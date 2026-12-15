//! CLI and stdio MCP (`hangar mcp`) integration tests over a local ControlServer (`#34`).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use hangar::cli::{execute, parse_args, CallerContext};
use hangar::control::{
    ControlBackend, ControlClient, ControlError, ControlHub, ControlServer, TabInfo,
};
use hangar::mcp;
use serde_json::Value;

struct MockBackend {
    tabs: Mutex<Vec<TabInfo>>,
    sent: Mutex<Vec<(u64, String, bool)>>,
}

impl ControlBackend for MockBackend {
    fn list_tabs(&self) -> Vec<TabInfo> {
        self.tabs.lock().unwrap().clone()
    }

    fn read_tab(&self, session_id: u64, max_lines: usize) -> Result<Vec<String>, ControlError> {
        let lines = vec![format!("output from #{session_id}")];
        Ok(lines.into_iter().take(max_lines).collect())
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
        program: "codex".into(),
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
        "/tmp/hangar-cli-mcp-{label}-{}.sock",
        std::process::id()
    ))
}

#[test]
fn cli_and_mcp_tools_execute_end_to_end_over_control_socket() {
    let backend = Arc::new(MockBackend {
        tabs: Mutex::new(vec![
            tab(19, "devops", "console", "idle"),
            tab(20, "devops", "ui-platform", "done"),
            tab(34, "test-platform", "qa-34", "done"),
        ]),
        sent: Mutex::new(Vec::new()),
    });
    let hub = Arc::new(ControlHub::new(backend.clone()));
    let sock = temp_sock("e2e");
    let _server = ControlServer::bind(&sock, Arc::clone(&hub)).unwrap();
    let client = ControlClient::new(&sock);
    let caller = CallerContext {
        workspace: Some("devops".into()),
        session_id: Some(19),
        from_label: Some("devops:console".into()),
    };

    // 1. CLI `hangar msg send ui-platform "hello" --json`
    let args: Vec<String> = ["msg", "send", "ui-platform", "hello", "--json"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    let cmd = parse_args(&args).unwrap().unwrap();
    let stdout = execute(cmd, &client, &caller).unwrap();
    let parsed: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(parsed["deliveries"][0]["to_session_id"], 20);
    assert_eq!(parsed["deliveries"][0]["delivery_state"], "delivered");

    // 2. CLI `hangar tab wait test-platform:qa-34 --states done --timeout 2 --json`
    let args: Vec<String> = [
        "tab",
        "wait",
        "test-platform:qa-34",
        "--states",
        "done",
        "--timeout",
        "2",
        "--json",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let cmd = parse_args(&args).unwrap().unwrap();
    let stdout = execute(cmd, &client, &caller).unwrap();
    let parsed: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(parsed["timed_out"], false);
    assert_eq!(parsed["tab"]["session_id"], 34);

    // 3. MCP stdio `initialize` + `tools/call` (`hangar_send_message`, `hangar_message_history`, `hangar_wait_session`)
    let input = concat!(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"hangar_send_message","arguments":{"to":"test-platform:qa-34","message":"from mcp"}}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"hangar_message_history","arguments":{"limit":10}}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"hangar_wait_session","arguments":{"target":"34","states":["done"],"timeout_sec":2}}}"#,
        "\n"
    );
    let mut out = Vec::new();
    mcp::serve(input.as_bytes(), &mut out, &client, &caller).unwrap();
    let responses: Vec<Value> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(responses.len(), 4);
    assert_eq!(responses[1]["result"]["isError"], false);
    assert_eq!(responses[2]["result"]["isError"], false);
    assert_eq!(responses[3]["result"]["isError"], false);

    let sent = backend.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 2);
    assert_eq!(
        sent[0],
        (20, "[Message from devops:console (#19)] hello".into(), true)
    );
    assert_eq!(
        sent[1],
        (
            34,
            "[Message from devops:console (#19)] from mcp".into(),
            true
        )
    );
}
