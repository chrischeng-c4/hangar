//! What the window does on a screen that is late or was never read, and with
//! a copy whose text is on its way (#174). Found in the review of the first
//! version. The stand-in holds the requests; nothing here makes load.

mod support;

use std::time::{Duration, Instant};

use rusterm::daemon::SpawnSessionRequest;
use rusterm::daemon_client::DaemonClient;
use support::slow_app::{command, grid, wait, App, ECHO};
use support::slow_daemon::Cut;
use support::{sh, PATIENCE};
use surface::Rect;
use surface_app::{Event, Key, KeyPress, Modifiers, PointerButton, PointerInput, PointerPhase};
use surface_platform::Clipboard;

const LATE: Duration = Duration::from_secs(2);

/// Shows control characters, and says that it is Claude Code.
const CLAUDE: &str = "stty -echo -icanon; \
    printf '\\033]7501;app=claude-code:state=blocked\\007\\033[?2004h\\033[?1h'; \
    echo CREADY; exec cat -v";

/// Waits until a line of the tab has `want`, and returns its lines.
fn until(client: &DaemonClient, id: u64, want: &str) -> Vec<String> {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let lines = client.tail_lines(id, 200).expect("tail");
        if lines.iter().any(|line| line.contains(want)) {
            return lines;
        }
        assert!(Instant::now() < deadline, "no {want}: {lines:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A window that attaches to two tabs. It has never shown the second one.
fn restarted(tag: &str, clipboard: Clipboard) -> App {
    App::with(tag, clipboard, |client| {
        for script in [ECHO, CLAUDE] {
            let tab = SpawnSessionRequest::from_options("w".into(), sh(script), false);
            client.spawn_session(tab).expect("spawn");
        }
        until(client, 1, "CREADY");
    })
}

#[test]
fn a_send_to_a_tab_that_was_never_shown_knows_its_paste_mode() {
    let mut app = restarted("send-hidden", Clipboard::memory());
    app.daemon.hold(&["snapshot"], Duration::from_millis(300));
    app.call(
        "tab.send",
        serde_json::json!({"session_id": 1, "text": "line one\nline two", "enter": false}),
    );
    let lines = until(&app.direct, 1, "line two");
    assert!(
        lines.iter().any(|l| l.contains("^[[200~line one")),
        "{lines:?}"
    );
}

#[test]
fn a_paste_and_a_key_before_the_first_screen_know_its_modes() {
    let clipboard = Clipboard::memory();
    clipboard.set_text("one\ntwo").expect("set");
    let mut app = restarted("paste-early", clipboard);
    app.daemon.hold(&["snapshot"], LATE);
    command(&mut app.harness, "]", true);
    command(&mut app.harness, "v", false);
    let up = KeyPress::new(Key::ArrowUp, Modifiers::default());
    assert!(app.harness.runtime_mut().key(&up).expect("the key"));
    app.daemon.release();
    let lines = until(&app.direct, 1, "^[OA");
    assert!(lines.iter().any(|l| l.contains("^[[200~one")), "{lines:?}");
}

fn point(app: &mut App, phase: PointerPhase, position: (f32, f32)) {
    clicks(app, phase, position, u32::from(phase == PointerPhase::Down));
}

fn clicks(app: &mut App, phase: PointerPhase, position: (f32, f32), count: u32) {
    app.harness
        .runtime_mut()
        .dispatch_pointer_input(PointerInput {
            phase,
            button: Some(PointerButton::Primary),
            position,
            bounds: Rect::default(),
            modifiers: Modifiers::default(),
            click_count: count as _,
        })
        .expect("the pointer is taken");
    app.harness.draw();
}

/// A place in the first cell of the first tab.
fn origin(app: &App) -> (f32, f32) {
    let dom = app.harness.runtime().dom();
    let node = dom.by_id("terminal-grid-0").expect("a grid");
    let layout = app.harness.runtime().computed().expect("a layout");
    let bounds = layout.nodes[node.index()].bounds;
    (bounds.x + 1., bounds.y + 1.)
}

/// Copies "ready" of the first tab, and its text is late.
fn copies_late(tag: &str) -> (App, Clipboard) {
    let clipboard = Clipboard::memory();
    clipboard.set_text("OLD").expect("set");
    let mut app = App::with(tag, clipboard.clone(), |_| {});
    app.second_tab();
    command(&mut app.harness, "[", true);
    app.settle();
    let (x, y) = origin(&app);
    point(&mut app, PointerPhase::Down, (x, y));
    point(&mut app, PointerPhase::Move, (x + 38., y));
    point(&mut app, PointerPhase::Up, (x + 38., y));
    app.daemon.hold(&["text_between"], LATE);
    command(&mut app.harness, "c", false);
    (app, clipboard)
}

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

#[test]
fn a_copy_here_is_what_a_paste_there_types() {
    let (mut app, _) = copies_late("copy-there");
    command(&mut app.harness, "]", true);
    command(&mut app.harness, "v", false);
    // Keys after the paste stay behind it.
    text(&mut app, "-after");
    enter(&mut app);
    app.daemon.release();
    let lines = until(&app.direct, 1, "-after");
    assert!(lines.contains(&"got-ready-after".into()), "{lines:?}");
}

#[test]
fn a_paste_that_waits_types_its_copy_and_nothing_newer() {
    let (mut app, clipboard) = copies_late("copy-hidden");
    command(&mut app.harness, "v", false);
    enter(&mut app);
    command(&mut app.harness, "]", true);
    app.daemon.release();
    until(&app.direct, 0, "got-ready");
    clipboard.set_text("MUCH-LATER").expect("set");
    command(&mut app.harness, "[", true);
    app.settle();
    app.print(0, "end");
    let lines = app.direct.tail_lines(0, 200).expect("tail");
    assert!(!lines.iter().any(|l| l.contains("LATER")), "{lines:?}");
}

/// A tab that is shown and prints, while its screen is late.
#[test]
fn a_command_that_is_gone_from_the_screen_is_not_run() {
    let mut app = App::open("stale-shown");
    app.direct.write_user(0, b"! echo ran-it\r").expect("write");
    let run = "bang-run-0-0";
    wait(&mut app.harness, "the button", |h| {
        h.runtime().dom().by_id(run).is_some()
    });
    app.settle();
    app.daemon.hold(&["snapshot"], LATE);
    for n in 0..60 {
        app.print(0, &format!("line-{n}"));
    }
    app.harness.runtime_mut().activate(run).expect("a press");
    app.daemon.release();
    app.settle();
    app.print(0, "end");
    let lines = app.direct.tail_lines(0, 200).expect("tail");
    let ran = lines.iter().any(|line| line.contains("got-echo ran-it"));
    assert!(!ran, "{lines:?}");
}

#[test]
fn a_subscription_that_was_lost_comes_back() {
    let mut app = App::open("subscription");
    app.second_tab();
    app.settle();
    app.daemon.cut_subscriptions();
    app.print(0, "unseen");
    app.print(1, "seen");
    wait(&mut app.harness, "the shown tab", |h| {
        grid(h, 1).contains("got-seen")
    });
    command(&mut app.harness, "[", true);
    wait(&mut app.harness, "the hidden tab", |h| {
        grid(h, 0).contains("got-unseen")
    });
    // It still takes keys, and says when it prints.
    text(&mut app, "typed");
    enter(&mut app);
    wait(&mut app.harness, "what was typed", |h| {
        grid(h, 0).contains("got-typed")
    });
}

/// Both tries of one question fail, and no further change comes.
#[test]
fn a_change_is_not_lost_when_its_question_fails() {
    let mut app = App::open("passing");
    app.settle();
    app.daemon.cut("snapshot", Cut::Before);
    app.daemon.cut("snapshot", Cut::Before);
    app.print(0, "kept");
    wait(&mut app.harness, "the change", |h| {
        grid(h, 0).contains("got-kept")
    });
}

/// The screen of a drag over the edge comes after a double click on a word.
#[test]
fn a_drag_that_ended_does_not_change_the_next_selection() {
    let clipboard = Clipboard::memory();
    let mut app = App::with("edge", clipboard.clone(), |_| {});
    for n in 0..60 {
        app.print(0, &format!("line-{n}"));
    }
    wait(&mut app.harness, "the lines", |h| {
        grid(h, 0).contains("got-line-59")
    });
    app.settle();
    let (x, y) = origin(&app);
    app.daemon.hold(&["snapshot"], LATE);
    point(&mut app, PointerPhase::Down, (x, y + 160.));
    point(&mut app, PointerPhase::Move, (x, y - 20.));
    point(&mut app, PointerPhase::Up, (x, y - 20.));
    clicks(&mut app, PointerPhase::Down, (x, y + 160.), 2);
    app.daemon.release();
    app.settle();
    // Before the button is up: that asks where the pointer is now.
    command(&mut app.harness, "c", false);
    app.settle();
    let copied = clipboard.get_text().expect("get").unwrap_or_default();
    assert!(
        copied.starts_with("got") && !copied.contains('\n'),
        "{copied:?}"
    );
}
