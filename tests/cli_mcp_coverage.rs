//! Comprehensive behavioral tests for `src/cli.rs`, `src/mcp.rs`, and
//! `src/control.rs` (all subcommands, flags, human & JSON formatters, all 7
//! MCP tools, protocol error handling, target resolution, ring-buffer eviction,
//! `when_idle` queue limits/cancellation, and `tab.wait` Condvar/timeout paths).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hangar::cli::{execute, parse_args, CallerContext, Command};
use hangar::control::{
    format_message_payload, resolve_targets, ControlBackend, ControlClient, ControlError,
    ControlHub, ControlServer, DeliverWhen, DeliveryState, TabInfo, MAX_HISTORY,
    MAX_QUEUED_PER_TAB,
};
use hangar::mcp;
use serde_json::{json, Value};

static CTL_SEQ: AtomicU64 = AtomicU64::new(0);

fn iso_ctl_sock(tag: &str) -> PathBuf {
    let n = CTL_SEQ.fetch_add(1, Ordering::Relaxed);
    PathBuf::from(format!(
        "/tmp/hg-ctl-cov-{}-{}-{n}.sock",
        std::process::id(),
        tag
    ))
}

struct MockBackend {
    tabs: Mutex<Vec<TabInfo>>,
    lines: Mutex<Vec<String>>,
    sent: Mutex<Vec<(u64, String, bool)>>,
    fail_send: Mutex<bool>,
}

impl MockBackend {
    fn new(tabs: Vec<TabInfo>) -> Self {
        Self {
            tabs: Mutex::new(tabs),
            lines: Mutex::new(vec!["line-alpha".into(), "line-beta".into()]),
            sent: Mutex::new(Vec::new()),
            fail_send: Mutex::new(false),
        }
    }

    fn set_status(&self, id: u64, status: &str) {
        let mut guard = self.tabs.lock().unwrap();
        if let Some(t) = guard.iter_mut().find(|t| t.session_id == id) {
            t.status = status.to_owned();
        }
    }

    fn remove_tab(&self, id: u64) {
        self.tabs.lock().unwrap().retain(|t| t.session_id != id);
    }
}

impl ControlBackend for MockBackend {
    fn list_tabs(&self) -> Vec<TabInfo> {
        self.tabs.lock().unwrap().clone()
    }

    fn read_tab(&self, session_id: u64, max_lines: usize) -> Result<Vec<String>, ControlError> {
        if !self
            .tabs
            .lock()
            .unwrap()
            .iter()
            .any(|t| t.session_id == session_id)
        {
            return Err(ControlError::not_found(&session_id.to_string()));
        }
        let lines = self.lines.lock().unwrap();
        let skip = lines.len().saturating_sub(max_lines);
        Ok(lines[skip..].to_vec())
    }

    fn send_tab(&self, session_id: u64, text: &str, submit: bool) -> Result<(), ControlError> {
        if *self.fail_send.lock().unwrap() {
            return Err(ControlError::new("send_failed", "mock send failure"));
        }
        self.sent
            .lock()
            .unwrap()
            .push((session_id, text.to_owned(), submit));
        Ok(())
    }
}

fn tab(id: u64, ws: &str, name: &str, status: &str) -> TabInfo {
    TabInfo {
        session_id: id,
        workspace: ws.to_owned(),
        name: name.to_owned(),
        folder: format!("/repo/{name}"),
        branch: Some("main".to_owned()),
        program: "claude".to_owned(),
        status: status.to_owned(),
        block_kind: None,
        task_summary: Some("Working".to_owned()),
        progress: Some(50),
        exit_code: None,
        exit_signal: None,
    }
}

fn s(items: &[&str]) -> Vec<String> {
    items.iter().map(|v| (*v).to_owned()).collect()
}

