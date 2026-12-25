//! What waits and goes on in the window: a command or a dialog that needs a
//! thread of its own for git, the disk or `rustermd`, and a command for a tab
//! whose shell is still starting. The rules are in
//! `docs/window-and-rustermd.md`.

use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

use serde_json::Value;

use crate::control::{is_thread_refused, Call, ControlResponse};
use crate::sessions::Sessions;
use crate::{Rusterm, Shared};

/// Run by the thread of the window.
pub(crate) type OnWindow = Box<dyn FnOnce(Shared, &Rc<Sessions>) + Send>;
/// The same, for what stays in the thread of the window.
pub(crate) type Waiting = Box<dyn FnOnce(Shared, &Rc<Sessions>)>;

/// The answer to a control request.
pub(crate) enum Reply {
    Now(Value),
    /// It waits for a terminal, rustermd or the disk, so it is worked out on a
    /// thread of its own.
    Later(Work),
    /// The same, and then the window goes on.
    Then(Step),
    /// The window goes on when the tab with this id has its shell, or is gone.
    WithShell(String, Next),
}

/// The flag says that the caller went away.
pub(crate) type Work = Box<dyn FnOnce(&Arc<AtomicBool>) -> Result<Value, String> + Send>;
/// The second step, on a thread. It returns the third one.
pub(crate) type Step = Box<dyn FnOnce(&Call) -> Third + Send>;
/// The third step, in the window.
pub(crate) type Third =
    Box<dyn FnOnce(Shared, &Rc<Sessions>, &Call) -> Result<Reply, String> + Send>;
pub(crate) type Next = Box<dyn FnOnce(Shared, &Rc<Sessions>, &Call) -> Result<Reply, String>>;

/// A request that waits for its answer.
pub(crate) struct Pending {
    pub id: Value,
    pub reply: mpsc::SyncSender<ControlResponse>,
    pub call: Call,
}

impl Pending {
    fn send(&self, result: Result<Value, String>) {
        // A caller that was told of a time-out does not listen any more.
        let _ = self.reply.send(response(self.id.clone(), result));
    }
}

fn response(id: Value, result: Result<Value, String>) -> ControlResponse {
    match result {
        Ok(value) => ControlResponse::ok(id, value),
        Err(error) => ControlResponse::err(id, error),
    }
}

/// Runs `work` on a thread of its own. Without one it is dropped.
fn on_a_thread(work: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    if is_thread_refused() {
        return Err(std::io::Error::other("refused"));
    }
    let thread = std::thread::Builder::new().name("control".into());
    thread.spawn(work).map(drop)
}

/// Answers `pending`, now or when what it waits for is there.
pub(crate) fn answer(
    shared: Shared,
    sessions: &Rc<Sessions>,
    pending: Pending,
    result: Result<Reply, String>,
) {
    match result {
        Ok(Reply::Now(value)) => pending.send(Ok(value)),
        Err(error) => pending.send(Err(error)),
        Ok(Reply::Later(work)) => {
            let (reply, id) = (pending.reply.clone(), pending.id.clone());
            let gone = Arc::clone(&pending.call.gone);
            let started = on_a_thread(move || {
                let _ = reply.send(response(id, work(&gone)));
            });
            if let Err(error) = started {
                // A text in the queue is not typed after this error. What the
                // window did before it stays.
                pending.call.gone.store(true, Ordering::SeqCst);
                pending.call.is_in_doubt();
                pending.send(Err(format!("cannot start a thread: {error}")));
            }
        }
        Ok(Reply::Then(step)) => {
            let call = pending.call.clone();
            let (reply, id) = (pending.reply.clone(), pending.id.clone());
            let started = off_window(
                shared,
                sessions,
                move || step(&call),
                move |shared, sessions, third| {
                    let result = third(shared, sessions, &pending.call);
                    answer(shared, sessions, pending, result);
                },
            );
            let (Err(error), Some(back)) = (started, sessions.way_back()) else {
                return;
            };
            // After what the step has sent back when it was dropped.
            back.send(Box::new(move |_, _| {
                let _ = reply.send(response(id, Err(error)));
            }));
        }
        Ok(Reply::WithShell(tab_id, next)) => {
            sessions.when_it_has_a_shell(
                tab_id,
                Box::new(move |shared, sessions| {
                    let result = next(shared, sessions, &pending.call);
                    answer(shared, sessions, pending, result);
                }),
            );
        }
    }
}

