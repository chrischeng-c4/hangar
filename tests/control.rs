//! End-to-end Control Plane Unix domain socket tests (`#34`).

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use hangar::control::{
    ControlBackend, ControlClient, ControlError, ControlHub, ControlServer, TabInfo,
};
use serde_json::json;

struct MockBackend {
    tabs: Mutex<Vec<TabInfo>>,
    sent: Mutex<Vec<(u64, String, bool)>>,
}

impl MockBackend {
    fn new(tabs: Vec<TabInfo>) -> Self {
        Self {
            tabs: Mutex::new(tabs),
            sent: Mutex::new(Vec::new()),
        }
    }
}

impl ControlBackend for MockBackend {
    fn list_tabs(&self) -> Vec<TabInfo> {
        self.tabs.lock().unwrap().clone()
    }

    fn read_tab(&self, session_id: u64, max_lines: usize) -> Result<Vec<String>, ControlError> {
        let all = vec![
            format!("session #{session_id} line 1"),
            format!("session #{session_id} line 2"),
            format!("session #{session_id} line 3"),
        ];
        let skip = all.len().saturating_sub(max_lines);
        Ok(all.into_iter().skip(skip).collect())
    }

    fn send_tab(&self, session_id: u64, text: &str, submit: bool) -> Result<(), ControlError> {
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
        workspace: ws.into(),
        name: name.into(),
        folder: format!("~/{ws}/{name}"),
        branch: Some("main".into()),
        program: "claude".into(),
        status: status.into(),
        block_kind: None,
        task_summary: None,
        progress: None,
        exit_code: None,
        exit_signal: None,
    }
}

fn temp_sock(label: &str) -> PathBuf {
    PathBuf::from(format!(
        "/tmp/hangar-ctl-test-{label}-{}.sock",
        std::process::id()
    ))
}

#[test]
fn uds_socket_is_0600_and_handles_messaging_waiting_and_when_idle() {
    let backend = Arc::new(MockBackend::new(vec![
        tab(19, "devops", "console", "idle"),
        tab(20, "devops", "ui-platform", "running"),
        tab(34, "test-platform", "qa-34", "done"),
    ]));
    let hub = Arc::new(ControlHub::new(backend.clone()));
    let sock = temp_sock("e2e");
    let server = ControlServer::bind(&sock, Arc::clone(&hub)).unwrap();

    // Verify 0600 permissions on the control socket.
    let mode = std::fs::metadata(server.path())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "control socket must be 0600");

    let client = ControlClient::new(&sock);

    // 1. Same-workspace when_idle message queues while target is running.
    let resp = client
        .call(
            "msg.send",
            json!({
                "to": "ui-platform",
                "message": "deploy check",
                "from_session_id": 19,
                "from_label": "devops:console",
                "caller_workspace": "devops",
                "deliver_when": "when_idle",
            }),
        )
        .unwrap();
    assert_eq!(resp["deliveries"][0]["delivery_state"], "queued");
    assert!(backend.sent.lock().unwrap().is_empty());

    // 2. Cross-workspace immediate message delivers right away with sender header.
    let resp = client
        .call(
            "msg.send",
            json!({
                "to": "test-platform:qa-34",
                "message": "sync schema",
                "from_session_id": 19,
                "from_label": "devops:console",
                "caller_workspace": "devops",
                "deliver_when": "immediate",
            }),
        )
        .unwrap();
    assert_eq!(resp["deliveries"][0]["delivery_state"], "delivered");
    assert_eq!(
        backend.sent.lock().unwrap()[0],
        (
            34,
            "[Message from devops:console (#19)] sync schema".into(),
            true
        )
    );

    // 3. tab.wait on running #20 blocks off-UI-thread and wakes immediately on transition,
    //    while when_idle auto-flushes the queued message!
    let wait_client = client.clone();
    let t0 = Instant::now();
    let waiter = thread::spawn(move || {
        wait_client
            .call(
                "tab.wait",
                json!({
                    "target": "ui-platform",
                    "caller_workspace": "devops",
                    "states": ["done", "idle"],
                    "timeout_sec": 5,
                }),
            )
            .unwrap()
    });

    // While waiter is blocked, concurrent RPCs (tab.list) still respond immediately!
    let list = client.call("tab.list", json!({})).unwrap();
    assert_eq!(list["tabs"].as_array().unwrap().len(), 3);

    thread::sleep(Duration::from_millis(40));
    backend.tabs.lock().unwrap()[1].status = "done".into();
    hub.notify_tab_state_changed(20);

    let waited = waiter.join().unwrap();
    assert_eq!(waited["timed_out"], false);
    assert_eq!(waited["tab"]["session_id"], 20);
    assert_eq!(waited["tab"]["status"], "done");
    assert!(t0.elapsed() < Duration::from_secs(2));

    // Verify queued message flushed to #20.
    let sent = backend.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 2);
    assert_eq!(
        sent[1],
        (
            20,
            "[Message from devops:console (#19)] deploy check".into(),
            true
        )
    );

    // Verify msg.history shows both records as delivered.
    let hist = client.call("msg.history", json!({ "limit": 10 })).unwrap();
    let messages = hist["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["delivery_state"], "delivered");
    assert_eq!(messages[1]["delivery_state"], "delivered");
}

