//! A `rustermd` that answers the greeting of a window and then no more (#322).
//! It may hold the tabs, so the window must not take it for one without tabs:
//! nothing is started and no layout is stored.

mod support;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rusterm::daemon::{SpawnSessionRequest, DAEMON_PROTOCOL_VERSION};
use rusterm::daemon_client::DaemonClient;
use rusterm::old_install::MacProcesses;
use rusterm::terminal::SpawnOptions;
use rusterm::Launch;
use support::slow_app::{empty_home, grid, wait, ECHO};
use support::slow_daemon::{Cut, SlowDaemon};
use support::{sh, PATIENCE};
use surface_app::Application;
use surface_platform::Clipboard;
use weave_desktop::testing::Harness;

/// Longer than the window asks, and with an end.
const FROZEN: Duration = Duration::from_secs(45);

/// The shell of each tab here, with nothing of the user's home.
fn shell() -> SpawnOptions {
    sh(ECHO)
        .env("HOME", env!("CARGO_TARGET_TMPDIR"))
        .env("HISTFILE", "/dev/null")
}

/// The window as `main` opens it, and how many shells it wanted to start.
fn open(socket: &Path) -> (Harness, Arc<AtomicUsize>) {
    let launched = Arc::new(AtomicUsize::new(0));
    let (count, path) = (Arc::clone(&launched), socket.to_owned());
    let mut harness = Harness::open(1000., 600., move |wake| {
        rusterm::live_app_auto_daemon(
            move || wake.wake(),
            move || {
                count.fetch_add(1, Ordering::SeqCst);
                Ok(Launch {
                    options: shell(),
                    fallback: false,
                })
            },
            Clipboard::memory(),
            None,
            Arc::new(rusterm::notify::NoopNotifier),
            path,
        )
    });
    harness.draw();
    (harness, launched)
}

fn texts(harness: &Harness) -> String {
    let dom = harness.runtime().dom();
    let mut stack = vec![dom.by_id("window").expect("window node")];
    let mut shown = String::new();
    while let Some(node) = stack.pop() {
        shown.push_str(dom.get(node).unwrap().name());
        shown.push('\n');
        stack.extend(dom.children(node));
    }
    shown
}

/// A `rustermd` with one tab, that has printed "ready".
fn with_a_tab(tag: &str) -> (SlowDaemon, DaemonClient) {
    empty_home();
    let daemon = SlowDaemon::start(tag);
    let direct = DaemonClient::connect(&daemon.direct).unwrap();
    let tab = SpawnSessionRequest::from_options("w".into(), shell(), false);
    direct.spawn_session(tab).unwrap();
    printed(&direct, "ready");
    (daemon, direct)
}

/// Waits until the tab has printed `text`, whatever the window knows.
#[track_caller]
fn printed(direct: &DaemonClient, text: &str) {
    let end = Instant::now() + PATIENCE;
    while !direct.tail_lines(0, 20).unwrap().concat().contains(text) {
        assert!(Instant::now() < end, "the tab does not print {text}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[track_caller]
fn nothing_was_started(harness: &Harness, daemon: &SlowDaemon) {
    let shown = texts(harness);
    assert!(shown.contains("Nothing was started or stopped."), "{shown}");
    assert!(shown.contains("did not answer within 10 sec"), "{shown}");
    let title = harness.runtime().app().title().to_owned();
    assert_eq!(title, "Rusterm · rustermd does not answer");
    for op in ["spawn_session", "save_layout"] {
        assert_eq!(daemon.asked(op, None), 0, "{op}");
    }
}

#[test]
fn a_status_without_an_answer_is_not_a_rustermd_without_tabs() {
    let (daemon, direct) = with_a_tab("status");
    daemon.hold(&["status"], FROZEN);
    let (harness, launched) = open(&daemon.socket);
    nothing_was_started(&harness, &daemon);
    assert_eq!(launched.load(Ordering::SeqCst), 0);
    drop(harness);

    // "Try again" opens Rusterm again.
    daemon.release();
    let (mut harness, launched) = open(&daemon.socket);
    wait(&mut harness, "the tab", |h| grid(h, 0).contains("ready"));
    assert_eq!(launched.load(Ordering::SeqCst), 0);
    assert_eq!(direct.status().unwrap().sessions.len(), 1);
}

#[test]
fn the_saved_tabs_stay_as_they_are_when_the_status_does_not_come() {
    let (daemon, _direct) = with_a_tab("file");
    daemon.hold(&["status"], FROZEN);
    let file = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("start-silent-{}.json", std::process::id()));
    let saved = r#"{"version":1,"selected":0,"workspaces":[{"name":"home","folder":"/",
        "selected":0,"tabs":[{"folder":"/"},{"folder":"/"}]}]}"#;
    std::fs::write(&file, saved).unwrap();
    let (path, kept) = (daemon.socket.clone(), file.clone());
    let control = daemon.socket.with_extension("ctl");
    let mut harness = Harness::open(1000., 600., move |wake| {
        rusterm::live_app_with_daemon_and_control(
            move || wake.wake(),
            || Err("no shell starts here".to_owned()),
            Clipboard::memory(),
            Some(kept),
            Arc::new(rusterm::notify::NoopNotifier),
            path,
            Some(control),
        )
    });
    harness.draw();
    nothing_was_started(&harness, &daemon);
    drop(harness);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), saved);
    std::fs::remove_file(file).unwrap();
}