/// Runs `work` on a thread of its own, and `then` in the window with what it
/// made. Without a way back, as in a window of a unit test, both run here.
/// Nothing runs when there is no thread: both are dropped, and the error says
/// why.
pub(crate) fn off_window<T: Send + 'static>(
    shared: Shared,
    sessions: &Rc<Sessions>,
    work: impl FnOnce() -> T + Send + 'static,
    then: impl FnOnce(Shared, &Rc<Sessions>, T) + Send + 'static,
) -> Result<(), String> {
    let Some(back) = sessions.way_back() else {
        let made = work();
        then(shared, sessions, made);
        return Ok(());
    };
    let started = on_a_thread(move || {
        let made = work();
        back.send(Box::new(move |shared, sessions| {
            then(shared, sessions, made);
        }));
    });
    started.map_err(|error| {
        let error = format!("cannot start a thread: {error}");
        eprintln!("{}: {error}", crate::names::CLI);
        error
    })
}

/// Goes on with what waited for a shell that is there now, in the order in
/// which it began to wait.
pub(crate) fn run_waiting(shared: Shared, sessions: &Rc<Sessions>) {
    let ready = sessions.take_waiting(|tab_id| {
        shared.0.with(|h| {
            h.tab_by_id(tab_id)
                .is_some_and(|tab| tab.live.is_none() && tab.starting.is_some())
        })
    });
    for then in ready {
        then(shared, sessions);
    }
}

impl Rusterm {
    fn tab_by_id(&self, tab_id: &str) -> Option<&crate::Session> {
        let all = self.profiles.iter().flat_map(|p| &p.workspaces);
        all.flat_map(|w| &w.sessions)
            .find(|tab| tab.tab_id == tab_id)
    }

    /// The profile of the tab, also when that is not the shown one.
    pub(crate) fn profile_of_tab(&self, tab_id: &str) -> Option<usize> {
        self.profiles.iter().position(|profile| {
            let mut tabs = profile.workspaces.iter().flat_map(|w| &w.sessions);
            tabs.any(|tab| tab.tab_id == tab_id)
        })
    }

    pub(crate) fn profile_with_id(&self, id: &str) -> Option<usize> {
        self.profiles.iter().position(|p| p.profile.id == id)
    }

    pub(crate) fn profile_of_workspace(&self, key: u64) -> Option<usize> {
        self.profiles
            .iter()
            .position(|profile| profile.workspaces.iter().any(|w| w.key.number() == key))
    }

    /// The place of the workspace in the profile that is looked at.
    pub(crate) fn workspace_of(&self, key: u64) -> Option<usize> {
        self.workspaces.iter().position(|w| w.key.number() == key)
    }
}

/// Runs `apply` and then `put_back`, also when `apply` panics. The panic goes
/// on after that: what still runs then, such as the save of the workspaces,
/// must not see what was only set for `apply` (#246).
pub(crate) fn then_put_back<S: ?Sized, T>(
    state: &mut S,
    apply: impl FnOnce(&mut S) -> T,
    put_back: impl FnOnce(&mut S),
) -> T {
    let result = catch_unwind(AssertUnwindSafe(|| apply(state)));
    put_back(state);
    result.unwrap_or_else(|panic| resume_unwind(panic))
}

/// Runs `apply` with the profile at `target` as the one that is looked at.
/// The window goes on to show the profile that it shows.
pub(crate) fn in_profile<T>(
    shared: Shared,
    sessions: &Rc<Sessions>,
    target: usize,
    apply: impl FnOnce() -> T,
) -> T {
    let current = shared.0.with(|h| h.profile_index);
    if current == target {
        return apply();
    }
    weave_reactive::batch(|| {
        sessions.background_request.set(true);
        shared.1.update(|h| h.profile_index = target);
        then_put_back(
            &mut (),
            |()| apply(),
            |()| {
                shared.1.update(|h| h.profile_index = current);
                sessions.background_request.set(false);
                sessions.show(shared.0.with(Rusterm::shown_live));
            },
        )
    })
}

