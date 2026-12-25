//! A session file that Claude Code is writing. A test program of its own: a
//! file that cannot be read keeps every conversation of its home from being
//! resumed.

#[path = "support/home.rs"]
mod home;

use std::time::{Duration, Instant};

use rusterm::daemon::DaemonServer;

#[path = "profile_claude_common/mod.rs"]
mod common;
use common::*;

#[test]
fn a_reattach_over_a_half_written_session_file_takes_no_saved_id_away() {
    let (folder, file, socket) = scratch("half");
    std::fs::write(&file, saved(&folder, "half", false, false).to_string()).unwrap();
    let server = DaemonServer::start(&socket).unwrap();
    let both = both("half");
    let noisy = agent("half").replace(
        "while read line; do echo \"got:$line\"; done",
        "while :; do echo tick; sleep 0.1; done",
    );
    let mut window = open(&file, &socket, &noisy);
    select_work(&mut window);
    wait(&mut window, "both sessions", |_| claude_ids(&file) == both);
    drop(window);

    // Claude is writing its file at the moment the window attaches.
    let status = rusterm::daemon_client::DaemonClient::connect(&socket)
        .and_then(|client| client.status())
        .unwrap();
    for pid in status.sessions.iter().filter_map(|s| s.pid) {
        for profile in ["default", WORK] {
            let path = config(profile).join("sessions").join(format!("{pid}.json"));
            if path.exists() {
                std::fs::write(path, "{").unwrap();
            }
        }
    }
    let mut window = open(&file, &socket, &noisy);
    let until = Instant::now() + Duration::from_secs(3);
    while Instant::now() < until {
        window.draw();
        assert_eq!(claude_ids(&file), both, "a saved id was taken away");
        let _ = window.take_wake(Duration::from_millis(20));
    }
    drop(window);
    server.state().shutdown();
}
