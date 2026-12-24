//! A tab starts while the disk is late (#298, `docs/window-and-rustermd.md`,
//! "What the start reads from the disk"). The start asks for the shell to use
//! first, so a stand-in for that choice that waits is a disk that is late.

mod support;

use std::cell::OnceCell;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use rusterm::Launch;
use serde_json::{json, Value};
use support::slow_app::{command, empty_home, grid, prompt, wait, App, Asked, ECHO};
use support::{sh, PATIENCE};
use surface_app::{Event, Key, KeyPress, Modifiers};
use surface_platform::Clipboard;

/// The window waits for no file. Far less than [`HELD`], and enough for a busy
/// computer.
const AT_ONCE: Duration = Duration::from_secs(4);
/// How long the disk is late when the test does not let it go: a window that
/// waits for it fails and does not hang.
const HELD: Duration = Duration::from_secs(8);
const NO_SHELL: &str = "there is no shell that can be used";

#[derive(Default)]
struct State {
    late: bool,
    /// It stays late until the test lets it go.
    for_long: bool,
    fails: bool,
    /// Who asked for the shell to use, in their order.
    asked: Vec<ThreadId>,
    /// The threads that asked, and those of them that have ended.
    begun: usize,
    ended: usize,
}

/// Says that a thread which asked the disk has ended: a start has a thread of
/// its own, which has done all it does by then.
struct Ends(Disk);

impl Drop for Ends {
    fn drop(&mut self) {
        self.0.set(|state| state.ended += 1);
    }
}

thread_local! {
    static ENDS: OnceCell<Ends> = const { OnceCell::new() };
}

/// The disk, as the start of a tab sees it.
#[derive(Clone, Default)]
struct Disk(Arc<(Mutex<State>, Condvar)>);

impl Disk {
    fn launch(&self) -> Result<Launch, String> {
        ENDS.with(|ends| {
            ends.get_or_init(|| {
                self.set(|state| state.begun += 1);
                Ends(self.clone())
            });
        });
        let (state, changed) = &*self.0;
        let mut state = state.lock().unwrap();
        state.asked.push(std::thread::current().id());
        changed.notify_all();
        let limit = if state.for_long { HELD * 8 } else { HELD };
        let (state, _) = changed
            .wait_timeout_while(state, limit, |state| state.late)
            .unwrap();
        if state.fails {
            return Err(NO_SHELL.to_owned());
        }
        Ok(Launch {
            options: sh(ECHO),
            fallback: false,
        })
    }

    fn set(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.0 .0.lock().unwrap());
        self.0 .1.notify_all();
    }

    fn hold(&self) {
        self.set(|state| state.late = true);
    }

    fn release(&self) {
        self.set(|state| state.late = false);
    }

    fn fail(&self, fails: bool) {
        self.set(|state| state.fails = fails);
    }

    fn all_ended(&self) -> bool {
        let state = self.0 .0.lock().unwrap();
        state.ended == state.begun
    }

    fn asked(&self) -> usize {
        self.0 .0.lock().unwrap().asked.len()
    }

    /// Nothing asked on this thread, which is that of the window.
    fn never_asked_here(&self) {
        let here = std::thread::current().id();
        let asked = &self.0 .0.lock().unwrap().asked;
        assert!(!asked.is_empty());
        assert!(!asked.contains(&here), "the window asked the disk itself");
    }
}

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("rt-start-disk-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(fs::canonicalize(path).unwrap())
    }

    fn sub(&self, name: &str) -> String {
        let path = self.0.join(name);
        fs::create_dir_all(&path).unwrap();
        path.to_str().unwrap().to_owned()
    }

    fn repo(&self) -> String {
        let repo = self.sub("repo");
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "t"],
            &["config", "user.email", "t@example.invalid"],
            &["commit", "-q", "--allow-empty", "-m", "one"],
        ] {
            let mut git = Command::new("git");
            git.arg("-C").arg(&repo).args(args);
            git.env("GIT_CONFIG_GLOBAL", "/dev/null");
            assert!(git.status().expect("git").success(), "{args:?}");
        }
        repo
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn open(tag: &str) -> (App, Disk) {
    empty_home();
    let disk = Disk::default();
    let of = disk.clone();
    let mut app = App::launching(tag, Clipboard::memory(), None, move || of.launch(), |_| {});
    app.settle();
    (app, disk)
}

