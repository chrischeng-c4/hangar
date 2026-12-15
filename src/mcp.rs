//! Stdio MCP server (`hangar mcp`, protocol `2025-06-18`) exposing Hangar's
//! Control Plane tools to any MCP-compatible CLI agent.

use std::io::{BufRead, Write};

use serde_json::{json, Value};

use crate::cli::CallerContext;
use crate::control::{
    ControlClient, DEFAULT_HISTORY_LIMIT, DEFAULT_READ_LINES, DEFAULT_WAIT_TIMEOUT_SEC,
};

pub const PROTOCOL_VERSION: &str = "2025-06-18";

/// Serves newline-delimited JSON-RPC 2.0 MCP messages over `reader`/`writer`.
pub fn serve<R: BufRead, W: Write>(
    mut reader: R,
    mut writer: W,
    client: &ControlClient,
    caller: &CallerContext,
) -> std::io::Result<()> {
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(response) = handle_line(trimmed, client, caller) else {
            continue;
        };
        let encoded = serde_json::to_string(&response)?;
        writeln!(writer, "{encoded}")?;
        writer.flush()?;
    }
    Ok(())
}

/// Runs `hangar mcp` on process stdin/stdout.
pub fn serve_stdio() -> std::io::Result<()> {
    let client = ControlClient::from_env();
    let caller = CallerContext::from_env();
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    serve(stdin.lock(), stdout.lock(), &client, &caller)
}

fn handle_line(line: &str, client: &ControlClient, caller: &CallerContext) -> Option<Value> {
    let req: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(err) => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32700, "message": format!("parse error: {err}") }
            }));
        }
    };
    let id = req.get("id").cloned();
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or(Value::Null);

    // Notifications (no `id`) receive no response.
    let id = id?;

    match method {
        "initialize" => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": { "tools": {} },
                "serverInfo": {
                    "name": "hangar",
                    "version": env!("CARGO_PKG_VERSION"),
                }
            }
        })),
        "ping" => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {}
        })),
        "tools/list" => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "tools": tool_definitions() }
        })),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let (is_error, text) = match call_tool(name, &args, client, caller) {
                Ok(val) => (
                    false,
                    serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string()),
                ),
                Err(err) => (
                    true,
                    serde_json::to_string_pretty(&err).unwrap_or_else(|_| err.to_string()),
                ),
            };
            Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "content": [{ "type": "text", "text": text }],
                    "isError": is_error,
                }
            }))
        }
        other => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32601, "message": format!("method not found: {other}") }
        })),
    }
}

fn call_tool(
    name: &str,
    args: &Value,
    client: &ControlClient,
    caller: &CallerContext,
) -> Result<Value, crate::control::ControlError> {
    match name {
        "hangar_list_tabs" => client.call("tab.list", json!({})),
        "hangar_tab_status" => client.call(
            "tab.status",
            json!({
                "target": args.get("target").cloned().unwrap_or(Value::Null),
                "caller_workspace": caller.workspace,
            }),
        ),
        "hangar_read_tab" => client.call(
            "tab.read",
            json!({
                "target": args.get("target").cloned().unwrap_or(Value::Null),
                "lines": args.get("lines").and_then(Value::as_u64).unwrap_or(DEFAULT_READ_LINES as u64),
                "caller_workspace": caller.workspace,
            }),
        ),
        "hangar_send_tab" => client.call(
            "tab.send",
            json!({
                "target": args.get("target").cloned().unwrap_or(Value::Null),
                "text": args.get("text").cloned().unwrap_or(Value::Null),
                "submit": args.get("submit").and_then(Value::as_bool).unwrap_or(true),
                "caller_workspace": caller.workspace,
            }),
        ),
        "hangar_wait_session" => client.call(
            "tab.wait",
            json!({
                "target": args.get("target").cloned().unwrap_or(Value::Null),
                "states": args.get("states").cloned().unwrap_or_else(|| json!([])),
                "timeout_sec": args.get("timeout_sec").and_then(Value::as_u64).unwrap_or(DEFAULT_WAIT_TIMEOUT_SEC),
                "caller_workspace": caller.workspace,
            }),
        ),
        "hangar_send_message" => client.call(
            "msg.send",
            json!({
                "to": args.get("to").cloned().unwrap_or(Value::Null),
                "message": args.get("message").cloned().unwrap_or(Value::Null),
                "deliver_when": args.get("deliver_when").and_then(Value::as_str).unwrap_or("immediate"),
                "from_session_id": caller.session_id,
                "from_label": caller.from_label,
                "caller_workspace": caller.workspace,
            }),
        ),
        "hangar_message_history" => client.call(
            "msg.history",
            json!({
                "workspace": args.get("workspace").cloned().unwrap_or(Value::Null),
                "session_id": args.get("session_id").cloned().unwrap_or(Value::Null),
                "limit": args.get("limit").and_then(Value::as_u64).unwrap_or(DEFAULT_HISTORY_LIMIT as u64),
            }),
        ),
        other => Err(crate::control::ControlError::new(
            "unknown_tool",
            format!("unknown MCP tool {other:?}"),
        )),
    }
}

