//! Control commands that start a shell or make a worktree, while `rustermd` or
//! git is late (#174, `docs/window-and-rustermd.md`). The window does not
//! wait, and what changed in the meantime is respected.

mod support;

use std::fs;
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use rusterm::daemon_client::requests_of_this_thread;
use serde_json::{json, Value};
use support::folder::Folder;
use support::slow_app::{command, grid, prompt, App, Asked};
use support::slow_daemon::Cut;
use support::PATIENCE;
use surface_platform::Clipboard;

const LATE: Duration = Duration::from_secs(2);
/// Longer than any test waits.
const HELD: Duration = Duration::from_secs(60);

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

const KEPT: &str = "11111111-1111-4111-8111-111111111111";

/// A window with one tab that runs, and a plain one that was kept from the
/// last run: it has no shell until it is shown.
fn with_a_kept_tab(tag: &str, folder: &Folder) -> App {
    let file = folder.0.join("workspaces.json");
    let tab = |id: &str| json!({"folder": folder.0, "tab_id": id});
    let saved = json!({
        "version": 1, "selected": 0,
        "workspaces": [{"name": "home", "folder": null, "selected": 0,
            "tabs": [tab("22222222-2222-4222-8222-222222222222"), tab(KEPT)]}],
    });
    fs::write(&file, saved.to_string()).unwrap();
    let mut app = App::keeping(tag, Clipboard::memory(), Some(file), |_| {});
    app.settle();
    assert_eq!(shells(&app), 1);
    app.daemon.hold(&["spawn_session"], LATE);
    app
}

#[test]
fn a_tab_that_is_shown_while_a_command_starts_it_gets_one_shell() {
    let folder = Folder::new();
    let mut app = with_a_kept_tab("shown-too", &folder);
    let before = app.daemon.asked("spawn_session", None);
    let asked = app.begin("tab.send", json!({"session_id": KEPT, "text": "one"}));
    asked_for_a_shell(&mut app, before);
    let runtime = app.harness.runtime_mut();
    runtime.activate("session-1").expect("a press");
    app.harness.draw();
    window_goes_on(&mut app);
    let number = app.end(&asked).expect("sent")["session_id"].clone();
    shells_become(&mut app, 2);
    let list = app.ask("tab.list");
    assert_eq!(list["tabs"][1]["session_id"], number);
    assert_eq!(list["tabs"][1]["active"], true);
    let number = number.as_u64().unwrap();
    let deadline = Instant::now() + PATIENCE;
    while !grid(&app.harness, number).contains("got-one") {
        assert!(Instant::now() < deadline, "{}", tail(&app, number));
        app.serve(Duration::from_millis(10));
    }
}

