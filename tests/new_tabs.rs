//! A new tab by mouse or key is there at once and keeps what is typed until
//! its shell runs (#174, `docs/window-and-rustermd.md`, "New tabs by mouse or
//! key"). The stand-in holds the requests of the window; nothing makes load.

mod support;

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rusterm::daemon_client::requests_of_this_thread;
use serde_json::{json, Value};
use support::slow_app::{command, empty_home, grid, wait, App, PROMPT};
use support::slow_daemon::Cut;
use support::{Window, PATIENCE};
use surface_app::{Event, ImeEvent, Key, KeyPress, Modifiers};
use surface_app::{PointerButton, PointerInput, PointerPhase};
use surface_platform::Clipboard;

const LATE: Duration = Duration::from_secs(2);
/// Every request that the window makes about its tabs.
const ALL: [&str; 14] = [
    "spawn_session",
    "status",
    "snapshot",
    "program_status",
    "text_between",
    "tail_lines",
    "write_user",
    "acknowledge_status",
    "resize",
    "scroll",
    "scroll_to_bottom",
    "close_session",
    "save_layout",
    "set_auto_nudge",
];

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("rt-new-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(fs::canonicalize(path).unwrap())
    }

    fn sub(&self, name: &str) -> String {
        let path = self.0.join(name);
        fs::create_dir_all(&path).unwrap();
        path.to_str().unwrap().to_owned()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn type_text(app: &mut App, text: &str) {
    let runtime = app.harness.runtime_mut();
    runtime.dispatch(Event::Text(text.into())).expect("text");
    app.harness.draw();
}

fn press_key(app: &mut App, key: Key) {
    let press = KeyPress::new(key, Modifiers::default());
    app.harness.runtime_mut().key(&press).expect("key");
    app.harness.draw();
}

/// Text and Enter, as typed.
fn type_line(app: &mut App, text: &str) {
    type_text(app, text);
    press_key(app, Key::Enter);
}

fn activate(app: &mut App, id: &str) {
    app.harness.runtime_mut().activate(id).expect(id);
    app.harness.draw();
    app.harness.draw();
}

fn new_tab(app: &mut App) {
    command(&mut app.harness, "t", false);
    app.harness.draw();
}

fn name(app: &App, id: &str) -> Option<String> {
    let dom = app.harness.runtime().dom();
    let node = dom.by_id(id)?;
    Some(dom.get(node).unwrap().name().to_owned())
}

/// What the window asked `rustermd` while `body` ran, on this thread.
fn requests_here(body: impl FnOnce()) -> Vec<String> {
    let before = requests_of_this_thread().len();
    body();
    requests_of_this_thread().split_off(before)
}

/// The action asks nothing on this thread and does not wait for the answers,
/// which are held. The limit is far above what a busy test machine needs.
fn at_once(what: &str, body: impl FnOnce()) {
    let start = Instant::now();
    let made = requests_here(body);
    let took = start.elapsed();
    assert_eq!(made, [""; 0], "{what} asked on the thread of the window");
    assert!(took < LATE / 2, "{what} took {took:?}");
}

/// The fastest of three, for an action that can be done again: a busy test
/// machine is not slow in all of them, a wait for `rustermd` is.
fn three_at_once(what: &str, app: &mut App, mut body: impl FnMut(&mut App)) {
    let mut fastest = Duration::MAX;
    for _ in 0..3 {
        let start = Instant::now();
        let made = requests_here(|| body(app));
        fastest = fastest.min(start.elapsed());
        assert_eq!(made, [""; 0], "{what} asked on the thread of the window");
    }
    assert!(fastest < PROMPT, "{what} took {fastest:?}");
}

fn shown_starting(app: &App) -> bool {
    let dom = app.harness.runtime().dom();
    let mut stack = vec![dom.by_id("window").expect("window node")];
    while let Some(node) = stack.pop() {
        if dom.get(node).unwrap().name() == "Starting this tab…" {
            return true;
        }
        stack.extend(dom.children(node));
    }
    false
}

fn count(text: &str, line: &str) -> usize {
    text.lines().filter(|l| l.trim_end() == line).count()
}

/// Waits until the tab `id` printed `got-<line>` once.
fn arrives(app: &mut App, id: u64, line: &str) {
    let want = format!("got-{line}");
    wait(&mut app.harness, &want, |h| grid(h, id).contains(&want));
    app.serve(Duration::from_millis(200));
    app.harness.draw();
    assert_eq!(count(&grid(&app.harness, id), &want), 1, "{want} once");
}

fn never_got(app: &App, id: u64, text: &str) {
    let lines = app.direct.tail_lines(id, 50).expect("tail");
    assert!(!lines.iter().any(|l| l.contains(text)), "{id}: {lines:?}");
}

fn shells(app: &App) -> usize {
    let running = |s: &&rusterm::daemon::SessionInfo| s.exit.is_none();
    let status = app.direct.status().expect("status");
    status.sessions.iter().filter(running).count()
}

fn shells_become(app: &mut App, want: usize) {
    let deadline = Instant::now() + PATIENCE;
    while shells(app) != want {
        assert!(Instant::now() < deadline, "{} shells", shells(app));
        app.serve(Duration::from_millis(20));
    }
    app.serve(Duration::from_millis(300));
    assert_eq!(shells(app), want);
}

fn open(tag: &str) -> App {
    empty_home();
    let mut app = App::open(tag);
    app.settle();
    app
}

fn tabs(app: &mut App) -> Vec<Value> {
    app.ask("tab.list")["tabs"]
        .as_array()
        .expect("tabs")
        .clone()
}

/// The number of the shell of the shown tab. Shells that are asked for at the
/// same time get their numbers in any order.
fn shown_shell(app: &mut App) -> u64 {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let all = tabs(app);
        let shown = all.iter().find(|tab| tab["active"] == true);
        if let Some(id) = shown.and_then(|tab| tab["session_id"].as_u64()) {
            return id;
        }
        assert!(Instant::now() < deadline, "no shell: {all:?}");
        app.serve(Duration::from_millis(10));
    }
}

