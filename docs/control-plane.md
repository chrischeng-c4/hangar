# Hangar Control Plane, CLI, and MCP Server

Hangar exposes a local Unix-domain-socket control plane so scripts, subagents, and Claude Code can discover workspace topology, spawn sibling worktrees, inspect terminal output, and drive sessions programmatically without AppleScript or UI automation.

## 1. Socket Architecture & Environment Injection

When Hangar starts a live window, `src/control.rs` (`ControlServer`) binds a newline-delimited JSON-RPC Unix domain socket:

- **Default socket path**: `/tmp/hangar-ctl-<uid>.sock` (resolved via `geteuid()`, overridable on the client via `HANGAR_SOCKET`).
- **Permissions & safety**:
  - Socket file mode is locked to `0600` (current user only).
  - `prepare_socket_path` refuses symlinks, non-socket files, and sockets owned by a different UID.
  - Stale sockets left behind by a crashed instance (`ECONNREFUSED`) are cleaned up before binding; an already-active socket prevents duplicate binding.
  - Removed cleanly on `Drop` only if `(st_dev, st_ino)` matches the socket bound by that process.
- **Framing & limits**:
  - Newline-delimited JSON: one request per line, one response per line.
  - Maximum request line length: `1 MiB` (`1024 * 1024` bytes); maximum concurrent client threads: `32`; per-request timeout: `15 s`.
- **Auto-injected session environment (`src/sessions.rs`)**:
  Every tab spawned by Hangar automatically receives:
  - `HANGAR_SESSION_ID`: numeric session ID of that tab.
  - `HANGAR_WORKSPACE`: display name of the owning workspace (when non-empty).
  - `HANGAR_SOCKET`: active control socket path (when the control server is running).

Because `HANGAR_SOCKET` and `HANGAR_WORKSPACE` are inherited inside every tab, running `hangar` CLI commands from an agent inside Hangar automatically targets the current Hangar instance and workspace without extra flags.

### Wire Format

Request:
```json
{"id":1,"method":"workspace.list","params":{}}
```

Success response:
```json
{"id":1,"ok":true,"result":{...}}
```

Error response:
```json
{"id":1,"ok":false,"error":"session 99 not found"}
```

## 2. JSON-RPC Method Reference (25 Methods)

Workspace selectors (`workspace`) accept either an exact workspace `name` (string) or a 0-based `index` (integer; numeric strings also fall back to index lookup). When `workspace` is omitted or `null` in methods that default it, Hangar uses the currently selected workspace (or `HANGAR_WORKSPACE` in the CLI).

### Target Selectors (Cross-Session Tab Methods)

`tab.status`, `tab.read`, `tab.send`, `tab.wait`, `tab.auto_nudge`, and `msg.send` accept **either** a numeric `session_id` (backward-compatible) **or** a flexible `target` selector string (with optional `caller_workspace`):

- `<session_id>`: Numeric session ID (e.g. `19`).
- `<tab-name>`: Tab name in `caller_workspace` (e.g. `ui-platform`).
- `<workspace>:<tab-name>`: Tab name in a specific workspace (e.g. `test-platform:qa-34`).
- `@all`: Broadcast to all tabs in `caller_workspace` excluding the sender (`msg.send` only).

If a selector matches more than one tab, Hangar returns an `ambiguous_target` error listing all matching `session_id`, `workspace`, `name`, and `folder` entries rather than guessing.

### Global & Workspace Methods

