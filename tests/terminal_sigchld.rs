//! Closing a terminal when something else reaps its program. `SIGCHLD` is a
//! setting of the whole process, so this test has a test binary to itself.

#[path = "support/home.rs"]
mod home;

use std::sync::mpsc;
use std::time::{Duration, Instant};

use rusterm::terminal::{ExitStatus, SpawnOptions, Terminal};

const PATIENCE: Duration = Duration::from_secs(10);

#[test]
fn closing_ends_when_the_system_reaps_the_program() {
    // SAFETY: no other test runs in this process.
    unsafe { libc::signal(libc::SIGCHLD, libc::SIG_IGN) };

    let running =
        Terminal::spawn(SpawnOptions::new("/bin/sleep", "/").args(["100"]), || {}).expect("spawn");
    let pid = running.pid() as libc::pid_t;
    let (sender, closed) = mpsc::channel();
    std::thread::spawn(move || {
        drop(running);
        let _ = sender.send(());
    });
    closed.recv_timeout(PATIENCE).expect("drop did not return");
    // SAFETY: signal 0 only checks.
    assert_ne!(unsafe { libc::kill(pid, 0) }, 0, "still running");

    // A program that ends by itself has no status left to read.
    let ended = Terminal::spawn(SpawnOptions::new("/usr/bin/true", "/"), || {}).expect("spawn");
    let deadline = Instant::now() + PATIENCE;
    while ended.exit_status().is_none() {
        assert!(Instant::now() < deadline, "no exit status");
        std::thread::yield_now();
    }
    assert_eq!(ended.exit_status(), Some(ExitStatus::Code(-1)));
}