#[test]
fn daemon_control_plane_delivers_messages_reads_tail_and_waits_on_real_pty() {
    use hangar::control::attach_control_plane;
    use hangar::daemon::{DaemonServer, SpawnSessionRequest};
    use hangar::terminal::SpawnOptions;

    let pty_sock = temp_sock("daemon-pty");
    let ctl_sock = temp_sock("daemon-ctl");
    let daemon = DaemonServer::start(&pty_sock).unwrap();
    let _ctl = attach_control_plane(daemon.state().clone(), &ctl_sock).unwrap();

    // Spawn a real PTY tab that prints working, echoes stdin, and emits OSC 7501 done.
    let mut opts = SpawnOptions::new("/bin/sh", "/tmp")
        .args([
            "-c",
            "printf '\\033]7501;state=working:app=claude-code\\033\\\\'; echo READY_PTY; IFS= read -r line; echo \"GOT:$line\"; printf '\\033]7501;state=done:app=claude-code\\033\\\\'; sleep 5",
        ])
        .env("PATH", "/usr/bin:/bin");
    opts.inherit_env = false;
    let req = SpawnSessionRequest::from_options("devops".into(), opts, false);
    let info = daemon.state().spawn_session(req).unwrap();
    let sid = info.id;

    let client = ControlClient::new(&ctl_sock);

    // Wait until READY_PTY appears via tab.read.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let read = client
            .call(
                "tab.read",
                json!({ "target": sid.to_string(), "lines": 50 }),
            )
            .unwrap();
        let lines = read["lines"].as_array().unwrap();
        if lines
            .iter()
            .any(|l| l.as_str().is_some_and(|s| s.contains("READY_PTY")))
        {
            break;
        }
        assert!(Instant::now() < deadline, "READY_PTY never appeared");
        thread::sleep(Duration::from_millis(20));
    }

    // Start tab.wait on another thread waiting for "done".
    let wait_client = client.clone();
    let waiter = thread::spawn(move || {
        wait_client
            .call(
                "tab.wait",
                json!({
                    "target": sid.to_string(),
                    "states": ["done"],
                    "timeout_sec": 5,
                }),
            )
            .unwrap()
    });

    // Send a cross-session message to the real PTY!
    let sent = client
        .call(
            "msg.send",
            json!({
                "to": sid.to_string(),
                "message": "ping-from-ctl",
                "from_session_id": 19,
                "from_label": "devops:console",
                "deliver_when": "immediate",
            }),
        )
        .unwrap();
    assert_eq!(sent["deliveries"][0]["delivery_state"], "delivered");

    // tab.wait wakes immediately when the script emits OSC 7501 done!
    let waited = waiter.join().unwrap();
    assert_eq!(waited["timed_out"], false);
    assert_eq!(waited["tab"]["status"], "done");
    assert_eq!(waited["tab"]["program"], "claude");

    // Verify the PTY echoed the formatted [Message from ...] payload.
    let read = client
        .call(
            "tab.read",
            json!({ "target": sid.to_string(), "lines": 50 }),
        )
        .unwrap();
    let joined: String = read["lines"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        joined.contains("GOT:[Message from devops:console (#19)] ping-from-ctl"),
        "expected formatted message in PTY output, got:\n{joined}"
    );

    daemon.shutdown();
}
