//! The window goes on while `rustermd` is late (#174). The stand-in holds the
//! requests; nothing here makes load.

mod support;

use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use rusterm::daemon_client::{requests_of_this_thread, DaemonClient};
use rusterm::Launch;
use support::slow_daemon::SlowDaemon;
use support::{sh, PATIENCE};
use surface::Rect;
use surface_app::{Key, KeyPress, Modifiers, PointerButton, PointerInput, PointerPhase};
use surface_platform::Clipboard;
use weave_desktop::testing::Harness;

/// What the issue allows for an answer of the window.
const PROMPT: Duration = Duration::from_millis(100);
const LATE: Duration = Duration::from_secs(2);
/// Every request that reads a tab.
const READS: [&str; 5] = [
    "snapshot",
    "program_status",
    "text_between",
    "tail_lines",
    "status",
];

/// Prints a line for each line it gets, and a command as it is.
const ECHO: &str = "stty -echo; echo ready; while read x; do \
    case $x in !*) echo \"$x\";; *) echo \"got-$x\";; esac; done";

struct App {
    harness: Harness,
    daemon: SlowDaemon,
    direct: DaemonClient,
    control: PathBuf,
}

impl App {
    fn open(tag: &str) -> Self {
        let daemon = SlowDaemon::start(tag);
        let control = daemon.socket.with_extension("ctl");
        let (path, ctl) = (daemon.socket.clone(), control.clone());
        let mut harness = Harness::open(1000., 600., move |wake| {
            rusterm::live_app_with_daemon_and_control(
                move || wake.wake(),
                || {
                    Ok(Launch {
                        options: sh(ECHO),
                        fallback: false,
                    })
                },
                Clipboard::memory(),
                None,
                Arc::new(rusterm::notify::NoopNotifier),
                path,
                Some(ctl),
            )
        });
        let direct = DaemonClient::connect(&daemon.direct).expect("connect");
        wait(&mut harness, "the first tab", |h| {
            grid(h, 0).contains("ready")
        });
        Self {
            harness,
            daemon,
            direct,
            control,
        }
    }

    /// Opens a second tab and shows it.
    fn second_tab(&mut self) {
        command(&mut self.harness, "t", false);
        wait(&mut self.harness, "the second tab", |h| {
            grid(h, 1).contains("ready")
        });
    }

    /// Lets the wakes of the start pass.
    fn settle(&mut self) {
        self.harness.settle(Duration::from_millis(300), PATIENCE);
    }

    /// Types into a tab past the window, and waits until the tab has printed.
    fn print(&self, id: u64, text: &str) {
        let (sent, client) = (format!("{text}\r"), &self.direct);
        client.write_user(id, sent.as_bytes()).expect("write");
        let deadline = Instant::now() + PATIENCE;
        let want = format!("got-{text}");
        while !client.tail_lines(id, 5).expect("tail").contains(&want) {
            assert!(Instant::now() < deadline, "no {want}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Asks over the control socket and serves the window until the answer.
    fn ask(&mut self, method: &'static str) -> serde_json::Value {
        let (send, answer) = mpsc::channel();
        let control = self.control.clone();
        std::thread::spawn(move || {
            let _ = send.send(rusterm::control::send_request(
                &control,
                method,
                serde_json::json!({}),
            ));
        });
        let deadline = Instant::now() + PATIENCE;
        loop {
            self.harness.take_wake(Duration::from_millis(5));
            if let Ok(answer) = answer.try_recv() {
                return answer.expect("an answer");
            }
            assert!(Instant::now() < deadline, "no answer to {method}");
        }
    }
}

fn grid(harness: &Harness, id: u64) -> String {
    let dom = harness.runtime().dom();
    dom.by_id(&format!("terminal-grid-{id}"))
        .and_then(|id| dom.get(id).ok()?.cell_grid_value())
        .map(|grid| grid.text())
        .unwrap_or_default()
}

fn wait(harness: &mut Harness, what: &str, done: impl Fn(&Harness) -> bool) {
    let deadline = Instant::now() + PATIENCE;
    loop {
        harness.draw();
        if done(harness) {
            return;
        }
        assert!(Instant::now() < deadline, "timeout: {what}");
        harness.take_wake(Duration::from_millis(20));
    }
}

fn command(harness: &mut Harness, letter: &str, shift: bool) {
    let modifiers = Modifiers {
        meta: true,
        shift,
        ..Modifiers::default()
    };
    let press = KeyPress::new(Key::Character(letter.into()), modifiers);
    assert!(harness.runtime_mut().shortcut(&press).expect("shortcut"));
    harness.draw();
}

/// The fastest of three tries takes less than [`PROMPT`]. A wait for rustermd
/// is in every one of them, a busy test machine is not.
fn prompt(what: &str, mut act: impl FnMut()) {
    let times: Vec<Duration> = (0..3)
        .map(|_| {
            let start = Instant::now();
            act();
            start.elapsed()
        })
        .collect();
    assert!(times.iter().min() < Some(&PROMPT), "{what}: {times:?}");
}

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
    app.daemon.hold(&["snapshot"], Duration::from_millis(600));
    for n in 0..8 {
        app.print(0, &format!("line-{n}"));
        app.harness.take_wake(Duration::from_millis(20));
    }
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
