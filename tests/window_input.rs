//! What the user types while `rustermd` is late, or its connection breaks
//! (#174): the window does not wait, the order stays, and each byte arrives
//! once. The stand-in holds the requests; nothing here makes load.

mod support;

use std::time::{Duration, Instant};

use rusterm::daemon_client::requests_of_this_thread;
use support::slow_app::{command, grid, prompt, wait, App};
use support::slow_daemon::Cut;
use support::PATIENCE;
use surface_app::{Event, Key, KeyPress, Modifiers, ScrollInput};

const LATE: Duration = Duration::from_secs(2);
/// Every request that changes a tab.
const CHANGES: [&str; 10] = [
    "write_user",
    "send_control_input",
    "resize",
    "scroll",
    "scroll_to_bottom",
    "scroll_to_match",
    "clear_scrollback",
    "acknowledge_status",
    "type_at_prompt",
    "close_session",
];

fn text(app: &mut App, text: &str) {
    app.harness
        .runtime_mut()
        .dispatch(Event::Text(text.into()))
        .expect("the text is taken");
}

fn enter(app: &mut App) {
    let press = KeyPress::new(Key::Enter, Modifiers::default());
    assert!(app.harness.runtime_mut().key(&press).expect("the key"));
}

/// The requests of `body` that change a tab and were made on this thread.
fn changes_here(body: impl FnOnce()) -> Vec<String> {
    let before = requests_of_this_thread().len();
    body();
    let mut made = requests_of_this_thread().split_off(before);
    made.retain(|op| CHANGES.contains(&op.as_str()));
    made
}

fn wheel(app: &mut App, pixels: f32) {
    let dom = app.harness.runtime().dom();
    let node = dom.by_id("terminal-grid-0").expect("a grid");
    let layout = app.harness.runtime().computed().expect("a layout");
    let bounds = layout.nodes[node.index()].bounds;
    app.harness
        .runtime_mut()
        .dispatch_scroll_input(ScrollInput {
            position: (bounds.x + 40., bounds.y + 40.),
            delta: (0., pixels),
            modifiers: Modifiers::default(),
        })
        .expect("the wheel is taken");
}

