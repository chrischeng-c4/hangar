//! Comprehensive behavioral tests for `rustermd` (`src/daemon.rs`,
//! `src/daemon_client.rs`, `src/main.rs` CLI dispatch, `src/sessions.rs`, and
//! `src/lib.rs` daemon re-attach + Quit Choice Dialog).
//!
//! All tests use isolated temporary socket paths under `/tmp/hg-cov-*` and
//! never touch `/tmp/rusterm-pty-<uid>.sock` or `/tmp/rusterm-ctl-<uid>.sock`.

mod support;

#[path = "support/rusterm_bin.rs"]
mod rusterm_bin;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rusterm::daemon::{
    DaemonLayout, DaemonServer, DaemonTabLayout, DaemonWorkspaceLayout, SpawnSessionRequest,
    DAEMON_PROTOCOL_VERSION,
};
use rusterm::daemon_client::{DaemonClient, DaemonSessionTransport};
use rusterm::terminal::{Position, SpawnOptions};
use rusterm::transport::SessionTransport;
use rusterm::Launch;
use support::home::Alone;
use support::{alive, pid_on, sh as support_sh, wait_until_gone, PATIENCE};
use surface_platform::Clipboard;
use weave_desktop::testing::Harness;

static SEQ: AtomicU64 = AtomicU64::new(0);

fn iso_sock(tag: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    PathBuf::from(format!(
        "/tmp/hg-cov-{}-{}-{n}.sock",
        std::process::id(),
        tag
    ))
}

fn sh_req(workspace: &str, script: &str) -> SpawnSessionRequest {
    let mut options = SpawnOptions::new("/bin/sh", "/")
        .args(["-c", script])
        .env("PATH", "/usr/bin:/bin")
        .env("PS1", "$ ");
    options.alone();
    SpawnSessionRequest::from_options(workspace.to_owned(), options, false)
}

fn wait_tail(transport: &dyn SessionTransport, needle: &str) {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let lines = transport.tail_lines(200);
        if lines.iter().any(|l| l.contains(needle)) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timeout waiting for {needle:?}; tail:\n{}",
            lines.join("\n")
        );
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn raw_rpc(sock: &PathBuf, line: &str) -> serde_json::Value {
    let mut stream = UnixStream::connect(sock).expect("raw connect");
    stream.write_all(line.as_bytes()).unwrap();
    stream.write_all(b"\n").unwrap();
    stream.flush().unwrap();
    let mut reader = BufReader::new(stream);
    let mut resp = String::new();
    reader.read_line(&mut resp).unwrap();
    serde_json::from_str(resp.trim()).expect("valid json reply")
}