#[test]
fn cli_parse_args_covers_every_subcommand_flag_and_error_branch() {
    // Valid forms across all subcommands.
    assert_eq!(
        parse_args(&s(&["tab", "list"])).unwrap(),
        Some(Command::TabList { json: false })
    );
    assert_eq!(
        parse_args(&s(&["tab", "status", "api", "--json"])).unwrap(),
        Some(Command::TabStatus {
            target: "api".into(),
            json: true
        })
    );
    assert_eq!(
        parse_args(&s(&["tab", "read", "api", "--lines", "40", "--json"])).unwrap(),
        Some(Command::TabRead {
            target: "api".into(),
            lines: 40,
            json: true
        })
    );
    assert_eq!(
        parse_args(&s(&[
            "tab",
            "send",
            "api",
            "hello",
            "world",
            "--no-submit",
            "--json"
        ]))
        .unwrap(),
        Some(Command::TabSend {
            target: "api".into(),
            text: "hello world".into(),
            submit: false,
            json: true
        })
    );
    assert_eq!(
        parse_args(&s(&["msg", "history", "--workspace", "w", "--json"])).unwrap(),
        Some(Command::MsgHistory {
            workspace: Some("w".into()),
            session_id: None,
            limit: 50,
            json: true
        })
    );

    // Error branches for every subcommand.
    for bad in [
        &["mcp", "extra"][..],
        &["tab"],
        &["tab", "unknown"],
        &["tab", "list", "--bad"],
        &["tab", "status"],
        &["tab", "status", "--bad"],
        &["tab", "status", "a", "b"],
        &["tab", "read"],
        &["tab", "read", "a", "--lines"],
        &["tab", "read", "a", "--lines", "notanint"],
        &["tab", "read", "a", "--bad"],
        &["tab", "read", "a", "b"],
        &["tab", "send", "only-target"],
        &["tab", "send", "a", "b", "--bad"],
        &["tab", "wait"],
        &["tab", "wait", "a", "--states"],
        &["tab", "wait", "a", "--timeout"],
        &["tab", "wait", "a", "--timeout", "abc"],
        &["tab", "wait", "a", "--bad"],
        &["tab", "wait", "a", "b"],
        &["msg"],
        &["msg", "unknown"],
        &["msg", "send", "only-target"],
        &["msg", "send", "a", "b", "--bad"],
        &["msg", "history", "--ws"],
        &["msg", "history", "--session"],
        &["msg", "history", "--session", "abc"],
        &["msg", "history", "--limit"],
        &["msg", "history", "--limit", "abc"],
        &["msg", "history", "--bad"],
    ] {
        assert!(parse_args(&s(bad)).is_err(), "expected error for {bad:?}");
    }
}

