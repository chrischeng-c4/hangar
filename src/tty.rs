//! A temporary, interactive PTY with a status-only return channel.
//! The calling CLI waits on its own socket. No terminal bytes are forwarded.
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::SyncSender,
    Arc,
};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::control::{ControlEnvelope, ControlResponse};
use crate::{find_session_location, show, ExitStatus, SessionId, Sessions, Shared, SpawnOptions};

#[derive(Serialize, Deserialize)]
struct Request {
    argv: Vec<String>,
    cwd: PathBuf,
    path: Option<String>,
    caller: Option<SessionId>,
}

pub(crate) fn run(socket: &Path, argv: Vec<String>) -> Result<(&'static str, i32), String> {
    let caller = std::env::var(crate::names::var!("SESSION_ID"))
        .ok()
        .filter(|_| crate::is_tab_owner(socket, crate::names::var!("TAB_SOCKET")))
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.parse()
                .map_err(|_| concat!("invalid ", crate::names::var_prefix!(), "SESSION_ID"))
        })
        .transpose()?;
    let request = Request {
        argv,
        cwd: std::env::current_dir().map_err(|e| e.to_string())?,
        path: std::env::var("PATH").ok(),
        caller,
    };
    let params = serde_json::to_value(request).map_err(|e| e.to_string())?;
    let result = crate::cli::send_request(socket, "tty.run", params)?;
    if result["cancelled"] == true {
        return Ok(("cancelled", 130));
    }
    if let Some(code) = result["code"].as_u64().filter(|v| *v <= 255) {
        return Ok((if code == 0 { "completed" } else { "failed" }, code as i32));
    }
    if let Some(sig) = result["signal"].as_u64().filter(|s| (1..=127).contains(s)) {
        return Ok((
            if sig == libc::SIGINT as u64 {
                "cancelled"
            } else {
                "terminated"
            },
            128 + sig as i32,
        ));
    }
    Err("missing or invalid terminal exit status".into())
}

pub(crate) struct Job {
    client: Arc<AtomicBool>,
    request_id: Value,
    reply: Option<SyncSender<ControlResponse>>,
}

