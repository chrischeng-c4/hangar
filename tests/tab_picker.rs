//! The tab picker (⌘⌥T) while the disk or git is late (#174,
//! `docs/window-and-rustermd.md`, "The tab picker").

mod support;

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::FileTypeExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::json;
use support::folder::Folder;
use support::slow_app::{grid, prompt, wait, App};
use support::PATIENCE;
use surface_app::{Event, Key, KeyPress, Modifiers};

const DIALOG: &str = "quick-tab-picker-dialog";
const FIELD: &str = "quick-tab-worktree-input";

/// A file that a reader waits for, as on a disk that does not answer.
struct Late(PathBuf);

impl Late {
    fn new(path: PathBuf) -> Self {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let _ = fs::remove_file(&path);
        let made = Command::new("/usr/bin/mkfifo").arg(&path).status();
        assert!(made.expect("mkfifo").success());
        // A window that waits for the disk makes the test fail, not hang.
        let fifo = path.clone();
        std::thread::spawn(move || {
            std::thread::sleep(PATIENCE / 2);
            if fs::metadata(&fifo).is_ok_and(|now| now.file_type().is_fifo()) {
                Self(fifo).answer("");
            }
        });
        Self(path)
    }

    /// It was moved.
    fn at(self, path: PathBuf) -> Self {
        assert!(path.exists());
        Self(path)
    }

