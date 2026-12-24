//! Rusterm talks only to a socket of its own user. Every socket is a temporary
//! one. A test has one user, so the comparisons are called with another uid.

mod support;

use std::os::unix::fs::symlink;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use rusterm::daemon::DaemonServer;
use rusterm::daemon_client::DaemonClient;
use serde_json::json;
use support::sh;
use surface_app::Application;
use weave_desktop::testing::Harness;

#[path = "support/rusterm_bin.rs"]
mod rusterm_bin;

fn temporary(tag: &str) -> PathBuf {
    let path = PathBuf::from(format!("/tmp/hg-pr-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

fn me() -> u32 {
    // SAFETY: `geteuid` has no preconditions.
    unsafe { libc::geteuid() }
}

#[test]
fn a_path_of_another_user_is_refused() {
    let socket = temporary("owner.sock");
    let _listener = UnixListener::bind(&socket).unwrap();
    rusterm::peer::check_path(&socket, me()).unwrap();
    let error = rusterm::peer::check_path(&socket, me() + 1).unwrap_err();
    assert!(
        error.to_string().contains("belongs to another user"),
        "{error}"
    );
    let _ = std::fs::remove_file(&socket);
}

#[test]
fn a_symbolic_link_and_a_file_are_refused() {
    let socket = temporary("real.sock");
    let link = temporary("link.sock");
    let file = temporary("plain.sock");
    let _listener = UnixListener::bind(&socket).unwrap();
    symlink(&socket, &link).unwrap();
    std::fs::write(&file, "").unwrap();
    let error = rusterm::peer::check_path(&link, me()).unwrap_err();
    assert!(error.to_string().contains("is a symbolic link"), "{error}");
    let error = rusterm::peer::check_path(&file, me()).unwrap_err();
    assert!(error.to_string().contains("is not a socket"), "{error}");
    for path in [socket, link, file] {
        let _ = std::fs::remove_file(path);
    }
}

#[test]
fn a_peer_of_another_user_is_refused() {
    let (near, _far) = UnixStream::pair().unwrap();
    rusterm::peer::check_peer(&near, Path::new("x"), me()).unwrap();
    let error = rusterm::peer::check_peer(&near, Path::new("x"), me() + 1).unwrap_err();
    assert!(
        error.to_string().contains("runs as another user"),
        "{error}"
    );
}

#[test]
fn no_client_follows_a_link_to_a_rustermd() {
    let socket = temporary("daemon.sock");
    let link = temporary("daemon-link.sock");
    let server = DaemonServer::start(&socket).unwrap();
    symlink(&socket, &link).unwrap();
    assert!(
        DaemonClient::connect(&link).is_err(),
        "the window and the CLI"
    );
    assert!(
        DaemonClient::connect_any_version(&link).is_err(),
        "daemon stop"
    );
    server.shutdown();
    let _ = std::fs::remove_file(&link);
}

#[test]
fn no_request_is_sent_over_a_link_to_a_control_socket() {
    let socket = temporary("ctl.sock");
    let link = temporary("ctl-link.sock");
    let seen = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&seen);
    let _server = rusterm::control::ControlServer::start(socket.clone(), move |envelope| {
        count.fetch_add(1, Ordering::SeqCst);
        let _ = envelope.reply.send(rusterm::control::ControlResponse::ok(
            envelope.request.id.clone(),
            json!(true),
        ));
    })
    .unwrap();
    symlink(&socket, &link).unwrap();
    assert!(rusterm::control::send_request(&link, "ping", json!({})).is_err());
    assert!(rusterm::cli::send_request(&link, "ping", json!({})).is_err());
    assert_eq!(seen.load(Ordering::SeqCst), 0);
    let _ = std::fs::remove_file(&link);
}

/// The window must show that it could not connect, and start no shell of its
/// own beside tabs that may still run.
fn refuses(path: PathBuf) {
    let launched = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&launched);
    let mut harness = Harness::open(1000., 600., move |wake| {
        rusterm::live_app_auto_daemon(
            move || wake.wake(),
            move || {
                count.fetch_add(1, Ordering::SeqCst);
                Ok(rusterm::Launch {
                    options: sh("read line"),
                    fallback: false,
                })
            },
            surface_platform::Clipboard::memory(),
            None,
            Arc::new(rusterm::notify::NoopNotifier),
            path.clone(),
        )
    });
    harness.draw();
    let dom = harness.runtime().dom();
    let mut stack = vec![dom.by_id("window").expect("window node")];
    let mut shown = String::new();
    while let Some(node) = stack.pop() {
        shown.push_str(dom.get(node).unwrap().name());
        shown.push('\n');
        stack.extend(dom.children(node));
    }
    assert!(shown.contains("Rusterm cannot reach rustermd"), "{shown}");
    assert!(shown.contains("Not connected: "), "{shown}");
    assert!(
        shown.contains(
            "Something else uses the address of the service that runs your tabs (rustermd), \
             so Rusterm did not connect."
        ),
        "{shown}"
    );
    assert!(shown.contains("Nothing was started or stopped."), "{shown}");
    assert!(!shown.contains("does not answer"), "{shown}");
    assert_eq!(
        harness.runtime().app().title(),
        "Rusterm · cannot reach rustermd"
    );
    assert_eq!(
        launched.load(Ordering::SeqCst),
        0,
        "a local shell was started"
    );
}

#[test]
fn the_window_does_not_fall_back_when_the_socket_is_a_link() {
    let socket = temporary("window.sock");
    let link = temporary("window-link.sock");
    let server = DaemonServer::start(&socket).unwrap();
    symlink(&socket, &link).unwrap();
    refuses(link.clone());
    server.shutdown();
    let _ = std::fs::remove_file(&link);
}

#[test]
fn the_window_does_not_fall_back_when_the_socket_path_is_a_file() {
    let file = temporary("window-file.sock");
    std::fs::write(&file, "").unwrap();
    refuses(file.clone());
    assert!(file.exists(), "the file is left alone");
    let _ = std::fs::remove_file(&file);
}

#[test]
fn rustermd_does_not_replace_a_link_at_its_socket_path() {
    let file = temporary("serve-file.sock");
    let link = temporary("serve-link.sock");
    std::fs::write(&file, "keep").unwrap();
    symlink(&file, &link).unwrap();
    assert!(DaemonServer::start(&link).is_err());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "keep");
    assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
    for path in [file, link] {
        let _ = std::fs::remove_file(path);
    }
}

