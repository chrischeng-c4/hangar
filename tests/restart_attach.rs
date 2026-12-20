//! A restart that stopped all tabs (#125): the new window, on a new `hangard`,
//! has the tabs that were saved before the stop and says it attached. It runs
//! alone in its binary, as the arrival is set once per process.
//!
//! Temporary folders, temporary sockets and a shell script for `claude`.

mod support;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use hangar::daemon::DaemonServer;
use hangar::daemon_client::DaemonClient;
use hangar::Launch;
use support::{sh, PATIENCE};
use surface_platform::Clipboard;
use weave_desktop::testing::Harness;

const SHELL: &str = "00000000-0000-4000-8000-00000000000a";
const CLAUDE: &str = "00000000-0000-4000-8000-00000000000b";

fn tab_ids(file: &Path) -> BTreeSet<String> {
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    saved["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|workspace| workspace["tabs"].as_array().unwrap())
        .filter_map(|tab| tab["tab_id"].as_str().map(str::to_owned))
        .collect()
}

fn window(file: PathBuf, socket: PathBuf) -> Harness {
    // A control socket of this test: the default one is the user's.
    let control = socket.with_extension("ctl");
    Harness::open(1100., 680., move |wake| {
        hangar::live_app_with_daemon_and_control(
            move || wake.wake(),
            || {
                Ok(Launch {
                    // Stands in for the shell and for `claude`.
                    options: sh("echo ready; while read line; do :; done"),
                    fallback: false,
                })
            },
            Clipboard::memory(),
            Some(file.clone()),
            Arc::new(hangar::notify::NoopNotifier),
            socket.clone(),
            Some(control.clone()),
        )
    })
}

/// Draws until the daemon at `socket` runs the tab `id`.
fn wait_for_tab(harness: &mut Harness, socket: &Path, id: &str) {
    let deadline = Instant::now() + PATIENCE;
    loop {
        harness.draw();
        let status = DaemonClient::connect(socket).and_then(|client| client.status());
        if status.is_ok_and(|s| s.sessions.iter().any(|s| s.tab_id.as_deref() == Some(id))) {
            return;
        }
        assert!(Instant::now() < deadline, "tab {id} never ran");
        let _ = harness.take_wake(std::time::Duration::from_millis(30));
    }
}

#[test]
fn the_new_window_after_a_stop_has_the_saved_tabs_and_says_it_attached() {
    let scratch = support::Scratch::new("restart-attach");
    let home = std::fs::canonicalize(&scratch.0).unwrap();
    let channel = home.join("Library/Application Support/hangar");
    std::fs::create_dir_all(&channel).unwrap();
    let file = channel.join("workspaces.json");
    let folder = home.to_string_lossy();
    let saved = serde_json::json!({
        "version": 1,
        "selected": 0,
        "workspaces": [{
            "name": "home",
            "folder": folder,
            "selected": 0,
            "tabs": [
                { "tab_id": SHELL, "folder": folder },
                { "tab_id": CLAUDE, "folder": folder, "claude_session_id": "conversation-1" },
            ],
        }],
    });
    std::fs::write(&file, serde_json::to_vec(&saved).unwrap()).unwrap();
    let socket =
        |name: &str| PathBuf::from(format!("/tmp/hg-ra-{}-{name}.sock", std::process::id()));

    // The old window, and then every tab and its hangard stop.
    let old = socket("old");
    let server = DaemonServer::start(&old).expect("start daemon");
    let mut first = window(file.clone(), old.clone());
    wait_for_tab(&mut first, &old, CLAUDE);
    drop(first);
    DaemonClient::connect(&old).unwrap().shutdown().unwrap();
    server.join();
    let before = tab_ids(&file);
    assert_eq!(
        before,
        BTreeSet::from([SHELL.to_owned(), CLAUDE.to_owned()])
    );

    // The handoff of an old window whose process has ended.
    let mut ended = std::process::Command::new("/usr/bin/true").spawn().unwrap();
    let pid = ended.id();
    ended.wait().unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let marker = serde_json::json!({
        "token": "tok",
        "old": { "pid": pid, "started": 1 },
        "build": "0.0.0+abcdef0",
        "state": "requested",
        "created": now,
    });
    std::fs::write(channel.join("restart.json"), marker.to_string()).unwrap();
    hangar::prepare_restart(Some("tok"), Some(home.clone().into())).unwrap();

    let new = socket("new");
    let server = DaemonServer::start(&new).expect("start daemon");
    let mut second = window(file.clone(), new.clone());
    wait_for_tab(&mut second, &new, CLAUDE);
    let marker: serde_json::Value =
        serde_json::from_slice(&std::fs::read(channel.join("restart.json")).unwrap()).unwrap();
    assert_eq!(marker["state"], "attached", "{marker}");
    assert_eq!(marker["tabs"], 2, "{marker}");
    assert_eq!(tab_ids(&file), before);
    drop(second);
    DaemonClient::connect(&new).unwrap().shutdown().unwrap();
    server.join();
}