/// The profile that is looked at for a moment, and a panic in that moment (#246).
#[cfg(test)]
mod tests {
    use weave_reactive::signal;

    use super::*;
    use crate::{Clipboard, ProfileState, Program, Session, Status, Workspace};

    const OTHERS_TAB: u64 = 7;

    /// Shows the first profile. The second one has the tab.
    fn two_profiles() -> Rusterm {
        let mut rusterm = Rusterm::new(vec![Workspace::new("shown", Vec::new())]);
        let mut tab = Session::new("~", None, Program::Shell, Status::Idle);
        tab.live = Some(OTHERS_TAB);
        rusterm.profiles.push(ProfileState {
            workspaces: vec![Workspace::new("other", vec![tab])],
            ..Default::default()
        });
        rusterm
    }

    /// The message of the panic in `run`.
    fn panic_of(run: impl FnOnce()) -> &'static str {
        let panic = catch_unwind(AssertUnwindSafe(run)).expect_err("a panic");
        panic.downcast_ref::<&str>().expect("its message")
    }

    #[test]
    fn a_change_for_a_tab_of_another_profile_sees_that_profile() {
        let mut rusterm = two_profiles();
        let mut seen = None;
        rusterm.in_owner(OTHERS_TAB, |h| {
            seen = Some((h.profile_index, h.workspaces[0].name.clone()));
        });
        assert_eq!(seen, Some((1, "other".to_owned())));
        assert_eq!(rusterm.profile_index, 0);
    }

    #[test]
    fn a_panic_in_a_change_for_another_profile_puts_the_shown_one_back() {
        let mut rusterm = two_profiles();
        let message = panic_of(|| rusterm.in_owner(OTHERS_TAB, |_| panic!("in the change")));
        assert_eq!(message, "in the change");
        assert_eq!(rusterm.profile_index, 0);
    }

    /// Runs `check` with the two profiles and sessions without a shell.
    fn in_window(check: impl FnOnce(Shared, &Rc<Sessions>) + 'static) {
        let ran = Rc::new(std::cell::Cell::new(false));
        let done = Rc::clone(&ran);
        let _app = weave_desktop::WeaveApp::new(
            || {},
            move |cx| {
                let (woken, _) = cx.channel();
                let (answered, _) = cx.channel();
                let (telemetry, _) = cx.channel();
                let (sys, _) = cx.channel();
                let sessions = Rc::new(Sessions::new(
                    || Err("no shell".to_owned()),
                    Clipboard::memory(),
                    woken,
                    answered,
                    telemetry,
                    sys,
                    Arc::new(|_, _| {}),
                ));
                check(signal(two_profiles()), &sessions);
                done.set(true);
                || surface_app::View::new(surface::Node::new(surface::Role::Group, "test"))
            },
        );
        assert!(ran.get(), "the check did not run");
    }

    #[test]
    fn a_command_for_another_profile_sees_that_profile() {
        in_window(|shared, sessions| {
            let seen = in_profile(shared, sessions, 1, || {
                (
                    shared.0.with(|h| h.profile_index),
                    sessions.background_request.get(),
                )
            });
            assert_eq!(seen, (1, true));
            assert_eq!(shared.0.with(|h| h.profile_index), 0);
            assert!(!sessions.background_request.get());
        });
    }

    #[test]
    fn a_panic_in_a_command_for_another_profile_puts_the_shown_one_back() {
        in_window(|shared, sessions| {
            let message = panic_of(|| in_profile(shared, sessions, 1, || panic!("in the command")));
            assert_eq!(message, "in the command");
            assert_eq!(shared.0.with(|h| h.profile_index), 0);
            assert!(!sessions.background_request.get());
        });
    }
}
