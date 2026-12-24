//! `⌘F` and `⌘K` in the window on a tab of `rustermd`. Every socket is a
//! temporary one.

mod support;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use rusterm::daemon::{DaemonServer, SpawnSessionRequest, DAEMON_PROTOCOL_VERSION};
use rusterm::daemon_client::{DaemonClient, DaemonSessionTransport};
use rusterm::terminal::{Position, SearchMatch, Terminal};
use rusterm::transport::{InProcessTransport, SessionTransport};
use rusterm::Launch;
use support::{sh, PATIENCE};
use surface_app::{Event, Key, KeyPress, Modifiers};
use surface_platform::Clipboard;
use weave_desktop::testing::Harness;

fn node_text(harness: &Harness, id: &str) -> String {
    let dom = harness.runtime().dom();
    dom.by_id(id)
        .and_then(|id| dom.get(id).ok().map(|node| node.name().to_owned()))
        .unwrap_or_default()
}

fn grid_text(harness: &Harness) -> String {
    let dom = harness.runtime().dom();
    dom.by_id("terminal-grid-0")
        .and_then(|id| dom.get(id).ok()?.cell_grid_value())
        .map(|grid| grid.text())
        .unwrap_or_default()
}

fn wait(harness: &mut Harness, what: &str, done: impl Fn(&Harness) -> bool) {
    let deadline = Instant::now() + PATIENCE;
    loop {
        harness.draw();
        if done(harness) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timeout: {what}; count={:?}\n{}",
            node_text(harness, "terminal-search-count"),
            grid_text(harness)
        );
        harness.take_wake(Duration::from_millis(20));
    }
}

fn command(harness: &mut Harness, letter: &str, shift: bool) {
    let modifiers = Modifiers {
        meta: true,
        shift,
        ..Modifiers::default()
    };
    let press = KeyPress::new(Key::Character(letter.into()), modifiers);
    assert!(harness.runtime_mut().shortcut(&press).expect("shortcut"));
    harness.draw();
}

#[test]
fn find_and_clear_work_on_a_tab_of_rustermd() {
    let socket = PathBuf::from(format!("/tmp/hg-fc-{}-window.sock", std::process::id()));
    let server = DaemonServer::start(&socket).expect("daemon");
    let path = socket.clone();
    let mut harness = Harness::open(1000., 600., move |wake| {
        rusterm::live_app_with_daemon(
            move || wake.wake(),
            move || {
                Ok(Launch {
                    options: sh("echo needle-first; i=0; \
                         while [ $i -lt 80 ]; do echo row-$i; i=$((i+1)); done; \
                         echo needle-last; read x; echo \"alive:$x\"; read y"),
                    fallback: false,
                })
            },
            Clipboard::memory(),
            None,
            Arc::new(rusterm::notify::NoopNotifier),
            path.clone(),
        )
    });
    wait(&mut harness, "output", |h| {
        grid_text(h).contains("needle-last")
    });

    command(&mut harness, "f", false);
    harness
        .runtime_mut()
        .dispatch(Event::Text("needle".into()))
        .expect("typed");
    wait(&mut harness, "both matches", |h| {
        node_text(h, "terminal-search-count") == "2 / 2"
    });

    command(&mut harness, "g", true);
    wait(&mut harness, "the match in the scrollback", |h| {
        node_text(h, "terminal-search-count") == "1 / 2" && grid_text(h).contains("needle-first")
    });

    command(&mut harness, "k", false);
    wait(&mut harness, "cleared", |h| {
        node_text(h, "terminal-search-count") == "1 / 1" && grid_text(h).contains("needle-last")
    });

    // The program still runs.
    let status = DaemonClient::connect(&socket)
        .expect("connect")
        .status()
        .expect("status");
    let id = status.sessions[0].id;
    let client = DaemonClient::connect(&socket).expect("connect");
    assert_eq!(client.snapshot(id).expect("snapshot").history, 0);
    client.write_user(id, b"yes\r").expect("write");
    let deadline = Instant::now() + PATIENCE;
    while !client
        .tail_lines(id, 10)
        .expect("tail")
        .iter()
        .any(|line| line.contains("alive:yes"))
    {
        assert!(Instant::now() < deadline, "the program is gone");
        std::thread::sleep(Duration::from_millis(15));
    }

    server.shutdown();
    let _ = std::fs::remove_file(&socket);
}

/// Starts a search and returns where its answer arrives.
fn search(
    transport: &dyn SessionTransport,
    query: &str,
) -> mpsc::Receiver<Option<Vec<SearchMatch>>> {
    let (send, receive) = mpsc::channel();
    transport.search(
        query,
        Box::new(move |matches: Option<Vec<SearchMatch>>| {
            let _ = send.send(matches);
        }),
    );
    receive
}