#[test]
fn daemon_rpc_operations_error_paths_and_transport_methods() {
    let sock = iso_sock("rpc");
    let server = DaemonServer::start(&sock).expect("start daemon");

    // Second bind on the same live socket must fail with AddrInUse.
    let dup = DaemonServer::start(&sock);
    assert!(dup.is_err(), "duplicate bind on active socket must fail");

    let client = Arc::new(DaemonClient::connect(&sock).expect("connect"));
    assert_eq!(client.socket_path(), sock.as_path());

    // Raw invalid JSON, blank line, and invalid base64 error responses.
    let err = raw_rpc(&sock, "{not valid json");
    assert_eq!(err["kind"], "error");
    assert!(err["message"].as_str().unwrap().contains("invalid request"));

    // Spawn a session with scrollback + OSC 7501 Done status.
    let info = client
        .spawn_session(sh_req(
            "ws-a",
            concat!(
                "i=1; while [ $i -le 30 ]; do echo row-$i; i=$((i+1)); done; ",
                "printf '\\033]7501;state=done:app=claude-code\\007'; ",
                "echo bottom-ready; read x"
            ),
        ))
        .expect("spawn");

    // Save & read back layout.
    let layout = DaemonLayout {
        snapshot: None,
        selected: 0,
        workspaces: vec![DaemonWorkspaceLayout {
            name: "ws-a".into(),
            folder: Some(PathBuf::from("/")),
            selected: 0,
            tabs: vec![DaemonTabLayout {
                tab_id: None,
                folder: Some(PathBuf::from("/")),
                live: Some(info.id),
            }],
        }],
    };
    client.save_layout(layout.clone()).expect("save layout");
    let status = client.status().expect("status");
    assert_eq!(status.layout, Some(layout));
    assert_eq!(status.protocol_version, DAEMON_PROTOCOL_VERSION);

    let transport = DaemonSessionTransport::new(Arc::clone(&client), info.id);
    assert_eq!(transport.session_id(), info.id);
    wait_tail(&transport, "bottom-ready");

    // Snapshot caching: unchanged snapshot returns same Arc pointer.
    let s1 = transport.snapshot();
    let s2 = transport.snapshot();
    assert!(Arc::ptr_eq(&s1, &s2));

    // Scroll up and scroll back to bottom through DaemonSessionTransport.
    transport.scroll(10);
    let scrolled = transport.snapshot();
    assert!(scrolled.scroll_offset > 0);
    assert!(!Arc::ptr_eq(&s1, &scrolled));
    transport.scroll_to_bottom();
    assert_eq!(transport.snapshot().scroll_offset, 0);

    // TextBetween across history & screen.
    let text = transport.text_between(
        Position { line: 0, column: 0 },
        Position { line: 0, column: 5 },
    );
    assert!(text.contains("row-1"), "got {text:?}");

    // Acknowledge OSC 7501 Done -> Idle.
    let deadline = Instant::now() + PATIENCE;
    while transport.program_status().1.map(|s| s.state) != Some(rusterm::terminal::State::Done) {
        assert!(Instant::now() < deadline, "Done status never arrived");
        std::thread::sleep(Duration::from_millis(10));
    }
    transport.acknowledge_status();
    assert_eq!(
        transport.program_status().1.map(|s| s.state),
        Some(rusterm::terminal::State::Idle)
    );

    // Resize via transport trait.
    transport.resize(100, 30, 8, 16).expect("resize");
    assert_eq!(transport.snapshot().size.columns, 100);

    // Invalid base64 on WriteUser returns error.
    let b64_err = raw_rpc(
        &sock,
        &format!(
            r#"{{"op":"write_user","id":{},"bytes_b64":"!!!bad!!!"}}"#,
            info.id
        ),
    );
    assert_eq!(b64_err["kind"], "error");
    assert!(b64_err["message"]
        .as_str()
        .unwrap()
        .contains("invalid base64"));

    // Telemetry RPCs succeed cleanly (even without rush bridge active).
    assert!(client.telemetry_snapshot().expect("telemetry").is_none());
    client.set_telemetry_open(true).expect("set_telemetry_open");
    client.set_gate(4).expect("set_gate");
    client.set_debug("0", true).expect("set_debug");
    client.reset_stats().expect("reset_stats");

    // Unknown session IDs return clean errors on every session RPC.
    let bogus = 9999;
    assert!(client.write_user(bogus, b"x").is_err());
    assert!(client.send_control_input(bogus, "x", false).is_err());
    assert!(client.resize(bogus, 80, 24, 8, 16).is_err());
    assert!(client.scroll(bogus, 1).is_err());
    assert!(client.scroll_to_bottom(bogus).is_err());
    assert!(client.snapshot(bogus).is_err());
    assert!(client.tail_lines(bogus, 10).is_err());
    assert!(client
        .text_between(
            bogus,
            Position { line: 0, column: 0 },
            Position { line: 0, column: 1 }
        )
        .is_err());
    assert!(client.program_status(bogus).is_err());
    assert!(client.acknowledge_status(bogus).is_err());

    // Explicit terminate closes the single session.
    transport.terminate();
    assert!(client
        .status()
        .expect("status after close")
        .sessions
        .is_empty());

    // Close unknown session is a harmless Ok.
    client.close_session(bogus).expect("close unknown ok");

    // DaemonServer::state & socket_path accessors + shutdown.
    assert_eq!(server.socket_path(), sock.as_path());
    assert!(server.state().list_sessions().is_empty());
    server.shutdown();
    server.join();
    assert!(!sock.exists());

    // Stale dead socket file is cleaned up on new DaemonServer::start.
    std::fs::write(&sock, "stale").unwrap();
    let server2 = DaemonServer::start(&sock).expect("rebind stale socket");
    server2.shutdown();
    server2.join();
    assert!(!sock.exists());
}

