//! The window goes on while `rustermd` is late (#174). The stand-in holds the
//! requests; nothing here makes load.

mod support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use rusterm::daemon_client::{requests_of_this_thread, DaemonClient};
use support::slow_app::{command, grid, prompt, wait, App};
use support::slow_daemon::SlowDaemon;
use surface::Rect;
use surface_app::{Modifiers, PointerButton, PointerInput, PointerPhase};
use weave_desktop::testing::Harness;

const LATE: Duration = Duration::from_secs(2);
/// Every request that reads a tab.
const READS: [&str; 5] = [
    "snapshot",
    "program_status",
    "text_between",
    "tail_lines",
    "status",
];

/// The requests of `body` that read a tab and were made on this thread.
fn reads_here(body: impl FnOnce()) -> Vec<String> {
    let before = requests_of_this_thread().len();
    body();
    let mut made = requests_of_this_thread().split_off(before);
    made.retain(|op| READS.contains(&op.as_str()));
    made
}

#[test]
fn a_late_rustermd_stops_neither_a_control_question_nor_a_change_of_tab() {
    let mut app = App::open("late");
    app.second_tab();
    app.settle();
    app.daemon.hold(&READS, LATE);
    app.print(1, "one");
    let reads = reads_here(|| {
        prompt("wake", || {
            app.harness.take_wake(Duration::from_millis(1));
        });
        prompt("tab list", || {
            let tabs = app.ask("tab.list");
            assert_eq!(tabs["tabs"].as_array().unwrap().len(), 2);
        });
        // The other tab, back, and again.
        let mut other = true;
        prompt("change of tab", || {
            command(&mut app.harness, if other { "[" } else { "]" }, true);
            let id = u64::from(!other);
            assert!(grid(&app.harness, id).contains("ready"), "tab {id}");
            other = !other;
        });
    });
    assert_eq!(reads, [""; 0], "asked on the thread of the window");
    app.daemon.release();
}

#[test]
fn the_last_screen_is_shown_and_the_ones_between_are_skipped() {
    let mut app = App::open("last");
    app.settle();
    let before = app.daemon.asked("snapshot", Some(0));
    // Held until all lines are there, however long that takes.
    app.daemon.hold(&["snapshot"], Duration::from_secs(60));
    for n in 0..8 {
        app.print(0, &format!("line-{n}"));
        app.harness.take_wake(Duration::from_millis(20));
    }
    app.daemon.release();
    wait(&mut app.harness, "the last line", |h| {
        grid(h, 0).contains("got-line-7")
    });
    let asked = app.daemon.asked("snapshot", Some(0)) - before;
    assert!(asked <= 4, "{asked} screens for eight changes");
}

#[test]
fn a_hidden_tab_is_asked_for_its_state_and_not_for_its_screen() {
    let mut app = App::open("hidden");
    app.second_tab();
    app.settle();
    let screens = app.daemon.asked("snapshot", Some(0));
    let states = app.daemon.asked("program_status", Some(0));
    app.print(0, "unseen");
    wait(&mut app.harness, "a question for the state", |_| {
        app.daemon.asked("program_status", Some(0)) > states
    });
    assert_eq!(app.daemon.asked("snapshot", Some(0)), screens);
    command(&mut app.harness, "[", true);
    wait(&mut app.harness, "the current screen", |h| {
        grid(h, 0).contains("got-unseen")
    });
}

#[test]
fn a_new_size_and_output_at_the_same_time_end_with_both() {
    let mut app = App::open("size");
    app.settle();
    let columns = |app: &App| app.direct.snapshot(0).expect("snapshot").size.columns;
    let before = columns(&app);
    app.daemon.hold(&["snapshot"], Duration::from_millis(300));
    app.print(0, "before");
    app.harness.resize(760., 500.);
    app.harness.draw();
    app.print(0, "after");
    wait(&mut app.harness, "both", |h| {
        let text = grid(h, 0);
        let dom = h.runtime().dom();
        let shown = dom.by_id("terminal-grid-0").and_then(|id| {
            let grid = dom.get(id).ok()?.cell_grid_value()?;
            Some(grid.columns())
        });
        let now = app.direct.snapshot(0).expect("snapshot").size.columns;
        text.contains("got-after") && now < before && shown == Some(u32::from(now))
    });
}

