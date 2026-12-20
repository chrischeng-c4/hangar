//! Not a test of this repository. `scripts/try-rename.sh` copies this file into
//! `tests/` of a checkout of v0.6.2 and runs it there: the window of 0.6.2, in
//! the `Harness` of Weave, on the file and the socket of one trial case. No
//! window is opened.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hangar::terminal::SpawnOptions;
use hangar::Launch;
use surface_platform::Clipboard;
use weave_desktop::testing::Harness;

#[test]
fn record_window() {
    let case = PathBuf::from(std::env::var_os("TRIAL_CASE").expect("TRIAL_CASE"));
    let seconds: u64 = std::env::var("TRIAL_SECONDS").unwrap().parse().unwrap();
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    // Never the installation of the user.
    assert!(home.starts_with(&case));
    let socket = PathBuf::from(std::env::var_os("HANGAR_PTY_SOCKET").unwrap());
    assert!(socket.starts_with(&case));
    let file = home.join("Library/Application Support/hangar/workspaces.json");
    let control = case.join("c.sock");
    let path = format!("{}:/usr/bin:/bin", case.join("bin").display());
    let log = case.join("starts.log");
    let shell_home = home.clone();
    let launch = move || {
        let mut options = SpawnOptions::new("/bin/sh", &shell_home)
            .args(["-i"])
            .env("HOME", &shell_home)
            .env("PATH", &path)
            .env("PS1", "$ ")
            .env("STANDIN_LOG", &log);
        options.inherit_env = false;
        Ok(Launch {
            options,
            fallback: false,
        })
    };
    let mut window = Harness::open(1280., 800., move |wake| {
        hangar::live_app_with_daemon_and_control(
            move || wake.wake(),
            launch,
            Clipboard::memory(),
            Some(file),
            Arc::new(hangar::notify::NoopNotifier),
            socket,
            Some(control),
        )
    });
    let end = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < end {
        window.take_wake(Duration::from_millis(100));
    }
}
