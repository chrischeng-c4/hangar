//! The window does not read the transcripts itself when a tab that waits for a
//! conversation shows another one (#298). The rules are in
//! docs/window-and-rustermd.md, "The conversation of a tab".
//!
//! Every folder and socket is temporary, and so is the home folder. A shell
//! script stands in for the shell and its `claude`.

mod support;

use std::process::{Child, Command};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rusterm::resume_guard::transcripts_read_by_this_thread;
use rusterm::Launch;
use serde_json::{json, Value};
use support::sh;
use support::slow_daemon::SlowDaemon;
use surface_platform::Clipboard;
use weave_desktop::testing::Harness;

const TAB: &str = "00000000-0000-4000-8000-000000000001";
/// The tab waits for x, which went on in y.
const X: &str = "00000000-0000-4000-9000-000000000001";
const Y: &str = "00000000-0000-4000-9000-000000000002";
const PATIENCE: Duration = Duration::from_secs(60);

/// Another program that has x, so that the tab goes on waiting for it.
struct Holder(Child);

impl Drop for Holder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_thread_reads_where_the_conversation_went_on() {
    let home = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("resume-look");
    let _ = std::fs::remove_dir_all(&home);
    let claude = home.join(".claude");
    std::fs::create_dir_all(claude.join("sessions")).unwrap();
    std::fs::create_dir_all(claude.join("projects/p")).unwrap();
    let home = home.canonicalize().unwrap();
    std::env::set_var("HOME", &home);
    std::env::remove_var("CLAUDE_CONFIG_DIR");

    let transcript = |id: &str, lines: &[Value]| {
        let lines: String = lines.iter().map(|line| format!("{line}\n")).collect();
        std::fs::write(claude.join(format!("projects/p/{id}.jsonl")), lines).unwrap();
    };
    let said = json!({ "type": "user", "message": { "content": "hi" } });
    let moved = json!({
        "type": "continued-in", "sessionId": X, "continuedInSessionId": Y,
    });
    transcript(X, &[said.clone(), moved]);
    transcript(Y, &[said]);
    let holder = Holder(Command::new("/bin/sleep").arg("120").spawn().unwrap());
    let session = |pid: &str, id: &str| {
        let file = claude.join(format!("sessions/{pid}.json"));
        let body = json!({ "sessionId": id, "pid": pid.parse::<u32>().unwrap() });
        std::fs::write(file, body.to_string()).unwrap();
    };
    session(&holder.0.id().to_string(), X);

    let file = home.join("workspaces.json");
    let tab = json!({ "tab_id": TAB, "folder": home, "waiting_claude_session_id": X });
    let state = json!({ "version": 1, "selected": 0, "workspaces": [
        { "name": "home", "folder": home, "selected": 0, "tabs": [tab] },
    ] });
    std::fs::write(&file, state.to_string()).unwrap();

    let daemon = SlowDaemon::start("look");
    let pid = home.join("pid");
    let script = format!(
        r#"echo $$ > '{}'; printf '$ '; while read line; do :; done"#,
        pid.display()
    );
    let options = sh(&script)
        .env("HOME", home.display().to_string())
        .env("HISTFILE", "/dev/null");
    let (kept, socket) = (file.clone(), daemon.socket.clone());
    let mut window = Harness::open(1280., 800., move |wake| {
        rusterm::live_app_with_daemon_and_control(
            move || wake.wake(),
            move || {
                Ok(Launch {
                    options: options.clone(),
                    fallback: false,
                })
            },
            Clipboard::memory(),
            Some(kept.clone()),
            Arc::new(rusterm::notify::NoopNotifier),
            socket.clone(),
            None,
        )
    });
    let mut wait = |what: &str, done: &dyn Fn() -> bool| {
        let deadline = Instant::now() + PATIENCE;
        while !done() {
            let now = std::fs::read_to_string(&file);
            assert!(Instant::now() < deadline, "no {what}: {now:?}");
            window.draw();
            window.take_wake(Duration::from_millis(20));
        }
    };
    let shell = || std::fs::read_to_string(&pid).unwrap_or_default();
    wait("shell", &|| shell().ends_with('\n'));

    let before = transcripts_read_by_this_thread();
    session(shell().trim(), Y);
    let saved = || {
        let state: Value = serde_json::from_slice(&std::fs::read(&file).ok()?).ok()?;
        Some(state["workspaces"][0]["tabs"][0].clone())
    };
    wait("new conversation", &|| {
        saved().is_some_and(|tab| tab["claude_session_id"] == Y)
    });
    let tab = saved().unwrap();
    assert!(tab["waiting_claude_session_id"].is_null(), "{tab}");
    assert_eq!(
        transcripts_read_by_this_thread(),
        before,
        "the thread of the window has read transcripts"
    );
}