pub fn tool_definitions() -> Value {
    json!([
        {
            "name": "hangar_list_tabs",
            "description": "List all Hangar tabs across workspaces with their session_id, program, status, and folder.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        {
            "name": "hangar_tab_status",
            "description": "Get the current status of one tab by session_id, tab name, or workspace:tab-name.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": { "type": "string", "description": "session_id, <tab-name>, or <workspace>:<tab-name>" }
                },
                "required": ["target"]
            }
        },
        {
            "name": "hangar_read_tab",
            "description": "Read the trailing terminal lines of a tab.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": { "type": "string" },
                    "lines": { "type": "integer", "minimum": 1 }
                },
                "required": ["target"]
            }
        },
        {
            "name": "hangar_send_tab",
            "description": "Send raw text to a tab's terminal.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": { "type": "string" },
                    "text": { "type": "string" },
                    "submit": { "type": "boolean" }
                },
                "required": ["target", "text"]
            }
        },
        {
            "name": "hangar_wait_session",
            "description": "Block until a target session reaches one of the requested states (e.g. done, waiting, failed, idle) or times out.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": { "type": "string" },
                    "states": { "type": "array", "items": { "type": "string" } },
                    "timeout_sec": { "type": "integer", "minimum": 0 }
                },
                "required": ["target"]
            }
        },
        {
            "name": "hangar_send_message",
            "description": "Send a cross-session message with sender identity header to a tab or @all in the workspace.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "to": { "type": "string", "description": "<tab-name>, <workspace>:<tab-name>, session_id, or @all" },
                    "message": { "type": "string" },
                    "deliver_when": { "type": "string", "enum": ["immediate", "when_idle"] }
                },
                "required": ["to", "message"]
            }
        },
        {
            "name": "hangar_message_history",
            "description": "Read recent cross-session messages from Hangar's bounded history buffer.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace": { "type": "string" },
                    "session_id": { "type": "integer" },
                    "limit": { "type": "integer", "minimum": 1 }
                }
            }
        }
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialize_and_tools_list_expose_all_seven_tools() {
        let client = ControlClient::new("/tmp/nonexistent-hangar-mcp-test.sock");
        let caller = CallerContext::default();
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            "\n"
        );
        let mut out = Vec::new();
        serve(input.as_bytes(), &mut out, &client, &caller).unwrap();
        let lines: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 2, "notification produces no response");
        assert_eq!(lines[0]["result"]["protocolVersion"], PROTOCOL_VERSION);
        let tools = lines[1]["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            [
                "hangar_list_tabs",
                "hangar_tab_status",
                "hangar_read_tab",
                "hangar_send_tab",
                "hangar_wait_session",
                "hangar_send_message",
                "hangar_message_history",
            ]
        );
    }
}