impl Job {
    fn respond(&mut self, result: Value) {
        if let Some(tx) = self.reply.take() {
            let _ = tx.try_send(ControlResponse::ok(self.request_id.take(), result));
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if self.reply.is_some() {
            self.respond(json!({"cancelled": true}));
        }
    }
}

pub(crate) fn handle(shared: Shared, sessions: &Rc<Sessions>, envelope: ControlEnvelope) {
    let Some(client) = envelope.tty_client else {
        return;
    };
    if client.load(Ordering::Acquire) {
        let id = sessions
            .tty_jobs
            .borrow()
            .iter()
            .find_map(|(id, job)| Arc::ptr_eq(&job.client, &client).then_some(*id));
        if let Some(id) = id {
            finish(shared, sessions, id, None);
        }
        return;
    }
    let request_id = envelope.request.id;
    match open(shared, sessions, envelope.request.params) {
        Ok(id) => {
            sessions.tty_jobs.borrow_mut().insert(
                id,
                Job {
                    client,
                    request_id,
                    reply: Some(envelope.reply),
                },
            );
        }
        Err(err) => {
            let _ = envelope
                .reply
                .try_send(ControlResponse::err(request_id, err));
        }
    }
}

fn open(
    (state, set_state): Shared,
    sessions: &Rc<Sessions>,
    params: Value,
) -> Result<SessionId, String> {
    let req: Request = serde_json::from_value(params).map_err(|_| "invalid tty.run request")?;
    let mut argv = req.argv.into_iter();
    let program = argv
        .next()
        .filter(|p| !p.is_empty())
        .ok_or("missing terminal program")?;
    if !req.cwd.is_absolute() {
        return Err("tty.run requires an absolute working directory".into());
    }
    let (ws_idx, parent, workspace) = state
        .with(|h| {
            let parent = req.caller.or_else(|| h.shown_live())?;
            let (wi, ti) = find_session_location(h, parent)?;
            let ws = &h.workspaces[wi];
            let source = &ws.sessions[ti];
            (source.tty_parent.is_none() && source.exit.is_none())
                .then(|| (wi, parent, ws.name.clone()))
        })
        .ok_or(concat!(
            "no live originating ",
            crate::names::app!(),
            " tab"
        ))?;
    let mut options = SpawnOptions::new(program, req.cwd)
        .args(argv)
        .env(crate::names::var!("WORKSPACE"), workspace);
    if let Some(path) = req.path {
        options = options.env("PATH", path);
    }
    if let Some(sock) = sessions.control_socket() {
        options = options.env(crate::names::var!("SOCKET"), sock);
    }
    let binding = state.with(|h| {
        let mut b = h.profile.binding();
        if let Some((w, t)) = find_session_location(h, parent) {
            b.auth_source = h.workspaces[w].sessions[t].auth_source;
        }
        b
    });
    binding.prepare_shell(&mut options)?;
    let mut tab = sessions.open_tty(options, parent)?;
    tab.auth_source = binding.auth_source;
    let id = tab.live.expect("open_tty always returns a live session");
    show(set_state, &Some(Rc::clone(sessions)), |h| {
        h.selected = ws_idx;
        h.open_session(tab);
    });
    sessions.show(Some(id));
    Ok(id)
}

/// A soft-closed shell may still be alive for undo, but should never leave a
/// login prompt active for a task that no longer has a visible owner.
pub(crate) fn cancel_children(shared: Shared, sessions: &Rc<Sessions>, parent: SessionId) {
    if sessions.tty_jobs.borrow().is_empty() {
        return;
    }
    let ids = shared.0.with(|h| {
        h.profiles
            .iter()
            .flat_map(|p| &p.workspaces)
            .flat_map(|w| &w.sessions)
            .filter(|s| s.tty_parent == Some(parent))
            .filter_map(|s| s.live)
            .collect::<Vec<_>>()
    });
    for id in ids {
        finish(shared, sessions, id, None);
    }
}

/// Remove only this PTY. If the user went elsewhere while it was running,
/// preserve their selection and keyboard focus.
pub(crate) fn finish(
    (state, set_state): Shared,
    sessions: &Rc<Sessions>,
    id: SessionId,
    exit: Option<ExitStatus>,
) {
    let Some(mut job) = sessions.tty_jobs.borrow_mut().remove(&id) else {
        return;
    };
    let was_shown = state.with(|h| h.shown_live() == Some(id));
    let remove = |h: &mut crate::Rusterm| {
        let Some((wi, ti)) = find_session_location(h, id) else {
            return;
        };
        h.tab_menu = None;
        let binding = h.profile.binding();
        let ws = &mut h.workspaces[wi];
        let tab = ws.sessions.remove(ti);
        if ti == ws.selected {
            ws.selected = ws
                .sessions
                .iter()
                .position(|s| s.live == tab.tty_parent)
                .unwrap_or_else(|| ti.min(ws.sessions.len().saturating_sub(1)));
        } else if ti < ws.selected {
            ws.selected -= 1;
        }
        if ws.sessions.is_empty() {
            ws.sessions.push(sessions.start_in(
                &crate::tab_id::new(),
                ws.folder.as_deref(),
                Some(&ws.name),
                true,
                &binding,
            ));
        }
    };
    if was_shown {
        show(set_state, &Some(Rc::clone(sessions)), remove);
    } else {
        set_state.update(|h| h.in_owner(id, remove));
    }
    sessions.hard_close(id);
    if was_shown {
        sessions.show(state.with(crate::Rusterm::shown_live));
    }
    if let Some(status) = exit {
        job.respond(crate::exit_json(Some(status)));
    }
}

#[cfg(test)]
mod tests {
    use crate::{Program, Rusterm, Session, Status, Workspace};