fn at_once<T>(what: &str, act: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let done = act();
    let took = start.elapsed();
    assert!(took < AT_ONCE, "{what} waited for the disk: {took:?}");
    done
}

fn type_line(app: &mut App, text: &str) {
    let runtime = app.harness.runtime_mut();
    runtime.dispatch(Event::Text(text.into())).expect("text");
    let enter = KeyPress::new(Key::Enter, Modifiers::default());
    app.harness.runtime_mut().key(&enter).expect("key");
    app.harness.draw();
}

fn new_tab(app: &mut App) {
    command(&mut app.harness, "t", false);
    app.harness.draw();
}

fn arrives(app: &mut App, id: u64, line: &str) {
    let want = format!("got-{line}");
    wait(&mut app.harness, &want, |h| grid(h, id).contains(&want));
}

fn shells(app: &App) -> usize {
    let running = |s: &&rusterm::daemon::SessionInfo| s.exit.is_none();
    let status = app.direct.status().expect("status");
    status.sessions.iter().filter(running).count()
}

/// Waits until each thread that asked the disk has ended. Before that, a late
/// start may not have left anything yet.
fn starts_end(app: &mut App, disk: &Disk) {
    let deadline = Instant::now() + PATIENCE;
    while !disk.all_ended() {
        assert!(Instant::now() < deadline, "a start does not end");
        app.serve(Duration::from_millis(20));
    }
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

fn tabs(app: &mut App) -> Vec<Value> {
    let list = app.ask("tab.list");
    list["tabs"].as_array().expect("tabs").clone()
}

/// Asks, and waits until the disk is asked for the shell.
fn begin(app: &mut App, disk: &Disk, method: &'static str, params: Value) -> Asked {
    let before = disk.asked();
    let asked = app.begin(method, params);
    let deadline = Instant::now() + PATIENCE;
    while disk.asked() == before {
        assert!(Instant::now() < deadline, "{method} looked for no shell");
        app.serve(Duration::from_millis(5));
    }
    asked
}

#[test]
fn a_new_tab_is_there_while_the_disk_is_late_and_gets_what_was_typed() {
    let (mut app, disk) = open("disk-new");
    disk.hold();
    at_once("a new tab", || {
        new_tab(&mut app);
        type_line(&mut app, "early");
        assert_eq!(tabs(&mut app).len(), 2);
    });
    assert_eq!(shells(&app), 1);
    disk.release();
    arrives(&mut app, 1, "early");
    disk.never_asked_here();
}

#[test]
fn a_tab_that_was_closed_while_the_disk_was_late_does_not_come_back() {
    let (mut app, disk) = open("disk-closed");
    disk.hold();
    at_once("a tab that goes again", || {
        new_tab(&mut app);
        command(&mut app.harness, "w", false);
        app.harness.draw();
        type_line(&mut app, "here");
        arrives(&mut app, 0, "here");
    });
    disk.release();
    // The shell that nobody has is asked for, and closed.
    starts_end(&mut app, &disk);
    shells_become(&mut app, 1);
    assert_eq!(tabs(&mut app).len(), 1);
}

#[test]
fn a_command_that_starts_a_shell_does_not_stop_the_window() {
    let (mut app, disk) = open("disk-commands");
    let folder = Folder::new();
    let cwd = folder.sub("one");
    for (method, params) in [
        ("tab.open", json!({"cwd": cwd, "focus": false})),
        (
            "workspace.create",
            json!({"folder": folder.sub("two"), "select": false}),
        ),
        ("tab.reopen", json!({})),
    ] {
        if method == "tab.reopen" {
            let opened = app.call("tab.open", json!({"cwd": cwd, "focus": false}));
            let close = json!({"session_id": opened["session_id"], "force": true});
            app.call("tab.close", close);
            app.settle();
        }
        disk.hold();
        let asked = at_once(method, || {
            let asked = begin(&mut app, &disk, method, params);
            app.serve(Duration::from_millis(100));
            asked
        });
        prompt("tab list", || {
            app.ask("tab.list");
        });
        disk.release();
        let answer = app.end(&asked).expect(method);
        assert!(answer["shell_error"].is_null(), "{method}: {answer}");
    }
    assert_eq!(tabs(&mut app).len(), 4);
    disk.never_asked_here();
}

#[test]
fn without_a_shell_to_use_a_new_tab_says_so() {
    let (mut app, disk) = open("disk-none");
    disk.hold();
    disk.fail(true);
    at_once("a new tab", || new_tab(&mut app));
    disk.release();
    wait(&mut app.harness, "the reason", |h| {
        let dom = h.runtime().dom();
        let says = dom.iter().filter_map(|(_, node)| node.text_value());
        dom.by_id("try-again").is_some() && says.into_iter().any(|text| text.contains(NO_SHELL))
    });
    assert_eq!(tabs(&mut app).len(), 2);

    disk.fail(false);
    let runtime = app.harness.runtime_mut();
    runtime.activate("try-again").expect("try again");
    app.harness.draw();
    app.harness.draw();
    wait(&mut app.harness, "the shell", |h| {
        grid(h, 1).contains("ready")
    });
    disk.never_asked_here();
}

/// A command that gets no shell leaves nothing: no tab, no workspace and no
/// worktree. A tab that is brought back stays, with the reason.
#[test]
fn without_a_shell_to_use_a_command_says_so_and_leaves_nothing() {
    let (mut app, disk) = open("disk-none-commands");
    let folder = Folder::new();
    let repo = folder.repo();
    let place = json!({"name": "repo", "folder": repo, "select": false});
    app.call("workspace.create", place);
    let back = app.call(
        "tab.open",
        json!({"cwd": folder.sub("back"), "focus": false}),
    );
    let close = json!({"session_id": back["session_id"], "force": true});
    app.call("tab.close", close);
    app.settle();
    let before = tabs(&mut app).len();

    disk.fail(true);
    let worktree = json!({"workspace": "repo", "worktree": "side", "focus": false});
    for (method, params) in [
        ("tab.open", worktree),
        ("workspace.create", json!({"folder": folder.sub("new")})),
    ] {
        let asked = app.begin(method, params);
        let error = app.end(&asked).expect_err(method);
        assert!(error.contains(NO_SHELL), "{method}: {error}");
    }
    assert_eq!(tabs(&mut app).len(), before);
    let mut git = Command::new("git");
    git.args(["-C", &repo, "worktree", "list", "--porcelain"]);
    let list = String::from_utf8(git.output().expect("git").stdout).unwrap();
    assert_eq!(list.matches("worktree ").count(), 1, "{list}");

    let reopened = app.call("tab.reopen", json!({}));
    let why = reopened["shell_error"].as_str().expect("the reason");
    assert!(why.contains(NO_SHELL), "{reopened}");
    assert_eq!(tabs(&mut app).len(), before + 1);
    disk.never_asked_here();
}

/// The callers have their answer before the disk has one.
#[test]
fn after_a_time_out_a_late_disk_leaves_nothing_behind() {
    let (mut app, disk) = open("disk-time-out");
    let folder = Folder::new();
    let repo = folder.repo();
    let back = app.call(
        "tab.open",
        json!({"cwd": folder.sub("back"), "focus": false}),
    );
    let close = json!({"session_id": back["session_id"], "force": true});
    app.call("tab.close", close);
    app.settle();
    // The list also has how long ago it was.
    let paths = |app: &mut App| {
        let list = app.ask("tab.closed");
        let all = list["closed"].as_array().expect("a list").iter();
        all.map(|tab| tab["path"].clone()).collect::<Vec<_>>()
    };
    let closed = paths(&mut app);
    assert_eq!(closed.len(), 1);

    disk.set(|state| (state.late, state.for_long) = (true, true));
    let worktree = json!({"cwd": repo, "worktree": "side", "focus": false});
    let place = json!({"folder": folder.sub("new"), "select": false});
    let asked = [
        begin(&mut app, &disk, "tab.open", worktree),
        begin(&mut app, &disk, "workspace.create", place),
        begin(&mut app, &disk, "tab.reopen", json!({})),
    ];
    for asked in &asked {
        app.end(asked).expect_err("a time-out");
    }
    disk.release();
    starts_end(&mut app, &disk);
    let deadline = Instant::now() + PATIENCE;
    while paths(&mut app) != closed {
        assert!(Instant::now() < deadline, "the closed tab is not back");
        app.serve(Duration::from_millis(20));
    }
    shells_become(&mut app, 1);
    assert_eq!(tabs(&mut app).len(), 1);
    assert!(!folder.0.join("repo-wt").exists(), "a worktree was made");
}