| Method | Parameters | Result | Notes |
|---|---|---|---|
| `config.auto_nudge` | `enabled` (`"on" \| "off"`, optional; omit to read) | `{ "auto_nudge": bool }` | Reads or updates the Global Auto-Ask default (`On` / `Off`, default `Off`) and syncs effective per-session flags to `hangard`. |
| `workspace.list` | `{}` | `{ "workspace_sort", "auto_nudge", "workspaces": [ { "index", "name", "folder", "selected", "pinned", "tab_sort", "auto_nudge", "tab_count", "failed", "waiting", "running", "done", "kind" } ] }` | `kind` is `"repo"`, `"group"`, or `"folder"` via zero-spawn inspection. `workspace_sort` and `tab_sort` are `"manual"`, `"status"`, `"name"`, or `"recent"`. Workspace `auto_nudge` is `"inherit" \| "on" \| "off"`. |
| `workspace.create` | `folder` (string, required, `~` expanded), `name` (string, optional; defaults to folder basename), `select` (bool, default `true`) | Workspace object plus `"session_id"` of its initial tab | Creates a new workspace (with `auto_nudge: "inherit"`) and opens one initial shell tab in `folder`. |
| `workspace.update` | `workspace` (selector, optional), `name` (string, optional; `""` derives name from folder), `folder` (string, optional, `~` expanded), `auto_nudge` (`"inherit" \| "on" \| "off"`, optional) | Updated workspace object | Updates folder, name, and/or workspace Auto-Ask flag without disturbing existing running tabs. Requires at least one field. |
| `workspace.select` | `workspace` (selector, required) | Selected workspace object | Switches the active workspace and focuses its selected tab. |
| `workspace.pin` | `workspace` (selector, optional), `pinned` (bool, optional; omit to toggle) | Updated workspace object | Pins or unpins a workspace, moving it across the pinned/unpinned boundary while preserving selection. Pinned workspaces stay in manual order at the top and cannot be closed until unpinned. |
| `workspace.move` | `workspace` (selector, optional), `delta` (integer) OR `index` (integer >= 0) | Updated workspace object plus `"moved"` and `"workspace_sort"` | Moves a workspace strictly within its own pin zone (`0..pinned_count` or `pinned_count..len`). Moving an unpinned workspace switches `workspace_sort` back to `"manual"`. |
| `workspace.sort` | `order` (`"manual" \| "status" \| "name" \| "recent"`, required) | `{ "order", "workspace_sort", "workspaces": [...] }` | Sorts unpinned workspaces (pinned workspaces keep manual order) while preserving the active workspace. |
| `workspace.discover` | `workspace` (selector, optional) | `{ "workspace", "index", "kind", "root", "worktrees", "repos" }` | Zero-spawn discovery. Enriches `worktrees` / `repos` with `open_session_ids` for matching open tabs. |

#### `workspace.discover` Classification (`src/discover.rs`)

- **`"repo"`**: `root/.git` exists (directory or worktree `gitdir:` file). Reads `<common_git_dir>/worktrees/*/gitdir` and `.git/HEAD` directly (zero subprocess spawns) to populate `worktrees`: `[{ "name", "path", "branch", "is_main", "open_session_ids" }]`.
- **`"group"`**: `root` has no `.git`, and one or more direct non-hidden subdirectories contain `.git` (skipping macOS TCC-guarded folders directly under `$HOME`). Populates `repos`: `[{ "name", "path", "branch", "open_session_ids" }]` sorted case-insensitively.
- **`"folder"`**: neither of the above (`worktrees: []`, `repos: []`).

### Tab Methods

