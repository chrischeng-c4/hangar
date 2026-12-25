//! The window that a new Rusterm shows while the rustermd of the previous
//! version still runs the tabs.
#[path = "support/home.rs"]
mod home;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use weave_desktop::testing::Harness;

/// A protocol 1 daemon with `tabs` sessions. It counts the shutdowns, and
/// then removes its socket as `rustermd` does.
fn old_daemon(tag: &str, tabs: usize) -> (PathBuf, Arc<AtomicUsize>) {
    let socket = PathBuf::from(format!("/tmp/hg-up-{}-{tag}.sock", std::process::id()));
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).unwrap();
    let stopped = Arc::new(AtomicUsize::new(0));
    let (count, path) = (Arc::clone(&stopped), socket.clone());
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let (count, path) = (Arc::clone(&count), path.clone());
            std::thread::spawn(move || {
                let reader = BufReader::new(stream.try_clone().unwrap());
                for line in reader.lines().map_while(Result::ok) {
                    let answer = if line.contains("\"hello\"") {
                        json!({"kind":"hello","protocol_version":1,"daemon_pid":1,
                            "uptime_secs":1,"session_count":tabs})
                    } else if line.contains("\"status\"") {
                        let sessions: Vec<_> = (1..=tabs)
                            .map(|id| {
                                json!({"id":id,"workspace":"home","folder":"/tmp","branch":null,
                                    "fallback":null,"pid":null,"exit":null,"status":null,
                                    "user_input_seq":0})
                            })
                            .collect();
                        json!({"kind":"status","protocol_version":1,"daemon_pid":1,
                            "uptime_secs":1,"sessions":sessions,"layout":null})
                    } else if line.contains("\"shutdown\"") {
                        count.fetch_add(1, Ordering::SeqCst);
                        std::fs::remove_file(&path).unwrap();
                        json!({"kind":"shutdown_ack"})
                    } else {
                        json!({"kind":"error","message":"unknown"})
                    };
                    let _ = writeln!(stream, "{answer}");
                }
            });
        }
    });
    (socket, stopped)
}

/// A file of the previous version: two tabs with a Claude id and one without.
fn saved(tag: &str) -> PathBuf {
    let file = PathBuf::from(format!("/tmp/hg-up-{}-{tag}.json", std::process::id()));
    // The tests run side by side, so each has conversations of its own.
    let tab = |id: Option<&str>| match id {
        Some(id) => json!({"folder":"/tmp","claude_session_id":format!("{tag}-{id}")}),
        None => json!({"folder":"/tmp"}),
    };
    let value = json!({"version":1,"selected":0,"workspaces":[{"name":"home","folder":"/tmp",
        "selected":0,"tabs":[tab(Some("a")), tab(None), tab(Some("b"))]}]});
    std::fs::write(&file, value.to_string()).unwrap();
    file
}

fn open(socket: PathBuf, file: PathBuf, relaunched: &Arc<AtomicUsize>) -> Harness {
    let relaunched = Arc::clone(relaunched);
    let mut window = Harness::open(1280., 800., move |wake| {
        let relaunched = Arc::clone(&relaunched);
        rusterm::daemon_upgrade_app(
            move || wake.wake(),
            socket.clone(),
            Some(file.clone()),
            move || {
                relaunched.fetch_add(1, Ordering::SeqCst);
            },
        )
    });
    window.draw();
    window.draw();
    window
}

fn texts(window: &Harness) -> String {
    let dom = window.runtime().dom();
    let mut stack = vec![dom.by_id("window").expect("window node")];
    let mut out = String::new();
    while let Some(node) = stack.pop() {
        out.push_str(dom.get(node).unwrap().name());
        out.push('\n');
        stack.extend(dom.children(node));
    }
    out
}

fn click(window: &mut Harness, id: &str) {
    assert!(window.runtime().dom().by_id(id).is_some(), "missing {id}");
    window.runtime_mut().activate(id).unwrap();
    window.draw();
    window.draw();
}