fn ime(app: &mut App, event: ImeEvent) {
    let runtime = app.harness.runtime_mut();
    let id = runtime.focused().expect("a field").to_owned();
    let event = Event::ImeFor { id, event };
    assert!(runtime.dispatch(event).expect("the event"), "not taken");
    app.harness.draw();
}

fn compose(app: &mut App, text: &str) {
    let selection = Some((text.len(), text.len()));
    let text = text.to_owned();
    ime(app, ImeEvent::Preedit { text, selection });
}

fn composes(app: &App) -> bool {
    let runtime = app.harness.runtime();
    runtime
        .input_snapshot()
        .is_some_and(|input| input.composing)
}

/// The lines that the tab `id` got, in their order.
fn got(app: &App, id: u64) -> Vec<String> {
    // Before its shell is there, a tab has no lines.
    let lines = app.direct.tail_lines(id, 50).unwrap_or_default();
    let got = lines.iter().filter_map(|line| line.strip_prefix("got-"));
    got.map(|line| line.trim_end().to_owned()).collect()
}

fn gets(app: &mut App, id: u64, want: &[&str]) {
    let deadline = Instant::now() + PATIENCE;
    while got(app, id).len() < want.len() {
        assert!(Instant::now() < deadline, "{:?}", got(app, id));
        app.serve(Duration::from_millis(10));
    }
    app.serve(Duration::from_millis(200));
    assert_eq!(got(app, id), want);
}

#[test]
fn cmd_t_shows_a_starting_tab_and_keeps_what_is_typed() {
    let mut app = open("new-key");
    app.daemon.hold(&ALL, LATE);
    three_at_once("⌘T", &mut app, new_tab);
    assert!(shown_starting(&app));
    at_once("typing", || {
        type_text(&mut app, "a");
        type_text(&mut app, "b");
        type_line(&mut app, "c");
        type_line(&mut app, "second");
    });
    never_got(&app, 0, "abc");
    app.daemon.release();
    let new = shown_shell(&mut app);
    arrives(&mut app, new, "abc");
    arrives(&mut app, new, "second");
    for other in (0..4).filter(|id| *id != new) {
        never_got(&app, other, "abc");
        never_got(&app, other, "second");
    }
}

#[test]
fn the_add_button_does_the_same() {
    let mut app = open("new-button");
    app.daemon.hold(&ALL, LATE);
    three_at_once("the + button", &mut app, |app| activate(app, "new-session"));
    type_line(&mut app, "mouse");
    app.daemon.release();
    let new = shown_shell(&mut app);
    arrives(&mut app, new, "mouse");
    never_got(&app, 0, "mouse");
}

#[test]
fn a_paste_is_kept_in_its_place_between_the_keys() {
    empty_home();
    let clipboard = Clipboard::memory();
    let mut app = App::with("new-paste", clipboard.clone(), |_| {});
    app.settle();
    app.daemon.hold(&ALL, LATE);
    new_tab(&mut app);
    clipboard.set_text("-pasted-").expect("clipboard");
    type_text(&mut app, "before");
    at_once("⌘V", || command(&mut app.harness, "v", false));
    // What is in the clipboard later is not what was pasted.
    clipboard.set_text("other").expect("clipboard");
    type_line(&mut app, "after");
    app.daemon.release();
    arrives(&mut app, 1, "before-pasted-after");
}