fn found(transport: &dyn SessionTransport, query: &str) -> Vec<SearchMatch> {
    search(transport, query)
        .recv_timeout(PATIENCE)
        .expect("an answer")
        .expect("no failure")
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !done() {
        assert!(Instant::now() < deadline, "timeout: {what}");
        std::thread::sleep(Duration::from_millis(15));
    }
}

#[test]
fn a_tab_of_rustermd_finds_what_a_tab_of_the_window_finds() {
    // Wide characters, a line that wraps, one that leaves a wide character no
    // room at its end, both cases, and lines in the scrollback.
    let script = "printf 'Alpha 中文字 beta\\n'; printf '%078d中文END\\n' 7; \
        printf '%0100dWRAPPED\\n' 1; i=0; while [ $i -lt 60 ]; do echo alpha-$i; i=$((i+1)); done; \
        echo DONE; read x";
    let socket = PathBuf::from(format!("/tmp/hg-fc-{}-same.sock", std::process::id()));
    let server = DaemonServer::start(&socket).expect("daemon");
    let client = Arc::new(DaemonClient::connect(&socket).expect("connect"));
    let info = client
        .spawn_session(SpawnSessionRequest::from_options(
            "w".into(),
            sh(script),
            false,
        ))
        .expect("spawn");
    let remote = DaemonSessionTransport::new(Arc::clone(&client), info.id);
    let local = InProcessTransport::new(Terminal::spawn(sh(script), || {}).expect("terminal"));
    let done = |t: &dyn SessionTransport| t.tail_lines(5).iter().any(|line| line == "DONE");
    until("local output", || done(&local));
    until("output in rustermd", || done(&remote));

    for query in [
        "alpha",
        "Alpha",
        "中文",
        "字 b",
        "7中",
        "1WRAPPED",
        "nothing-here",
    ] {
        let expected = found(&local, query);
        assert_eq!(found(&remote, query), expected, "{query}");
        assert_eq!(expected.is_empty(), query == "nothing-here", "{query}");
    }

    let first = found(&remote, "Alpha")[0];
    assert_eq!(remote.scroll_to_match("Alpha", first), Some(first));
    assert_eq!(local.scroll_to_match("Alpha", first), Some(first));
    assert!(remote.snapshot().text().contains("Alpha"));
    assert_eq!(remote.snapshot().text(), local.snapshot().text());

    remote.clear_scrollback();
    local.clear_scrollback();
    assert_eq!(remote.snapshot().history, 0);
    assert_eq!(remote.snapshot().scroll_offset, 0);
    assert_eq!(found(&remote, "alpha"), found(&local, "alpha"));

    server.shutdown();
    let _ = std::fs::remove_file(&socket);
}

/// How the pretend daemon treats a `search`.
#[derive(Clone, Copy)]
enum Fake {
    /// A `rustermd` that does not know the new requests.
    Old,
    /// Answers after a while, with no match.
    Late,
    Never,
}

/// A pretend `rustermd`, and the queries it was asked.
fn fake(tag: &str, kind: Fake) -> (PathBuf, Arc<Mutex<Vec<String>>>) {
    let socket = PathBuf::from(format!("/tmp/hg-fc-{}-{tag}.sock", std::process::id()));
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).expect("bind");
    let queries = Arc::new(Mutex::new(Vec::new()));
    let asked = Arc::clone(&queries);
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let asked = Arc::clone(&asked);
            std::thread::spawn(move || {
                let reader = BufReader::new(stream.try_clone().expect("clone"));
                for line in reader.lines().map_while(Result::ok) {
                    let request: serde_json::Value = serde_json::from_str(&line).expect("json");
                    let op = request["op"].as_str().unwrap_or_default();
                    let unknown = serde_json::json!({"kind":"error",
                        "message":format!("invalid request: unknown variant `{op}`")});
                    let answer = match (op, kind) {
                        ("hello", _) => serde_json::json!({"kind":"hello",
                            "protocol_version":DAEMON_PROTOCOL_VERSION,"daemon_pid":1,
                            "uptime_secs":1,"session_count":0}),
                        ("acknowledge_status", _) => serde_json::json!({"kind":"ok"}),
                        ("search", Fake::Late | Fake::Never) => {
                            let query = request["query"].as_str().unwrap_or_default();
                            asked.lock().unwrap().push(query.to_owned());
                            if matches!(kind, Fake::Never) {
                                std::thread::sleep(Duration::from_secs(60));
                                return;
                            }
                            std::thread::sleep(Duration::from_millis(400));
                            serde_json::json!({"kind":"matches","matches":[]})
                        }
                        _ => unknown,
                    };
                    if writeln!(stream, "{answer}").is_err() {
                        return;
                    }
                }
            });
        }
    });
    (socket, queries)
}