#[test]
fn a_command_for_a_tab_without_a_shell_does_not_wait() {
    let folder = Folder::new();
    let id = KEPT;
    let mut app = with_a_kept_tab("no-shell", &folder);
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
    assert!(plain.contains("no tab opens"), "{plain}");
    assert!(!plain.contains("may still be"), "{plain}");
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

/// The tab would close without a shell in its place, so it stays.
#[test]
fn after_a_time_out_the_last_tab_of_a_workspace_stays_open() {
    let mut app = App::open("close-late");
    app.settle();
    app.daemon.hold(&["spawn_session"], HELD);
    let asked = app.begin("tab.close", json!({"session_id": 0, "force": true}));
    let error = app.end(&asked).expect_err("a time-out");
    assert!(error.contains("stays open"), "{error}");
    assert!(!error.contains("may still be"), "{error}");
    app.daemon.release();
    app.serve(Duration::from_secs(1));
    assert_eq!(tabs(&mut app), [("home".to_owned(), 0)]);
    shells_become(&mut app, 1);
    assert!(prompt_of(&mut app, 0));
}

fn prompt_of(app: &mut App, id: u64) -> bool {
    app.call("tab.send", json!({"session_id": id, "text": "alive"}));
    let deadline = Instant::now() + PATIENCE;
    while !tail(app, id).contains("got-alive") {
        if Instant::now() > deadline {
            return false;
        }
        app.serve(Duration::from_millis(10));
    }
    true
}

/// The paths of the closed tabs, the last one first.
fn closed_paths(app: &mut App) -> Vec<Value> {
    let closed = app.ask("tab.closed");
    let all = closed["closed"].as_array().expect("a list").iter();
    all.map(|tab| tab["path"].clone()).collect()
}

/// Opens a tab in each folder and closes it.
fn close_tabs_in(app: &mut App, folders: &[&String]) {
    for folder in folders {
        let tab = app.call("tab.open", json!({"cwd": folder, "focus": false}));
        let named = json!({"session_id": tab["session_id"], "force": true});
        app.call("tab.close", named);
    }
    app.settle();
}

#[test]
fn after_a_time_out_a_closed_tab_is_in_the_list_again() {
    let folder = Folder::new();
    let mut app = App::open("reopen-late");
    let only = folder.sub("only");
    close_tabs_in(&mut app, &[&only]);
    app.daemon.hold(&["spawn_session"], HELD);
    let asked = app.begin("tab.reopen", json!({}));
    let error = app.end(&asked).expect_err("a time-out");
    assert!(error.contains("tab closed"), "{error}");
    assert!(!error.contains("may still be"), "{error}");
    app.daemon.release();
    app.serve(Duration::from_secs(1));
    assert_eq!(closed_paths(&mut app), [json!(only)]);
    assert_eq!(tabs(&mut app).len(), 1);
    shells_become(&mut app, 1);
}

/// A worktree that was removed is an everyday case.
#[test]
fn the_last_tab_closes_also_when_the_folder_of_its_workspace_is_gone() {
    let folder = Folder::new();
    let mut app = App::open("gone-close");
    for (name, force) in [("soft", false), ("hard", true)] {
        let gone = folder.sub(name);
        workspace(&mut app, name, &gone);
        let tab = app.call("tab.list", json!({"workspace": name}))["tabs"][0].clone();
        fs::remove_dir_all(&gone).unwrap();
        let named = json!({"session_id": tab["session_id"], "force": force});
        let closed = app.call("tab.close", named);
        assert_eq!(closed["closed"], true, "{closed}");
        assert_eq!(closed_paths(&mut app)[0], tab["path"]);
        let list = app.call("tab.list", json!({"workspace": name}));
        let all = list["tabs"].as_array().unwrap();
        assert_eq!(all.len(), 1, "{list}");
        assert_ne!(all[0]["tab_id"], tab["tab_id"]);
    }
}

#[test]
fn a_closed_tab_whose_folder_is_gone_does_not_hide_the_older_ones() {
    let folder = Folder::new();
    let mut app = App::open("gone-reopen");
    let (older, gone) = (folder.sub("older"), folder.sub("gone"));
    close_tabs_in(&mut app, &[&older, &gone]);
    fs::remove_dir_all(&gone).unwrap();
    for path in [&gone, &older] {
        let reopened = app.call("tab.reopen", json!({}));
        let list = app.ask("tab.list");
        let mut all = list["tabs"].as_array().unwrap().iter();
        let tab = all.find(|tab| tab["session_id"] == reopened["session_id"]);
        assert_eq!(tab.expect("the tab")["path"], json!(path));
    }
    assert!(closed_paths(&mut app).is_empty());
}

#[test]
fn without_a_thread_a_closed_tab_is_in_the_list_again() {
    let folder = Folder::new();
    let mut app = App::open("no-thread");
    let only = folder.sub("only");
    close_tabs_in(&mut app, &[&only]);
    rusterm::control::refuse_the_next_thread();
    let asked = app.begin("tab.reopen", json!({}));
    let error = app.end(&asked).expect_err("no thread");
    assert!(error.contains("cannot start a thread"), "{error}");
    app.serve(Duration::from_millis(100));
    assert_eq!(closed_paths(&mut app), [json!(only)]);
    app.call("tab.reopen", json!({}));
}

/// The answer to the command was lost, and rustermd names the shell that the
/// window has started for the same tab meanwhile.
#[test]
fn a_shell_that_the_tab_has_is_not_closed_as_a_second_one() {
    let folder = Folder::new();
    let mut app = with_a_kept_tab("one-shell", &folder);
    app.daemon.release();
    app.daemon.hold(&["status"], HELD);
    app.daemon.cut("spawn_session", Cut::After);
    let before = app.daemon.asked("spawn_session", None);
    let status = app.daemon.asked("status", None);
    let asked = app.begin("tab.read", json!({"session_id": KEPT}));
    asked_for_a_shell(&mut app, before);
    let deadline = Instant::now() + PATIENCE;
    while app.daemon.asked("status", None) == status {
        assert!(Instant::now() < deadline, "the answer was not lost");
        app.serve(Duration::from_millis(5));
    }
    let runtime = app.harness.runtime_mut();
    runtime.activate("session-1").expect("a press");
    app.harness.draw();
    let mut number = None;
    while number.is_none() {
        assert!(Instant::now() < deadline, "no shell for the tab");
        app.serve(Duration::from_millis(5));
        number = app.ask("tab.list")["tabs"][1]["session_id"].as_u64();
    }
    app.daemon.release();
    let _ = app.end(&asked);
    app.serve(Duration::from_millis(300));
    assert!(prompt_of(&mut app, number.unwrap()));
}

/// A script that sends and leaves.
#[test]
fn a_caller_that_closed_its_connection_still_gets_its_tab() {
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
    let folder = Folder::new();
    let file = folder.0.join("workspaces.json");
    let space = |name: &str, id: &str, source: &str| {
        let tab = json!({"folder": folder.0, "tab_id": id, "auth_source": source});
        json!([{"name": name, "folder": folder.0, "selected": 0, "tabs": [tab]}])
    };
    let work = "cccccccccccccccccccccccccccccccc";
    let saved = json!({
        "version": 2, "selected": 0, "profile_index": 0,
        "workspaces": space("mine", "22222222-2222-4222-8222-222222222222", "native"),
        "inactive": [{
            "profile": {"id": work, "name": "Work", "source": "oauth", "configured": true},
            "selected": 0,
            "workspaces": space("theirs", "11111111-1111-4111-8111-111111111111", "oauth"),
        }],
    });
    fs::write(&file, saved.to_string()).unwrap();
    let mut app = App::keeping("profiles", Clipboard::memory(), Some(file), |_| {});
    app.call("profile.select", json!({"profile": "Work"}));
    let caller = json!({
        "session_id": app.ask("tab.list")["tabs"][0]["session_id"],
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
            .by_id("go-to-tab-dialog")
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
