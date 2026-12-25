//! Control commands that start a shell or make a worktree, while `rustermd` or
//! git is late (#174, `docs/window-and-rustermd.md`). The window does not
//! wait, and what changed in the meantime is respected.

mod support;

use std::fs;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rusterm::daemon_client::requests_of_this_thread;
use serde_json::{json, Value};
use support::slow_app::{command, empty_home, prompt, App, Asked};
use support::slow_daemon::Cut;
use support::PATIENCE;
use surface_app::Event;
use surface_platform::Clipboard;

const LATE: Duration = Duration::from_secs(2);
/// Longer than any test waits.
const HELD: Duration = Duration::from_secs(60);

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("rt-starts-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(fs::canonicalize(path).unwrap())
    }

    fn sub(&self, name: &str) -> String {
        let path = self.0.join(name);
        fs::create_dir_all(&path).unwrap();
        path.to_str().unwrap().to_owned()
    }

    /// A repository whose `git worktree add` needs `seconds` at its end.
    fn repo(&self, seconds: u32) -> String {
        let repo = self.sub("repo");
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
        let hook = self.0.join("repo/.git/hooks/post-checkout");
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        fs::write(&hook, format!("#!/bin/sh\nsleep {seconds}\n")).unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        repo
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The window has taken a command, and answers while the command waits.
fn window_goes_on(app: &mut App) {
    let start = Instant::now();
    app.serve(Duration::from_millis(100));
    let took = start.elapsed();
    assert!(took < LATE / 2, "the window waited: {took:?}");
    prompt("tab list", || {
        app.ask("tab.list");
    });
}

/// Serves the window until `rustermd` was asked for one more shell.
fn asked_for_a_shell(app: &mut App, before: usize) {
    let deadline = Instant::now() + PATIENCE;
    while app.daemon.asked("spawn_session", None) == before {
        assert!(Instant::now() < deadline, "no shell was asked for");
        app.serve(Duration::from_millis(5));
    }
}

fn shells(app: &App) -> usize {
    let running = |s: &&rusterm::daemon::SessionInfo| s.exit.is_none();
    let status = app.direct.status().expect("status");
    status.sessions.iter().filter(running).count()
}

/// The shells that run go down to `want`, and stay there.
fn shells_become(app: &mut App, want: usize) {
    let deadline = Instant::now() + PATIENCE;
    while shells(app) != want {
        assert!(Instant::now() < deadline, "{} shells", shells(app));
        app.serve(Duration::from_millis(20));
    }
    app.serve(Duration::from_millis(300));
    assert_eq!(shells(app), want);
}

/// The names of the workspaces, each with the folders of its tabs.
fn tabs(app: &mut App) -> Vec<(String, u64)> {
    let list = app.ask("tab.list");
    let all = list["tabs"].as_array().expect("tabs");
    all.iter()
        .map(|tab| {
            let of = tab["workspace"].as_str().unwrap().to_owned();
            (of, tab["session_id"].as_u64().unwrap_or(999))
        })
        .collect()
}

fn workspace(app: &mut App, name: &str, folder: &str) {
    let params = json!({"name": name, "folder": folder, "select": false});
    app.call("workspace.create", params);
}

/// Each command that starts a shell, one after the other.
#[test]
fn a_shell_that_starts_late_does_not_stop_the_window() {
    empty_home();
    let folder = Folder::new();
    let mut app = App::open("late-shell");
    app.second_tab();
    let kept = folder.sub("kept");
    app.call("tab.open", json!({"cwd": kept, "focus": false}));
    app.call("tab.close", json!({"session_id": 2, "force": true}));
    app.settle();
    app.daemon.hold(&["spawn_session"], LATE);
    let other = folder.sub("other");
    let commands = [
        ("tab.open", json!({"cwd": other, "focus": false})),
        ("tab.open", json!({"cwd": other, "cmd": "typed"})),
        ("tab.reopen", json!({})),
        ("workspace.create", json!({"name": "new", "folder": other})),
        (
            "tab.open",
            json!({"cwd": kept, "reuse_existing": true, "workspace": "new"}),
        ),
    ];
    for (method, params) in commands {
        let before = requests_of_this_thread().len();
        let start = Instant::now();
        let asked = app.begin(method, params);
        window_goes_on(&mut app);
        let done = app.end(&asked).unwrap_or_else(|e| panic!("{method}: {e}"));
        assert!(start.elapsed() >= LATE, "{method}: {:?}", start.elapsed());
        let made = requests_of_this_thread().split_off(before);
        assert!(!made.contains(&"spawn_session".to_owned()), "{method}");
        let id = done["session_id"].as_u64().expect("a number");
        assert!(tabs(&mut app).iter().any(|(_, tab)| *tab == id), "{done}");
        if method == "tab.reopen" {
            assert_eq!(done["revived_live"], false);
        }
        if done["index"].is_u64() && method == "tab.open" {
            assert_eq!(done["reused"], false, "{done}");
        }
    }
    let typed = tabs(&mut app)
        .into_iter()
        .any(|(_, id)| tail(&app, id).contains("got-typed"));
    assert!(typed, "the command was not typed");
    // The one that was not to be shown is not shown, the last one is.
    assert_eq!(app.ask("workspace.list")["workspaces"][1]["selected"], true);
}

fn tail(app: &App, id: u64) -> String {
    app.direct.tail_lines(id, 50).expect("tail").join("\n")
}

/// The last tab of a workspace gets a new shell in its place.
#[test]
fn closing_the_last_tab_does_not_wait_for_the_new_shell() {
    empty_home();
    let mut app = App::open("last-tab");
    app.settle();
    app.daemon.hold(&["spawn_session"], LATE);
    let asked = app.begin("tab.close", json!({"session_id": 0, "force": true}));
    window_goes_on(&mut app);
    let closed = app.end(&asked).expect("closed");
    assert_eq!(closed["session_id"], 0);
    assert_eq!(tabs(&mut app), [("home".to_owned(), 1)]);
    shells_become(&mut app, 1);
}

/// A tab that was kept from the last run has no shell until it is shown.
#[test]
fn a_command_for_a_tab_without_a_shell_does_not_wait() {
    empty_home();
    let folder = Folder::new();
    let file = folder.0.join("workspaces.json");
    let id = "11111111-1111-4111-8111-111111111111";
    let tab = |id: &str| json!({"folder": folder.0, "tab_id": id});
    let saved = json!({
        "version": 1, "selected": 0,
        "workspaces": [{"name": "home", "folder": null, "selected": 0,
            "tabs": [tab("22222222-2222-4222-8222-222222222222"), tab(id)]}],
    });
    fs::write(&file, saved.to_string()).unwrap();
    let mut app = App::keeping("no-shell", Clipboard::memory(), Some(file), |_| {});
    app.settle();
    assert_eq!(shells(&app), 1);
    app.daemon.hold(&["spawn_session"], LATE);
    let ask =
        |app: &App, text: &str| app.begin("tab.send", json!({"session_id": id, "text": text}));
    let before = app.daemon.asked("spawn_session", None);
    let first = ask(&app, "one");
    asked_for_a_shell(&mut app, before);
    // It is not started twice.
    let second = ask(&app, "two");
    window_goes_on(&mut app);
    let first = app.end(&first).expect("sent");
    let second = app.end(&second).expect("sent");
    assert_eq!(first["session_id"], second["session_id"]);
    shells_become(&mut app, 2);
    let number = first["session_id"].as_u64().unwrap();
    let deadline = Instant::now() + PATIENCE;
    while !(tail(&app, number).contains("got-one") && tail(&app, number).contains("got-two")) {
        assert!(Instant::now() < deadline, "{}", tail(&app, number));
        app.serve(Duration::from_millis(10));
    }
    let list = app.ask("tab.list");
    assert_eq!(list["tabs"][1]["tab_id"], id);
    assert_eq!(list["tabs"][1]["session_id"], number);
}

#[test]
fn the_tab_goes_to_its_workspace_wherever_that_is_by_then() {
    empty_home();
    let folder = Folder::new();
    let mut app = App::open("moved");
    workspace(&mut app, "target", &folder.sub("target"));
    app.settle();
    let before = app.daemon.asked("spawn_session", None);
    app.daemon.hold(&["spawn_session"], HELD);
    let params = json!({"workspace": "target", "focus": false});
    let asked = app.begin("tab.open", params);
    asked_for_a_shell(&mut app, before);
    app.call(
        "workspace.update",
        json!({"workspace": "target", "name": "renamed"}),
    );
    app.call(
        "workspace.move",
        json!({"workspace": "renamed", "delta": -1}),
    );
    // Another one has the old name and the old place.
    app.call(
        "workspace.update",
        json!({"workspace": "home", "name": "target"}),
    );
    app.daemon.release();
    let opened = app.end(&asked).expect("opened");
    assert_eq!(opened["workspace"], "renamed");
    let count = |all: &[(String, u64)], name: &str| all.iter().filter(|t| t.0 == name).count();
    let all = tabs(&mut app);
    assert_eq!((count(&all, "renamed"), count(&all, "target")), (2, 1));
}

#[test]
fn a_workspace_that_was_closed_meanwhile_gets_no_tab_and_leaves_no_shell() {
    empty_home();
    let folder = Folder::new();
    let mut app = App::open("closed");
    workspace(&mut app, "target", &folder.sub("target"));
    app.call("workspace.select", json!({"workspace": "target"}));
    app.settle();
    let before = app.daemon.asked("spawn_session", None);
    app.daemon.hold(&["spawn_session"], HELD);
    let asked = app.begin("tab.open", json!({"workspace": "target"}));
    asked_for_a_shell(&mut app, before);
    app.harness
        .runtime_mut()
        .activate("close-workspace")
        .expect("close");
    app.harness.draw();
    app.daemon.release();
    let error = app.end(&asked).expect_err("no workspace");
    assert!(error.contains("closed"), "{error}");
    assert_eq!(tabs(&mut app), [("home".to_owned(), 0)]);
    shells_become(&mut app, 1);
}

#[test]
fn two_calls_that_want_the_same_tab_get_the_same_one() {
    empty_home();
    let folder = Folder::new();
    let cwd = folder.sub("same");
    let mut app = App::open("reuse");
    app.settle();
    app.daemon.hold(&["spawn_session"], LATE);
    let ask = |app: &App| {
        let params = json!({"cwd": cwd, "reuse_existing": true, "focus": false});
        app.begin("tab.open", params)
    };
    let (one, two) = (ask(&app), ask(&app));
    let (one, two) = (app.end(&one).expect("one"), app.end(&two).expect("two"));
    assert_eq!(one["session_id"], two["session_id"]);
    assert_ne!(one["reused"], two["reused"]);
    assert_eq!(tabs(&mut app).len(), 2);
    shells_become(&mut app, 2);
}

/// Without a worktree nothing is left, with one it stays and is named.
#[test]
fn after_a_time_out_no_shell_is_left_without_a_tab() {
    empty_home();
    let folder = Folder::new();
    let repo = folder.repo(20);
    let mut app = App::open("time-out");
    app.settle();
    let before = app.daemon.asked("spawn_session", None);
    app.daemon.hold(&["spawn_session"], HELD);
    let plain = app.begin("tab.open", json!({"focus": false}));
    let made = app.begin("tab.open", json!({"cwd": repo, "worktree": "side"}));
    asked_for_a_shell(&mut app, before);
    let plain = app.end(&plain).expect_err("a time-out");
    assert!(plain.contains("second tab"), "{plain}");
    let made = app.end(&made).expect_err("a time-out");
    let place = folder.0.join("repo-wt/side");
    assert!(made.contains("git still works"), "{made}");
    assert!(made.contains(place.to_str().unwrap()), "{made}");
    app.daemon.release();
    app.serve(Duration::from_secs(8));
    assert!(place.join(".git").exists());
    assert_eq!(tabs(&mut app).len(), 1);
    shells_become(&mut app, 1);
    // For the worktree none was asked for.
    assert_eq!(app.daemon.asked("spawn_session", None), before + 1);
}

/// The worktree is complete, and the call waits for another one.
#[test]
fn the_time_out_for_a_new_worktree_that_is_there_says_what_it_waits_for() {
    empty_home();
    let folder = Folder::new();
    let repo = folder.repo(0);
    let mut app = App::open("another");
    app.settle();
    let side = json!({"cwd": repo, "worktree": "side", "focus": false});
    app.call("tab.open", side.clone());
    let common = fs::File::open(folder.0.join("repo/.git")).unwrap();
    // SAFETY: the file is open.
    assert_eq!(unsafe { libc::flock(common.as_raw_fd(), libc::LOCK_EX) }, 0);
    let asked = app.begin("tab.open", side);
    let error = app.end(&asked).expect_err("a time-out");
    let place = folder.0.join("repo-wt/side");
    let there = format!("the worktree {} is there", place.display());
    assert!(error.contains(&there), "{error}");
    let waits = "waits because a worktree of this repository is being made";
    assert!(error.contains(waits), "{error}");
    assert!(!error.contains("git still works on"), "{error}");
    assert!(error.contains("no tab was made yet"), "{error}");
}

/// A script that sends and leaves.
#[test]
fn a_caller_that_closed_its_connection_still_gets_its_tab() {
    empty_home();
    let mut app = App::open("left");
    app.settle();
    let before = app.daemon.asked("spawn_session", None);
    app.daemon.hold(&["spawn_session"], HELD);
    let mut caller = UnixStream::connect(&app.control).expect("connect");
    let request = json!({"id": 1, "method": "tab.open", "params": {"cmd": "typed"}});
    writeln!(caller, "{request}").expect("write");
    asked_for_a_shell(&mut app, before);
    drop(caller);
    // The server looks for the caller four times in a second.
    app.serve(Duration::from_millis(800));
    app.daemon.release();
    let deadline = Instant::now() + PATIENCE;
    while tabs(&mut app).len() < 2 || !tail(&app, 1).contains("got-typed") {
        assert!(Instant::now() < deadline, "no tab, or nothing typed");
    }
}

#[test]
fn a_shell_that_does_not_start_is_an_error_and_no_tab() {
    empty_home();
    let folder = Folder::new();
    let mut app = App::open("no-start");
    let (first, last) = (folder.sub("first"), folder.sub("last"));
    for cwd in [&first, &last] {
        app.call("tab.open", json!({"cwd": cwd, "focus": false}));
    }
    for id in [1, 2] {
        app.call("tab.close", json!({"session_id": id, "force": true}));
    }
    app.settle();
    let closed = app.ask("tab.closed");
    // It is asked for twice when the connection ends.
    let fail = |app: &App| {
        for _ in 0..2 {
            app.daemon.cut("spawn_session", Cut::Before);
        }
    };
    fail(&app);
    let asked = app.begin("tab.reopen", json!({}));
    app.end(&asked).expect_err("no shell");
    let places = |closed: &Value| {
        let all = closed["closed"].as_array().expect("a list").iter();
        all.map(|tab| tab["path"].clone()).collect::<Vec<_>>()
    };
    let now = app.ask("tab.closed");
    assert_eq!(places(&now), places(&closed), "{now}");
    let other = folder.sub("other");
    for (method, params) in [
        ("tab.open", json!({"cwd": other})),
        ("workspace.create", json!({"folder": other})),
    ] {
        fail(&app);
        let asked = app.begin(method, params);
        app.end(&asked).expect_err("no shell");
    }
    assert_eq!(tabs(&mut app), [("home".to_owned(), 0)]);
    // The one that was closed last comes first.
    let reopened = app.call("tab.reopen", json!({}));
    let list = app.ask("tab.list");
    let mut all = list["tabs"].as_array().unwrap().iter();
    let tab = all.find(|tab| tab["session_id"] == reopened["session_id"]);
    assert_eq!(tab.expect("the tab")["path"], json!(last));
}

/// The profile that is shown stays, also when the tab of the caller is closed
/// before the shell runs.
#[test]
fn a_caller_of_another_profile_does_not_change_the_one_that_is_shown() {
    empty_home();
    let folder = Folder::new();
    let file = folder.0.join("workspaces.json");
    // Only the Default profile signs in natively, and its tabs with it.
    let space = |name: &str, id: &str, source: &str| {
        let tab = json!({"folder": folder.0, "tab_id": id, "auth_source": source});
        json!([{"name": name, "folder": null, "selected": 0, "tabs": [tab]}])
    };
    let profile = |id: &str, name: &str, source: &str| json!({"id": id, "name": name, "source": source, "features": {}});
    let work = "33333333333333333333333333333333";
    let saved = json!({
        "version": 2, "selected": 0,
        "profile": profile("default", "Default", "native"),
        "workspaces": space("mine", "22222222-2222-4222-8222-222222222222", "native"),
        "inactive": [{
            "profile": profile(work, "Work", "oauth"),
            "selected": 0,
            "workspaces": space("theirs", "11111111-1111-4111-8111-111111111111", "oauth"),
        }],
    });
    fs::write(&file, saved.to_string()).unwrap();
    let mut app = App::keeping("profiles", Clipboard::memory(), Some(file), |_| {});
    app.call("profile.select", json!({"profile": "Work"}));
    // Its shell starts when it is first shown, on a thread.
    let deadline = Instant::now() + PATIENCE;
    let number = loop {
        if let Some(number) = app.ask("tab.list")["tabs"][0]["session_id"].as_u64() {
            break number;
        }
        assert!(Instant::now() < deadline, "no shell");
        app.serve(Duration::from_millis(10));
    };
    let caller = json!({
        "session_id": number,
        "profile_id": work,
    });
    app.call("profile.select", json!({"profile": "Default"}));
    app.settle();
    let before = app.daemon.asked("spawn_session", None);
    app.daemon.hold(&["spawn_session"], HELD);
    let asked = app.begin("tab.open", json!({"_caller": caller.clone()}));
    asked_for_a_shell(&mut app, before);
    assert_eq!(app.ask("profile.current")["name"], "Default");
    app.daemon.release();
    let opened = app.end(&asked).expect("opened");
    assert_eq!(opened["workspace"], "theirs");
    assert_eq!(app.ask("profile.current")["name"], "Default");
    assert_eq!(tabs(&mut app).len(), 1);
    let theirs = app.call("tab.list", json!({"_caller": caller}));
    assert_eq!(theirs["tabs"].as_array().unwrap().len(), 2);
}

/// Two worktrees with one name: one is made, and both calls get a tab in it.
#[test]
fn a_slow_git_does_not_stop_the_window() {
    empty_home();
    let folder = Folder::new();
    let repo = folder.repo(2);
    let mut app = App::open("slow-git");
    app.second_tab();
    app.settle();
    let ask = |app: &App| -> Asked {
        let params = json!({"cwd": repo, "worktree": "side", "focus": false});
        app.begin("tab.open", params)
    };
    let one = ask(&app);
    window_goes_on(&mut app);
    let two = ask(&app);
    window_goes_on(&mut app);
    let (one, two) = (app.end(&one).expect("one"), app.end(&two).expect("two"));
    let place = json!(folder.0.join("repo-wt/side"));
    assert_eq!((&one["path"], &two["path"]), (&place, &place));
    assert_eq!(one["branch"], "side");
    assert_ne!(one["session_id"], two["session_id"]);
    assert_eq!(tabs(&mut app).len(), 4);
}

/// The user sees a dialog, and the new tab does not take its place.
#[test]
fn a_dialog_that_opened_meanwhile_stays_and_the_tab_opens_behind_it() {
    empty_home();
    let mut app = App::open("dialog");
    app.settle();
    let before = app.daemon.asked("spawn_session", None);
    app.daemon.hold(&["spawn_session"], HELD);
    let asked = app.begin("tab.open", json!({}));
    asked_for_a_shell(&mut app, before);
    command(&mut app.harness, "p", false);
    let open = |app: &App| {
        app.harness
            .runtime()
            .dom()
            .by_id("go-to-tab-input")
            .is_some()
    };
    assert!(open(&app), "no dialog");
    app.daemon.release();
    let opened = app.end(&asked).expect("opened");
    assert!(open(&app), "the dialog has gone");
    let list = app.ask("tab.list");
    let shown: Vec<_> = list["tabs"].as_array().unwrap().iter().collect();
    assert_eq!(shown.len(), 2);
    assert_eq!(shown[0]["active"], true, "{list}");
    assert_eq!(opened["session_id"], 1);
}

/// A window with a plain tab that has no shell, and the id of that tab.
fn with_a_tab_without_a_shell(tag: &str, folder: &Folder) -> (App, &'static str) {
    let file = folder.0.join("workspaces.json");
    let id = "11111111-1111-4111-8111-111111111111";
    let tab = |id: &str| json!({"folder": folder.0, "tab_id": id});
    let saved = json!({
        "version": 1, "selected": 0,
        "workspaces": [{"name": "home", "folder": null, "selected": 0,
            "tabs": [tab("22222222-2222-4222-8222-222222222222"), tab(id)]}],
    });
    fs::write(&file, saved.to_string()).unwrap();
    let mut app = App::keeping(tag, Clipboard::memory(), Some(file), |_| {});
    app.settle();
    (app, id)
}

#[test]
fn a_time_out_before_the_shell_is_there_says_that_nothing_was_typed() {
    empty_home();
    let folder = Folder::new();
    let (mut app, id) = with_a_tab_without_a_shell("late-shell", &folder);
    app.daemon.hold(&["spawn_session"], HELD);
    let asked = app.begin("tab.send", json!({"session_id": id, "text": "never"}));
    let error = app.end(&asked).expect_err("a time-out");
    assert!(error.contains("nothing was typed"), "{error}");
    app.daemon.release();
    shells_become(&mut app, 2);
    app.serve(Duration::from_secs(2));
    assert!(!tail(&app, 1).contains("never"), "{}", tail(&app, 1));
}

/// The shell takes a part of the 15 s, and the write the rest.
#[test]
fn a_time_out_after_the_shell_came_does_not_say_that_nothing_was_done() {
    empty_home();
    let folder = Folder::new();
    let (mut app, id) = with_a_tab_without_a_shell("late-write", &folder);
    app.daemon.hold(&["spawn_session"], Duration::from_secs(9));
    app.daemon.hold(&["write_user"], Duration::from_secs(9));
    let asked = app.begin("tab.send", json!({"session_id": id, "text": "once"}));
    let error = app.end(&asked).expect_err("a time-out");
    assert!(!error.contains("nothing"), "{error}");
    assert!(error.contains("may still be carried out"), "{error}");
    let deadline = Instant::now() + PATIENCE;
    while !tail(&app, 1).contains("got-once") {
        assert!(Instant::now() < deadline, "{}", tail(&app, 1));
        app.serve(Duration::from_millis(20));
    }
}

#[test]
fn a_tab_that_is_there_at_the_time_out_stays() {
    empty_home();
    let mut app = App::open("there");
    app.settle();
    app.daemon.hold(&["write_user"], HELD);
    let asked = app.begin("tab.open", json!({"cmd": "typed"}));
    let error = app.end(&asked).expect_err("a time-out");
    assert!(error.contains("the tab is open as session 1"), "{error}");
    app.daemon.release();
    app.serve(Duration::from_secs(1));
    assert_eq!(tabs(&mut app).len(), 2);
    assert!(tail(&app, 1).contains("got-typed"), "{}", tail(&app, 1));
}

/// The folders of the closed tabs, the newest first.
fn closed_paths(app: &mut App) -> Vec<String> {
    let closed = app.ask("tab.closed");
    let all = closed["closed"].as_array().expect("a list").iter();
    all.map(|tab| tab["path"].as_str().unwrap_or("").to_owned())
        .collect()
}

/// Opens a tab in `cwd` in the workspace and closes it for good.
fn open_and_close(app: &mut App, workspace: &str, cwd: &str) {
    let params = json!({"workspace": workspace, "cwd": cwd, "focus": false});
    let id = app.call("tab.open", params)["session_id"].clone();
    app.call("tab.close", json!({"session_id": id, "force": true}));
}

/// Another tab is closed while the shell is on its way, so the entry does not
/// only go to the end of the list.
#[test]
fn a_reopen_that_gets_no_tab_puts_the_entry_back_in_its_place() {
    empty_home();
    let folder = Folder::new();
    let [a, b, c] = ["a", "b", "c"].map(|name| folder.sub(name));
    let mut app = App::open("back");
    workspace(&mut app, "target", &folder.sub("target"));
    open_and_close(&mut app, "home", &a);
    open_and_close(&mut app, "target", &b);
    let other = app.call("tab.open", json!({"cwd": c, "focus": false}));
    app.settle();
    let d = folder.sub("d");
    for closes_the_workspace in [false, true] {
        if closes_the_workspace {
            // The newest one is of the workspace that is going to be closed.
            open_and_close(&mut app, "target", &d);
            app.settle();
        }
        let before = app.daemon.asked("spawn_session", None);
        app.daemon.hold(&["spawn_session"], HELD);
        let asked = app.begin("tab.reopen", json!({}));
        asked_for_a_shell(&mut app, before);
        if closes_the_workspace {
            app.call("workspace.select", json!({"workspace": "target"}));
            app.harness
                .runtime_mut()
                .activate("close-workspace")
                .expect("close");
            app.harness.draw();
            app.daemon.release();
            let error = app.end(&asked).expect_err("no workspace");
            assert!(error.contains("closed"), "{error}");
            let kept = closed_paths(&mut app);
            assert!(kept.contains(&d), "{d}: {kept:?}");
        } else {
            let id = other["session_id"].clone();
            app.call("tab.close", json!({"session_id": id, "force": true}));
            let error = app.end(&asked).expect_err("a time-out");
            assert!(error.contains("list of closed tabs"), "{error}");
            app.daemon.release();
            app.serve(Duration::from_secs(1));
            assert_eq!(closed_paths(&mut app), [c.clone(), b.clone(), a.clone()]);
        }
    }
    let now = closed_paths(&mut app);
    let at = |path: &String| now.iter().position(|p| p == path).expect("listed");
    assert!(at(&c) < at(&b) && at(&b) < at(&a), "{now:?}");
}

/// The shells that run are counted, and the one that is on its way.
fn the_quit_question_counts_one_more(app: &mut App, what: &str) {
    let want = format!("{} 個執行中", shells(app) + 1);
    let may_close = app.harness.runtime_mut().request_close().expect("close");
    app.harness.draw();
    assert!(!may_close, "{what}");
    let dom = app.harness.runtime().dom();
    let summary = dom.by_id("quit-dialog-summary").expect("the question");
    let said = dom.get(summary).unwrap().name().to_owned();
    assert!(said.contains(&want), "{what}: {want}: {said}");
    let runtime = app.harness.runtime_mut();
    runtime.dispatch(Event::Cancel).expect("cancel");
    app.harness.draw();
}

#[test]
fn the_quit_question_counts_the_shells_that_commands_wait_for() {
    empty_home();
    let folder = Folder::new();
    let other = folder.sub("other");
    let mut app = App::open("quit");
    open_and_close(&mut app, "home", &other);
    app.settle();
    for (method, params) in [
        ("tab.open", json!({"focus": false})),
        (
            "workspace.create",
            json!({"folder": other, "select": false}),
        ),
        ("tab.reopen", json!({})),
    ] {
        let before = app.daemon.asked("spawn_session", None);
        app.daemon.hold(&["spawn_session"], HELD);
        let asked = app.begin(method, params);
        asked_for_a_shell(&mut app, before);
        the_quit_question_counts_one_more(&mut app, method);
        app.daemon.release();
        let opened = app.end(&asked).expect("opened");
        let id = opened["session_id"].clone();
        app.call("tab.close", json!({"session_id": id, "force": true}));
        app.settle();
    }
}

/// The window can end while the shell is on its way. The next one needs the
/// saved file to know the tab and its conversation.
#[test]
fn a_reopened_conversation_is_saved_while_its_shell_is_on_its_way() {
    empty_home();
    let folder = Folder::new();
    let file = folder.0.join("workspaces.json");
    let id = "11111111-1111-4111-8111-111111111111";
    let talk = "99999999-9999-4999-8999-999999999999";
    let saved = json!({
        "version": 1, "selected": 0,
        "workspaces": [{"name": "home", "folder": null, "selected": 0, "tabs": [
            {"folder": folder.0, "tab_id": "22222222-2222-4222-8222-222222222222"},
            {"folder": folder.0, "tab_id": id, "claude_session_id": talk},
        ]}],
    });
    fs::write(&file, saved.to_string()).unwrap();
    let mut app = App::keeping("talk", Clipboard::memory(), Some(file.clone()), |_| {});
    app.settle();
    app.call("tab.close", json!({"session_id": id}));
    let kept = || fs::read_to_string(&file).unwrap_or_default();
    let deadline = Instant::now() + PATIENCE;
    while kept().contains(talk) {
        assert!(Instant::now() < deadline, "{}", kept());
        app.serve(Duration::from_millis(20));
    }
    let before = app.daemon.asked("spawn_session", None);
    app.daemon.hold(&["spawn_session"], HELD);
    let asked = app.begin("tab.reopen", json!({}));
    asked_for_a_shell(&mut app, before);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !(kept().contains(talk) && kept().contains(id)) {
        assert!(Instant::now() < deadline, "not saved: {}", kept());
        app.serve(Duration::from_millis(20));
    }
    app.daemon.release();
    app.end(&asked).expect("opened");
    app.serve(Duration::from_millis(500));
    assert_eq!(kept().matches(id).count(), 1, "{}", kept());
    assert!(kept().contains(talk), "{}", kept());
}

/// The reopened tab is saved in its place while its shell is on its way, and
/// the tab that was shown stays the one that is.
#[test]
fn the_saved_file_keeps_the_shown_tab_while_an_earlier_one_is_reopened() {
    empty_home();
    let folder = Folder::new();
    let file = folder.0.join("workspaces.json");
    let back = "11111111-1111-4111-8111-111111111111";
    let shown = "22222222-2222-4222-8222-222222222222";
    let tab = |id: &str| json!({"folder": folder.0, "tab_id": id});
    let saved = json!({
        "version": 1, "selected": 0,
        "workspaces": [{"name": "home", "folder": null, "selected": 1,
            "tabs": [tab(back), tab(shown)]}],
    });
    fs::write(&file, saved.to_string()).unwrap();
    let mut app = App::keeping("shown", Clipboard::memory(), Some(file.clone()), |_| {});
    app.settle();
    app.call("tab.close", json!({"session_id": back}));
    let kept = || {
        let text = fs::read_to_string(&file).unwrap_or_default();
        serde_json::from_str::<Value>(&text).unwrap_or_default()["workspaces"][0].clone()
    };
    let deadline = Instant::now() + PATIENCE;
    while kept()["tabs"].as_array().is_none_or(|tabs| tabs.len() != 1) {
        assert!(Instant::now() < deadline, "{}", kept());
        app.serve(Duration::from_millis(20));
    }
    let before = app.daemon.asked("spawn_session", None);
    app.daemon.hold(&["spawn_session"], HELD);
    let asked = app.begin("tab.reopen", json!({}));
    asked_for_a_shell(&mut app, before);
    let deadline = Instant::now() + PATIENCE;
    while kept()["tabs"].as_array().is_none_or(|tabs| tabs.len() != 2) {
        assert!(Instant::now() < deadline, "{}", kept());
        app.serve(Duration::from_millis(20));
    }
    let workspace = kept();
    let selected = workspace["selected"].as_u64().expect("a number") as usize;
    assert_eq!(workspace["tabs"][selected]["tab_id"], shown, "{workspace}");
    app.daemon.release();
    app.end(&asked).expect("opened");
}

/// A worktree that was removed is an everyday case. `rustermd` says why there
/// is no shell, and would say it each time (#268).
#[test]
fn a_closed_tab_whose_folder_is_gone_does_not_hide_the_older_ones() {
    empty_home();
    let folder = Folder::new();
    let file = folder.0.join("workspaces.json");
    let (older, gone) = (folder.sub("older"), folder.sub("gone"));
    let id = "11111111-1111-4111-8111-111111111111";
    let talk = "99999999-9999-4999-8999-999999999815";
    let saved = json!({
        "version": 1, "selected": 0,
        "workspaces": [{"name": "home", "folder": null, "selected": 0, "tabs": [
            {"folder": folder.0, "tab_id": "22222222-2222-4222-8222-222222222222"},
            {"folder": gone, "tab_id": id, "claude_session_id": talk, "session_name": "talk"},
        ]}],
    });
    fs::write(&file, saved.to_string()).unwrap();
    let mut app = App::keeping("gone-reopen", Clipboard::memory(), Some(file), |_| {});
    app.settle();
    open_and_close(&mut app, "home", &older);
    app.call("tab.close", json!({"session_id": id, "force": true}));
    app.settle();
    assert_eq!(closed_paths(&mut app), [gone.clone(), older.clone()]);
    fs::remove_dir_all(&gone).unwrap();

    let failed = app.call("tab.reopen", json!({}));
    let why = failed["shell_error"].as_str().expect("the reason");
    assert!(!why.is_empty() && failed["session_id"].is_u64(), "{failed}");
    assert!(failed["claude_resume"].is_null(), "{failed}");
    assert_eq!(closed_paths(&mut app), [older.as_str()]);
    let list = app.ask("tab.list");
    let all = list["tabs"].as_array().expect("tabs").iter();
    let back: Vec<_> = all.filter(|tab| tab["tab_id"] == id).collect();
    assert_eq!(back.len(), 1, "{list}");
    assert_eq!(back[0]["session_id"], failed["session_id"]);
    assert_eq!(back[0]["claude_session_id"], talk);
    assert_eq!(back[0]["session_name"], "talk");
    app.harness.draw();
    assert!(app.harness.runtime().dom().by_id("try-again").is_some());

    let next = app.call("tab.reopen", json!({}));
    assert!(next["shell_error"].is_null(), "{next}");
    assert!(closed_paths(&mut app).is_empty());
    let list = app.ask("tab.list");
    let mut all = list["tabs"].as_array().expect("tabs").iter();
    let tab = all.find(|tab| tab["session_id"] == next["session_id"]);
    assert_eq!(tab.expect("the tab")["path"], json!(older));
}

/// The entry is on its way to a thread that never runs.
#[test]
fn without_a_thread_a_closed_tab_is_in_the_list_again() {
    empty_home();
    let folder = Folder::new();
    let (older, last) = (folder.sub("older"), folder.sub("last"));
    let mut app = App::open("no-thread");
    for path in [&older, &last] {
        open_and_close(&mut app, "home", path);
    }
    app.settle();
    rusterm::control::refuse_the_next_thread();
    let asked = app.begin("tab.reopen", json!({}));
    let error = app.end(&asked).expect_err("no thread");
    assert!(error.contains("cannot start a thread"), "{error}");
    // It is there when the caller has the answer.
    assert_eq!(closed_paths(&mut app), [last, older]);
    let again = app.call("tab.reopen", json!({}));
    assert!(again["shell_error"].is_null(), "{again}");
}

/// What the error says is true when the caller reads it.
#[test]
fn the_time_out_of_a_reopen_says_where_the_tab_is() {
    empty_home();
    let folder = Folder::new();
    let (older, last) = (folder.sub("older"), folder.sub("last"));
    let mut app = App::open("where");
    for path in [&older, &last] {
        open_and_close(&mut app, "home", path);
    }
    app.settle();
    app.daemon.hold(&["spawn_session"], HELD);
    let asked = app.begin("tab.reopen", json!({}));
    let error = app.end(&asked).expect_err("a time-out");
    assert_eq!(closed_paths(&mut app), [older.as_str()]);
    assert!(
        error.contains("goes back to the list of closed tabs when"),
        "{error}"
    );
    assert!(error.contains("next older"), "{error}");
    app.daemon.release();
    let deadline = Instant::now() + PATIENCE;
    while closed_paths(&mut app).len() < 2 {
        assert!(Instant::now() < deadline, "not in the list again");
        app.serve(Duration::from_millis(20));
    }
    assert_eq!(closed_paths(&mut app), [last, older]);
}