/// Presses the stop button of the confirmation, which waits for the look for
/// Claude sessions.
fn confirm_stop(window: &mut Harness) {
    let until = Instant::now() + Duration::from_secs(20);
    while texts(window).contains("Checking Claude conversations") {
        assert!(Instant::now() < until, "timed out: {}", texts(window));
        window.take_wake(Duration::from_millis(20));
        window.draw();
    }
    click(window, "upgrade-dialog-confirm");
}

#[test]
fn it_counts_the_tabs_and_stops_them_only_after_a_confirmation() {
    let (socket, stopped) = old_daemon("stop", 9);
    let file = saved("stop");
    let before = std::fs::read(&file).unwrap();
    let relaunched = Arc::new(AtomicUsize::new(0));
    let mut window = open(socket, file.clone(), &relaunched);
    let shown = texts(&window);
    assert!(shown.contains("9 tabs are still running."), "{shown}");
    assert!(shown.contains("Updating stops all 9 tabs."), "{shown}");

    click(&mut window, "upgrade-stop");
    let shown = texts(&window);
    assert!(shown.contains("Stop all 9 tabs and update?"), "{shown}");
    assert!(
        shown.contains("2 tabs have a saved Claude session ID"),
        "{shown}"
    );
    assert!(
        shown.contains("1 tab has none and reopens as a plain shell."),
        "{shown}"
    );
    assert_eq!(stopped.load(Ordering::SeqCst), 0);

    click(&mut window, "upgrade-dialog-cancel");
    assert!(!texts(&window).contains("Stop all 9 tabs and update?"));
    assert_eq!(stopped.load(Ordering::SeqCst), 0);

    click(&mut window, "upgrade-stop");
    confirm_stop(&mut window);
    wait_for(&mut window, || relaunched.load(Ordering::SeqCst) == 1);
    assert_eq!(stopped.load(Ordering::SeqCst), 1);
    assert_eq!(
        std::fs::read(&file).unwrap(),
        before,
        "the file is as it was"
    );
    std::fs::remove_file(file).unwrap();
}

#[test]
fn close_window_stops_nothing() {
    let (socket, stopped) = old_daemon("close", 1);
    let file = saved("close");
    let relaunched = Arc::new(AtomicUsize::new(0));
    let mut window = open(socket.clone(), file.clone(), &relaunched);
    assert!(texts(&window).contains("1 tab is still running."));
    click(&mut window, "upgrade-close");
    assert!(window.runtime_mut().take_close());
    assert_eq!(stopped.load(Ordering::SeqCst), 0);
    assert_eq!(relaunched.load(Ordering::SeqCst), 0);
    std::fs::remove_file(socket).unwrap();
    std::fs::remove_file(file).unwrap();
}

/// Draws until `done`; the stop runs beside the window.
#[track_caller]
fn wait_for(window: &mut Harness, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < until, "timed out: {}", texts(window));
        window.take_wake(Duration::from_millis(20));
        window.draw();
    }
}

/// A daemon that answers every request with `answer` and, after `linger`,
/// removes its socket when it was told to shut down.
fn daemon(tag: &str, linger: Option<Duration>) -> PathBuf {
    let socket = PathBuf::from(format!("/tmp/hg-up-{}-{tag}.sock", std::process::id()));
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).unwrap();
    let path = socket.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let path = path.clone();
            std::thread::spawn(move || {
                let reader = BufReader::new(stream.try_clone().unwrap());
                for line in reader.lines().map_while(Result::ok) {
                    let shutdown = line.contains("\"shutdown\"");
                    let answer = match linger {
                        Some(_) if shutdown => json!({"kind":"shutdown_ack"}),
                        _ => json!({"kind":"error","message":"busy"}),
                    };
                    let _ = writeln!(stream, "{answer}");
                    if let (true, Some(linger)) = (shutdown, linger) {
                        std::thread::sleep(linger);
                        let _ = std::fs::remove_file(&path);
                    }
                }
            });
        }
    });
    socket
}