| Method | Parameters | Result | Notes |
|---|---|---|---|
| `tab.list` | `workspace` (selector, optional) | `{ "tabs": [ { "session_id", "workspace", "workspace_index", "index", "name", "folder", "path", "branch", "program", "status", "task_summary", "exit", "active", "pinned" } ] }` | Lists all tabs, or filters to `workspace`. `status` is `"running"`, `"waiting"`, `"failed"`, `"done"`, or `"idle"`. |
| `tab.open` | `workspace` (selector, optional), `cwd` (string, optional), `worktree` (string, optional), `branch` (string, optional), `base` (string, optional), `cmd` (string, optional), `focus` (bool, default `true`), `reuse_existing` (bool, default `false`) | `{ "session_id", "workspace", "index", "folder", "path", "branch", "reused" }` | If `worktree` is set, ensures sibling worktree at `../<repo>-wt/<worktree>` (see below). If `cmd` is set, writes `<cmd>\r` to the PTY. |
| `tab.focus` | `session_id` (integer, required) | Tab info object | Focuses the tab and switches workspaces if needed. |
| `tab.pin` | `session_id` (integer, required), `pinned` (bool, optional; omit to toggle) | Updated tab info object | Pins or unpins a tab, moving it into the pinned/unpinned partition while preserving selection. |
| `tab.move` | `session_id` (integer, required), `delta` (integer) OR `index` (integer >= 0) | Updated tab info object plus `"moved"` and `"tab_sort"` | Moves a tab strictly within its own pin zone (`0..pinned_count` or `pinned_count..len`). Moving an unpinned tab switches the workspace's `tab_sort` back to `"manual"`. |
| `tab.sort` | `workspace` (selector, optional), `order` (`"manual" \| "status" \| "name" \| "recent"`, required) | `{ "workspace", "workspace_index", "order", "tab_sort", "tabs": [...] }` | Sorts unpinned tabs in the target workspace (pinned tabs keep manual order) while preserving the selected tab. |
| `tab.close` | `session_id` (integer, required), `force` (bool, default `false`) | `{ "closed": true, "session_id", "forced", "parked" }` | Refuses pinned tabs until unpinned. By default (`force: false`) soft-closes the tab, keeping its PTY alive in the undo pool for 60s (`parked: true`) for instant `tab.reopen`; `force: true` terminates the PTY immediately. If it was the last tab in its workspace, opens a fresh shell tab so the workspace stays valid. |
| `tab.reopen` | `{}` | `{ "session_id", "workspace", "workspace_index", "index", "revived_live", "resumed_claude" }` | Reopens the most recently closed tab across workspaces (LIFO). Revives the live PTY instantaneously if still within the 60s grace window (`revived_live: true`), otherwise opens a fresh tab at the original folder and runs `claude --resume <id>` when a Claude session ID was recorded (`resumed_claude: true`). Errors when no closed tabs exist. |
| `tab.closed` | `{}` | `{ "closed": [ { "index", "workspace", "folder", "path", "session_name", "claude_session_id", "live", "seconds_ago" } ] }` | Lists recently closed tabs (most recent first, up to 20 entries) with live/cold revival status and age in seconds. |
| `tab.status` | `session_id` OR `target` (required), `caller_workspace` (optional) | Tab info object (`session_id`, `workspace`, `index`, `name`, `folder`, `path`, `branch`, `program`, `status`, `block_kind`, `task_summary`, `progress`, `exit`, `active`, `pinned`, `auto_nudge`, `auto_nudge_effective`, `auto_nudge_source`) | Reads live folder, branch, program, OSC 7501 status, and resolved 3-tier Auto-Ask state (`"inherit" \| "on" \| "off"` + effective bool + source `"global" \| "workspace" \| "tab"`). |
| `tab.read` | `session_id` OR `target` (required), `lines` (integer `1..=2000`, default `80`), `caller_workspace` (optional) | `{ "session_id", "lines": [...], "text": "..." }` | Returns trailing lines from scrollback + visible screen (trailing blank lines trimmed). |
| `tab.send` | `session_id` OR `target` (required), `text` (string, required), `enter` / `submit` (bool, default `true`), `paste` (bool, default `false`), `caller_workspace` (optional) | `{ "sent": true, "session_id", "bytes" }` | Writes `text` to the PTY (auto-wrapping long/multiline Claude Code messages in bracketed paste when active) and delivers `\r` as a separate delayed PTY write (50–80 ms) for TUI/long/pasted messages so Ink does not swallow Enter as part of the paste burst. |
| `tab.wait` | `session_id` OR `target` (required), `states` (array, default `["done","waiting","failed","idle"]`), `timeout_sec` (integer, default `300`), `caller_workspace` (optional) | Resolved tab status payload | Blocks the RPC connection off the UI thread (`Condvar`-driven) until the target enters one of `states` or times out. |
| `tab.auto_nudge` | `session_id` OR `target` (required), `mode` (`"inherit" \| "on" \| "off"`, required), `caller_workspace` (optional) | `{ "session_id", "auto_nudge", "auto_nudge_effective", "auto_nudge_source" }` | Sets the per-tab 3-state Auto-Ask flag and immediately syncs the effective value to `hangard`. |

### Cross-Session Messaging Methods