#[test]
fn a_new_workspace_keeps_what_is_typed() {
    let folder = Folder::new();
    let mut app = open("new-space");
    let other = folder.sub("made");
    app.daemon.hold(&ALL, LATE);
    activate(&mut app, "new-workspace");
    let meta = Modifiers {
        meta: true,
        ..Modifiers::default()
    };
    let press = KeyPress::new(Key::Character("a".into()), meta);
    app.harness.runtime_mut().key(&press).expect("select all");
    type_text(&mut app, &other);
    let dialog = "new-workspace-dialog";
    let made = requests_here(|| {
        activate(&mut app, &format!("{dialog}-confirm"));
        // The folder is checked on a thread of its own.
        let start = Instant::now();
        wait(&mut app.harness, "the closed dialog", |h| {
            h.runtime().dom().by_id(dialog).is_none()
        });
        assert!(start.elapsed() < LATE / 2, "the window waited");
    });
    assert_eq!(made, [""; 0], "asked on the thread of the window");
    assert!(shown_starting(&app));
    type_line(&mut app, "space");
    app.daemon.release();
    arrives(&mut app, 1, "space");
    never_got(&app, 0, "space");
    let all = tabs(&mut app);
    assert_eq!(all.len(), 2);
    assert!(all.iter().any(|tab| tab["path"] == json!(other)), "{all:?}");
}

#[test]
fn a_reopened_tab_keeps_what_is_typed() {
    let mut app = open("new-reopen");
    for _ in 0..3 {
        new_tab(&mut app);
    }
    shells_become(&mut app, 4);
    for id in [1, 2, 3] {
        app.call("tab.close", json!({"session_id": id, "force": true}));
    }
    app.settle();
    app.daemon.hold(&ALL, LATE);
    three_at_once("⌘⇧T", &mut app, |app| {
        command(&mut app.harness, "t", true)
    });
    app.harness.draw();
    type_line(&mut app, "back");
    app.daemon.release();
    let new = shown_shell(&mut app);
    arrives(&mut app, new, "back");
    never_got(&app, 0, "back");
    assert_eq!(tabs(&mut app).len(), 4);
}

#[test]
fn start_again_keeps_what_is_typed() {
    let mut app = open("new-again");
    app.direct.write_user(0, b"\x04").expect("the end of input");
    wait(&mut app.harness, "the ended shell", |h| {
        h.runtime().dom().by_id("start-again").is_some()
    });
    app.settle();
    app.daemon.hold(&ALL, LATE);
    at_once("Start again", || activate(&mut app, "start-again"));
    assert!(shown_starting(&app));
    type_line(&mut app, "again");
    app.daemon.release();
    arrives(&mut app, 1, "again");
}

#[test]
fn try_again_keeps_what_is_typed() {
    let mut app = open("new-try");
    for _ in 0..2 {
        app.daemon.cut("spawn_session", Cut::Before);
    }
    new_tab(&mut app);
    wait(&mut app.harness, "the failed shell", |h| {
        h.runtime().dom().by_id("try-again").is_some()
    });
    app.daemon.hold(&ALL, LATE);
    at_once("Try again", || activate(&mut app, "try-again"));
    type_line(&mut app, "tried");
    app.daemon.release();
    arrives(&mut app, 1, "tried");
    never_got(&app, 0, "tried");
}

#[test]
fn closing_the_last_tab_by_key_shows_a_starting_one() {
    let mut app = open("new-last");
    app.daemon.hold(&ALL, LATE);
    at_once("⌘W on the last tab", || {
        command(&mut app.harness, "w", false)
    });
    app.harness.draw();
    type_line(&mut app, "next");
    app.daemon.release();
    arrives(&mut app, 1, "next");
    never_got(&app, 0, "next");
}

/// A repository with one worktree that has no tab.
fn repo(folder: &Folder) -> String {
    let repo = folder.sub("repo");
    let git = |args: &[&str]| {
        let mut git = Command::new("git");
        git.arg("-C").arg(&repo).args(args);
        git.env("GIT_CONFIG_GLOBAL", "/dev/null");
        assert!(git.status().expect("git").success(), "{args:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.name", "t"]);
    git(&["config", "user.email", "t@example.invalid"]);
    git(&["commit", "-q", "--allow-empty", "-m", "one"]);
    let tree = folder.0.join("tree");
    git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "tree",
        tree.to_str().unwrap(),
    ]);
    repo
}

