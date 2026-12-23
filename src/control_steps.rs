//! A control command in up to three steps: the window, a thread, and the
//! window again (`docs/window-and-rustermd.md`, "Control commands").

use std::rc::Rc;
use std::sync::mpsc::SyncSender;

use serde_json::Value;

use crate::control::{Call, ControlResponse};
use crate::sessions::{Sessions, Started};
use crate::{Reply, Shared};

/// Work for the thread of the window.
pub(crate) type WindowStep = Box<dyn FnOnce(Shared, &Rc<Sessions>) + Send>;
/// The last step of a command, in the profile of its caller.
pub(crate) type Apply = Box<dyn FnOnce(Shared, &Rc<Sessions>) -> Result<Reply, String> + Send>;
/// The step before it, which may wait.
pub(crate) type Job = Box<dyn FnOnce(&Call) -> Result<Apply, String> + Send>;
/// What is done with a tab whose shell runs.
type Next = Box<dyn FnOnce(Shared, &Rc<Sessions>) -> Result<Reply, String> + Send>;

/// Who waits for the answer of a command, and where it is carried out.
pub(crate) struct Asker {
    pub(crate) reply: SyncSender<ControlResponse>,
    pub(crate) id: Value,
    pub(crate) call: Call,
    pub(crate) profile: String,
}

impl Asker {
    fn answer(self, result: Result<Value, String>) {
        let response = match result {
            Ok(value) => ControlResponse::ok(self.id, value),
            Err(error) => ControlResponse::err(self.id, error),
        };
        let _ = self.reply.send(response);
    }
}

/// Answers, or goes on with the next step of the command.
pub(crate) fn go_on(sessions: &Rc<Sessions>, asker: Asker, result: Result<Reply, String>) {
    match result {
        Ok(Reply::Now(value)) => asker.answer(Ok(value)),
        Err(error) => asker.answer(Err(error)),
        Ok(Reply::Later(work)) => on_a_thread(asker, move |asker| {
            let result = work(&asker.call.gone);
            asker.answer(result);
        }),
        Ok(Reply::Then(job)) => {
            let Some(steps) = sessions.steps() else {
                return asker.answer(Err("the window takes no more steps".to_owned()));
            };
            on_a_thread(asker, move |asker| match job(&asker.call) {
                Err(error) => asker.answer(Err(error)),
                Ok(apply) => {
                    let step: WindowStep = Box::new(move |shared, sessions| {
                        let place = shared.0.with(|h| {
                            let mut all = h.profiles.iter();
                            all.position(|p| p.profile.id == asker.profile)
                        });
                        let result = match place {
                            Some(place) => crate::in_profile(shared, sessions, place, || {
                                apply(shared, sessions)
                            }),
                            None => Err("the profile was removed in the meantime".to_owned()),
                        };
                        go_on(sessions, asker, result);
                    });
                    let _ = steps.send(step);
                }
            });
        }
    }
}

fn on_a_thread(asker: Asker, work: impl FnOnce(Asker) + Send + 'static) {
    let (reply, id, call) = (asker.reply.clone(), asker.id.clone(), asker.call.clone());
    let started = if crate::control::is_thread_refused() {
        drop(work);
        Err(std::io::Error::other("a test refused it"))
    } else {
        let thread = std::thread::Builder::new().name("control".into());
        thread.spawn(move || work(asker))
    };
    if let Err(error) = started {
        // A text in the queue is not typed after this error.
        call.gone.store(true, std::sync::atomic::Ordering::SeqCst);
        let error = format!("cannot start a thread: {error}");
        let _ = reply.send(ControlResponse::err(id, error));
    }
}

/// The caller heard of a time-out before the tab was there. It may have tried
/// again, so nothing is opened for it.
pub(crate) fn still_wanted(call: &Call) -> Result<(), String> {
    wanted(!call.is_told())
}

/// As [`still_wanted`], at the begin of the last step.
pub(crate) fn last_step(call: &Call) -> Result<(), String> {
    wanted(call.apply())
}

fn wanted(is_it: bool) -> Result<(), String> {
    match is_it {
        true => Ok(()),
        false => Err("the caller did not wait".to_owned()),
    }
}

/// Starts the shell of the tab `tab_id`, which has none, and does `next`.
pub(crate) fn start_tab(
    (state, _): Shared,
    sessions: &Rc<Sessions>,
    tab_id: String,
    visible: bool,
    next: Next,
) -> Result<Reply, String> {
    let gone = || format!("no tab with id {tab_id}");
    let (path, workspace, binding) = state
        .with(|h| {
            let (w, t) = crate::find_tab(h, &tab_id)?;
            let (ws, mut binding) = (&h.workspaces[w], h.profile.binding());
            let tab = &ws.sessions[t];
            binding.auth_source = tab.auth_source;
            // A plain shell in such a tab would lose its conversation.
            Some(match tab.has_conversation() {
                true => Err(crate::not_started(tab)),
                false => Ok((tab.path.clone(), ws.name.clone(), binding)),
            })
        })
        .ok_or_else(gone)??;
    let start = sessions.begin_start(&tab_id, &workspace, visible, &binding)?;
    Ok(Reply::Then(Box::new(move |call| {
        call.waits("the shell of the tab did not start in time, so nothing was done".to_owned());
        let mut started = start.run(path)?;
        let call = call.clone();
        Ok(Box::new(move |shared, sessions| {
            // Two starts for one tab can have been given one shell.
            sessions.keep_attached(&mut started);
            last_step(&call)?;
            put_shell(shared, sessions, &tab_id, started)?;
            next(shared, sessions)
        }))
    })))
}

/// Gives the tab its shell, unless another command was faster.
fn put_shell(
    (state, set_state): Shared,
    sessions: &Rc<Sessions>,
    tab_id: &str,
    started: Started,
) -> Result<(), String> {
    let live = state
        .with(|h| crate::find_tab(h, tab_id).map(|(w, t)| h.workspaces[w].sessions[t].live))
        .ok_or("the tab was closed in the meantime")?;
    if live.is_some() {
        return Ok(());
    }
    let session = sessions.finish_start(started)?;
    set_state.update(|h| {
        if let Some((w, t)) = crate::find_tab(h, tab_id) {
            let shown = h.selected == w && h.workspaces[w].selected == t;
            let tab = &mut h.workspaces[w].sessions[t];
            crate::apply_started_session(tab, session);
            // The tab was shown on the way, and its own shell comes later. That
            // one is closed when it finds this one.
            if tab.starting.take().is_some() {
                if let Some(live) = tab.live.and_then(|id| sessions.live(id)) {
                    live.set_visible(shown && !sessions.background_request.get());
                }
            }
        }
    });
    let (global, map) = state.with(crate::Rusterm::auto_nudge_sync_payload);
    sessions.sync_auto_nudge(global, map);
    Ok(())
}
