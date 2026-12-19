//! The window that a new Hangar shows while the hangard of the previous
//! version still runs the tabs.
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use serde_json::json;
use weave_desktop::testing::Harness;

/// A protocol 1 daemon with `tabs` sessions. It counts the shutdowns, and
/// then removes its socket as `hangard` does.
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
    let tab = |id: Option<&str>| match id {
        Some(id) => json!({"folder":"/tmp","claude_session_id":id}),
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
        hangar::daemon_upgrade_app(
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
    assert!(shown.contains("cannot tell"), "{shown}");
    assert_eq!(stopped.load(Ordering::SeqCst), 0);

    click(&mut window, "upgrade-dialog-cancel");
    assert!(!texts(&window).contains("Stop all 9 tabs and update?"));
    assert_eq!(stopped.load(Ordering::SeqCst), 0);

    click(&mut window, "upgrade-stop");
    click(&mut window, "upgrade-dialog-confirm");
    assert_eq!(stopped.load(Ordering::SeqCst), 1);
    assert_eq!(relaunched.load(Ordering::SeqCst), 1);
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

#[test]
fn it_invents_no_number_that_the_old_daemon_did_not_give() {
    // Nothing answers at this socket.
    let socket = PathBuf::from(format!("/tmp/hg-up-{}-none.sock", std::process::id()));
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
    click(&mut window, "upgrade-dialog-confirm");
    assert!(texts(&window).contains("Could not stop hangard"));
    assert_eq!(relaunched.load(Ordering::SeqCst), 0);
}