#[test]
fn a_chosen_row_of_the_tab_picker_keeps_what_is_typed() {
    let folder = Folder::new();
    let repo = repo(&folder);
    let mut app = open("new-picker");
    app.call("workspace.create", json!({"name": "there", "folder": repo}));
    app.settle();
    let modifiers = Modifiers {
        meta: true,
        alt: true,
        ..Modifiers::default()
    };
    let press = KeyPress::new(Key::Character("t".into()), modifiers);
    if !app.harness.runtime_mut().key(&press).expect("key") {
        assert!(app
            .harness
            .runtime_mut()
            .shortcut(&press)
            .expect("shortcut"));
    }
    app.harness.draw();
    let row = |app: &App| {
        (0..10)
            .map(|n| format!("quick-tab-row-{n}"))
            .find(|id| name(app, id).is_some_and(|name| name == "tree"))
    };
    wait(&mut app.harness, "the row of the worktree", |h| {
        (0..10).any(|n| {
            let dom = h.runtime().dom();
            dom.by_id(&format!("quick-tab-row-{n}"))
                .is_some_and(|id| dom.get(id).unwrap().name() == "tree")
        })
    });
    let id = row(&app).expect("the row");
    app.daemon.hold(&ALL, LATE);
    at_once("a row of the picker", || activate(&mut app, &id));
    assert!(shown_starting(&app));
    type_line(&mut app, "picked");
    app.daemon.release();
    arrives(&mut app, 2, "picked");
}

#[test]
fn two_new_tabs_each_get_their_own_keys() {
    let mut app = open("new-two");
    app.daemon.hold(&ALL, LATE);
    new_tab(&mut app);
    type_line(&mut app, "one");
    new_tab(&mut app);
    type_line(&mut app, "two");
    app.daemon.release();
    let two = shown_shell(&mut app);
    arrives(&mut app, two, "two");
    command(&mut app.harness, "[", true);
    let one = shown_shell(&mut app);
    arrives(&mut app, one, "one");
    never_got(&app, one, "two");
    never_got(&app, two, "one");
    never_got(&app, 0, "one");
    never_got(&app, 0, "two");
}

#[test]
fn after_a_change_of_tab_the_keys_go_there_and_the_answer_takes_nothing() {
    let mut app = open("new-switch");
    app.daemon.hold(&ALL, LATE);
    new_tab(&mut app);
    type_text(&mut app, "kept");
    command(&mut app.harness, "[", true);
    app.harness.draw();
    type_line(&mut app, "old");
    app.daemon.release();
    arrives(&mut app, 0, "old");
    shells_become(&mut app, 2);
    app.settle();
    type_line(&mut app, "still-old");
    arrives(&mut app, 0, "still-old");
    never_got(&app, 1, "still-old");
    command(&mut app.harness, "]", true);
    app.harness.draw();
    type_line(&mut app, "-and-more");
    arrives(&mut app, 1, "kept-and-more");
    never_got(&app, 0, "kept");
}

#[test]
fn a_text_from_outside_comes_after_the_kept_keys() {
    let mut app = open("new-send");
    app.daemon.hold(&["spawn_session"], LATE);
    new_tab(&mut app);
    type_line(&mut app, "typed");
    let all = tabs(&mut app);
    let id = all[1]["tab_id"].clone();
    let sent = app.begin("tab.send", json!({"session_id": id, "text": "sent"}));
    app.serve(Duration::from_millis(100));
    app.daemon.release();
    app.end(&sent).expect("sent");
    arrives(&mut app, 1, "sent");
    let shown = grid(&app.harness, 1);
    let at = |line: &str| shown.find(line).unwrap_or_else(|| panic!("{shown}"));
    assert!(at("got-typed") < at("got-sent"), "{shown}");
}

#[test]
fn a_tab_that_is_closed_while_it_starts_leaves_no_shell_and_types_nothing() {
    let mut app = open("new-closed");
    app.daemon.hold(&["spawn_session"], LATE);
    new_tab(&mut app);
    type_line(&mut app, "gone");
    command(&mut app.harness, "w", false);
    app.harness.draw();
    type_line(&mut app, "here");
    app.daemon.release();
    arrives(&mut app, 0, "here");
    shells_become(&mut app, 1);
    never_got(&app, 0, "gone");
    assert_eq!(tabs(&mut app).len(), 1);
}

#[test]
fn a_tab_that_is_reopened_while_its_first_shell_is_on_its_way_has_one_shell() {
    let mut app = open("new-closed-back");
    app.daemon.hold(&["spawn_session"], LATE);
    new_tab(&mut app);
    command(&mut app.harness, "w", false);
    command(&mut app.harness, "t", true);
    app.harness.draw();
    type_line(&mut app, "back");
    app.daemon.release();
    shells_become(&mut app, 2);
    assert_eq!(tabs(&mut app).len(), 2);
}

/// The answer finds the tab by its id, wherever it is by then.
#[test]
fn a_tab_that_is_moved_or_whose_workspace_is_renamed_still_gets_its_keys() {
    let mut app = open("new-moved");
    app.daemon.hold(&["spawn_session"], LATE);
    new_tab(&mut app);
    type_line(&mut app, "moved");
    let id = tabs(&mut app)[1]["tab_id"].clone();
    app.call("tab.move", json!({"session_id": id, "index": 0}));
    let named = json!({"workspace": "home", "name": "other"});
    app.call("workspace.update", named);
    app.daemon.release();
    gets(&mut app, 1, &["moved"]);
    let all = tabs(&mut app);
    assert_eq!(
        (&all[0]["tab_id"], &all[0]["workspace"]),
        (&id, &json!("other"))
    );
    assert_eq!(all[0]["session_id"], 1);
    never_got(&app, 0, "moved");
}

