//! The tab picker (`⌘⌥T`) does not wait for the disk, git or `rustermd`
//! (#174, `docs/window-and-rustermd.md`).

mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rusterm::daemon_client::requests_of_this_thread;
use serde_json::json;
use support::slow_app::{empty_home, prompt, App};
use support::PATIENCE;
use surface_app::{Event, Key, KeyPress, Modifiers};

const DIALOG: &str = "quick-tab-picker-dialog";
const FIELD: &str = "quick-tab-worktree-input";
const LATE: Duration = Duration::from_secs(2);

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("rt-picker-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(fs::canonicalize(path).unwrap())
    }

    /// A repository whose `git worktree add` needs `seconds` at its end.
    fn repo(&self, seconds: u32) -> String {
        let repo = self.0.join("repo");
        fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["config", "user.name", "t"]);
        git(&repo, &["config", "user.email", "t@example.invalid"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "one"]);
        let hook = repo.join(".git/hooks/post-checkout");
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        fs::write(&hook, format!("#!/bin/sh\nsleep {seconds}\n")).unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        repo.to_str().unwrap().to_owned()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let mut git = Command::new("git");
    git.arg("-C").arg(dir).args(args);
    git.env("GIT_CONFIG_GLOBAL", "/dev/null");
    assert!(git.status().expect("git").success(), "{args:?}");
}

/// The picker is opened, and no wake is taken.
fn open_picker(app: &mut App) {
    let modifiers = Modifiers {
        meta: true,
        alt: true,
        ..Modifiers::default()
    };
    let press = KeyPress::new(Key::Character("t".into()), modifiers);
    let runtime = app.harness.runtime_mut();
    if !runtime.key(&press).expect("key") {
        assert!(runtime.shortcut(&press).expect("shortcut"));
    }
    app.harness.draw();
}

/// A key press, as the host routes it.
fn press(app: &mut App, key: Key) {
    let cancels = key == Key::Escape;
    let press = KeyPress::new(key, Modifiers::default());
    let runtime = app.harness.runtime_mut();
    if !runtime.key(&press).expect("key") && !runtime.shortcut(&press).expect("shortcut") && cancels
    {
        runtime.dispatch(Event::Cancel).expect("cancel");
    }
    app.harness.draw();
}

fn type_text(app: &mut App, text: &str) {
    let runtime = app.harness.runtime_mut();
    runtime.dispatch(Event::Text(text.into())).expect("text");
    app.harness.draw();
}

fn name(app: &App, id: &str) -> Option<String> {
    let dom = app.harness.runtime().dom();
    let node = dom.by_id(id)?;
    Some(dom.get(node).unwrap().name().to_owned())
}

fn value(app: &App, id: &str) -> Option<String> {
    let dom = app.harness.runtime().dom();
    let node = dom.by_id(id)?;
    dom.get(node).unwrap().text_value().map(str::to_owned)
}

fn focused(app: &App) -> Option<&str> {
    app.harness.runtime().focused()
}

fn serve_until(app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !done(app) {
        assert!(Instant::now() < deadline, "no {what}");
        app.serve(Duration::from_millis(10));
    }
}

fn count(app: &mut App) -> usize {
    app.ask("tab.list")["tabs"].as_array().expect("tabs").len()
}

fn workspace(app: &mut App, folder: &str, select: bool) {
    let params = json!({"name": "there", "folder": folder, "select": select});
    app.call("workspace.create", params);
    app.settle();
}

#[test]
fn what_is_known_is_there_at_once_and_what_comes_later_moves_nothing() {
    empty_home();
    let folder = Folder::new();
    let repo = folder.repo(0);
    let mut app = App::open("picker-known");
    workspace(&mut app, &repo, true);
    // The window has looked at the repository. This one is new to it.
    let later = folder.0.join("later");
    git(
        &folder.0.join("repo"),
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "later",
            later.to_str().unwrap(),
        ],
    );

    open_picker(&mut app);
    let first = name(&app, "quick-tab-row-0").expect("a row at once");
    assert_eq!(name(&app, "quick-tab-row-1"), None);
    assert_eq!(focused(&app), Some(FIELD));
    type_text(&mut app, "ab");
    assert_eq!(value(&app, FIELD).as_deref(), Some("ab"));

    serve_until(&mut app, "second row", |app| {
        name(app, "quick-tab-row-1").is_some()
    });
    assert_eq!(name(&app, "quick-tab-row-0"), Some(first));
    assert_eq!(name(&app, "quick-tab-row-1").as_deref(), Some("later"));
    assert_eq!(value(&app, FIELD).as_deref(), Some("ab"));
    assert_eq!(focused(&app), Some(FIELD));
}

