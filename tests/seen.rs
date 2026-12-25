//! While nobody sees the window, the screen of its tab in view is read at most
//! once in a second (#329). The rules are in `docs/window-and-rustermd.md`.

mod support;

use std::time::{Duration, Instant};

use rusterm::redraws::counts;
use rusterm::seen::{self, Seen};
use support::slow_app::{command, empty_home, grid, prompt, wait, App};
use support::PATIENCE;
use surface_app::{Key, KeyPress, Modifiers};

/// A window, and the hand of macOS that covers it.
fn open(tag: &str) -> (App, Seen) {
    empty_home();
    let seen = Seen::default();
    seen::tell_next_window(&seen);
    let mut app = App::open(tag);
    app.settle();
    (app, seen)
}

/// Types a new line into the tab 20 times in a second, and serves the window.
/// Returns how many screens were asked for.
fn screens_in(app: &mut App, span: Duration) -> usize {
    let (before, end) = (app.daemon.asked("snapshot", Some(0)), Instant::now() + span);
    for n in 0.. {
        if Instant::now() >= end {
            break;
        }
        app.direct
            .write_user(0, format!("{n}\r").as_bytes())
            .expect("write");
        app.serve(Duration::from_millis(50));
    }
    app.daemon.asked("snapshot", Some(0)) - before
}

/// Waits for a screen that is read only now, so that the next one has to wait.
fn just_read(app: &mut App, text: &str) {
    app.print(0, text);
    wait(&mut app.harness, text, |h| grid(h, 0).contains(text));
}

fn report(app: &App, state: &str, progress: u8) {
    let line = format!("!\x1b]7501;state={state}:app=claude-code:progress={progress}\x07\r");
    app.direct.write_user(0, line.as_bytes()).expect("write");
}

#[test]
fn a_covered_window_reads_its_tab_in_view_once_in_a_second() {
    let (mut app, seen) = open("covered");
    seen.set(false);
    let covered = screens_in(&mut app, Duration::from_secs(4));
    // At once, and then after each second.
    assert!((2..=6).contains(&covered), "{covered} screens in 4 s");
    // The last output is not lost, also when nothing comes after it.
    just_read(&mut app, "the-last-line");
}

#[test]
fn a_window_counts_as_seen_until_macos_says_something() {
    let (mut app, _seen) = open("seen");
    let read = screens_in(&mut app, Duration::from_secs(2));
    assert!(read > 6, "{read} screens in 2 s");
}

#[test]
fn a_window_that_is_seen_again_reads_at_once() {
    let (mut app, seen) = open("again");
    // The fastest of three tries: a busy test machine is not in each of them.
    let times: Vec<Duration> = (0..3)
        .map(|n| {
            seen.set(false);
            just_read(&mut app, &format!("before-{n}"));
            app.print(0, &format!("after-{n}"));
            let start = Instant::now();
            seen.set(true);
            wait(&mut app.harness, "the newest screen", |h| {
                grid(h, 0).contains(&format!("after-{n}"))
            });
            start.elapsed()
        })
        .collect();
    assert!(
        times.iter().min() < Some(&Duration::from_millis(300)),
        "{times:?}"
    );
    // And it goes on as before.
    let read = screens_in(&mut app, Duration::from_secs(2));
    assert!(read > 6, "{read} screens in 2 s");
}

#[test]
fn the_state_of_the_tab_in_view_does_not_wait_for_its_screen() {
    let (mut app, seen) = open("state");
    seen.set(false);
    let is = |app: &mut App, status: &str| {
        let tabs = app.ask("tab.list").to_string();
        tabs.contains(&format!("\"status\":\"{status}\""))
    };
    // One of three tries: on a busy machine the second can pass meanwhile.
    let quick = (0..3).any(|n| {
        let (state, wanted) = [("working", "running"), ("blocked", "waiting")][n % 2];
        just_read(&mut app, &format!("line-{n}"));
        let screens = app.daemon.asked("snapshot", Some(0));
        report(&app, state, 1);
        let end = Instant::now() + PATIENCE;
        while !is(&mut app, wanted) {
            assert!(Instant::now() < end, "no {wanted}");
        }
        app.daemon.asked("snapshot", Some(0)) == screens
    });
    assert!(quick, "each state came with a screen");
}

#[test]
fn reports_that_nobody_can_see_do_not_wake_a_covered_window() {
    let (mut app, seen) = open("reports");
    report(&app, "working", 1);
    app.serve(Duration::from_millis(500));
    seen.set(false);
    app.serve(Duration::from_millis(1500));
    let heard = || counts().values.get("shown tab").copied().unwrap_or(0);
    let before = heard();
    let end = Instant::now() + Duration::from_secs(3);
    for progress in 2.. {
        if Instant::now() >= end {
            break;
        }
        report(&app, "working", progress);
        app.serve(Duration::from_millis(100));
    }
    // One for each screen, which has the new lines, and no more.
    let wakes = heard() - before;
    assert!(wakes <= 5, "{wakes} wakes in 3 s");
}

#[test]
fn a_tab_that_a_command_shows_in_a_covered_window_is_read_at_once() {
    let (mut app, seen) = open("shows");
    app.second_tab();
    seen.set(false);
    app.settle();
    let times: Vec<Duration> = (0..3)
        .map(|n| {
            // The tab 1 is in view, and was read just now.
            let text = format!("while-hidden-{n}");
            app.print(0, &text);
            let start = Instant::now();
            command(&mut app.harness, "[", true);
            wait(&mut app.harness, "the other tab", |h| {
                grid(h, 0).contains(&text)
            });
            let took = start.elapsed();
            command(&mut app.harness, "]", true);
            app.settle();
            took
        })
        .collect();
    assert!(
        times.iter().min() < Some(&Duration::from_millis(500)),
        "{times:?}"
    );
}

#[test]
fn a_key_in_a_window_that_macos_wrongly_calls_covered_ends_the_wait() {
    let (mut app, seen) = open("key");
    seen.set(false);
    app.settle();
    let press = KeyPress::new(Key::Enter, Modifiers::default());
    assert!(app.harness.runtime_mut().key(&press).expect("key"));
    let read = screens_in(&mut app, Duration::from_secs(2));
    assert!(read > 6, "{read} screens in 2 s");
}

/// The hold against App Nap (#318) is for these.
#[test]
fn a_covered_window_answers_commands_at_once_and_with_the_newest_text() {
    let (mut app, seen) = open("commands");
    seen.set(false);
    just_read(&mut app, "in-view");
    let mut n = 0;
    prompt("tab.read", || {
        n += 1;
        let line = format!("newer-{n}");
        app.print(0, &line);
        let told = app.call(
            "tab.read",
            serde_json::json!({ "session_id": 0, "lines": 5 }),
        );
        assert!(told.to_string().contains(&line), "{told}");
    });
    prompt("tab.list", || drop(app.ask("tab.list")));
}