/// It has no number and its name is refused, until its shell is there.
#[test]
fn a_text_for_the_name_of_a_starting_tab_is_refused_and_not_typed() {
    let folder = Folder::new();
    let mut app = open("new-name");
    let params = json!({"name": "place", "folder": folder.sub("alone")});
    app.call("workspace.create", params);
    app.settle();
    app.daemon.hold(&["spawn_session"], LATE);
    command(&mut app.harness, "w", false);
    app.harness.draw();
    type_line(&mut app, "typed");
    let to = json!({"target": "place:alone", "text": "sent"});
    let asked = app.begin("tab.send", to.clone());
    let error = app.end(&asked).expect_err("no shell yet");
    assert!(error.contains("has not started"), "{error}");
    app.daemon.release();
    gets(&mut app, 2, &["typed"]);
    app.call("tab.send", to);
    gets(&mut app, 2, &["typed", "sent"]);
}

/// "你" with the empty preedit that the host sends before a commit.
fn commit(app: &mut App) {
    compose(app, "ㄋㄧˇ");
    compose(app, "");
    ime(app, ImeEvent::Commit("你".into()));
}

#[test]
fn committed_text_is_kept_in_its_place_between_the_keys() {
    let mut app = open("new-ime");
    app.daemon.hold(&["spawn_session"], LATE);
    new_tab(&mut app);
    type_text(&mut app, "a");
    commit(&mut app);
    type_text(&mut app, "b");
    compose(&mut app, "ㄏㄠˇ");
    ime(&mut app, ImeEvent::Cancel);
    type_line(&mut app, "c");
    app.daemon.release();
    gets(&mut app, 1, &["a你bc"]);
}

/// The user is in the middle of a word and has not done anything to end it.
#[test]
fn a_composition_goes_on_when_the_shell_arrives() {
    for cancelled in [false, true] {
        let mut app = open("new-ime-late");
        app.daemon.hold(&["spawn_session"], LATE);
        new_tab(&mut app);
        type_text(&mut app, "a");
        compose(&mut app, "ㄋㄧ");
        app.daemon.release();
        wait(&mut app.harness, "the shell", |h| {
            grid(h, 1).contains("ready")
        });
        app.settle();
        app.harness.draw();
        assert!(composes(&app), "the composition was ended");
        compose(&mut app, "ㄋㄧˇ");
        if cancelled {
            ime(&mut app, ImeEvent::Cancel);
        } else {
            compose(&mut app, "");
            ime(&mut app, ImeEvent::Commit("你".into()));
        }
        type_line(&mut app, "b");
        gets(&mut app, 1, &[if cancelled { "ab" } else { "a你b" }]);
        // The keyboard is where it is in every tab.
        type_line(&mut app, "next");
        assert_eq!(count(&grid(&app.harness, 0), "got-next"), 0);
        gets(
            &mut app,
            1,
            &[if cancelled { "ab" } else { "a你b" }, "next"],
        );
    }
}

/// A composition belongs to the tab in which it began.
#[test]
fn a_composition_does_not_go_to_another_tab() {
    let mut app = open("new-ime-other");
    app.daemon.hold(&["spawn_session"], LATE);
    new_tab(&mut app);
    compose(&mut app, "ㄋㄧˇ");
    let first = tabs(&mut app)[0]["tab_id"].clone();
    app.call("tab.focus", json!({"session_id": first}));
    app.harness.draw();
    assert!(!composes(&app));
    type_line(&mut app, "here");
    gets(&mut app, 0, &["here"]);
    app.daemon.release();
    shells_become(&mut app, 2);
    assert_eq!(got(&app, 1), [""; 0]);
}

/// The window has heard of the shell and has not drawn it yet, too.
#[test]
fn no_key_is_lost_while_the_shell_arrives() {
    let mut app = open("new-between");
    for id in 1..5 {
        app.daemon.hold(&["spawn_session"], LATE);
        new_tab(&mut app);
        let mut typed = String::new();
        // A line of the terminal has room for all of them.
        for n in 0..70 {
            if n == 10 {
                app.daemon.release();
            }
            let key = char::from(b'a' + (n % 26) as u8).to_string();
            let runtime = app.harness.runtime_mut();
            runtime.dispatch(Event::Text(key.clone())).expect("text");
            typed.push_str(&key);
            app.harness.take_wake(Duration::from_millis(1));
        }
        press_key(&mut app, Key::Enter);
        gets(&mut app, id, &[&typed]);
    }
}