#[test]
fn a_folder_that_was_not_looked_at_shows_its_tabs_and_then_no_field() {
    empty_home();
    let folder = Folder::new();
    let plain = folder.0.join("plain");
    fs::create_dir_all(&plain).unwrap();
    let mut app = App::open("picker-new");
    workspace(&mut app, plain.to_str().unwrap(), false);
    app.harness
        .runtime_mut()
        .activate("workspace-1")
        .expect("shown");
    app.harness.draw();

    open_picker(&mut app);
    // The folder of its open tab, before anything was read.
    assert_eq!(name(&app, "quick-tab-row-0").as_deref(), Some("plain"));
    assert_eq!(focused(&app), Some(FIELD));
    type_text(&mut app, "x");
    assert_eq!(value(&app, FIELD).as_deref(), Some("x"));

    serve_until(&mut app, "answer", |app| value(app, FIELD).is_none());
    assert!(name(&app, "quick-tab-row-0").is_some_and(|row| row.ends_with("plain")));
    assert_eq!(focused(&app), Some("quick-tab-row-0"));
}

#[test]
fn a_worktree_that_is_made_does_not_stop_the_window_and_is_made_once() {
    empty_home();
    let folder = Folder::new();
    let repo = folder.repo(2);
    let mut app = App::open("picker-make");
    workspace(&mut app, &repo, true);
    let before = count(&mut app);
    app.daemon.hold(&["spawn_session"], LATE);
    let asked = requests_of_this_thread().len();

    open_picker(&mut app);
    type_text(&mut app, "side");
    let start = Instant::now();
    press(&mut app, Key::Enter);
    assert!(start.elapsed() < LATE / 2, "{:?}", start.elapsed());
    prompt("tab list", || {
        app.ask("tab.list");
    });
    // A second Enter and the button do nothing.
    press(&mut app, Key::Enter);
    let _ = app
        .harness
        .runtime_mut()
        .activate("quick-tab-worktree-create");
    assert!(name(&app, DIALOG).is_some());

    serve_until(&mut app, "closed picker", |app| name(app, DIALOG).is_none());
    assert!(start.elapsed() >= LATE * 2, "{:?}", start.elapsed());
    app.serve(Duration::from_secs(3));
    assert_eq!(count(&mut app), before + 1);
    assert!(folder.0.join("repo-wt/side/.git").exists());
    let made = requests_of_this_thread().split_off(asked);
    assert!(!made.contains(&"spawn_session".to_owned()), "{made:?}");
}

#[test]
fn escape_closes_the_picker_and_git_goes_on_without_a_tab() {
    empty_home();
    let folder = Folder::new();
    let repo = folder.repo(2);
    let mut app = App::open("picker-escape");
    workspace(&mut app, &repo, true);
    let before = count(&mut app);
    let shells = app.daemon.asked("spawn_session", None);

    open_picker(&mut app);
    type_text(&mut app, "side");
    press(&mut app, Key::Enter);
    press(&mut app, Key::Escape);
    assert!(name(&app, DIALOG).is_none());

    app.serve(Duration::from_secs(4));
    assert!(folder.0.join("repo-wt/side/.git").exists());
    assert_eq!(count(&mut app), before);
    assert_eq!(app.daemon.asked("spawn_session", None), shells);
}

#[test]
fn what_git_refuses_is_said_in_the_picker_and_it_can_be_asked_again() {
    empty_home();
    let folder = Folder::new();
    let repo = folder.repo(0);
    let mut app = App::open("picker-refused");
    workspace(&mut app, &repo, true);
    let before = count(&mut app);
    // Another folder is where the worktree would be.
    fs::create_dir_all(folder.0.join("repo-wt/taken")).unwrap();

    open_picker(&mut app);
    type_text(&mut app, "taken");
    press(&mut app, Key::Enter);
    app.serve(Duration::from_secs(1));
    assert!(name(&app, DIALOG).is_some());
    fs::remove_dir_all(folder.0.join("repo-wt/taken")).unwrap();
    press(&mut app, Key::Enter);
    serve_until(&mut app, "closed picker", |app| name(app, DIALOG).is_none());
    assert_eq!(count(&mut app), before + 1);
}

/// The node of the row with this name.
fn row(app: &App, label: &str) -> Option<String> {
    (0..10)
        .map(|n| format!("quick-tab-row-{n}"))
        .find(|id| name(app, id).is_some_and(|name| name == label))
}