#[test]
fn the_window_says_how_long_it_waited_for_a_silent_rustermd() {
    let socket = temporary("silent.sock");
    // It takes connections, up to the backlog, and answers none.
    let _listener = UnixListener::bind(&socket).unwrap();
    let path = socket.clone();
    let harness = Harness::open(1000., 600., move |wake| {
        rusterm::live_app_auto_daemon(
            move || wake.wake(),
            || Err("no shell starts here".to_owned()),
            surface_platform::Clipboard::memory(),
            None,
            Arc::new(rusterm::notify::NoopNotifier),
            path.clone(),
        )
    });
    let dom = harness.runtime().dom();
    let mut stack = vec![dom.by_id("window").expect("window node")];
    let mut shown = String::new();
    while let Some(node) = stack.pop() {
        shown.push_str(dom.get(node).unwrap().name());
        shown.push('\n');
        stack.extend(dom.children(node));
    }
    assert!(
        shown.contains("rustermd did not answer within 10 seconds."),
        "{shown}"
    );
    assert!(!shown.contains("os error"), "{shown}");
    assert_eq!(
        harness.runtime().app().title(),
        "Rusterm · rustermd does not answer"
    );
    let _ = std::fs::remove_file(&socket);
}

/// `daemon status` and `daemon stop` name the reason. The socket is always
/// given, so that no run can reach the rustermd of the user.
#[test]
fn the_daemon_commands_say_why_they_do_not_connect() {
    let socket = temporary("cli.sock");
    let link = temporary("cli-link.sock");
    let server = DaemonServer::start(&socket).unwrap();
    symlink(&socket, &link).unwrap();
    for command in ["status", "stop"] {
        let output = rusterm_bin::command(env!("CARGO_BIN_EXE_rusterm"))
            .args(["daemon", command, "--socket"])
            .arg(&link)
            .env("RUSTERM_PTY_SOCKET", &link)
            .output()
            .unwrap();
        assert!(!output.status.success(), "{command}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr).trim_end(),
            format!("Not connected: {} is a symbolic link.", link.display()),
            "{command}"
        );
    }
    assert!(DaemonClient::connect(&socket).is_ok(), "it was not stopped");
    server.shutdown();
    let _ = std::fs::remove_file(&link);
}
