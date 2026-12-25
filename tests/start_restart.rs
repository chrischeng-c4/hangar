//! The window of a restart that is closed before it has its tabs (#352): the
//! restart has failed, and does not hold up the next one. It runs alone in its
//! binary, as the arrival is set once per process.

mod support;

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusterm::daemon::SpawnSessionRequest;
use rusterm::daemon_client::DaemonClient;
use rusterm::old_install::MacProcesses;
use serde_json::{json, Value};
use support::slow_app::{empty_home, ECHO};
use support::slow_daemon::SlowDaemon;
use support::start_host::Host;
use support::{sh, Scratch};

const CLOSED: &str = "the window was closed before the tabs were there";

fn read(marker: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(marker).unwrap()).unwrap()
}

fn set_state(marker: &Path, state: &str) {
    let mut value = read(marker);
    value["state"] = state.into();
    value.as_object_mut().unwrap().remove("reason");
    std::fs::write(marker, value.to_string()).unwrap();
}

#[test]
fn a_restart_whose_window_is_closed_without_tabs_has_failed() {
    empty_home();
    let home = Scratch::new("start-restart");
    let channel = home.0.join("Library/Application Support/rusterm");
    std::fs::create_dir_all(&channel).unwrap();
    let marker = channel.join("restart.json");
    let mut ended = std::process::Command::new("/usr/bin/true").spawn().unwrap();
    let pid = ended.id();
    ended.wait().unwrap();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let asked = json!({
        "token": "tok",
        "old": { "pid": pid, "started": 1 },
        "build": "0.0.0+abcdef0",
        "state": "requested",
        "created": now.as_secs(),
    });
    std::fs::write(&marker, asked.to_string()).unwrap();
    rusterm::prepare_restart(Some("tok"), Some(home.0.clone().into())).unwrap();
    assert_eq!(read(&marker)["state"], "started");

    // Closed on the page of the wait.
    let daemon = SlowDaemon::start("start-restart");
    let direct = DaemonClient::connect(&daemon.direct).unwrap();
    let tab = SpawnSessionRequest::from_options("w".into(), sh(ECHO), false);
    direct.spawn_session(tab).unwrap();
    daemon.hold(&["status"], Duration::from_secs(45));
    let mut host = Host::open(daemon.socket.clone(), sh(ECHO), None);
    host.wait("page of the wait", |h| h.has("waiting-close"));
    assert_eq!(read(&marker)["state"], "started", "it can still attach");
    host.press("waiting-close");
    assert!(host.runtime.take_close());
    drop(host);
    let said = read(&marker);
    assert_eq!(
        (&said["state"], &said["reason"]),
        (&"failed".into(), &CLOSED.into())
    );
    daemon.release();

    // Closed on a page that says why there are no tabs.
    set_state(&marker, "started");
    let socket = PathBuf::from(format!("/tmp/rt-restart-{}.sock", std::process::id()));
    let record = PathBuf::from(format!("{}.stopping", socket.display()));
    let mut ending = std::process::Command::new("/bin/sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let started = MacProcesses.one(ending.id()).unwrap().started_us;
    std::fs::write(&record, format!("daemon {} {started}\n", ending.id())).unwrap();
    let mut host = Host::open(socket, sh(ECHO), None);
    host.wait("page of the stop", |h| {
        h.texts().contains("Your tabs are still ending")
    });
    drop(host);
    ending.kill().unwrap();
    ending.wait().unwrap();
    let _ = std::fs::remove_file(record);
    let said = read(&marker);
    assert_eq!(
        (&said["state"], &said["reason"]),
        (&"failed".into(), &CLOSED.into())
    );

    // A window that had its tabs has said how it went, and that stays.
    set_state(&marker, "started");
    let mut host = Host::open(daemon.socket.clone(), sh(ECHO), None);
    host.wait("tab", |h| h.grid(0).contains("ready"));
    let said = read(&marker);
    assert_ne!(said["state"], "started");
    drop(host);
    assert_eq!(read(&marker), said);

    // Neither does it touch the restart that comes after its own.
    let mut next = read(&marker);
    next["token"] = "next".into();
    std::fs::write(&marker, next.to_string()).unwrap();
    set_state(&marker, "started");
    drop(Host::open(daemon.socket.clone(), sh(ECHO), None));
    assert_eq!(read(&marker)["state"], "started");
}