/// Both starts lose their answer and find the newest shell of this tab.
#[test]
fn a_shell_that_two_starts_of_one_tab_found_is_not_closed() {
    for _ in 0..3 {
        let mut app = open("new-shared");
        app.daemon.hold(&["spawn_session", "status"], PATIENCE);
        for _ in 0..2 {
            app.daemon.cut("spawn_session", Cut::After);
        }
        let before = app.daemon.asked("spawn_session", None);
        let looks = app.daemon.asked("status", None);
        new_tab(&mut app);
        command(&mut app.harness, "w", false);
        command(&mut app.harness, "t", true);
        app.harness.draw();
        type_line(&mut app, "back");
        let deadline = Instant::now() + PATIENCE;
        while app.daemon.asked("spawn_session", None) < before + 2 {
            assert!(Instant::now() < deadline, "not asked twice");
            app.serve(Duration::from_millis(5));
        }
        // Both shells run before one of the starts looks for its own.
        app.daemon.release();
        app.daemon.hold(&["status"], PATIENCE);
        while app.daemon.asked("status", None) < looks + 2 || shells(&app) < 3 {
            assert!(Instant::now() < deadline, "no two looks");
            app.serve(Duration::from_millis(5));
        }
        app.daemon.release();
        let id = shown_shell(&mut app);
        gets(&mut app, id, &["back"]);
        app.serve(Duration::from_millis(500));
        type_line(&mut app, "alive");
        gets(&mut app, id, &["back", "alive"]);
    }
}

/// The tab of a shell that is closed while its temporary terminal is open: the
/// terminal goes too, and it was the last tab.
#[test]
fn closing_a_tab_with_its_temporary_terminal_does_not_wait() {
    let mut app = open("new-tty");
    let run = json!({"argv": ["/bin/sh", "-c", "read x"], "cwd": "/", "caller": 0});
    let terminal = app.begin("tty.run", run);
    wait(&mut app.harness, "the terminal", |h| {
        h.runtime().dom().by_id("session-1").is_some()
    });
    activate(&mut app, "session-0");
    app.settle();
    app.daemon.hold(&ALL, LATE);
    at_once("⌘W with a terminal", || {
        command(&mut app.harness, "w", false)
    });
    app.harness.draw();
    assert!(shown_starting(&app));
    type_line(&mut app, "next");
    app.daemon.release();
    let result = app.end(&terminal).expect("an answer");
    assert_eq!(result["cancelled"], true);
    let id = shown_shell(&mut app);
    gets(&mut app, id, &["next"]);
    assert_eq!(tabs(&mut app).len(), 1);
}

#[test]
fn a_workspace_that_is_closed_while_its_tab_starts_leaves_no_shell() {
    let folder = Folder::new();
    let mut app = open("new-space-closed");
    let params = json!({"name": "brief", "folder": folder.sub("b"), "select": true});
    app.call("workspace.create", params);
    app.settle();
    app.daemon.hold(&["spawn_session"], LATE);
    new_tab(&mut app);
    type_line(&mut app, "lost");
    activate(&mut app, "close-workspace");
    app.daemon.release();
    shells_become(&mut app, 1);
    never_got(&app, 0, "lost");
}

#[test]
fn a_shell_that_does_not_start_drops_the_keys_and_says_so() {
    let mut app = open("new-fails");
    app.daemon
        .hold(&["spawn_session"], Duration::from_millis(500));
    for _ in 0..2 {
        app.daemon.cut("spawn_session", Cut::Before);
    }
    new_tab(&mut app);
    type_line(&mut app, "nowhere");
    app.daemon.release();
    wait(&mut app.harness, "the failed shell", |h| {
        h.runtime().dom().by_id("try-again").is_some()
    });
    activate(&mut app, "try-again");
    wait(&mut app.harness, "the shell", |h| {
        grid(h, 1).contains("ready")
    });
    type_line(&mut app, "fresh");
    arrives(&mut app, 1, "fresh");
    never_got(&app, 1, "nowhere");
    never_got(&app, 0, "nowhere");
}

#[test]
fn a_reopened_tab_whose_shell_does_not_start_stays() {
    let mut app = open("new-back-fails");
    new_tab(&mut app);
    wait(&mut app.harness, "the tab", |h| {
        grid(h, 1).contains("ready")
    });
    app.call("tab.close", json!({"session_id": 1, "force": true}));
    app.settle();
    for _ in 0..2 {
        app.daemon.cut("spawn_session", Cut::Before);
    }
    command(&mut app.harness, "t", true);
    wait(&mut app.harness, "the failed shell", |h| {
        h.runtime().dom().by_id("try-again").is_some()
    });
    assert_eq!(tabs(&mut app).len(), 2);
}

