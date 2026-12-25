//! The prompt of a tab of `rustermd` (#75): the daemon checks and writes, on a
//! socket of its own. An older daemon is a stub.

#[path = "support/home.rs"]
mod home;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use rusterm::daemon::{DaemonServer, SpawnSessionRequest};
use rusterm::daemon_client::{DaemonClient, DaemonSessionTransport};
use rusterm::terminal::{Prompt, SpawnOptions};
use rusterm::transport::SessionTransport;

const SCRIPT: &str = "stty raw -echo
printf '\\033]133;A\\007$ \\033]133;B\\007\\033[?2004h'
sleep 2; exec cat -u -v";

fn socket(tag: &str) -> PathBuf {
    PathBuf::from(format!("/tmp/hg-sc-{tag}-{}.sock", std::process::id()))
}

#[test]
fn the_daemon_checks_the_prompt_and_types_once() {
    let sock = socket("real");
    let server = DaemonServer::start(&sock).expect("a daemon");
    let client = Arc::new(DaemonClient::connect(&sock).expect("connected"));
    let options = SpawnOptions::new("/bin/sh", "/")
        .args(["-c", SCRIPT])
        .env("PATH", "/usr/bin:/bin");
    let request = SpawnSessionRequest::from_options("w".to_owned(), options, false);
    let id = client.spawn_session(request).expect("a session").id;
    let transport = DaemonSessionTransport::new(Arc::clone(&client), id);

    let deadline = Instant::now() + Duration::from_secs(20);
    while transport.prompt() != Prompt::Ready {
        assert!(Instant::now() < deadline, "{:?}", transport.prompt());
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        transport.type_at_prompt("a\rb").expect("an answer"),
        Prompt::Refused
    );
    let typed = transport.type_at_prompt("hello-once");
    assert_eq!(typed.expect("an answer"), Prompt::Ready);
    let again = transport.type_at_prompt("hello-once");
    assert_eq!(again.expect("an answer"), Prompt::Busy);
    // `cat` starts late and shows an Enter as `^M`. Input keeps its order, so
    // all that was typed is on the screen once `END` is there.
    transport.write_user(b"END").expect("input is taken");
    let deadline = Instant::now() + Duration::from_secs(20);
    let screen = loop {
        let screen = transport.tail_lines(10).join("\n");
        if screen.contains("END") {
            break screen;
        }
        assert!(Instant::now() < deadline, "no END:\n{screen}");
        thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(screen.matches("hello-once").count(), 1, "{screen}");
    server.shutdown();
    server.join();
}

/// A daemon that answers as `respond` says, and counts the lines to type.
fn stub(tag: &str, respond: fn(&str) -> Option<&'static str>) -> (PathBuf, Arc<AtomicUsize>) {
    let sock = socket(tag);
    let _ = std::fs::remove_file(&sock);
    let listener = UnixListener::bind(&sock).expect("a socket");
    let typed = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&typed);
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let count = Arc::clone(&count);
            thread::spawn(move || {
                let mut writer = stream.try_clone().expect("a stream");
                for line in BufReader::new(stream).lines().map_while(Result::ok) {
                    if line.contains("type_at_prompt") {
                        count.fetch_add(1, Ordering::SeqCst);
                    }
                    let Some(answer) = respond(&line) else {
                        return;
                    };
                    let _ = writeln!(writer, "{answer}");
                }
            });
        }
    });
    (sock, typed)
}

const HELLO: &str =
    r#"{"kind":"hello","protocol_version":2,"daemon_pid":1,"uptime_secs":1,"session_count":0}"#;

#[test]
fn an_older_daemon_is_unsupported() {
    let (sock, _) = stub("old", |line| {
        Some(if line.contains("hello") {
            HELLO
        } else {
            r#"{"kind":"error","message":"invalid request: unknown variant"}"#
        })
    });
    let client = DaemonClient::connect(&sock).expect("connected");
    assert_eq!(client.prompt(1).expect("an answer"), Prompt::Unsupported);
    let typed = client.type_at_prompt(1, "claude");
    assert_eq!(typed.expect("an answer"), Prompt::Unsupported);
    let _ = std::fs::remove_file(sock);
}

#[test]
fn a_lost_answer_does_not_send_the_line_again() {
    // It takes the line and closes without an answer.
    let (sock, typed) = stub("lost", |line| line.contains("hello").then_some(HELLO));
    let client = DaemonClient::connect(&sock).expect("connected");
    assert!(client.type_at_prompt(1, "claude").is_err());
    thread::sleep(Duration::from_millis(200));
    assert_eq!(typed.load(Ordering::SeqCst), 1);
    let _ = std::fs::remove_file(sock);
}