| Method | Parameters | Result | Notes |
|---|---|---|---|
| `msg.send` | `to` (selector or `@all`, required), `message` (string, required), `from_session_id` (optional), `from_label` (optional), `caller_workspace` (optional), `deliver_when` (`"immediate" \| "when_idle"`, default `"immediate"`) | Delivery result(s) (`delivered` \| `queued` \| `failed`) | Prepends `[Message from <label> (#<id>)] ` and delivers immediately or queues while `running` (capped at 32 per tab) to auto-flush on OSC 7501 `done`/`idle`/`waiting`. Recorded in the 500-item `msg.history` ring buffer. |
| `msg.history` | `workspace` (optional), `session_id` (optional), `limit` (integer, default `50`) | `{ "messages": [...] }` | Returns recent cross-session message records (`delivered` \| `queued` \| `failed`). |

### Sibling Worktree Creation (`ensure_sibling_worktree`)

When `tab.open` receives `worktree`:
1. Resolves the main repository root from `cwd` (or the workspace folder), even if invoked from inside an existing linked worktree.
2. Places the sibling worktree at `<repo_parent>/<repo_name>-wt/<worktree>`.
3. **Idempotent**: if that directory already exists and contains `.git`, returns its canonical path immediately without calling `git`.
4. Otherwise checks `git -C <base_repo> show-ref --verify --quiet refs/heads/<branch>` (where `<branch>` defaults to `<worktree>`):
   - If the local branch exists, runs `git worktree add -- <wt_path> <branch>`.
   - Otherwise runs `git worktree add -b <branch> -- <wt_path> [base]`.

## 3. `~/.local/bin/hangar` CLI & Workflows

`scripts/bundle-app.sh` symlinks `~/.local/bin/hangar` to `~/Applications/Hangar.app/Contents/MacOS/hangar`. When invoked with `ws`/`workspace`, `tab`, `mcp`, or `help`/`--help`/`-h`, the binary runs in zero-dependency CLI/MCP mode (`src/cli.rs`) without launching a GUI window. Every RPC command supports `--json` for scriptable machine output.

```text
hangar config auto-nudge [on|off] [--json]

hangar ws list [--json]
hangar ws create <folder> [--name <name>] [--bg] [--json]
hangar ws update [workspace] [--name <name>] [--folder <dir>] [--auto-nudge inherit|on|off] [--json]
hangar ws select <workspace> [--json]
hangar ws pin <workspace> [--unpin | --toggle] [--json]
hangar ws unpin <workspace> [--json]
hangar ws move <workspace> (--up | --down | --to <index>) [--json]
hangar ws sort <manual|status|name|recent> [--json]
hangar ws discover [workspace] [--json]

hangar tab list [--ws <ws>] [--json]
hangar tab open [--ws <ws>] [--cwd <dir>] [--worktree <name>]
                [--branch <br>] [--base <ref>] [--cmd <cmd>]
                [--reuse] [--bg] [--json]
hangar tab focus <id> [--json]
hangar tab pin <id> [--unpin | --toggle] [--json]
hangar tab unpin <id> [--json]
hangar tab move <id> (--left | --right | --to <index>) [--json]
hangar tab sort [--ws <ws>] <manual|status|name|recent> [--json]
hangar tab close <id> [--force] [--json]
hangar tab reopen [--json]
hangar tab closed [--json]
hangar tab status <target> [--json]
hangar tab read <target> [--lines <n>] [--json]
hangar tab send <target> <text> [--no-enter | --no-submit] [--paste] [--json]
hangar tab wait <target> [--states done,waiting,failed,idle] [--timeout 300] [--json]
hangar tab auto-nudge <target> <inherit|on|off> [--json]

hangar msg send <to> <message> [--when-idle] [--json]
hangar msg history [--ws <workspace>] [--session <id>] [--limit 50] [--json]
hangar daemon <run|status|stop>
hangar mcp
```

### Workflow 1: GitLab Group / Multi-Repo `1+N` Orchestration

Run an orchestrator agent in the group root workspace, discover all child repos, spin up background worker tabs in target repos, and monitor/interact with them:

```bash
# 1. Discover child repos and already-open session IDs in the current workspace
hangar ws discover --json
# -> { "kind": "group", "root": "/Users/you/repos/platform",
#      "repos": [ { "name": "api-gw", "path": ".../api-gw", "branch": "main", "open_session_ids": [] }, ... ] }

# 2. Open (or reuse) background tabs in target repos and launch Claude Code
hangar tab open --cwd ~/repos/platform/api-gw --cmd "claude" --reuse --bg --json
# -> { "session_id": 12, "workspace": "platform", "index": 1, "folder": "~/repos/platform/api-gw", "reused": false }

hangar tab open --cwd ~/repos/platform/worker --cmd "claude" --reuse --bg --json
# -> { "session_id": 13, "workspace": "platform", "index": 2, "folder": "~/repos/platform/worker", "reused": false }

# 3. Poll status, read recent terminal output, and send follow-up instructions
hangar tab status 12 --json
hangar tab read 12 --lines 60 --json
hangar tab send 12 "Run cargo test and summarize failures" --paste --json
```

### Workflow 2: Single Repo + Milestone Sibling Worktrees

Keep the main checkout clean while spawning isolated sibling worktree tabs under `../<repo>-wt/<name>`:

```bash
# 1. Create or reuse ../hangar-wt/m1-auth on branch feat/m1-auth from main, and start claude in background
hangar tab open --worktree m1-auth --branch feat/m1-auth --base main --cmd "claude" --bg --json
# -> { "session_id": 21, "workspace": "hangar", "folder": "m1-auth",
#      "path": "/Users/you/faberline/hangar-wt/m1-auth", "branch": "feat/m1-auth", "reused": false }

# 2. Inspect worktrees and open sessions in the workspace
hangar ws discover --json

# 3. Check progress or bring tab #21 to the foreground when ready
hangar tab read 21 --lines 40
hangar tab focus 21
```

## 4. Zero-Dependency MCP Stdio Server (`hangar mcp`)

`hangar mcp` (`src/mcp.rs`) runs a newline-delimited JSON-RPC 2.0 Model Context Protocol server on `stdin`/`stdout` (supporting protocol versions `2024-11-05`, `2025-03-26`, `2025-06-18`) and forwards tool calls directly over `HANGAR_SOCKET`.

Register it in Claude Code:

```bash
claude mcp add hangar -- ~/.local/bin/hangar mcp
```

### Exposed MCP Tools (31 Tools)

The 7 [Hive tools](hive.md) connect directly to the local `hangard` socket, including while the GUI is detached. The other 24 tools use the GUI control socket.

| MCP Tool | Backing RPC Method |
|---|---|
| `hangar_config_auto_nudge` | `config.auto_nudge` |
| `hangar_list_workspaces` | `workspace.list` |
| `hangar_create_workspace` | `workspace.create` |
| `hangar_update_workspace` | `workspace.update` |
| `hangar_select_workspace` | `workspace.select` |
| `hangar_pin_workspace` | `workspace.pin` |
| `hangar_sort_workspaces` | `workspace.sort` |
| `hangar_discover_workspace` | `workspace.discover` |
| `hangar_list_tabs` | `tab.list` |
| `hangar_open_tab` | `tab.open` |
| `hangar_focus_tab` | `tab.focus` |
| `hangar_pin_tab` | `tab.pin` |
| `hangar_move_tab` | `tab.move` |
| `hangar_sort_tabs` | `tab.sort` |
| `hangar_close_tab` | `tab.close` |
| `hangar_reopen_tab` | `tab.reopen` |
| `hangar_list_closed_tabs` | `tab.closed` |
| `hangar_tab_status` | `tab.status` |
| `hangar_read_screen` | `tab.read` |
| `hangar_send_input` | `tab.send` |
| `hangar_wait_session` | `tab.wait` |
| `hangar_set_tab_auto_nudge` | `tab.auto_nudge` |
| `hangar_send_message` | `msg.send` |
| `hangar_message_history` | `msg.history` |
| `hangar_pipeline_profiles` | `pipeline` / `profiles` |
| `hangar_pipeline_submit` | `pipeline` / `submit` |
| `hangar_pipeline_list` | `pipeline` / `list` |
| `hangar_pipeline_status` | `pipeline` / `status` |
| `hangar_pipeline_pause` | `pipeline` / `pause` |
| `hangar_pipeline_resume` | `pipeline` / `resume` |
| `hangar_pipeline_cancel` | `pipeline` / `cancel` |
