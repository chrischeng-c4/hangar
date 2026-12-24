//! Tabs that are resuming keep their conversation, name and pin through a
//! closed window, a stop of everything and a restart (#125). It runs alone in
//! its binary, as the arrival is set once per process.
//!
//! Temporary folders and sockets. The shell script stands in for a `claude`
//! that cannot be started: it takes the resume command and runs nothing, so
//! no look ever sees a Claude.

mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rusterm::daemon::DaemonServer;
use rusterm::daemon_client::DaemonClient;
use rusterm::Launch;
use serde_json::{json, Value};
use support::{sh, PATIENCE};
use surface_platform::Clipboard;
use weave_desktop::testing::Harness;

const WORKSPACES: usize = 3;
const TABS: usize = 20;
/// Longer than the time between the window's own looks.
const LOOKS: Duration = Duration::from_secs(7);

/// What the file has to say of the tabs, from start to end.
fn expected(folder: &str) -> Value {
    let workspaces: Vec<Value> = (0..WORKSPACES)
        .map(|w| {
            let tabs: Vec<Value> = (0..TABS)
                .map(|t| {
                    let n = w * TABS + t;
                    let mut tab = json!({
                        "tab_id": format!("00000000-0000-4000-8000-{n:012x}"),
                        "folder": folder,
                        "claude_session_id": format!("00000000-0000-4000-9000-{n:012x}"),
                        "session_name": format!("conversation {n}"),
                    });
                    if t < 2 {
                        tab["pinned"] = json!(true);
                    }
                    tab
                })
                .collect();
            // Quiet tabs stay in the strip, where `show_all` presses each.
            json!({
                "name": format!("ws-{w}"), "folder": folder, "selected": 1, "tabs": tabs,
                "keep_quiet_tabs": true,
            })
        })
        .collect();
    json!({ "version": 1, "selected": 0, "workspaces": workspaces })
}

/// The parts of a saved state that must not change.
fn kept(state: &Value) -> Vec<(String, Vec<[Value; 4]>)> {
    state["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|workspace| {
            let tabs = workspace["tabs"].as_array().unwrap().iter().map(|tab| {
                [
                    tab["tab_id"].clone(),
                    tab["claude_session_id"].clone(),
                    tab["session_name"].clone(),
                    json!(tab["pinned"] == true),
                ]
            });
            (
                workspace["name"].as_str().unwrap().to_owned(),
                tabs.collect(),
            )
        })
        .collect()
}

fn read(file: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap()
}

fn window(file: PathBuf, socket: PathBuf) -> Harness {
    // A control socket of this test: the default one is the user's.
    let control = socket.with_extension("ctl");
    Harness::open(1100., 680., move |wake| {
        rusterm::live_app_with_daemon_and_control(
            move || wake.wake(),
            || {
                Ok(Launch {
                    options: sh("read line; echo 'claude: command not found'; \
                                 while read line; do :; done"),
                    fallback: false,
                })
            },
            Clipboard::memory(),
            Some(file.clone()),
            Arc::new(rusterm::notify::NoopNotifier),
            socket.clone(),
            Some(control.clone()),
        )
    })
}

fn draw_for(harness: &mut Harness, time: Duration) {
    let until = Instant::now() + time;
    while Instant::now() < until {
        harness.draw();
        let _ = harness.take_wake(Duration::from_millis(30));
    }
}

/// Draws until the daemon runs this many tabs, and then past a look.
fn settle(harness: &mut Harness, socket: &Path, tabs: usize) {
    let deadline = Instant::now() + PATIENCE;
    loop {
        harness.draw();
        let status = DaemonClient::connect(socket).and_then(|client| client.status());
        if status.is_ok_and(|s| s.sessions.len() >= tabs) {
            break;
        }
        assert!(Instant::now() < deadline, "not every tab ran");
        let _ = harness.take_wake(Duration::from_millis(30));
    }
    draw_for(harness, LOOKS);
}

/// Shows every tab once: a saved tab starts then (#217).
fn show_all(harness: &mut Harness) {
    for w in 0..WORKSPACES {
        for t in 0..TABS {
            for id in [format!("workspace-{w}"), format!("session-{t}")] {
                harness.runtime_mut().activate(&id).expect("a tab");
                harness.draw();
            }
        }
    }
}

/// ⌘Q and "stop all", pressed again when it asks, until the window closes.
fn stop_all(harness: &mut Harness) {
    assert!(!harness.runtime_mut().request_close().expect("close"));
    harness.draw();
    harness.runtime_mut().activate("quit-stop-all").unwrap();
    let deadline = Instant::now() + PATIENCE;
    loop {
        harness.draw();
        if harness.runtime_mut().take_close() {
            return;
        }
        assert!(Instant::now() < deadline, "the window did not close");
        let _ = harness.take_wake(Duration::from_millis(200));
        harness.draw();
        let _ = harness.runtime_mut().activate("stop-confirm");
    }
}

#[test]
fn resuming_tabs_keep_their_conversation_through_close_stop_and_restart() {
    let scratch = support::Scratch::new("restart-attach");
    let home = std::fs::canonicalize(&scratch.0).unwrap();
    let channel = home.join("Library/Application Support/rusterm");
    std::fs::create_dir_all(&channel).unwrap();
    let file = channel.join("workspaces.json");
    let start = expected(&home.to_string_lossy());
    std::fs::write(&file, serde_json::to_vec(&start).unwrap()).unwrap();
    let socket =
        |name: &str| PathBuf::from(format!("/tmp/hg-ra-{}-{name}.sock", std::process::id()));

    // The first window resumes every tab, and is closed while they resume.
    let all = WORKSPACES * TABS;
    let old = socket("old");
    let server = DaemonServer::start(&old).expect("start daemon");
    let mut first = window(file.clone(), old.clone());
    show_all(&mut first);
    settle(&mut first, &old, all);
    assert!(!first.runtime_mut().request_close().expect("close"));
    first.draw();
    first.runtime_mut().activate("quit-detach").unwrap();
    first.draw();
    drop(first);
    assert_eq!(kept(&read(&file)), kept(&start), "after the first window");

    // The second window attaches, and stops everything.
    let mut second = window(file.clone(), old.clone());
    settle(&mut second, &old, all);
    assert_eq!(kept(&read(&file)), kept(&start), "after attaching again");
    stop_all(&mut second);
    drop(second);
    server.join();
    assert_eq!(kept(&read(&file)), kept(&start), "after the stop");

    // The new window of a restart, on a new rustermd.
    let mut ended = std::process::Command::new("/usr/bin/true").spawn().unwrap();
    let pid = ended.id();
    ended.wait().unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let marker = json!({
        "token": "tok",
        "old": { "pid": pid, "started": 1 },
        "build": "0.0.0+abcdef0",
        "state": "requested",
        "created": now,
    });
    std::fs::write(channel.join("restart.json"), marker.to_string()).unwrap();
    rusterm::prepare_restart(Some("tok"), Some(home.clone().into())).unwrap();

    let new = socket("new");
    let server = DaemonServer::start(&new).expect("start daemon");
    let mut third = window(file.clone(), new.clone());
    // The shown tab and the first pinned ones start; none is lost.
    settle(&mut third, &new, 5);
    let marker = read(&channel.join("restart.json"));
    assert_eq!(marker["state"], "attached", "{marker}");
    assert_eq!(marker["tabs"], WORKSPACES * TABS, "{marker}");
    assert_eq!(kept(&read(&file)), kept(&start), "after the restart");
    drop(third);
    DaemonClient::connect(&new).unwrap().shutdown().unwrap();
    server.join();
}