/// `click` does nothing while the shown screen of the tab is an old one.
fn an_old_screen_ignores(tag: &str, click: impl FnOnce(&mut Harness)) {
    let mut app = App::open(tag);
    app.direct.write_user(0, b"! echo ran-it\r").expect("write");
    let run = "bang-run-0-0";
    wait(&mut app.harness, "the button", |h| {
        h.runtime().dom().by_id(run).is_some()
    });
    app.second_tab();
    // The command leaves the screen while the tab is hidden.
    for n in 0..60 {
        app.print(0, &format!("line-{n}"));
    }
    app.daemon.hold(&["snapshot"], LATE);
    command(&mut app.harness, "[", true);
    assert!(app.harness.runtime().dom().by_id(run).is_some(), "old");
    click(&mut app.harness);
    app.harness.draw();
    app.daemon.release();
    wait(&mut app.harness, "the current screen", |h| {
        grid(h, 0).contains("got-line-59")
    });
    app.print(0, "end");
    let lines = app.direct.tail_lines(0, 200).expect("tail");
    let ran = lines.iter().any(|line| line.contains("got-echo ran-it"));
    assert!(!ran, "{lines:?}");
}

#[test]
fn a_click_does_not_run_what_a_tab_showed_before_it_was_hidden() {
    an_old_screen_ignores("old-click", |harness| {
        harness
            .runtime_mut()
            .activate("bang-run-0-0")
            .expect("a press");
    });
}

#[test]
fn a_command_click_does_not_run_what_a_tab_showed_before_it_was_hidden() {
    an_old_screen_ignores("old-link", |harness| {
        let at = second_row(harness);
        command_click(harness, PointerPhase::Down, at);
        command_click(harness, PointerPhase::Up, at);
    });
}

/// A place in the second row. The cells of the harness are 8 by 16 pixels.
fn second_row(harness: &Harness) -> (f32, f32) {
    let dom = harness.runtime().dom();
    let grid = dom.by_id("terminal-grid-0").expect("a grid");
    let bounds = harness.runtime().computed().expect("a layout").nodes[grid.index()].bounds;
    (bounds.x + 4. * 8. + 1., bounds.y + 17.)
}

fn command_click(harness: &mut Harness, phase: PointerPhase, position: (f32, f32)) {
    harness
        .runtime_mut()
        .dispatch_pointer_input(PointerInput {
            phase,
            button: Some(PointerButton::Primary),
            position,
            bounds: Rect::default(),
            modifiers: Modifiers {
                meta: true,
                ..Modifiers::default()
            },
            click_count: u32::from(phase == PointerPhase::Down) as _,
        })
        .expect("the pointer is taken");
    harness.draw();
}

#[test]
fn a_rustermd_that_is_gone_leaves_the_last_screen() {
    let mut app = App::open("gone");
    app.print(0, "kept");
    wait(&mut app.harness, "the line", |h| {
        grid(h, 0).contains("got-kept")
    });
    app.daemon.server.shutdown();
    let reads = reads_here(|| {
        let end = Instant::now() + Duration::from_millis(500);
        while Instant::now() < end {
            app.harness.take_wake(Duration::from_millis(20));
        }
        app.ask("tab.list");
    });
    assert_eq!(reads, [""; 0]);
    app.harness.draw();
    assert!(grid(&app.harness, 0).contains("got-kept"));
}

#[test]
fn requests_of_two_threads_do_not_wait_for_each_other() {
    let daemon = SlowDaemon::start("two");
    let client = Arc::new(DaemonClient::connect(&daemon.socket).expect("connect"));
    daemon.hold(&["status"], LATE);
    let slow = Arc::clone(&client);
    let waiting = std::thread::spawn(move || slow.status().is_ok());
    while daemon.asked("status", None) == 0 {
        std::thread::sleep(Duration::from_millis(5));
    }
    // Once only: after a wait for the first one, the next would be quick.
    let start = Instant::now();
    client.telemetry_snapshot().expect("an answer");
    assert!(start.elapsed() < LATE / 2, "{:?}", start.elapsed());
    daemon.release();
    assert!(waiting.join().unwrap());
}