    /// The disk answers with `text`, and at once from now on.
    fn answer(self, text: &str) {
        // Both ways, so this does not wait for a reader.
        let both = OpenOptions::new().read(true).write(true).open(&self.0);
        let mut both: File = both.unwrap();
        both.write_all(text.as_bytes()).unwrap();
        let new = self.0.with_extension("new");
        fs::write(&new, text).unwrap();
        fs::rename(new, &self.0).unwrap();
        // A reader that was woken has it open by then.
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// The window with a workspace in `folder`, which it has not shown yet.
fn app(tag: &str, folder: &str) -> App {
    let mut app = App::open(tag);
    let params = json!({"name": "target", "folder": folder, "select": false});
    app.call("workspace.create", params);
    app.settle();
    app
}

fn select(app: &mut App) {
    app.call("workspace.select", json!({"workspace": "target"}));
    app.harness.draw();
}

fn key(app: &mut App, key: Key, modifiers: Modifiers) {
    let press = KeyPress::new(key, modifiers);
    if !app.harness.runtime_mut().key(&press).expect("key") {
        app.harness.runtime_mut().shortcut(&press).expect("key");
    }
    app.harness.draw();
}

fn open_picker(app: &mut App) {
    let modifiers = Modifiers {
        meta: true,
        alt: true,
        ..Modifiers::default()
    };
    key(app, Key::Character("t".into()), modifiers);
}

fn enter(app: &mut App) {
    let press = KeyPress::new(Key::Enter, Modifiers::default());
    let runtime = app.harness.runtime_mut();
    if !runtime.key(&press).expect("key") {
        runtime.dispatch(Event::Activate).expect("press");
    }
    app.harness.draw();
}

fn escape(app: &mut App) {
    let press = KeyPress::new(Key::Escape, Modifiers::default());
    let runtime = app.harness.runtime_mut();
    if !runtime.key(&press).expect("key") {
        runtime.dispatch(Event::Cancel).expect("cancel");
    }
    app.harness.draw();
}

fn write(app: &mut App, text: &str) {
    let event = Event::Text(text.into());
    app.harness.runtime_mut().dispatch(event).expect("text");
    app.harness.draw();
}

fn has(app: &App, id: &str) -> bool {
    app.harness.runtime().dom().by_id(id).is_some()
}

fn field(app: &App) -> String {
    let editor = app.harness.runtime().editor(FIELD);
    editor.expect("the field").value().to_owned()
}

/// The names of the entries, in their order.
fn rows(app: &App) -> Vec<String> {
    let dom = app.harness.runtime().dom();
    (0..)
        .map_while(|n| dom.by_id(&format!("quick-tab-row-{n}")))
        .map(|id| dom.get(id).unwrap().name().to_owned())
        .collect()
}

fn row_comes(app: &mut App, name: &str) {
    let has = |h: &weave_desktop::testing::Harness| {
        let dom = h.runtime().dom();
        (0..)
            .map_while(|n| dom.by_id(&format!("quick-tab-row-{n}")))
            .any(|id| dom.get(id).unwrap().name() == name)
    };
    wait(&mut app.harness, name, has);
}

fn closes(app: &mut App) {
    wait(&mut app.harness, "the picker closes", |h| {
        h.runtime().dom().by_id(DIALOG).is_none()
    });
}

fn folders(app: &mut App) -> Vec<String> {
    let list = app.call("tab.list", json!({"workspace": "target"}));
    let all = list["tabs"].as_array().expect("tabs").iter();
    all.map(|tab| tab["path"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn letters_typed_at_once_go_into_the_field_and_stay_there() {
    let folder = Folder::new();
    let repo = folder.repo(0);
    let mut app = app("typed", &repo);
    let late = Late::new(folder.0.join("repo/.git/worktrees/side/gitdir"));
    select(&mut app);
    // The first time counts, so this is not the fastest of three.
    let start = Instant::now();
    open_picker(&mut app);
    let took = start.elapsed();
    assert!(
        took < Duration::from_secs(2),
        "waited for the disk: {took:?}"
    );
    assert!(has(&app, DIALOG));
    write(&mut app, "next");
    assert_eq!(field(&app), "next");
    // An entry that is known already, and nothing that says there is no more.
    assert_eq!(rows(&app).len(), 1);
    late.answer("/nowhere/.git\n");
    row_comes(&mut app, "Main checkout (repo)");
    assert_eq!(field(&app), "next");
    assert_eq!(app.harness.runtime().focused(), Some(FIELD));
    write(&mut app, "-one");
    assert_eq!(field(&app), "next-one");
    app.serve(Duration::from_millis(300));
    assert!(!grid(&app.harness, 1).contains("next"), "in the terminal");
}

#[test]
fn the_field_goes_away_when_the_folder_is_no_repository() {
    let folder = Folder::new();
    let repo = folder.repo(0);
    let mut app = app("group", &repo);
    let late = Late::new(folder.0.join("repo/.git/worktrees/side/gitdir"));
    select(&mut app);
    open_picker(&mut app);
    assert!(has(&app, FIELD));
    // While the disk is read it becomes a folder with a repository in it. The
    // picker opened after that look began, so there is another one.
    let git = folder.0.join("repo/.git");
    fs::create_dir_all(git.with_file_name("api/.git")).unwrap();
    fs::write(
        git.with_file_name("api/.git/HEAD"),
        "ref: refs/heads/main\n",
    )
    .unwrap();
    fs::rename(&git, git.with_file_name(".old")).unwrap();
    late.at(git.with_file_name(".old/worktrees/side/gitdir"))
        .answer("/nowhere/.git\n");
    row_comes(&mut app, "api");
    assert_eq!(rows(&app), ["Root (target)", "api"]);
    assert!(!has(&app, FIELD));
    // The keys stay in the picker.
    assert_eq!(app.harness.runtime().focused(), Some("quick-tab-row-0"));
    write(&mut app, "lost");
    app.serve(Duration::from_millis(300));
    assert!(!grid(&app.harness, 1).contains("lost"), "in the terminal");
}

#[test]
fn an_entry_that_was_there_does_not_move_and_keeps_the_focus() {
    let folder = Folder::new();
    let repo = folder.repo(0);
    let add = |name: &str| {
        let place = folder.0.join("repo-wt").join(name);
        folder.git(&["worktree", "add", "-q", place.to_str().unwrap()]);
    };
    add("middle");
    let mut app = app("focus", &repo);
    select(&mut app);
    open_picker(&mut app);
    row_comes(&mut app, "middle");
    let main = "Main checkout (repo)";
    assert_eq!(rows(&app), [main, "middle"]);
    escape(&mut app);
    app.settle();
    // Before the other one in the alphabet.
    add("early");
    let late = Late::new(folder.0.join("repo/.git/worktrees/side/gitdir"));
    open_picker(&mut app);
    assert_eq!(rows(&app), [main, "middle"]);
    for _ in 0..12 {
        if app.harness.runtime().focused() == Some("quick-tab-row-1") {
            break;
        }
        let next = Event::FocusNext { reverse: false };
        app.harness.runtime_mut().dispatch(next).expect("focus");
    }
    let focused = app.harness.runtime().focused();
    assert_eq!(focused, Some("quick-tab-row-1"));
    late.answer("/nowhere/.git\n");
    row_comes(&mut app, "early");
    assert_eq!(rows(&app), [main, "middle", "early"]);
    let focused = app.harness.runtime().focused();
    assert_eq!(focused, Some("quick-tab-row-1"));
    enter(&mut app);
    closes(&mut app);
    wait(&mut app.harness, "its shell", |h| {
        grid(h, 2).contains("ready")
    });
    let middle = folder.0.join("repo-wt/middle");
    assert_eq!(folders(&mut app)[1], middle.to_str().unwrap());
}

#[test]
fn a_second_enter_makes_no_second_worktree_and_the_window_goes_on() {
    let folder = Folder::new();
    let repo = folder.repo(2);
    let mut app = app("twice", &repo);
    select(&mut app);
    open_picker(&mut app);
    row_comes(&mut app, "Main checkout (repo)");
    write(&mut app, "side");
    prompt("enter", || enter(&mut app));
    assert!(has(&app, DIALOG));
    prompt("tab list", || {
        app.ask("tab.list");
    });
    closes(&mut app);
    app.serve(Duration::from_millis(500));
    let side = folder.0.join("repo-wt/side");
    assert_eq!(folders(&mut app), [repo.as_str(), side.to_str().unwrap()]);
    assert_eq!(fs::read_dir(folder.0.join("repo-wt")).unwrap().count(), 1);
}

#[test]
fn after_escape_git_goes_on_and_no_tab_opens() {
    let folder = Folder::new();
    let repo = folder.repo(1);
    let mut app = app("escape", &repo);
    select(&mut app);
    open_picker(&mut app);
    row_comes(&mut app, "Main checkout (repo)");
    write(&mut app, "side");
    enter(&mut app);
    escape(&mut app);
    assert!(!has(&app, DIALOG));
    // An opened again picker is another one.
    open_picker(&mut app);
    app.serve(Duration::from_secs(3));
    assert!(has(&app, DIALOG));
    assert!(folder.0.join("repo-wt/side/.git").exists());
    assert_eq!(folders(&mut app), [repo]);
}

#[test]
fn an_error_of_git_is_said_in_the_picker() {
    let folder = Folder::new();
    let repo = folder.repo(0);
    // The branch is in use, so git refuses it.
    let mut app = app("refused", &repo);
    select(&mut app);
    open_picker(&mut app);
    row_comes(&mut app, "Main checkout (repo)");
    write(&mut app, "main");
    enter(&mut app);
    wait(&mut app.harness, "the error", |h| {
        let dom = h.runtime().dom();
        let mut all = dom.iter().filter_map(|(_, node)| node.text_value());
        all.any(|text| text.contains("main") && text.contains("already"))
    });
    assert!(has(&app, DIALOG));
    // It can be tried again.
    write(&mut app, "-two");
    enter(&mut app);
    closes(&mut app);
    let place = folder.0.join("repo-wt/main-two");
    wait(&mut app.harness, "its shell", |h| {
        grid(h, 2).contains("ready")
    });
    assert_eq!(folders(&mut app)[1], place.to_str().unwrap());
}