/// Waits until the tab has printed `want`, and returns all it printed.
fn printed(app: &App, id: u64, want: &str) -> Vec<String> {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let lines = app.direct.tail_lines(id, 200).expect("tail");
        if lines.iter().any(|line| line == want) {
            return lines
                .into_iter()
                .filter(|line| line.starts_with("got-"))
                .collect();
        }
        assert!(Instant::now() < deadline, "no {want}: {lines:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn keys_a_paste_a_size_and_scrolling_do_not_wait() {
    let mut app = App::open("keys");
    app.settle();
    app.daemon.hold(&CHANGES, LATE);
    let made = changes_here(|| {
        prompt("a key", || text(&mut app, "a"));
        prompt("enter", || enter(&mut app));
        let mut width = 900.;
        prompt("a size", || {
            app.harness.resize(width, 560.);
            app.harness.draw();
            width -= 40.;
        });
        prompt("clear", || command(&mut app.harness, "k", false));
    });
    assert_eq!(made, [""; 0], "asked on the thread of the window");
    app.daemon.release();
    text(&mut app, "end");
    enter(&mut app);
    // Each was done three times.
    assert_eq!(
        printed(&app, 0, "got-end"),
        ["got-aaa", "got-", "got-", "got-end"]
    );
}

#[test]
fn what_was_typed_arrives_in_its_order() {
    let mut app = App::open("order");
    app.settle();
    app.daemon.hold(&["write_user"], Duration::from_millis(15));
    for word in ["one", "two", "three"] {
        for letter in word.chars() {
            text(&mut app, &letter.to_string());
        }
        enter(&mut app);
    }
    let sent = app.call(
        "tab.send",
        serde_json::json!({"session_id": 0, "text": "four", "enter": true}),
    );
    assert_eq!(sent["sent"], true);
    text(&mut app, "five");
    enter(&mut app);
    assert_eq!(
        printed(&app, 0, "got-five"),
        ["got-one", "got-two", "got-three", "got-four", "got-five"]
    );
}

/// The Enter of a long command comes after a pause.
#[test]
fn a_key_does_not_get_in_front_of_an_enter_that_waits() {
    let mut app = App::open("enter");
    app.settle();
    let long = "x".repeat(60);
    app.call(
        "tab.send",
        serde_json::json!({"session_id": 0, "text": long, "enter": true}),
    );
    text(&mut app, "after");
    enter(&mut app);
    assert_eq!(
        printed(&app, 0, "got-after"),
        [format!("got-{long}"), "got-after".into()]
    );
}

#[test]
fn a_connection_that_breaks_neither_loses_nor_repeats_a_key() {
    for (tag, when) in [("cut-before", Cut::Before), ("cut-after", Cut::After)] {
        let mut app = App::open(tag);
        app.settle();
        text(&mut app, "a");
        app.settle();
        app.daemon.cut("write_user", when);
        text(&mut app, "b");
        text(&mut app, "c");
        enter(&mut app);
        assert_eq!(printed(&app, 0, "got-abc"), ["got-abc"], "{tag}");
    }
}

/// Longer than a request waits for its answer.
#[test]
fn an_answer_that_takes_very_long_does_not_repeat_the_key() {
    let mut app = App::open("very-late");
    app.settle();
    let before = app.daemon.asked("write_user", Some(0));
    app.daemon.hold(&["write_user"], Duration::from_secs(12));
    text(&mut app, "a");
    let end = Instant::now() + Duration::from_secs(11);
    while Instant::now() < end {
        app.harness.take_wake(Duration::from_millis(100));
    }
    assert_eq!(app.daemon.asked("write_user", Some(0)) - before, 1);
    app.daemon.release();
    enter(&mut app);
    assert_eq!(printed(&app, 0, "got-a"), ["got-a"]);
}

#[test]
fn a_tab_that_closes_drops_what_waits() {
    let mut app = App::open("close");
    app.second_tab();
    app.settle();
    app.daemon.hold(&["write_user"], Duration::from_secs(8));
    text(&mut app, "a");
    let deadline = Instant::now() + PATIENCE;
    while app.daemon.asked("write_user", Some(1)) == 0 {
        assert!(Instant::now() < deadline, "no key");
        std::thread::sleep(Duration::from_millis(5));
    }
    text(&mut app, "b");
    let made = changes_here(|| {
        let start = Instant::now();
        app.call(
            "tab.close",
            serde_json::json!({"session_id": 1, "force": true}),
        );
        assert!(start.elapsed() < LATE, "{:?}", start.elapsed());
    });
    assert_eq!(made, [""; 0]);
    // The other tab takes keys at once.
    app.daemon.release();
    wait(&mut app.harness, "the other tab", |h| {
        grid(h, 0).contains("ready")
    });
    text(&mut app, "other");
    enter(&mut app);
    printed(&app, 0, "got-other");
    assert_eq!(app.daemon.asked("write_user", Some(1)), 1, "b was sent");
}

#[test]
fn sizes_in_a_row_become_the_last_one() {
    let mut app = App::open("sizes");
    app.settle();
    let before = app.daemon.asked("resize", Some(0));
    app.daemon.hold(&["resize"], Duration::from_millis(400));
    for step in 0..12_u8 {
        app.harness.resize(980. - 24. * f32::from(step), 560.);
        app.harness.draw();
    }
    wait(&mut app.harness, "the last size", |h| {
        let dom = h.runtime().dom();
        let columns = dom
            .by_id("terminal-grid-0")
            .and_then(|id| Some(dom.get(id).ok()?.cell_grid_value()?.columns()));
        let now = app.direct.snapshot(0).expect("snapshot").size.columns;
        columns == Some(u32::from(now)) && now < 62
    });
    let sent = app.daemon.asked("resize", Some(0)) - before;
    assert!(sent <= 3, "{sent} sizes for twelve");
}

#[test]
fn find_and_clear_do_not_wait_and_end_right() {
    let mut app = App::open("find");
    for n in 0..60 {
        app.print(0, &format!("needle-{n}"));
    }
    app.settle();
    let count = |app: &App| {
        let dom = app.harness.runtime().dom();
        dom.by_id("terminal-search-count")
            .and_then(|id| dom.get(id).ok().map(|node| node.name().to_owned()))
            .unwrap_or_default()
    };
    command(&mut app.harness, "f", false);
    text(&mut app, "needle");
    let deadline = Instant::now() + PATIENCE;
    while count(&app) != "60 / 60" {
        assert!(Instant::now() < deadline, "{}", count(&app));
        app.harness.take_wake(Duration::from_millis(20));
        app.harness.draw();
    }
    app.daemon
        .hold(&["scroll_to_match", "clear_scrollback"], LATE);
    let made = changes_here(|| {
        prompt("next", || command(&mut app.harness, "g", false));
        prompt("clear", || command(&mut app.harness, "k", false));
    });
    assert_eq!(made, [""; 0]);
    app.daemon.release();
    wait(&mut app.harness, "cleared", |h| {
        grid(h, 0).contains("needle-59") && !grid(h, 0).contains("needle-2\n")
    });
    let deadline = Instant::now() + PATIENCE;
    while app.direct.snapshot(0).expect("snapshot").history != 0 || count(&app).ends_with("/ 60") {
        assert!(Instant::now() < deadline, "{}", count(&app));
        app.harness.take_wake(Duration::from_millis(20));
        app.harness.draw();
    }
}

/// Waits until the stand-in has a further request of this kind.
fn asked_again(app: &App, op: &str, id: u64, before: usize) {
    let deadline = Instant::now() + PATIENCE;
    while app.daemon.asked(op, Some(id)) == before {
        assert!(Instant::now() < deadline, "no {op}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_tab_that_is_closed_and_reopened_does_not_get_what_waited() {
    let mut app = App::open("parked");
    app.second_tab();
    app.settle();
    app.daemon.hold(&["write_user"], Duration::from_secs(20));
    text(&mut app, "a");
    asked_again(&app, "write_user", 1, 0);
    text(&mut app, "b");
    enter(&mut app);
    command(&mut app.harness, "w", false);
    command(&mut app.harness, "t", true);
    app.daemon.release();
    text(&mut app, "end");
    enter(&mut app);
    // The first key was on its way already.
    assert_eq!(printed(&app, 1, "got-aend"), ["got-aend"]);
}

/// The worker has asked how the tab is, and would type at the answer.
#[test]
fn a_tab_that_is_closed_does_not_get_a_send_that_is_being_prepared() {
    let mut app = App::open("parked-send");
    app.second_tab();
    app.settle();
    let before = app.daemon.asked("snapshot", Some(1));
    app.daemon.hold(&["snapshot"], Duration::from_secs(20));
    let sent = app.begin(
        "tab.send",
        serde_json::json!({"session_id": 1, "text": "late", "enter": true}),
    );
    app.serve(Duration::from_millis(100));
    asked_again(&app, "snapshot", 1, before);
    command(&mut app.harness, "w", false);
    command(&mut app.harness, "t", true);
    app.daemon.release();
    app.settle();
    text(&mut app, "end");
    enter(&mut app);
    assert_eq!(printed(&app, 1, "got-end"), ["got-end"]);
    let error = app.end(&sent).expect_err("not typed");
    assert!(error.contains("failed to write to terminal"), "{error}");
    assert!(error.contains("nothing was typed"), "{error}");
}

/// Only what is typed goes with the scroll, not the size and Clear.
#[test]
fn a_scroll_that_loses_its_connection_keeps_the_size_and_clear() {
    let mut app = App::open("scroll-cut");
    for n in 0..60 {
        app.print(0, &format!("line-{n}"));
    }
    wait(&mut app.harness, "the lines", |h| {
        grid(h, 0).contains("got-line-59")
    });
    app.settle();
    let before = app.daemon.asked("scroll", Some(0));
    let columns = app.direct.snapshot(0).expect("snapshot").size.columns;
    app.daemon.hold(&["scroll"], Duration::from_secs(20));
    app.daemon.cut("scroll", Cut::Before);
    wheel(&mut app, -200.);
    asked_again(&app, "scroll", 0, before);
    app.harness.resize(700., 560.);
    app.harness.draw();
    command(&mut app.harness, "k", false);
    app.daemon.release();
    let deadline = Instant::now() + PATIENCE;
    loop {
        let now = app.direct.snapshot(0).expect("snapshot");
        if now.size.columns < columns && now.history == 0 {
            return;
        }
        let (size, history) = (now.size.columns, now.history);
        assert!(Instant::now() < deadline, "{columns} {size} {history}");
        app.harness.take_wake(Duration::from_millis(20));
    }
}

/// The connection breaks after a write, and another client typed too.
#[test]
fn after_a_write_that_nobody_knows_of_the_rest_is_not_typed() {
    let mut app = App::open("unknown");
    app.settle();
    let count = |app: &App| {
        let state = app.direct.program_status(0).expect("status");
        state.user_input_seq
    };
    let (asked, typed) = (app.daemon.asked("write_user", Some(0)), count(&app));
    app.daemon.hold(&["write_user"], Duration::from_secs(20));
    app.daemon.cut("write_user", Cut::After);
    text(&mut app, "rm");
    asked_again(&app, "write_user", 0, asked);
    text(&mut app, "-rest");
    enter(&mut app);
    app.direct.write_user(0, b"o").expect("write");
    app.daemon.release();
    // A dot is dropped too, or it is the first that arrives.
    let deadline = Instant::now() + PATIENCE;
    while count(&app) < typed + 3 {
        assert!(Instant::now() < deadline, "nothing arrives");
        app.harness.take_wake(Duration::from_millis(100));
        text(&mut app, ".");
        app.settle();
    }
    enter(&mut app);
    let lines = printed(&app, 0, "got-orm.");
    assert_eq!(lines, ["got-orm."]);
}

/// The key comes before the screen that is scrolled.
#[test]
fn a_key_right_after_the_wheel_returns_to_the_bottom() {
    let mut app = App::open("wheel-key");
    for n in 0..60 {
        app.print(0, &format!("line-{n}"));
    }
    wait(&mut app.harness, "the lines", |h| {
        grid(h, 0).contains("got-line-59")
    });
    app.settle();
    app.daemon.hold(&["snapshot"], LATE);
    wheel(&mut app, -200.);
    text(&mut app, "k");
    enter(&mut app);
    printed(&app, 0, "got-k");
    assert!(app.daemon.asked("scroll", Some(0)) > 0, "not scrolled");
    app.daemon.release();
    app.settle();
    let screen = app.direct.snapshot(0).expect("snapshot");
    assert_eq!(screen.scroll_offset, 0);
}