/// The greeting of the thread that subscribes. The next try is a second later.
#[test]
fn a_second_greeting_that_fails_changes_nothing() {
    let (daemon, direct) = with_a_tab("second");
    daemon.hold(&["status"], FROZEN);
    let (mut harness, launched) = std::thread::scope(|scope| {
        scope.spawn(|| {
            let end = Instant::now() + PATIENCE;
            while daemon.asked("status", None) == 0 && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(5));
            }
            // The second greeting waits too, so the third one is late.
            daemon.hold(&["hello"], FROZEN);
            daemon.cut("hello", Cut::Before);
            daemon.let_through("status");
        });
        open(&daemon.socket)
    });
    wait(&mut harness, "the tab", |h| grid(h, 0).contains("ready"));
    direct.write_user(0, b"later\r").unwrap();
    printed(&direct, "got-later");
    // The answer to a new size has the screen, without a subscription. So this
    // text says nothing about the greetings.
    harness.resize(1100., 700.);
    wait(&mut harness, "the screen", |h| {
        grid(h, 0).contains("got-later")
    });
    // Nobody tells the window about this one before it has subscribed.
    direct.write_user(0, b"news\r").unwrap();
    printed(&direct, "got-news");
    daemon.release();
    wait(&mut harness, "a third greeting", |_| {
        daemon.asked("hello", None) > 2
    });
    wait(&mut harness, "its news", |h| {
        grid(h, 0).contains("got-news")
    });
    assert_eq!(launched.load(Ordering::SeqCst), 0);
    assert_eq!(daemon.asked("spawn_session", None), 0);
}

/// Then a stop has begun: the window waits for its end, as when it is opened
/// during a stop.
#[test]
fn a_rustermd_that_is_stopped_right_after_the_greeting_is_waited_for() {
    empty_home();
    let socket = PathBuf::from(format!("/tmp/rt-stops-{}.sock", std::process::id()));
    let record = PathBuf::from(format!("{}.stopping", socket.display()));
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).unwrap();
    // The process that ends slowly.
    let mut ending = std::process::Command::new("/bin/sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let started = MacProcesses.one(ending.id()).unwrap().started_us;
    let written = format!("daemon {} {started}\n", ending.id());
    let (path, noted) = (socket.clone(), record.clone());
    let pid = ending.id();
    // It answers greetings. The first other question ends it: the record of a
    // stop is there, and nothing listens at the path any more. The window keeps
    // the connection of its greeting, so each one has a thread.
    let serve = Arc::new(move |mut stream: UnixStream| {
        let requests = BufReader::new(stream.try_clone().unwrap());
        for line in requests.lines().map_while(Result::ok) {
            if !line.contains("\"hello\"") {
                std::fs::write(&noted, &written).unwrap();
                std::fs::remove_file(&path).unwrap();
                return;
            }
            let hello = serde_json::json!({"kind": "hello", "daemon_pid": pid,
                "protocol_version": DAEMON_PROTOCOL_VERSION,
                "uptime_secs": 1, "session_count": 1});
            if writeln!(stream, "{hello}").is_err() {
                return;
            }
        }
    });
    // It ends with the test program at the latest.
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let serve = Arc::clone(&serve);
            std::thread::spawn(move || serve(stream));
        }
    });
    let (harness, launched) = open(&socket);
    let shown = texts(&harness);
    let stopped = record.exists();
    drop(harness);
    ending.kill().unwrap();
    ending.wait().unwrap();
    let _ = std::fs::remove_file(record);
    assert!(stopped, "nothing but greetings was asked");
    assert!(shown.contains("Your tabs are still ending"), "{shown}");
    assert_eq!(launched.load(Ordering::SeqCst), 0);
}
