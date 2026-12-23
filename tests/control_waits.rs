//! Control commands while `rustermd` or the disk is late (#174). The window
//! does not wait for them, and what a caller has given up is not done later.

mod support;

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rusterm::daemon_client::requests_of_this_thread;
use serde_json::{json, Value};
use support::slow_app::{command, prompt, App};
use support::PATIENCE;

const LATE: Duration = Duration::from_secs(2);

/// The window answers while a command waits.
fn window_goes_on(app: &mut App) {
    // It takes the command here.
    let start = Instant::now();
    app.serve(Duration::from_millis(100));
    let took = start.elapsed();
    assert!(took < LATE / 2, "the window waited: {took:?}");
    prompt("tab list", || {
        app.ask("tab.list");
    });
    let mut other = true;
    prompt("change of tab", || {
        command(&mut app.harness, if other { "[" } else { "]" }, true);
        other = !other;
    });
}

fn tail(app: &App, id: u64) -> String {
    app.direct.tail_lines(id, 50).expect("tail").join("\n")
}

/// Asks without waiting for the answer.
fn only_ask(app: &App, method: &str, params: Value) -> UnixStream {
    let mut stream = UnixStream::connect(&app.control).expect("connect");
    let request = json!({"id": 1, "method": method, "params": params});
    writeln!(stream, "{request}").expect("write");
    stream
}

#[test]
fn reading_a_tab_does_not_stop_the_window() {
    let mut app = App::open("read");
    app.second_tab();
    app.print(1, "one");
    app.settle();
    app.daemon.hold(&["tail_lines"], LATE);
    let before = requests_of_this_thread().len();
    let asked = app.begin("tab.read", json!({"session_id": 1, "lines": 5}));
    window_goes_on(&mut app);
    let read = app.end(&asked).expect("read");
    assert!(read["text"].as_str().unwrap().contains("got-one"), "{read}");
    assert_eq!(read["session_id"], 1);
    let made = requests_of_this_thread().split_off(before);
    assert!(!made.contains(&"tail_lines".to_owned()), "{made:?}");
}

/// Serves the window until one more text is on its way to the first tab.
fn serve_until_written(app: &mut App, before: usize) {
    let deadline = Instant::now() + PATIENCE;
    while app.daemon.asked("write_user", Some(0)) == before {
        assert!(Instant::now() < deadline, "nothing was written");
        app.serve(Duration::from_millis(5));
    }
}

/// A repository with one file that nobody can read until `write` is called.
struct LateRepo {
    root: PathBuf,
    late: PathBuf,
}

impl LateRepo {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("rt-late-repo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let entry = root.join(".git/worktrees/side");
        std::fs::create_dir_all(&entry).unwrap();
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let late = entry.join("gitdir");
        Self { root, late }
    }

    fn hold(&self) {
        let made = std::process::Command::new("/usr/bin/mkfifo")
            .arg(&self.late)
            .status();
        assert!(made.expect("mkfifo").success());
    }
}

impl Drop for LateRepo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn write_late(path: &Path, after: Duration) {
    let path = path.to_owned();
    std::thread::spawn(move || {
        std::thread::sleep(after);
        let _ = std::fs::write(path, "/nowhere/.git\n");
    });
}

#[test]
fn a_slow_disk_does_not_stop_the_window_during_a_discovery() {
    let mut app = App::open("discover");
    app.second_tab();
    let repo = LateRepo::new();
    let folder = repo.root.to_str().unwrap();
    app.call(
        "workspace.create",
        json!({"name": "late", "folder": folder, "select": false}),
    );
    app.settle();
    repo.hold();
    write_late(&repo.late, LATE);
    let asked = app.begin("workspace.discover", json!({"workspace": "late"}));
    window_goes_on(&mut app);
    let found = app.end(&asked).expect("found");
    assert_eq!(found["workspace"], "late");
    assert_eq!(found["kind"], "repo");
    let main = &found["worktrees"][0];
    assert_eq!(main["branch"], "main", "{found}");
    assert_eq!(main["open_session_ids"], json!([2]), "{found}");
}

#[test]
fn a_text_is_sent_when_it_is_written_and_not_before() {
    let mut app = App::open("written");
    app.second_tab();
    app.settle();
    app.daemon.hold(&["write_user"], LATE);
    for (text, enter, want) in [("half", false, None), ("", true, Some("got-half"))] {
        let start = Instant::now();
        let params = json!({"session_id": 1, "text": text, "enter": enter});
        let asked = app.begin("tab.send", params);
        window_goes_on(&mut app);
        let sent = app.end(&asked).expect("sent");
        assert_eq!(sent["sent"], true);
        assert_eq!(sent["bytes"], if enter { 1 } else { 4 });
        assert!(start.elapsed() >= LATE, "{text:?}: {:?}", start.elapsed());
        let deadline = Instant::now() + PATIENCE;
        while want.is_some_and(|want| !tail(&app, 1).contains(want)) {
            assert!(Instant::now() < deadline, "{}", tail(&app, 1));
        }
    }
}

