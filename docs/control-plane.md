# Hangar Control Plane, CLI, and MCP (`#34`)

Hangar exposes an agent-agnostic local Control Plane over a `0600` local-user Unix domain socket so any CLI agent (`claude`, `codex`, `agy`, or shell) can inspect sibling tabs, send cross-session messages with sender identity, queue messages until idle, and wait for state transitions without polling.

## Socket & Environment Variables

Every tab spawned by Hangar unconditionally receives:

- `HANGAR_SOCKET`: Control Plane Unix domain socket path (default `/tmp/hangar-ctl-<uid>.sock`, mode `0600`).
- `HANGAR_WORKSPACE`: Name of the tab's workspace.
- `HANGAR_SESSION_ID`: Numeric ID of the tab's session.

`hangar` CLI commands and `hangar mcp` read these variables automatically to populate `caller_workspace`, `from_session_id`, and `from_label`.

## Target Selectors

- `<session_id>`: Numeric session ID (e.g. `19`).
- `<tab-name>`: Tab name in the caller's workspace (e.g. `ui-platform`).
- `<workspace>:<tab-name>`: Tab name in a specific workspace (e.g. `test-platform:qa-34`).
- `@all`: Broadcast to all tabs in the caller's workspace excluding the sender (`msg.send` only).

If a selector matches more than one tab, Hangar returns an `ambiguous_target` error containing every matching `session_id`, `workspace`, `name`, and `folder` rather than guessing.

## Control Plane JSON-RPC Methods

Line-delimited JSON requests: `{"id": 1, "method": "<method>", "params": { ... }}`  
Responses: `{"id": 1, "ok": true, "result": ...}` or `{"id": 1, "ok": false, "error": {"code": "...", "message": "...", "matches": [...]}}`.

| Method | Params | Description |
|---|---|---|
| `tab.list` | `{}` | List all tabs across workspaces (`session_id`, `workspace`, `name`, `folder`, `branch`, `program`, `status`, `block_kind`, `task_summary`, `progress`, exit status). |
| `tab.status` | `{ target, caller_workspace? }` | Return one resolved tab's status payload. |
| `tab.read` | `{ target, lines? (200), caller_workspace? }` | Return the trailing terminal lines of a tab. |
| `tab.send` | `{ target, text, submit? (true), caller_workspace? }` | Deliver raw input via `send_control_input` (bracketed paste + delayed `\r` when `submit: true`). |
| `tab.wait` | `{ target, states? (["done","waiting","failed","idle"]), timeout_sec? (300), caller_workspace? }` | Block the RPC connection (off the UI thread, `Condvar`-driven) until the target enters one of `states` or times out. |
| `msg.send` | `{ to, message, from_session_id?, from_label?, caller_workspace?, deliver_when? ("immediate" \| "when_idle") }` | Prepend `[Message from <label> (#<id>)] ` and deliver immediately or queue while `running` (capped at 32 per tab) to auto-flush on OSC 7501 `done`/`idle`/`waiting`. Recorded in the 500-item `msg.history` ring buffer. |
| `msg.history` | `{ workspace?, session_id?, limit? (50) }` | Return recent cross-session message records (`delivered` \| `queued` \| `failed`). |

## CLI Reference

```sh
hangar tab list [--json]
hangar tab status <target> [--json]
hangar tab read <target> [--lines 200] [--json]
hangar tab send <target> <text> [--no-submit] [--json]
hangar tab wait <target> [--states done,waiting,failed] [--timeout 300] [--json]
hangar msg send <to> <message> [--when-idle] [--json]
hangar msg history [--ws <workspace>] [--session <id>] [--limit 50] [--json]
hangar mcp
```

## MCP Server (`hangar mcp`)

`hangar mcp` speaks stdio JSON-RPC 2.0 (MCP protocol `2025-06-18`) and exposes 7 tools:

- `hangar_list_tabs`
- `hangar_tab_status`
- `hangar_read_tab`
- `hangar_send_tab`
- `hangar_wait_session`
- `hangar_send_message`
- `hangar_message_history`