    #[test]
    fn daemon_keeps_only_the_caller_while_tty_is_open() {
        use crate::{daemon::DaemonServer, daemon_client::DaemonClient, Launch, SpawnOptions};
        use std::sync::Arc;
        use std::time::{Duration, Instant};
        let base = std::path::PathBuf::from(format!("/tmp/hgr-tty-{}", std::process::id()));
        let control = base.with_extension("sock");
        let daemon = DaemonServer::start(base.with_extension("pty")).unwrap();
        let client = Arc::new(DaemonClient::connect(daemon.socket_path()).unwrap());
        let sock = control.clone();
        let mut app = weave_desktop::testing::Harness::open(800., 500., move |wake| {
            crate::window(
                move || wake.wake(),
                || {
                    Ok(Launch {
                        options: SpawnOptions::new("/bin/sh", "/tmp").args(["-c", "read x"]),
                        fallback: false,
                    })
                },
                surface_platform::Clipboard::memory(),
                |_, _| {},
                crate::sessions::default_folder_picker(),
                None,
                Some(sock),
                Arc::new(crate::notify::NoopNotifier),
                crate::DEFAULT_UNDO_GRACE,
                Some(client),
            )
        });
        // The shell starts on a thread of its own (#217).
        let deadline = Instant::now() + Duration::from_secs(60);
        let origin = loop {
            let layout = daemon.state().status().layout;
            let tab = layout.and_then(|l| l.workspaces.first()?.tabs.first()?.live);
            if let Some(id) = tab {
                break id;
            }
            assert!(Instant::now() < deadline, "the first shell did not start");
            app.draw();
            app.take_wake(Duration::from_millis(10));
        };
        let waiter = std::thread::spawn(move || {
            crate::cli::send_request(
                &control,
                "tty.run",
                serde_json::json!({
                    "argv":["/bin/sh", "-c", "test -t 0 && read x"],
                    "cwd":"/tmp", "caller":origin,
                }),
            )
        });
        let deadline = Instant::now() + Duration::from_secs(8);
        while app.runtime().dom().by_id("close-1").is_none() {
            assert!(Instant::now() < deadline, "temporary tab did not open");
            app.take_wake(Duration::from_millis(10));
        }
        let status = daemon.state().status();
        assert_eq!(status.sessions.len(), 1);
        let layout = status.layout.unwrap();
        assert_eq!(layout.workspaces[0].tabs.len(), 1);
        assert_eq!(layout.workspaces[0].tabs[0].live, Some(origin));
        app.runtime_mut().activate("close-1").unwrap();
        app.draw();
        while !waiter.is_finished() {
            assert!(Instant::now() < deadline);
            app.take_wake(Duration::from_millis(10));
        }
        assert_eq!(waiter.join().unwrap().unwrap()["cancelled"], true);
        assert_eq!(daemon.state().status().sessions[0].id, origin);
        drop(app);
        daemon.shutdown();
        daemon.join();
    }

    #[test]
    fn temporary_pty_is_not_saved_or_attached_to_daemon() {
        let mut parent = Session::new("repo", None, Program::Claude, Status::Running);
        parent.live = Some(0);
        let mut tty = Session::new("private", None, Program::Shell, Status::Running);
        tty.live = Some(90);
        tty.tty_parent = Some(0);
        let mut other = Session::new("other", None, Program::Shell, Status::Idle);
        other.live = Some(1);
        let mut app = Rusterm::new(vec![Workspace::new("w", vec![tty, other, parent])]);
        assert!(app.set_session_pinned(0, 0, true).is_none());
        let saved = app.saved();
        let daemon = app.daemon_layout();
        assert_eq!(saved.workspaces[0].tabs.len(), 2);
        assert_eq!(saved.workspaces[0].selected, 1);
        assert_eq!(daemon.workspaces[0].tabs.len(), 2);
        assert_eq!(daemon.workspaces[0].selected, 1);
        assert_eq!(daemon.workspaces[0].tabs[1].live, Some(0));
        assert_eq!(app.auto_nudge_sync_payload().1.len(), 2);
        app.select_session(1);
        assert_eq!(app.saved().workspaces[0].selected, 0);
    }
}