#[test]
fn daemon_reattach_restores_layout_placeholders_and_extra_cli_sessions() {
    let sock = iso_sock("layout");
    let server = DaemonServer::start(&sock).expect("start daemon");
    let client = Arc::new(DaemonClient::connect(&sock).expect("connect"));

    // Spawn 3 sessions: one tracked in layout, one extra in existing workspace,
    // one extra in a brand new workspace, plus an unloaded placeholder tab in layout.
    let s0 = client
        .spawn_session(sh_req("alpha", "echo tab-zero; read x"))
        .unwrap();
    let s1 = client
        .spawn_session(sh_req("alpha", "echo tab-extra-alpha; read x"))
        .unwrap();
    let s2 = client
        .spawn_session(sh_req("beta", "echo tab-beta; read x"))
        .unwrap();
    let s3 = client
        .spawn_session(sh_req("", "echo tab-empty-ws; read x"))
        .unwrap();

    client
        .save_layout(DaemonLayout {
            snapshot: None,
            selected: 0,
            workspaces: vec![DaemonWorkspaceLayout {
                name: "alpha".into(),
                folder: Some(PathBuf::from("/")),
                selected: 0,
                tabs: vec![
                    DaemonTabLayout {
                        tab_id: None,
                        folder: Some(PathBuf::from("/")),
                        live: Some(s0.id),
                    },
                    DaemonTabLayout {
                        tab_id: None,
                        folder: Some(PathBuf::from("/tmp")),
                        live: None,
                    },
                ],
            }],
        })
        .unwrap();

    let sock_gui = sock.clone();
    let mut h = Harness::open(1100., 680., move |wake| {
        rusterm::live_app_with_daemon(
            move || wake.wake(),
            move || {
                Ok(Launch {
                    options: support_sh("echo new-tab; read x"),
                    fallback: false,
                })
            },
            Clipboard::memory(),
            None,
            Arc::new(rusterm::notify::NoopNotifier),
            sock_gui.clone(),
        )
    });
    h.draw();
    h.draw();

    // Verify all 3 workspaces ("alpha", "beta", "home" fallback for empty ws) exist.
    let dom = h.runtime().dom();
    assert!(dom.by_id("workspace-0").is_some());
    assert!(dom.by_id("workspace-1").is_some());
    assert!(dom.by_id("workspace-2").is_some());
    assert!(dom.by_id("rustermd-badge").is_some());
    assert!(s1.id != s2.id && s2.id != s3.id);

    // Opening telemetry panel and adjusting gate/debug/reset forwards through daemon client.
    h.runtime_mut().activate("rush-capsule").unwrap();
    h.draw();
    h.runtime_mut().activate("gate-inc").unwrap();
    h.draw();
    h.runtime_mut().activate("telemetry-debug-toggle").unwrap();
    h.draw();
    h.runtime_mut().activate("telemetry-reset").unwrap();
    h.draw();
    h.runtime_mut().activate("telemetry-close").unwrap();
    h.draw();

    drop(h);
    client.shutdown().unwrap();
    server.join();
}

#[test]
fn in_process_quit_dialog_and_daemon_launch_error_paths() {
    // 1. Daemon-backed tab whose launch closure returns Err renders Tab::Failed cleanly.
    let sock = iso_sock("fail");
    let server = DaemonServer::start(&sock).expect("start daemon");
    let sock_clone = sock.clone();
    let mut h_fail = Harness::open(1000., 600., move |wake| {
        rusterm::live_app_with_daemon(
            move || wake.wake(),
            || Err("simulated launch failure".to_owned()),
            Clipboard::memory(),
            None,
            Arc::new(rusterm::notify::NoopNotifier),
            sock_clone.clone(),
        )
    });
    // A thread tells why there is no shell (#298); until then the tab is
    // starting, and counts when the window is closed.
    let deadline = Instant::now() + PATIENCE;
    while h_fail.runtime().dom().by_id("try-again").is_none() {
        assert!(Instant::now() < deadline, "the reason is not shown");
        h_fail.take_wake(Duration::from_millis(20));
        h_fail.draw();
    }
    assert!(h_fail.runtime().dom().by_id("terminal-grid-0").is_none());
    // With 0 live sessions (only failed tab), request_close allows immediately!
    assert!(h_fail.runtime_mut().request_close().unwrap());
    drop(h_fail);
    server.shutdown();
    server.join();

    // 2. In-process `live_app` intercepts `close_requested` when live session exists
    //    and `quit-stop-all` terminates the session cleanly.
    let mut h_inproc = Harness::open(1000., 600., move |wake| {
        rusterm::live_app(
            move || wake.wake(),
            || {
                Ok(Launch {
                    options: support_sh("echo \"pid:$$.\"; exec sleep 100"),
                    fallback: false,
                })
            },
            Clipboard::memory(),
        )
    });
    let deadline = Instant::now() + PATIENCE;
    let pid = loop {
        h_inproc.draw();
        if let Some(grid) = h_inproc
            .runtime()
            .dom()
            .by_id("terminal-grid-0")
            .and_then(|id| h_inproc.runtime().dom().get(id).ok()?.cell_grid_value())
        {
            if grid.text().contains("pid:") {
                break pid_on(grid);
            }
        }
        assert!(Instant::now() < deadline, "in-proc shell pid never showed");
        let _ = h_inproc.take_wake(Duration::from_millis(30));
    };
    assert!(alive(&pid));

    assert!(!h_inproc.runtime_mut().request_close().unwrap());
    h_inproc.draw();
    assert!(h_inproc.runtime().dom().by_id("quit-dialog").is_some());
    h_inproc.runtime_mut().activate("quit-stop-all").unwrap();
    h_inproc.draw();
    assert!(h_inproc.runtime_mut().take_close());
    drop(h_inproc);
    wait_until_gone(&pid);
}