/// The first text is on its way already, the second one is not.
#[test]
fn a_text_whose_sender_has_gone_is_not_typed_later() {
    let mut app = App::open("gone");
    app.settle();
    let before = app.daemon.asked("write_user", Some(0));
    app.daemon.hold(&["write_user"], Duration::from_secs(20));
    let send = |text: &str| json!({"session_id": 0, "text": text, "enter": false});
    let first = only_ask(&app, "tab.send", send("one"));
    serve_until_written(&mut app, before);
    let second = only_ask(&app, "tab.send", send("two"));
    app.serve(Duration::from_millis(200));
    drop((first, second));
    app.serve(Duration::from_millis(600));
    app.daemon.release();
    app.serve(Duration::from_millis(200));
    app.direct.write_user(0, b"end\r").expect("write");
    let deadline = Instant::now() + PATIENCE;
    while !tail(&app, 0).contains("end") {
        assert!(Instant::now() < deadline, "{}", tail(&app, 0));
        app.serve(Duration::from_millis(10));
    }
    assert!(tail(&app, 0).contains("got-oneend"), "{}", tail(&app, 0));
}

/// The window was busy, and the caller has gone in the meantime.
#[test]
fn a_command_whose_caller_has_gone_is_not_carried_out_later() {
    let mut app = App::open("late-command");
    app.settle();
    let names = |app: &mut App| {
        let list = app.ask("workspace.list");
        let all = list["workspaces"].as_array().expect("a list").clone();
        all.iter()
            .map(|w| w["name"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let before = names(&mut app);
    let rename = json!({"workspace": 0, "name": "too late"});
    let caller = only_ask(&app, "workspace.update", rename.clone());
    std::thread::sleep(Duration::from_millis(100));
    drop(caller);
    // The window is not served, and the server looks for the caller.
    std::thread::sleep(Duration::from_millis(700));
    app.serve(Duration::from_millis(300));
    assert_eq!(names(&mut app), before);
    // With its caller it is carried out.
    app.call("workspace.update", rename);
    assert_eq!(names(&mut app), ["too late"]);
}

/// The error of `rusterm` itself, after the 15 s of a command.
#[test]
fn a_time_out_says_whether_the_command_can_still_be_carried_out() {
    let mut app = App::open("time-out");
    app.settle();
    app.daemon.hold(&["write_user"], Duration::from_secs(60));
    let text = json!({"session_id": 0, "text": "one", "enter": false});
    let before = app.daemon.asked("write_user", Some(0));
    let sent = app.begin("tab.send", text.clone());
    serve_until_written(&mut app, before);
    // The window is not served any more.
    let late = app.begin("tab.send", text);
    // As the `rusterm` command and the MCP tools ask.
    let (send, rename) = std::sync::mpsc::channel();
    let control = app.control.clone();
    std::thread::spawn(move || {
        let params = json!({"workspace": 0, "name": "no"});
        let _ = send.send(rusterm::cli::send_request(
            &control,
            "workspace.update",
            params,
        ));
    });
    for (asked, want) in [
        (sent, "may still be carried out"),
        (rename, "nothing was done"),
        // To find its tab can have started a shell.
        (late, "nothing was typed"),
    ] {
        let answer = asked.recv_timeout(PATIENCE).expect("an answer");
        let error = answer.expect_err("a time-out");
        assert!(error.contains(want), "{error}");
    }
}

/// `rustermd` keeps the switch of each tab that it was told of.
#[test]
fn auto_ask_is_off_for_a_tab_that_is_closed_right_after_it_was_switched_off() {
    let mut app = App::open("parked-ask");
    app.call("config.auto_nudge", json!({"enabled": true}));
    app.second_tab();
    app.settle();
    let told = |app: &App| {
        let last = app.daemon.last("set_auto_nudge").expect("told");
        last["sessions"].clone()
    };
    assert_eq!(told(&app), json!([[0, true], [1, true]]));
    app.daemon
        .hold(&["set_auto_nudge"], Duration::from_secs(20));
    app.call("tab.auto_nudge", json!({"session_id": 0, "mode": "off"}));
    app.call("tab.auto_nudge", json!({"session_id": 1, "mode": "off"}));
    command(&mut app.harness, "w", false);
    app.daemon.release();
    app.settle();
    assert_eq!(told(&app), json!([[0, false], [1, false]]));
    // Closed while it was on, and opened again.
    app.call("tab.auto_nudge", json!({"session_id": 0, "mode": "on"}));
    command(&mut app.harness, "t", true);
    app.call("tab.auto_nudge", json!({"session_id": 1, "mode": "on"}));
    app.settle();
    assert_eq!(told(&app), json!([[0, true], [1, true]]));
    command(&mut app.harness, "w", false);
    app.settle();
    assert_eq!(told(&app), json!([[0, true], [1, false]]));
}