#[test]
fn it_waits_for_a_daemon_that_is_slow_to_stop_and_says_so() {
    let socket = daemon("slow", Some(Duration::from_secs(7)));
    let relaunched = Arc::new(AtomicUsize::new(0));
    let mut window = open(socket, saved("slow"), &relaunched);
    click(&mut window, "upgrade-stop");
    confirm_stop(&mut window);
    let until = Instant::now() + Duration::from_secs(20);
    while !texts(&window).contains("Stopping rustermd") {
        assert!(Instant::now() < until, "{}", texts(&window));
        window.take_wake(Duration::from_millis(20));
        window.draw();
    }
    assert_eq!(relaunched.load(Ordering::SeqCst), 0);
    wait_for(&mut window, || relaunched.load(Ordering::SeqCst) == 1);
}

#[test]
fn a_daemon_that_already_stopped_is_not_an_error() {
    let (socket, _) = old_daemon("gone", 2);
    let relaunched = Arc::new(AtomicUsize::new(0));
    let mut window = open(socket.clone(), saved("gone"), &relaunched);
    std::fs::remove_file(socket).unwrap();
    click(&mut window, "upgrade-stop");
    confirm_stop(&mut window);
    wait_for(&mut window, || relaunched.load(Ordering::SeqCst) == 1);
    assert!(!texts(&window).contains("Could not stop"));
}

#[test]
fn a_rustermd_that_does_not_answer_the_greeting_is_never_replaced_by_local_shells() {
    let socket = daemon("mute", None);
    let file = saved("mute");
    let started = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&started);
    let mut window = Harness::open(1280., 800., move |wake| {
        let count = Arc::clone(&count);
        rusterm::live_app_auto_daemon(
            move || wake.wake(),
            move || {
                count.fetch_add(1, Ordering::SeqCst);
                Err("no shell in this test".to_owned())
            },
            surface_platform::Clipboard::system(),
            Some(file.clone()),
            Arc::new(rusterm::notify::MacOsNotifier),
            socket.clone(),
        )
    });
    window.draw();
    let shown = texts(&window);
    assert!(shown.contains("Rusterm cannot reach rustermd"), "{shown}");
    assert_eq!(started.load(Ordering::SeqCst), 0);
}

#[test]
fn it_invents_no_number_that_the_old_daemon_did_not_give() {
    // It answers every request with an error.
    let socket = daemon("none", None);
    let relaunched = Arc::new(AtomicUsize::new(0));
    let mut window = open(
        socket,
        PathBuf::from("/nonexistent/workspaces.json"),
        &relaunched,
    );
    let shown = texts(&window);
    assert!(shown.contains("could not count your tabs"), "{shown}");
    click(&mut window, "upgrade-stop");
    let shown = texts(&window);
    assert!(shown.contains("Stop all tabs and update?"), "{shown}");
    assert!(shown.contains("could not read the saved tabs"), "{shown}");
    // The stop fails: it says so and does not reopen.
    confirm_stop(&mut window);
    let until = Instant::now() + Duration::from_secs(20);
    while !texts(&window).contains("Could not stop rustermd") {
        assert!(Instant::now() < until, "{}", texts(&window));
        window.take_wake(Duration::from_millis(20));
        window.draw();
    }
    assert_eq!(relaunched.load(Ordering::SeqCst), 0);
}

#[test]
fn a_socket_that_turns_into_a_link_is_reported_at_once() {
    let (socket, stopped) = old_daemon("link", 1);
    let file = saved("link");
    let relaunched = Arc::new(AtomicUsize::new(0));
    let mut window = open(socket.clone(), file.clone(), &relaunched);
    let real = socket.with_extension("real");
    std::fs::rename(&socket, &real).unwrap();
    std::os::unix::fs::symlink(&real, &socket).unwrap();
    click(&mut window, "upgrade-stop");
    confirm_stop(&mut window);
    let started = Instant::now();
    while !texts(&window).contains("Could not stop rustermd") {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "{}",
            texts(&window)
        );
        window.take_wake(Duration::from_millis(20));
        window.draw();
    }
    let shown = texts(&window);
    assert!(shown.contains("is a symbolic link."), "{shown}");
    assert!(started.elapsed() < Duration::from_secs(3), "it waited");
    assert_eq!(stopped.load(Ordering::SeqCst), 0);
    for path in [socket, real, file] {
        std::fs::remove_file(path).unwrap();
    }
}
