//! A window whose subscription is not answered (#322): it shows its tabs, and
//! hears what it missed once the answer is there. The stand-in answers
//! everything else.

mod support;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rusterm::daemon::{SpawnSessionRequest, DAEMON_PROTOCOL_VERSION};
use rusterm::daemon_client::DaemonClient;
use rusterm::terminal::SpawnOptions;
use rusterm::Launch;
use support::slow_app::{empty_home, grid, wait, ECHO};
use support::slow_daemon::SlowDaemon;
use support::{sh, PATIENCE};
use surface_platform::Clipboard;
use weave_desktop::testing::Harness;

/// So long that a window that waits for it does not get through, and with an
/// end, so that the test has one too.
const LATE: Duration = Duration::from_secs(8);

/// The shell of each tab here, with nothing of the user's home.
fn shell() -> SpawnOptions {
    sh(ECHO)
        .env("HOME", env!("CARGO_TARGET_TMPDIR"))
        .env("HISTFILE", "/dev/null")
}

fn open(socket: &Path) -> Harness {
    let (path, control) = (socket.to_owned(), socket.with_extension("ctl"));
    Harness::open(1000., 600., move |wake| {
        rusterm::live_app_with_daemon_and_control(
            move || wake.wake(),
            || {
                Ok(Launch {
                    options: shell(),
                    fallback: false,
                })
            },
            Clipboard::memory(),
            None,
            Arc::new(rusterm::notify::NoopNotifier),
            path,
            Some(control),
        )
    })
}

fn until(client: &DaemonClient, want: &str) {
    let end = Instant::now() + PATIENCE;
    while !client.tail_lines(0, 20).unwrap().concat().contains(want) {
        assert!(Instant::now() < end, "no {want}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn the_window_shows_its_tab_before_the_subscription_is_answered() {
    empty_home();
    let daemon = SlowDaemon::start("subscribe");
    let direct = DaemonClient::connect(&daemon.direct).unwrap();
    let tab = SpawnSessionRequest::from_options("w".into(), shell(), false);
    direct.spawn_session(tab).unwrap();
    until(&direct, "ready");
    daemon.hold(&["subscribe"], LATE);

    let mut harness = open(&daemon.socket);
    wait(&mut harness, "the tab", |h| grid(h, 0).contains("ready"));
    wait(&mut harness, "the question", |_| {
        daemon.asked("subscribe", None) > 0
    });
    assert!(
        daemon.last("subscribe").is_none(),
        "the window waited for the answer to its subscription"
    );

    // Nobody tells the window of this.
    direct.write_user(0, b"unheard\r").unwrap();
    until(&direct, "got-unheard");
    daemon.release();
    wait(&mut harness, "what came before the answer", |h| {
        grid(h, 0).contains("got-unheard")
    });
    direct.write_user(0, b"heard\r").unwrap();
    wait(&mut harness, "what came after it", |h| {
        grid(h, 0).contains("got-heard")
    });
}

/// Then no `rustermd` has the tabs, and the window runs its own shells.
#[test]
fn a_rustermd_that_ends_right_after_the_first_greeting_leaves_a_window_with_a_shell() {
    empty_home();
    let socket = PathBuf::from(format!("/tmp/rt-sub-gone-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).unwrap();
    let path = socket.clone();
    let standin = std::thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        let end = Instant::now() + PATIENCE;
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(_) => assert!(Instant::now() < end, "nobody greets"),
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        stream.set_nonblocking(false).unwrap();
        drop(listener);
        std::fs::remove_file(path).unwrap();
        stream.set_read_timeout(Some(PATIENCE)).unwrap();
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line).unwrap();
        let hello = serde_json::json!({"kind": "hello", "daemon_pid": 1, "uptime_secs": 1,
            "protocol_version": DAEMON_PROTOCOL_VERSION, "session_count": 0});
        writeln!(stream, "{hello}").unwrap();
    });
    let mut harness = open(&socket);
    standin.join().unwrap();
    wait(&mut harness, "its own shell", |h| {
        grid(h, 0).contains("ready")
    });
}