#[test]
fn an_answer_after_ten_seconds_still_makes_one_shell() {
    let mut app = open("new-late");
    app.daemon.hold(&["spawn_session"], Duration::from_secs(12));
    new_tab(&mut app);
    type_line(&mut app, "patient");
    app.serve(Duration::from_secs(13));
    arrives(&mut app, 1, "patient");
    shells_become(&mut app, 2);
    assert_eq!(app.daemon.asked("spawn_session", None), 2);
}

#[test]
fn a_lost_answer_still_makes_one_shell() {
    let mut app = open("new-lost");
    app.daemon.cut("spawn_session", Cut::After);
    new_tab(&mut app);
    type_line(&mut app, "found");
    arrives(&mut app, 1, "found");
    shells_become(&mut app, 2);
}

#[test]
fn a_tab_that_starts_is_saved_and_counted_by_the_quit_question() {
    empty_home();
    let folder = Folder::new();
    let file = folder.0.join("workspaces.json");
    let mut app = App::keeping("new-quit", Clipboard::memory(), Some(file.clone()), |_| {});
    app.settle();
    app.daemon.hold(&["spawn_session"], Duration::from_secs(60));
    new_tab(&mut app);
    type_line(&mut app, "unsent");
    let id = tabs(&mut app)[1]["tab_id"].as_str().unwrap().to_owned();
    let may_close = app.harness.runtime_mut().request_close().expect("close");
    app.harness.draw();
    assert!(!may_close);
    let said = name(&app, "quit-dialog-summary").expect("the question");
    assert!(said.contains("2 個執行中"), "{said}");
    let deadline = Instant::now() + PATIENCE;
    while !fs::read_to_string(&file).unwrap_or_default().contains(&id) {
        assert!(Instant::now() < deadline, "not saved");
        app.serve(Duration::from_millis(20));
    }
}

/// A window in which ⌘⇧T brings back a tab with a conversation.
fn with_closed_conversation(tag: &str, conversation: &str, folder: &Folder) -> App {
    empty_home();
    let file = folder.0.join("workspaces.json");
    let state = json!({"version": 1, "selected": 0, "workspaces": [{
    "name": "home", "folder": folder.0, "selected": 0, "tabs": [
        {"tab_id": "00000000-0000-4000-8000-000000000001", "folder": folder.0},
        {"tab_id": "00000000-0000-4000-8000-000000000002", "folder": folder.0,
         "claude_session_id": conversation, "session_name": "talk"},
    ]}]});
    fs::write(&file, state.to_string()).unwrap();
    let mut app = App::keeping(tag, Clipboard::memory(), Some(file), |_| {});
    app.settle();
    let params = json!({"target": "talk", "force": true});
    app.call("tab.close", params);
    app.settle();
    app
}

fn focused(app: &App) -> String {
    let focused = app.harness.runtime().focused();
    focused.unwrap_or_default().to_owned()
}

fn click(app: &mut App, id: &str) {
    app.harness.draw();
    let runtime = app.harness.runtime();
    let node = runtime.dom().by_id(id).expect(id);
    let bounds = runtime.computed().expect("a layout").nodes[node.index()].bounds;
    let position = (bounds.x + bounds.width - 4., bounds.y + bounds.height / 2.);
    for (phase, click_count) in [(PointerPhase::Down, 1), (PointerPhase::Up, 0)] {
        let input = PointerInput {
            phase,
            button: Some(PointerButton::Primary),
            position,
            bounds,
            modifiers: Modifiers::default(),
            click_count,
        };
        let runtime = app.harness.runtime_mut();
        runtime.dispatch_pointer_input(input).expect("a click");
        app.harness.draw();
    }
}

const FIND: &str = "terminal-search-input";

/// The search bar stays open, and the new tab has the keyboard.
#[test]
fn with_the_search_bar_open_a_new_tab_gets_the_keyboard() {
    let mut app = open("new-find");
    command(&mut app.harness, "f", false);
    type_text(&mut app, "read");
    app.daemon.hold(&["spawn_session"], LATE);
    new_tab(&mut app);
    type_text(&mut app, "a");
    app.daemon.release();
    wait(&mut app.harness, "the keyboard in the terminal", |h| {
        h.runtime().focused() == Some("terminal-input-1")
    });
    commit(&mut app);
    type_line(&mut app, "b");
    gets(&mut app, 1, &["a你b"]);
    // The query is for the new terminal too.
    wait(&mut app.harness, "the matches", |h| {
        let dom = h.runtime().dom();
        let count = dom.by_id("terminal-search-count").expect("the search bar");
        dom.get(count).unwrap().name() == "1 / 1"
    });
}