/// Moves the focus as the Tab key of the host does, until the row with this name has it.
fn choose(app: &mut App, label: &str) {
    let id = row(app, label).expect("the row");
    for _ in 0..20 {
        if focused(app) == Some(id.as_str()) {
            return;
        }
        let runtime = app.harness.runtime_mut();
        let next = Event::FocusNext { reverse: false };
        runtime.dispatch(next).expect("focus");
        app.harness.draw();
    }
    panic!("no focus on {label}: {:?}", focused(app));
}

#[test]
fn a_worktree_that_is_gone_leaves_and_the_chosen_row_stays_chosen() {
    empty_home();
    let folder = Folder::new();
    let repo = folder.repo(0);
    let main = folder.0.join("repo");
    for name in ["first", "second", "third"] {
        let place = folder.0.join(name);
        git(
            &main,
            &["worktree", "add", "-q", "-b", name, place.to_str().unwrap()],
        );
    }
    let mut app = App::open("picker-gone");
    workspace(&mut app, &repo, true);
    for (gone, chosen) in [("first", "third"), ("second", "second")] {
        let place = folder.0.join(gone);
        git(
            &main,
            &["worktree", "remove", "--force", place.to_str().unwrap()],
        );
        // What was read before still has it.
        open_picker(&mut app);
        assert!(row(&app, gone).is_some(), "{gone} at once");
        choose(&mut app, chosen);
        serve_until(&mut app, "the row to leave", |app| row(app, gone).is_none());
        match gone == chosen {
            // Nothing else is taken for it.
            true => assert_eq!(focused(&app), Some(FIELD)),
            false => assert_eq!(focused(&app), row(&app, chosen).as_deref()),
        }
        press(&mut app, Key::Escape);
        app.settle();
    }
}

#[test]
fn open_tab_of_a_plain_folder_opens_the_folder_of_the_workspace() {
    empty_home();
    let folder = Folder::new();
    let [plain, other] = ["plain", "other"].map(|name| {
        let path = folder.0.join(name);
        fs::create_dir_all(&path).unwrap();
        path.to_str().unwrap().to_owned()
    });
    let mut app = App::open("picker-plain");
    workspace(&mut app, &plain, false);
    let params = json!({"workspace": "there", "cwd": other, "focus": false});
    let added = app.call("tab.open", params)["session_id"].clone();
    // It is the first tab, and so the first row.
    app.call("tab.pin", json!({"session_id": added}));
    app.settle();
    app.harness
        .runtime_mut()
        .activate("workspace-1")
        .expect("shown");
    app.harness.draw();
    open_picker(&mut app);
    assert_eq!(name(&app, "quick-tab-row-0").as_deref(), Some("other"));
    serve_until(&mut app, "answer", |app| value(app, FIELD).is_none());
    let before = count(&mut app);
    app.harness
        .runtime_mut()
        .activate("quick-tab-picker-dialog-confirm")
        .expect("open");
    app.harness.draw();
    serve_until(&mut app, "closed picker", |app| name(app, DIALOG).is_none());
    app.settle();
    let list = app.ask("tab.list");
    let tabs = list["tabs"].as_array().expect("tabs");
    assert_eq!(tabs.len(), before + 1, "{list}");
    let new = tabs
        .iter()
        .find(|tab| tab["active"] == true)
        .expect("shown");
    assert_eq!(new["path"], json!(plain), "{list}");
}

#[test]
fn escape_while_the_shell_is_starting_leaves_no_tab_and_no_shell() {
    empty_home();
    let folder = Folder::new();
    let repo = folder.repo(0);
    let mut app = App::open("picker-late");
    workspace(&mut app, &repo, true);
    let before = count(&mut app);
    let asked = app.daemon.asked("spawn_session", None);
    app.daemon.hold(&["spawn_session"], Duration::from_secs(60));
    open_picker(&mut app);
    type_text(&mut app, "side");
    press(&mut app, Key::Enter);
    let deadline = Instant::now() + PATIENCE;
    while app.daemon.asked("spawn_session", None) == asked {
        assert!(Instant::now() < deadline, "no shell was asked for");
        app.serve(Duration::from_millis(10));
    }
    press(&mut app, Key::Escape);
    assert!(name(&app, DIALOG).is_none());
    app.daemon.release();
    let running = |app: &App| {
        let status = app.direct.status().expect("status");
        status.sessions.iter().filter(|s| s.exit.is_none()).count()
    };
    serve_until(&mut app, "the shell to end", |app| running(app) == before);
    app.serve(Duration::from_millis(500));
    assert_eq!(count(&mut app), before);
    assert_eq!(running(&app), before);
}