fn fake_tab(socket: &PathBuf) -> (Arc<DaemonClient>, DaemonSessionTransport) {
    let client = Arc::new(DaemonClient::connect(socket).expect("connect"));
    let tab = DaemonSessionTransport::new(Arc::clone(&client), 0);
    (client, tab)
}

#[test]
fn a_rustermd_that_does_not_know_the_requests_finds_nothing_and_goes_on() {
    let (socket, _) = fake("old", Fake::Old);
    let (client, tab) = fake_tab(&socket);
    for _ in 0..3 {
        assert!(found(&tab, "needle").is_empty());
    }
    let at = Position { line: 0, column: 0 };
    let gone = SearchMatch { start: at, end: at };
    assert_eq!(tab.scroll_to_match("needle", gone), None);
    assert!(!tab.clear_scrollback());
    client
        .acknowledge_status(0)
        .expect("the connection is kept");
    let _ = std::fs::remove_file(socket);
}

#[test]
fn a_search_is_not_waited_for_and_a_newer_query_replaces_an_older_one() {
    let (socket, queries) = fake("late", Fake::Late);
    let (client, tab) = fake_tab(&socket);
    let start = Instant::now();
    let first = search(&tab, "a");
    until("the first query is on its way", || {
        !queries.lock().unwrap().is_empty()
    });
    let replaced = search(&tab, "ab");
    let last = search(&tab, "abc");
    client.acknowledge_status(0).expect("other requests go on");
    assert!(
        start.elapsed() < Duration::from_millis(300),
        "{:?}",
        start.elapsed()
    );
    first.recv_timeout(PATIENCE).expect("first answer");
    last.recv_timeout(PATIENCE).expect("last answer");
    assert!(
        replaced.recv().is_err(),
        "the replaced query gets no answer"
    );
    assert_eq!(*queries.lock().unwrap(), ["a", "abc"]);
    let _ = std::fs::remove_file(socket);
}

#[test]
fn a_search_that_is_never_answered_ends_as_a_failure() {
    let (socket, _) = fake("never", Fake::Never);
    let (client, tab) = fake_tab(&socket);
    let start = Instant::now();
    let answer = search(&tab, "a");
    assert!(
        start.elapsed() < Duration::from_millis(300),
        "{:?}",
        start.elapsed()
    );
    client.acknowledge_status(0).expect("other requests go on");
    assert_eq!(
        answer
            .recv_timeout(Duration::from_secs(20))
            .expect("an end"),
        None,
        "a failure is not an empty result"
    );
    let _ = std::fs::remove_file(socket);
}

/// The view stays on its lines, and `rustermd` answers for this tab and others.
#[test]
fn a_tab_that_is_scrolled_up_stays_while_a_part_of_the_screen_scrolls() {
    let socket = PathBuf::from(format!("/tmp/hg-fc-{}-part.sock", std::process::id()));
    let server = DaemonServer::start(&socket).expect("daemon");
    let client = DaemonClient::connect(&socket).expect("connect");
    let open = |script: &str| {
        let options = sh(script).size(40, 10);
        let request = SpawnSessionRequest::from_options("w".into(), options, false);
        client.spawn_session(request).expect("spawn").id
    };
    let until = |id, title: &str| {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let screen = client.snapshot(id).expect("a screen");
            if screen.title.as_deref() == Some(title) {
                return screen;
            }
            assert!(Instant::now() < deadline, "{title}:\n{}", screen.text());
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    // A file says when to go on: a key would move the view itself.
    let go_on = socket.with_extension("go-on");
    let _ = std::fs::remove_file(&go_on);
    let id = open(&format!(
        "i=1; while [ $i -le 15 ]; do echo line$i; i=$((i+1)); done; \
         printf '\\033]0;ready\\007'; until [ -e {} ]; do sleep 0.02; done; \
         printf '\\033[3;8r\\033[8;1H'; \
         i=1; while [ $i -le 2000 ]; do echo part$i; i=$((i+1)); done; \
         printf '\\033]0;done\\007'; read x",
        go_on.display()
    ));
    until(id, "ready");
    client.scroll(id, 2).expect("scroll");
    let before = client.snapshot(id).expect("before");
    assert_eq!((before.history, before.scroll_offset), (6, 2));
    std::fs::write(&go_on, "").unwrap();
    let after = until(id, "done");
    let _ = std::fs::remove_file(&go_on);
    assert_eq!((after.history, after.scroll_offset), (6, 2));
    assert_eq!(after.row_text(0), before.row_text(0));
    assert_eq!(after.row_text(1), before.row_text(1));
    let other = open("printf '\\033]0;other\\007'; read x");
    until(other, "other");
    server.shutdown();
    server.join();
}