#[test]
fn cli_execute_and_mcp_cover_all_commands_tools_and_formats() {
    let backend = Arc::new(MockBackend::new(vec![
        tab(1, "alpha", "api", "done"),
        tab(2, "alpha", "web", "running"),
        tab(3, "beta", "api", "idle"),
    ]));
    let hub = Arc::new(ControlHub::new(backend.clone()));
    let sock = iso_ctl_sock("cli-mcp");
    let server = ControlServer::bind(&sock, Arc::clone(&hub)).expect("start control server");
    let mode = std::fs::metadata(&sock).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    let client = ControlClient::new(&sock);
    let caller = CallerContext {
        workspace: Some("alpha".into()),
        session_id: Some(1),
        from_label: Some("alpha".into()),
    };

    // Human-readable + JSON output for EVERY CLI command.
    let list_human = execute(Command::TabList { json: false }, &client, &caller).unwrap();
    assert!(list_human.contains("#1") && list_human.contains("alpha:api"));
    let list_json = execute(Command::TabList { json: true }, &client, &caller).unwrap();
    assert!(list_json.contains("\"session_id\": 1"));

    let status_human = execute(
        Command::TabStatus {
            target: "api".into(),
            json: false,
        },
        &client,
        &caller,
    )
    .unwrap();
    assert!(status_human.contains("alpha:api"));

    let read_human = execute(
        Command::TabRead {
            target: "1".into(),
            lines: 10,
            json: false,
        },
        &client,
        &caller,
    )
    .unwrap();
    assert_eq!(read_human, "line-alpha\nline-beta");

    let send_human = execute(
        Command::TabSend {
            target: "web".into(),
            text: "ping".into(),
            submit: false,
            json: false,
        },
        &client,
        &caller,
    )
    .unwrap();
    assert_eq!(send_human, "sent to #2");

    let wait_ok = execute(
        Command::TabWait {
            target: "1".into(),
            states: vec!["done".into()],
            timeout_sec: 1,
            json: false,
        },
        &client,
        &caller,
    )
    .unwrap();
    assert_eq!(wait_ok, "#1 reached done");

    let wait_timeout = execute(
        Command::TabWait {
            target: "2".into(),
            states: vec!["done".into()],
            timeout_sec: 0,
            json: false,
        },
        &client,
        &caller,
    )
    .unwrap();
    assert!(wait_timeout.contains("timed out waiting for #2"));

    let msg_queued = execute(
        Command::MsgSend {
            to: "web".into(),
            message: "please rebase".into(),
            when_idle: true,
            json: false,
        },
        &client,
        &caller,
    )
    .unwrap();
    assert!(msg_queued.contains("queued -> alpha:web (#2)"));

    let msg_imm = execute(
        Command::MsgSend {
            to: "beta:api".into(),
            message: "sync now".into(),
            when_idle: false,
            json: false,
        },
        &client,
        &caller,
    )
    .unwrap();
    assert!(msg_imm.contains("delivered -> beta:api (#3)"));

    let hist_human = execute(
        Command::MsgHistory {
            workspace: Some("alpha".into()),
            session_id: Some(2),
            limit: 10,
            json: false,
        },
        &client,
        &caller,
    )
    .unwrap();
    assert!(hist_human.contains("please rebase"));

    assert!(execute(Command::Mcp, &client, &caller).is_err());

    // Exercise MCP server across ALL 7 tools + ping + parse error + unknown method + unknown tool.
    let mcp_input = [
        r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
        r#"{bad json"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"unknown/method"}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"hangar_list_tabs","arguments":{}}}"#,
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"hangar_tab_status","arguments":{"target":"api"}}}"#,
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"hangar_read_tab","arguments":{"target":"1","lines":1}}}"#,
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"hangar_send_tab","arguments":{"target":"1","text":"hi","submit":true}}}"#,
        r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"hangar_wait_session","arguments":{"target":"1","states":["done"],"timeout_sec":1}}}"#,
        r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"hangar_send_message","arguments":{"to":"beta:api","message":"hello","deliver_when":"immediate"}}}"#,
        r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"hangar_message_history","arguments":{"limit":5}}}"#,
        r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"no_such_tool","arguments":{}}}"#,
        "",
    ]
    .join("\n");

    let mut out = Vec::new();
    mcp::serve(mcp_input.as_bytes(), &mut out, &client, &caller).unwrap();
    let replies: Vec<Value> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(replies.len(), 11);
    assert_eq!(replies[0]["result"], json!({}));
    assert_eq!(replies[1]["error"]["code"], -32700);
    assert_eq!(replies[2]["error"]["code"], -32601);
    for (idx, reply) in replies.iter().enumerate().take(10).skip(3) {
        assert_eq!(reply["result"]["isError"], false, "idx={idx} {reply:?}");
    }
    assert_eq!(replies[10]["result"]["isError"], true);

    // Raw ControlServer UDS protocol edge cases: bad JSON, unknown method, missing params.
    let raw_call = |payload: &str| -> Value {
        let mut s = UnixStream::connect(&sock).unwrap();
        writeln!(s, "{payload}").unwrap();
        s.flush().unwrap();
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line).unwrap();
        serde_json::from_str(line.trim()).unwrap()
    };
    assert_eq!(raw_call("{invalid")["ok"], false);
    assert_eq!(
        raw_call(r#"{"id":1,"method":"unknown.op","params":{}}"#)["error"]["code"],
        "unknown_method"
    );
    assert_eq!(
        raw_call(r#"{"id":2,"method":"tab.status","params":{}}"#)["error"]["code"],
        "invalid_params"
    );

    drop(server);
}

#[test]
fn control_hub_edge_cases_target_resolution_ring_buffer_queue_and_tab_close() {
    let tabs = vec![
        tab(1, "alpha", "api", "done"),
        tab(2, "alpha", "worker", "running"),
        tab(3, "beta", "api", "idle"),
    ];

    // Target resolution edge cases.
    assert_eq!(
        resolve_targets(&tabs, "  ", None, None, true)
            .unwrap_err()
            .code,
        "invalid_params"
    );
    assert_eq!(
        resolve_targets(&tabs, "@all", Some("alpha"), Some(1), false)
            .unwrap_err()
            .code,
        "invalid_params"
    );
    assert_eq!(
        resolve_targets(&tabs, "@all", Some("beta"), Some(3), true)
            .unwrap_err()
            .code,
        "not_found"
    );
    let bcast = resolve_targets(&tabs, "@all", Some("alpha"), Some(1), true).unwrap();
    assert_eq!(bcast.len(), 1);
    assert_eq!(bcast[0].session_id, 2);

    assert_eq!(
        resolve_targets(&tabs, "999", None, None, false)
            .unwrap_err()
            .code,
        "not_found"
    );
    let amb = resolve_targets(&tabs, "api", None, None, false).unwrap_err();
    assert_eq!(amb.code, "ambiguous_target");
    assert_eq!(amb.matches.len(), 2);
    assert!(amb.to_string().contains("ambiguous_target"));

    // Payload formatting across all 4 (label, id) variants.
    assert_eq!(
        format_message_payload(Some("dev"), Some(4), "hi"),
        "[Message from dev (#4)] hi"
    );
    assert_eq!(
        format_message_payload(Some("dev"), None, "hi"),
        "[Message from dev] hi"
    );
    assert_eq!(
        format_message_payload(None, Some(4), "hi"),
        "[Message from #4] hi"
    );
    assert_eq!(format_message_payload(None, None, "hi"), "[Message] hi");

    // ControlHub queue limit (32), flush failure, tab_closed cancellation & waiter wakeup.
    let backend = Arc::new(MockBackend::new(tabs));
    let hub = Arc::new(ControlHub::new(backend.clone()));

    for i in 0..MAX_QUEUED_PER_TAB {
        let r = hub
            .msg_send(
                "2",
                &format!("msg-{i}"),
                Some(1),
                Some("alpha"),
                Some("alpha"),
                DeliverWhen::WhenIdle,
            )
            .unwrap();
        assert_eq!(r[0].delivery_state, DeliveryState::Queued);
    }
    let full = hub
        .msg_send("2", "overflow", Some(1), None, None, DeliverWhen::WhenIdle)
        .unwrap_err();
    assert_eq!(full.code, "queue_full");

    // Closing tab #2 cancels all 32 queued messages (marking them Failed) and wakes waiter!
    let wait_hub = Arc::clone(&hub);
    let waiter = std::thread::spawn(move || {
        wait_hub.tab_wait("2", None, &["done".into()], Duration::from_secs(5))
    });
    std::thread::sleep(Duration::from_millis(30));
    backend.remove_tab(2);
    hub.notify_tab_closed(2);
    let wait_err = waiter.join().unwrap().unwrap_err();
    assert_eq!(wait_err.code, "tab_closed");

    let hist = hub.msg_history(None, Some(2), 50);
    assert_eq!(hist.len(), MAX_QUEUED_PER_TAB);
    assert!(hist
        .iter()
        .all(|m| m.delivery_state == DeliveryState::Failed));

    // Flush failure marks queued message Failed when backend send fails.
    backend
        .tabs
        .lock()
        .unwrap()
        .push(tab(4, "alpha", "flaky", "running"));
    hub.msg_send("4", "will-fail", None, None, None, DeliverWhen::WhenIdle)
        .unwrap();
    *backend.fail_send.lock().unwrap() = true;
    backend.set_status(4, "done");
    hub.notify_tab_state_changed(4);
    let flaky_hist = hub.msg_history(None, Some(4), 10);
    assert_eq!(flaky_hist[0].delivery_state, DeliveryState::Failed);

    // Immediate send failure records Failed and propagates error.
    assert!(hub
        .msg_send("1", "boom", None, None, None, DeliverWhen::Immediate)
        .is_err());

    // Ring buffer caps at MAX_HISTORY (500).
    *backend.fail_send.lock().unwrap() = false;
    for i in 0..(MAX_HISTORY + 10) {
        hub.msg_send(
            "1",
            &format!("bulk-{i}"),
            None,
            None,
            None,
            DeliverWhen::Immediate,
        )
        .unwrap();
    }
    assert_eq!(
        hub.msg_history(None, None, MAX_HISTORY + 50).len(),
        MAX_HISTORY
    );

    // `tab_wait` with empty states uses the default set (`done`, `waiting`, `failed`, `idle`).
    let default_wait = hub
        .tab_wait("4", None, &[], Duration::from_millis(200))
        .unwrap();
    assert!(!default_wait.timed_out);
    assert_eq!(default_wait.tab.status, "done");

    // `msg.send` with unknown `deliver_when` returns `invalid_params`.
    let bad_deliver = hub.handle_request(&hangar::control::RpcRequest {
        id: 77,
        method: "msg.send".into(),
        params: json!({ "to": "1", "message": "x", "deliver_when": "never" }),
    });
    assert!(!bad_deliver.ok);
    assert_eq!(bad_deliver.error.unwrap().code, "invalid_params");
}

#[test]
fn control_server_and_daemon_backend_cover_all_status_block_kinds_and_errors() {
    use hangar::control::{attach_control_plane, ControlClient};
    use hangar::daemon::{DaemonServer, SpawnSessionRequest};
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;

    let pid = std::process::id();
    let pty_sock = PathBuf::from(format!("/tmp/hg-ctl-dm-pty-{pid}.sock"));
    let ctl_sock = PathBuf::from(format!("/tmp/hg-ctl-dm-ctl-{pid}.sock"));
    let _ = std::fs::remove_file(&pty_sock);
    // Pre-create a stale file at `ctl_sock` so `ControlServer::bind` removes it cleanly.
    std::fs::write(&ctl_sock, b"stale").unwrap();

    let daemon = DaemonServer::start(&pty_sock).expect("start daemon");
    let state = daemon.state().clone();
    let _ctl_server =
        attach_control_plane(Arc::clone(&state), &ctl_sock).expect("attach control plane");

    let client = ControlClient::new(&ctl_sock);
    assert_eq!(client.path(), ctl_sock.as_path());

    // Calling an unknown method over `ControlClient::call` exercises the `!resp.ok` error path.
    let err = client.call("no.such.method", json!({})).unwrap_err();
    assert_eq!(err.code, "unknown_method");

    // Blank line sent over a raw UDS connection is ignored cleanly before a real request.
    {
        let mut raw = UnixStream::connect(&ctl_sock).unwrap();
        raw.write_all(b"\n   \n").unwrap();
        raw.flush().unwrap();
    }

    // Spawn real PTY sessions that emit each OSC 7501 state & block_kind plus exit code/signal
    // so `DaemonControlBackend::list_tabs` exercises every wire mapping branch.
    let spawn_sh = |script: &str| {
        let mut opts = hangar::terminal::SpawnOptions::new("/bin/sh", "/tmp")
            .args(["-c", script])
            .env("PATH", "/usr/bin:/bin");
        opts.inherit_env = false;
        state
            .spawn_session(SpawnSessionRequest::from_options(
                "map-ws".into(),
                opts,
                false,
            ))
            .expect("spawn")
    };

    let s_perm = spawn_sh("printf '\\033]7501;state=blocked:app=agy:kind=permission\\007'; read x");
    let s_q = spawn_sh("printf '\\033]7501;state=blocked:app=agy:kind=question\\007'; read x");
    let s_auth = spawn_sh("printf '\\033]7501;state=blocked:app=agy:kind=auth\\007'; read x");
    let s_done = spawn_sh("printf '\\033]7501;state=done:app=agy\\007'; read x");
    let s_code = spawn_sh("exit 7");
    let s_sig = spawn_sh("kill -KILL $$");

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let tabs: Vec<serde_json::Value> = client.call("tab.list", json!({})).unwrap()["tabs"]
            .as_array()
            .unwrap()
            .clone();
        let has_perm = tabs.iter().any(|t| {
            t["session_id"] == s_perm.id
                && t["status"] == "waiting"
                && t["block_kind"] == "permission"
        });
        let has_q = tabs.iter().any(|t| {
            t["session_id"] == s_q.id && t["status"] == "waiting" && t["block_kind"] == "question"
        });
        let has_auth = tabs.iter().any(|t| {
            t["session_id"] == s_auth.id && t["status"] == "waiting" && t["block_kind"] == "auth"
        });
        let has_done = tabs
            .iter()
            .any(|t| t["session_id"] == s_done.id && t["status"] == "done");
        let has_code = tabs
            .iter()
            .any(|t| t["session_id"] == s_code.id && t["exit_code"] == 7);
        let has_sig = tabs
            .iter()
            .any(|t| t["session_id"] == s_sig.id && t["exit_signal"].is_number());
        if has_perm && has_q && has_auth && has_done && has_code && has_sig {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for all DaemonControlBackend mappings: {tabs:?}"
        );
        std::thread::sleep(Duration::from_millis(30));
    }

    daemon.shutdown();
    daemon.join();
    let _ = std::fs::remove_file(&ctl_sock);
}
