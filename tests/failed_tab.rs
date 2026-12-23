//! A tab whose shell cannot start has a number of its own (#217). When rustermd
//! was not asked for the shell, the tab had the number that rustermd gives to
//! the next one, and then the two tabs had one terminal: what was typed for the
//! failed one went to the other.

mod support;

use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use rusterm::daemon::DaemonServer;
use rusterm::Launch;
use serde_json::{json, Value};
use support::{sh, PATIENCE};
use surface_platform::Clipboard;
use weave_desktop::testing::Harness;

struct App {
    window: Harness,
    control: PathBuf,
}

impl App {
    fn call(&mut self, method: &'static str, params: Value) -> Result<Value, String> {
        let (send, answer) = mpsc::channel();
        let control = self.control.clone();
        std::thread::spawn(move || {
            let _ = send.send(rusterm::control::send_request(&control, method, params));
        });
        let deadline = Instant::now() + PATIENCE;
        loop {
            self.window.draw();
            self.window.take_wake(Duration::from_millis(5));
            if let Ok(answer) = answer.try_recv() {
                return answer.map_err(|error| error.to_string());
            }
            assert!(Instant::now() < deadline, "no answer to {method}");
        }
    }

    /// Shows a tab and returns its number when it has one.
    fn show(&mut self, tab: usize) -> u64 {
        self.window
            .runtime_mut()
            .activate(&format!("session-{tab}"))
            .unwrap();
        let deadline = Instant::now() + PATIENCE;
        loop {
            let list = self.call("tab.list", json!({})).unwrap();
            if let Some(number) = list["tabs"][tab]["session_id"].as_u64() {
                return number;
            }
            assert!(Instant::now() < deadline, "tab {tab} has no number");
        }
    }

    fn reads(&mut self, number: u64, text: &str) {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let screen = self.call("tab.read", json!({ "session_id": number }));
            if screen.as_ref().is_ok_and(|s| s.to_string().contains(text)) {
                return;
            }
            assert!(Instant::now() < deadline, "no {text:?} in {screen:?}");
        }
    }
}

#[test]
fn a_tab_whose_shell_does_not_start_shares_its_number_with_no_other() {
    support::slow_app::empty_home();
    let scratch = support::Scratch::new("failed-tab");
    let dir = std::fs::canonicalize(&scratch.0).unwrap();
    let file = dir.join("workspaces.json");
    let tabs = [0; 4].map(|_| json!({ "folder": dir }));
    let state = json!({ "version": 1, "selected": 0, "workspaces": [
        { "name": "home", "folder": dir, "selected": 0, "tabs": tabs }
    ]});
    std::fs::write(&file, state.to_string()).unwrap();
    let socket = PathBuf::from(format!("/tmp/hg-ft-{}.sock", std::process::id()));
    let control = socket.with_extension("ctl");
    let server = DaemonServer::start(&socket).unwrap();
    // While this file is there, no shell is found.
    let no_shell = dir.join("no-shell");
    let missing = no_shell.clone();
    let (kept, at, ctl) = (file.clone(), socket.clone(), control.clone());
    let window = Harness::open(1100., 680., move |wake| {
        rusterm::live_app_with_daemon_and_control(
            move || wake.wake(),
            move || {
                if missing.exists() {
                    return Err("no shell".to_owned());
                }
                Ok(Launch {
                    options: sh("echo \"number:$RUSTERM_SESSION_ID.\"; exec cat"),
                    fallback: false,
                })
            },
            Clipboard::memory(),
            Some(kept.clone()),
            Arc::new(rusterm::notify::NoopNotifier),
            at.clone(),
            Some(ctl.clone()),
        )
    });
    let mut app = App { window, control };
    let numbers = [0, 1, 2, 3].map(|tab| {
        if tab % 2 == 1 {
            std::fs::write(&no_shell, "").unwrap();
        }
        let number = app.show(tab);
        let _ = std::fs::remove_file(&no_shell);
        number
    });
    let mut different = numbers.to_vec();
    different.sort_unstable();
    different.dedup();
    assert_eq!(different.len(), 4, "{numbers:?}");
    // Nothing reaches another tab through the failed one.
    let text = json!({ "session_id": numbers[1], "text": "lost" });
    assert!(app.call("tab.send", text).is_err());

    // Started again, it has the number of its new shell.
    app.show(1);
    app.window.draw();
    app.window.runtime_mut().activate("try-again").unwrap();
    app.window.draw();
    let number = app.show(1);
    assert!(!numbers.contains(&number), "{number} of {numbers:?}");
    app.reads(number, &format!("number:{number}."));
    assert!(app
        .call("tab.read", json!({ "session_id": numbers[1] }))
        .is_err());
    drop(app);
    server.state().shutdown();
}