#[test]
fn with_the_search_bar_open_a_reopened_conversation_gets_the_keyboard() {
    let folder = Folder::new();
    let mut app = with_closed_conversation(
        "new-find-back",
        "00000000-0000-4000-9000-0000000000aa",
        &folder,
    );
    command(&mut app.harness, "f", false);
    app.daemon.hold(&["spawn_session"], LATE);
    command(&mut app.harness, "t", true);
    app.harness.draw();
    app.daemon.release();
    wait(&mut app.harness, "the keyboard in the terminal", |h| {
        let focused = h.runtime().focused().unwrap_or_default();
        focused.starts_with("terminal-input-") && focused != "terminal-input-0"
    });
}

/// The user went to the search bar while the tab started.
#[test]
fn a_search_bar_that_the_user_chose_keeps_the_keyboard() {
    for clicked in [false, true] {
        let mut app = open("new-find-chosen");
        if clicked {
            command(&mut app.harness, "f", false);
        }
        app.daemon.hold(&["spawn_session"], LATE);
        new_tab(&mut app);
        assert_eq!(focused(&app), "starting-input");
        if clicked {
            click(&mut app, FIND);
        } else {
            command(&mut app.harness, "f", false);
        }
        assert_eq!(focused(&app), FIND);
        app.daemon.release();
        shells_become(&mut app, 2);
        app.settle();
        assert_eq!(focused(&app), FIND);
    }
}

/// An input method writes only into a text field.
#[test]
fn a_click_on_a_starting_tab_gives_its_field_the_keyboard() {
    let mut app = open("new-click");
    app.daemon.hold(&["spawn_session"], LATE);
    new_tab(&mut app);
    for first in ["starting-screen", "workspace-filter"] {
        click(&mut app, first);
        click(&mut app, "starting-screen");
        assert_eq!(focused(&app), "starting-input");
    }
    commit(&mut app);
    app.daemon.release();
    wait(&mut app.harness, "the keyboard in the terminal", |h| {
        h.runtime().focused() == Some("terminal-input-1")
    });
    type_line(&mut app, "b");
    gets(&mut app, 1, &["你b"]);
}

#[test]
fn a_reopened_conversation_takes_no_keys() {
    let folder = Folder::new();
    let mut app = with_closed_conversation(
        "new-resume",
        "00000000-0000-4000-9000-0000000000bb",
        &folder,
    );
    app.daemon.hold(&["spawn_session"], LATE);
    command(&mut app.harness, "t", true);
    app.harness.draw();
    assert!(shown_starting(&app));
    type_line(&mut app, "stray");
    app.daemon.release();
    shells_become(&mut app, 2);
    app.serve(Duration::from_secs(2));
    for id in [0, 1] {
        never_got(&app, id, "stray");
    }
}

/// A window without `rustermd` starts the shell at once, as before.
#[test]
fn without_rustermd_a_new_tab_gets_its_keys() {
    let script = "stty -echo; echo ready; while read x; do echo \"got-$x\"; done";
    let mut window = Window::tabs(&[script]);
    window.see("ready");
    window.chord("t");
    window.wait("the second tab", |w| w.grid_of(1).text().contains("ready"));
    window.type_text("alone");
    window.enter();
    window.wait("the answer", |w| w.grid_of(1).text().contains("got-alone"));
}

/// Set for the test that runs as a program of its own, to read its log.
const ALONE: &str = "RUSTERM_TEST_ALONE";

#[test]
fn kept_keys_that_are_dropped() {
    if std::env::var_os(ALONE).is_none() {
        return;
    }
    let folder = Folder::new();
    let mut app = open("new-log");
    let params = json!({"name": "brief", "folder": folder.sub("b"), "select": true});
    app.call("workspace.create", params);
    app.settle();
    app.daemon.hold(&["spawn_session"], PATIENCE);
    for way in ["key", "command", "workspace"] {
        new_tab(&mut app);
        type_line(&mut app, "secret");
        match way {
            "key" => command(&mut app.harness, "w", false),
            "command" => {
                let all = tabs(&mut app);
                let tab = all.iter().find(|tab| tab["active"] == true).unwrap();
                app.call("tab.close", json!({"session_id": tab["tab_id"]}));
            }
            _ => activate(&mut app, "close-workspace"),
        }
        app.harness.draw();
        eprintln!("closed: {way}");
    }
    app.daemon.release();
}

#[test]
fn the_log_says_that_kept_keys_were_dropped_and_not_which() {
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["kept_keys_that_are_dropped", "--exact", "--nocapture"])
        .env(ALONE, "1")
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{log}");
    assert!(!log.contains("secret"), "{log}");
    let mut left = &*log;
    for way in ["key", "command", "workspace"] {
        let (said, rest) = left.split_once(&format!("closed: {way}")).expect(way);
        // Six letters and Enter. It is not kept until the shell answers.
        let line = "about 7 bytes: the tab was closed";
        assert_eq!(said.matches(line).count(), 1, "{way}: {log}");
        left = rest;
    }
}