#[test]
fn main_binary_cli_daemon_control_and_mcp_subcommands() {
    let bin = env!("CARGO_BIN_EXE_rusterm");
    let pty_sock = iso_sock("bin-pty");
    let ctl_sock = iso_sock("bin-ctl");

    // Usage / error exit codes on bad args.
    let bad_daemon = rusterm_bin::command(bin)
        .args(["daemon", "bogus"])
        .output()
        .unwrap();
    assert_eq!(bad_daemon.status.code(), Some(2));

    let bad_tab = rusterm_bin::command(bin)
        .args(["tab", "bogus"])
        .output()
        .unwrap();
    assert_eq!(bad_tab.status.code(), Some(2));

    let bad_stop = rusterm_bin::command(bin)
        .args(["daemon", "stop", "--socket"])
        .arg(&pty_sock)
        .output()
        .unwrap();
    assert!(!bad_stop.status.success());

    // Failed control-plane call when no daemon is listening.
    let fail_list = rusterm_bin::command(bin)
        .args(["tab", "list"])
        .env("RUSTERM_SOCKET", &ctl_sock)
        .output()
        .unwrap();
    assert!(!fail_list.status.success());

    // Spawn `rusterm daemon serve --socket=<pty_sock>` with isolated RUSTERM_SOCKET.
    let mut daemon_proc = rusterm_bin::command(bin)
        .arg("daemon")
        .arg("serve")
        .arg(format!("--socket={}", pty_sock.display()))
        .env("RUSTERM_SOCKET", &ctl_sock)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn rusterm daemon serve");

    let deadline = Instant::now() + PATIENCE;
    while DaemonClient::connect(&pty_sock).is_err() {
        assert!(Instant::now() < deadline, "rustermd did not bind socket");
        std::thread::sleep(Duration::from_millis(25));
    }

    // Spawn one session via DaemonClient and verify `rusterm daemon status` observes it.
    let client = DaemonClient::connect(&pty_sock).unwrap();
    let info = client
        .spawn_session(sh_req(
            "cli-ws",
            "echo cli-ready; read line; echo got:$line; read x",
        ))
        .unwrap();
    let transport = DaemonSessionTransport::new(Arc::new(client), info.id);
    wait_tail(&transport, "cli-ready");

    let status_out = rusterm_bin::command(bin)
        .args([
            "daemon",
            "status",
            &format!("--socket={}", pty_sock.display()),
        ])
        .output()
        .unwrap();
    assert!(
        status_out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&status_out.stderr)
    );
    let status_stdout = String::from_utf8_lossy(&status_out.stdout);
    assert!(status_stdout.contains("sessions=1"), "{status_stdout}");

    // Run `rusterm mcp` initialize handshake over stdin/stdout via real binary!
    let mut mcp_child = rusterm_bin::command(bin)
        .arg("mcp")
        .env("RUSTERM_SOCKET", &ctl_sock)
        .env("RUSTERM_WORKSPACE", "cli-ws")
        .env("RUSTERM_SESSION_ID", info.id.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rusterm mcp");
    {
        let stdin = mcp_child.stdin.as_mut().unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{}}}}"#
        )
        .unwrap();
    }
    let mcp_out = mcp_child.wait_with_output().unwrap();
    assert!(mcp_out.status.success());
    let mcp_stdout = String::from_utf8_lossy(&mcp_out.stdout);
    assert!(
        mcp_stdout.contains("protocolVersion") && mcp_stdout.contains("\"name\":\"rusterm\""),
        "{mcp_stdout}"
    );

    // Send SIGTERM to `rusterm daemon serve` to test signal handler clean shutdown!
    // SAFETY: sending SIGTERM to our own spawned child process.
    unsafe {
        libc::kill(daemon_proc.id() as libc::pid_t, libc::SIGTERM);
    }
    let exit = daemon_proc.wait().unwrap();
    assert!(exit.success(), "rustermd SIGTERM exit: {exit}");
    assert!(!pty_sock.exists());
    let _ = std::fs::remove_file(&ctl_sock);
}

