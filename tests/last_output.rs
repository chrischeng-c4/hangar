//! A program can end before its output was read. The output must still show.
//!
//! The loss this guards against is a race in the last moment of a program, so
//! each case starts many programs, several at a time, on a machine kept busy.
//! These tests have a file of their own: the load they make would slow the
//! other terminal tests, and Cargo runs one test file at a time.

#[path = "support/home.rs"]
mod home;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Mutex, PoisonError};
use std::time::Duration;

use home::Alone;
use rusterm::terminal::{ExitStatus, Snapshot, SpawnOptions, State, Terminal};

/// Far above what one run needs, so a loaded machine does not fail it.
const PATIENCE: Duration = Duration::from_secs(60);
const AT_ONCE: usize = 32;

/// Start the program `runs` times, `AT_ONCE` at a time, with every core busy.
/// Each run must end with a screen that `shown` accepts.
fn every_time(
    runs: usize,
    program: &str,
    args: &[&str],
    shown: impl Fn(&Terminal, &Snapshot) -> bool + Sync,
) {
    // One case at a time: together they would need too many open files.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);

    let started = AtomicUsize::new(0);
    let failed = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let cores = std::thread::available_parallelism().map_or(4, usize::from);
    std::thread::scope(|scope| {
        for _ in 0..cores {
            scope.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            });
        }
        let workers: Vec<_> = (0..AT_ONCE)
            .map(|_| {
                scope.spawn(|| {
                    while started.fetch_add(1, Ordering::Relaxed) < runs {
                        let mut options = SpawnOptions::new(program, "/").args(args);
                        options.alone();
                        let (sender, wakes) = mpsc::channel();
                        let terminal = Terminal::spawn(options, move || {
                            let _ = sender.send(());
                        })
                        .expect("spawn");
                        let screen = loop {
                            let screen = terminal.snapshot();
                            if screen.exit.is_some() {
                                break screen;
                            }
                            wakes.recv_timeout(PATIENCE).expect("no exit");
                        };
                        if !shown(&terminal, &screen) {
                            failed.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                })
            })
            .collect();
        let results: Vec<_> = workers.into_iter().map(|worker| worker.join()).collect();
        // Before a panic is passed on, or the busy threads never stop.
        stop.store(true, Ordering::Relaxed);
        for result in results {
            result.expect("a run failed");
        }
    });
    let failed = failed.into_inner();
    assert_eq!(failed, 0, "output lost in {failed} of {runs} runs");
}

#[test]
fn a_line_printed_just_before_the_end_is_never_lost() {
    every_time(600, "/bin/echo", &["hello"], |_, screen| {
        screen.row_text(0) == "hello"
    });
}

#[test]
fn output_without_a_newline_is_never_lost() {
    every_time(400, "/usr/bin/printf", &["abc"], |_, screen| {
        screen.row_text(0) == "abc"
    });
}

#[test]
fn output_before_a_signal_is_never_lost() {
    let script = "printf abc; kill -TERM $$";
    every_time(400, "/bin/sh", &["-c", script], |_, screen| {
        screen.row_text(0) == "abc" && screen.exit == Some(ExitStatus::Signal(libc::SIGTERM))
    });
}

#[test]
fn a_large_output_just_before_the_end_arrives_whole() {
    // Far more than the PTY holds, then one last line.
    let script = "head -c 200000 /dev/zero | tr '\\0' x; printf '\\nlast'";
    every_time(50, "/bin/sh", &["-c", script], |_, screen| {
        screen.text().trim_end().ends_with("x\nlast")
    });
}

#[test]
fn a_status_report_as_the_last_output_is_never_lost() {
    let report = "\\033]7501;state=done:app=x\\007";
    every_time(400, "/usr/bin/printf", &[report], |terminal, _| {
        terminal.program_status().map(|status| status.state) == Some(State::Done)
    });
}