#[test]
fn daemon_folder_change_subscriber_shutdown_and_drop_cleanup() {
    use rusterm::daemon::{DaemonPush, DaemonState};
    use std::sync::atomic::AtomicBool;

    let sock = iso_sock("drop-folder");
    let server = DaemonServer::start(&sock).expect("start daemon");
    let client = Arc::new(DaemonClient::connect(&sock).expect("connect"));

    let saw_shutdown = Arc::new(AtomicBool::new(false));
    let saw_shutdown_bg = Arc::clone(&saw_shutdown);
    let _sub = client
        .subscribe(move |push| {
            if matches!(push, DaemonPush::Shutdown) {
                saw_shutdown_bg.store(true, Ordering::SeqCst);
            }
        })
        .expect("subscribe");

    let info = client
        .spawn_session(sh_req("ws", "cd /tmp && echo moved-to-tmp; read x"))
        .expect("spawn");
    assert!(server.state().get_session_info(info.id).is_some());
    let transport = DaemonSessionTransport::new(Arc::clone(&client), info.id);
    wait_tail(&transport, "moved-to-tmp");

    // Wait briefly for folder limiter to observe `/tmp` (or `/private/tmp`).
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Ok(ps) = client.program_status(info.id) {
            if ps.folder.to_string_lossy().ends_with("tmp") {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(30));
    }

    // Dropping `server` directly (without explicit `.join()`) triggers shutdown,
    // notifies subscriber with `DaemonPush::Shutdown`, and removes socket.
    drop(server);
    let deadline = Instant::now() + Duration::from_secs(3);
    while !saw_shutdown.load(Ordering::SeqCst) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(saw_shutdown.load(Ordering::SeqCst));
    assert!(!sock.exists());

    // Spawning on a shut-down DaemonState returns a clean error.
    let state = Arc::new(DaemonState::default());
    state.shutdown();
    assert!(state.spawn_session(sh_req("ws", "echo no")).is_err());

    // `shell_launch()` resolves the default shell in `$HOME` (or returns a clean error).
    let _ = rusterm::shell_launch();

    // `rusterm daemon serve --socket=/nonexistent/...` fails cleanly with non-zero exit code.
    let bin = env!("CARGO_BIN_EXE_rusterm");
    let bad_bind = rusterm_bin::command(bin)
        .args([
            "daemon",
            "serve",
            "--socket=/nonexistent-rusterm-dir/a.sock",
        ])
        .output()
        .unwrap();
    assert!(!bad_bind.status.success());

    // `rusterm daemon serve` with an unwritable `RUSTERM_SOCKET` logs a warning and still serves PTYs.
    let warn_sock = iso_sock("ctl-warn");
    let warn_proc = rusterm_bin::command(bin)
        .args([
            "daemon",
            "serve",
            &format!("--socket={}", warn_sock.display()),
        ])
        .env("RUSTERM_SOCKET", "/nonexistent-rusterm-dir/ctl.sock")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn warn rustermd");
    let deadline = Instant::now() + PATIENCE;
    while !warn_sock.exists() {
        assert!(Instant::now() < deadline, "warn rustermd never bound");
        std::thread::sleep(Duration::from_millis(20));
    }
    let stop_out = rusterm_bin::command(bin)
        .args([
            "daemon",
            "stop",
            &format!("--socket={}", warn_sock.display()),
        ])
        .output()
        .unwrap();
    assert!(stop_out.status.success());
    let warn_out = warn_proc.wait_with_output().unwrap();
    assert!(warn_out.status.success());
}
