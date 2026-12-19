# Tab Inspector: Technical Document and Design

This document specifies the Tab Inspector, the right-hand panel that shows the state of the selected tab. It covers issues #63 (panel and overview), #64 (Processes page), #65 (pull request line) and #75 (Start Claude with a session name). Each part is marked:

- **Today**: the code does this now. The file and type are named.
- **Planned**: no code yet. The text says what will be built.
- **Open**: the issue and the code disagree, or a decision is still needed. Each open item is also reported to `hangar:console`.

Profiles and the sign-in method are left out here. Profiles exist only in the open PR #66; they come after it.

> **Approval needed.** The new artboards listed in section 10 are not approved yet. The owner has to approve them before the window code starts. No window code is written until then.

## 1. What the Inspector shows

The Inspector is a 320 px panel at the right of the terminal. It opens and closes with a button in the context row and with `⌘I`. The context row keeps the path, the branch and the Inspector button. Other items move into the panel (#63). **Planned.** Today, `context_row` in `src/view.rs:1733` also draws the agent label (`info-agent`) and the session name (`info-session-name`).

Every panel has one status line at the top, in the same place for every state, with the time since the state began. For a shell tab, the status line and the pages are not shown (section 1.3).

### 1.1 Agent tab (Claude Code, Codex, agy)

| Part | Content | Source today | Status |
|---|---|---|---|
| Status line | State label and elapsed time | `Session.status` (`src/lib.rs`, `Status` at line 113) | Label **today** in `shown_state` (`src/lib.rs:165`). Elapsed time **planned**: no timestamp exists yet, `Session` only has `last_active_seq` |
| Overview: task | Task title, detail, progress | `Session.task_title`, `task_message`, `progress` (`src/lib.rs` around lines 391–401) | **Today** |
| Overview: subtasks | Count of active sub-task records | `Session.subtasks` | **Today** |
| Overview: changes | `5 files +120 -34` | `worktree_diff::inspect` (`src/worktree_diff.rs:91`) returns `WorktreeDiff` | Module exists. **No UI caller** today. **Planned** |
| Overview: resources | Processes, CPU, memory of the tab | `SessionMetrics` (`src/sys_metrics.rs:54`) | Totals **today** (`telemetry_view.rs` shows them). Inspector line **planned** |
| Overview: pull request | PR or MR of the branch, checks | none | **Planned** (#65, section 3.2) |
| Processes page | Commands, time, CPU, memory, ports | none | **Planned** (#64, section 3.1) |

### 1.2 Shell tab

Shell tabs have no status line and no pages (#63). Their content is:

- **Start agent**: a "Start Claude" button with a session name field (#75, section 4). **Planned.**
- **Resume recent session**: one line per recent Claude Code session of the folder. The data can come from `claude_session::find_latest_assistant_turn_in` (`src/claude_session.rs:261`), which reads the project folder. **Planned.** No list function exists today.
- **Changes**: one line, as above. **Planned.**
- **Resources**: total processes, CPU and memory of the tab. **Planned** as an Inspector line; the totals are **today**.

A shell tab changes to the agent content when an agent starts in it (#63, criterion 8). This comes from the OSC 7501 report (section 2).

### 1.3 States

`Today` means the code can produce the state now. `Planned` means it is part of the work listed in the issues.

| State | Meaning and source | What the Inspector shows | Artboard | Status |
|---|---|---|---|---|
| **waiting** | Agent blocked: `State::Blocked` in `src/terminal/status.rs:34` becomes `Status::Waiting`. Block kind `Permission`, `Question` or `Auth` (`BlockKind`, `src/terminal/status.rs:52`) | Amber status line: `Waiting for permission` (or question, sign-in) with elapsed time | `Main-inspector` (shows "Waiting for permission 3 min") | Today for the state. Elapsed time planned. Label for `Auth` is open (section 9) |
| **running** | `State::Working` becomes `Status::Running` | Running label, elapsed time | none new | Today for the state. The design of the Inspector for running is not confirmed (section 9) |
| **done** | `State::Done` becomes `Status::Done` | Done label, elapsed time | none new | Today for the state. Design not confirmed |
| **failed** | `State::Error` becomes `Status::Failed` | Red label with the task message | `Main-agents-failed`, `Shell/Failed-agent` (title "Failed agent state") | Today. Inspector content of these two artboards not checked line by line |
| **idle** | `State::Idle` becomes `Status::Idle` | Idle label, no elapsed time | none new | Today. See the conflict with "no report" below |
| **no report** | The tab has no OSC 7501 report. `shown_state` (`src/lib.rs:165`) gives `Program::Shell` and `Status::Idle`. If the process exited with success it gives `Status::Done` | Per issue #63 criterion 2: no invented state | none new | **Open**: the code shows Idle or Done, the issue says no state. See section 9 |
| **narrow window** | Below the minimum width the panel hides and the terminal keeps full width (#63, criterion 7) | Panel hidden, context row with path, branch and Inspector button | `Main-narrow` | **Planned**. No minimum width constant exists in the code (section 9) |
| **missing tool** | `gh` or `glab` is not installed: `Quiet(ToolMissing)` (#65, criterion 4) | One quiet line in the Overview: "gh is not installed. Pull request status is unavailable." Not an error color | `Main-pr-line` (quiet-line card) | **Planned** |
| **offline** | No network, or the host does not answer | One quiet line, the rest of the panel keeps working | none new (same line as missing tool) | **Planned**. Wording open |
| **signed out** | `gh` or `glab` has no session for the host | One quiet line, as offline | none new | **Planned**. Wording open |

Shell tab states that already exist in the design: `Shell/Shell-fallback` (rush not found, the tab uses zsh), `Shell/Shell-failed` (shell did not start), `Shell/Shell-exited` (shell ended). The behavior is **today** as described in `README.md` ("重新啟動之後" and "分頁列" sections: exit code shown, error shown when the start fails, fallback notice when rush is missing).

## 2. Where each value comes from today

| Value | Module and type | Refresh | Status |
|---|---|---|---|
| Folder and branch of a tab | `Session.folder`, `Session.branch` (`src/lib.rs`); branch from `git_head::branch_for` (`src/git_head.rs`) | Polled by the live thread every loop in `src/live.rs` (around line 296) | Today |
| Program kind and status | `ProgramStatus` (`src/terminal/status.rs:70`), read from OSC 7501 and turned into `Program` and `Status` by `shown_state` (`src/lib.rs:165`) | On each OSC 7501 report | Today |
| Block kind | `BlockKind` (`src/terminal/status.rs:52`), `Session.block_kind` | On each report | Today |
| Task title, detail, summary, progress | `Session.task_title`, `task_message`, `task_summary`, `progress`; `shown_summary` (`src/lib.rs`) | On each report | Today |
| Sub-task count | `ProgramStatus` sub-task records, `Session.subtasks` | On each report | Today |
| Time since the state began | none. `Session.last_active_seq` is a sequence number, not a time | Planned: set a `status_since: Instant` only when the `Status` value changes (#63, criterion 3) | Planned |
| Claude Code session id and name | `ClaudeSessionInfo { id, name }` (`src/claude_session.rs:27`) from `~/.claude/sessions/<pid>.json`, via `claude_session::for_process_tree` (`src/claude_session.rs:53`); stored in `Session.claude_session_id` and `Session.session_name` | Every poll in `src/live.rs` (around line 303) | Today |
| Resources of a tab | `SysMetricsSampler` (`src/sys_metrics.rs:795`) with `SAMPLE_INTERVAL` = 2.0 s (`src/sys_metrics.rs:19`), `aggregate_session_trees` (`src/sys_metrics.rs:191`) giving `SessionMetrics { procs, cpu_pct, rss_bytes }`. Started in `src/sessions.rs:255` | Every 2.0 s, background thread `hangar-sys-metrics` | Today |
| Changed files | `worktree_diff::inspect(dir, DiffBase)` (`src/worktree_diff.rs:91`) returns `WorktreeDiff` | Not called by the UI | Module exists. Planned |
| Telemetry panel gate | `telemetry_open` (`src/lib.rs:868`), toggled at `src/lib.rs:3910`, forwarded to `sessions.set_telemetry_open` and to the daemon (`DaemonState::set_telemetry_open`, `src/daemon.rs:931`; `DaemonClient::set_telemetry_open`, `src/daemon_client.rs:329`) | On toggle | Today. The same pattern is the precedent for gating the Processes page (section 3.1) |
| Per-tab stable id | `HANGAR_TAB_ID` (`src/tab_id.rs`), `SavedTab.tab_id` (`src/store.rs:133`) | Created once per tab | Today (see section 9 on #57) |
| Shell prompt mark | OSC 133 `A` (prompt start) is parsed in `src/terminal/status.rs:250` | On each prompt | Parser today. Whether rush emits it: to confirm |

## 3. Data contract for the background parts

The window only reads snapshots. The background parts run on their own threads and send results over a channel. Each send wakes the window through the `wake` handle that the app already receives (`live_app`, `src/main.rs`; the wake rate is limited by `src/wake.rs`). A slow request never blocks the window or the terminal (#65, criterion 6).

### 3.1 Process list (#64): planned contract

Today the sampler gives totals only: `ProcSample { pid, ppid, rss_bytes, cpu_time_ns }` (`src/sys_metrics.rs:180`), read with `list_proc_samples` (`src/sys_metrics.rs:627`). The command text and the listening ports are not read yet.

Proposed types, not yet written (name and module are proposals):

```rust
// proposed: a new module, for example src/processes.rs
pub struct ProcessRow {
    pub pid: u32,
    pub ppid: u32,
    pub command: String,      // secrets already masked (section 3.1.3)
    pub started_at: Instant,  // running time is derived from it
    pub cpu_pct: f32,
    pub rss_bytes: u64,
    pub ports: Vec<u16>,      // TCP ports in LISTEN state
    pub origin: RowOrigin,    // InTree | Detached | RushRun
}

pub struct TabProcesses {
    pub tab_id: String,       // HANGAR_TAB_ID, not HANGAR_SESSION_ID
    pub rows: Vec<ProcessRow>,
    pub collected_at: Instant,
}
```

**Key.** The key is `tab_id`. The README says `HANGAR_SESSION_ID` is a small integer that can change after a restart. `HANGAR_TAB_ID` does not change.

**3.1.1 Refresh.** The walk of the process tree runs with the sampler, every 2.0 s, as today. CPU and memory are read every tick. Command text and ports are read only while the Processes page is open. This follows the telemetry gate (section 2). The gate is a flag that the window sets when the page opens and clears when it closes, the same way `telemetry_open` works.

**3.1.2 What stops while the page is closed.**
- Command text and ports are not collected (#64, criterion 7).
- The tree walk keeps running. It has to: criterion 3 needs the processes that were seen in the tree before they detached. The walk stores only pids and start times for that. This is a design decision for the owner to confirm.
- Totals (CPU, memory) keep running, as today.

**3.1.3 Secrets.** Before a command is stored in `ProcessRow.command`, arguments that look like a token or a password are replaced with `••••••`. This covers `--token VALUE`, `--password=VALUE` and `NAME=VALUE` assignments with a secret-like name. The rule is applied in the producer, so the window never holds the raw text.

**3.1.4 Detached processes.** A process that leaves the tree has parent 1. Its environment still holds `HANGAR_SESSION_ID`, but macOS does not show another process's environment to the user. So the producer remembers each pid it has seen in a tab's tree. The row moves to the "Left this tab" group and stays until the process ends (#64, criterion 3).

**3.1.5 Commands run by rush.** Rush reports only a count of active commands per tab (`src/rush_bridge.rs`, through `rpc.sock`). The command text is not reported. The planned contract asks `faberline/rush` for `{ tab_id, command, started_at }` per active command. That change is in another repo. Until it exists, the page shows the arguments of the process (`rush-agent`). **Planned, depends on rush.**

**Candidate macOS calls** (to verify when the code is written, no subprocess): `sysctl` with `KERN_PROCARGS2` for the arguments, and `proc_pidinfo` with the socket flavour for the ports. These are not verified yet.

### 3.2 Pull request line (#65): contract

The lookup is written in another session, on branch `feat/issue-65-pr-lookup`: `src/pull_request.rs` and `docs/pull-request-lookup.md`. That branch is not on `main` yet. The full design is in its `docs/pull-request-lookup.md`, and that document is the source of truth. This section lists only the types the window reads. The types below were sent by `hangar:console`:

```rust
// from feat/issue-65-pr-lookup, src/pull_request.rs
pub struct PullRequest {
    pub number: u64,
    pub title: String,            // text from outside: one line, cut with an ellipsis
    pub review: ReviewState,
    pub checks: ChecksState,
    pub link: Option<String>,     // opens in the browser on click
}
pub enum ReviewState { Approved, ChangesRequested, ReviewRequired, None, Unknown }
pub enum ChecksState { Passing, Failing, Pending, None, Unknown }
pub enum Quiet { ToolMissing, SignedOut, Offline, Timeout, Unavailable }
pub enum Lookup { Found(PullRequest), None, Quiet(Quiet) }
pub enum Status { Ready(Lookup), Pending }
// Lookups::request(folder) -> Status. It never waits.
```

**What the window shows.**

| `Status` | Line in the Overview |
|---|---|
| `Ready(Found(pr))` | The line: number, title (one line, ellipsis), review, checks. A click opens `link` |
| `Ready(None)` | Nothing. No line, no error (#65, criterion 3) |
| `Ready(Quiet(q))` | One quiet line, not an error color. The rest of the panel keeps working (#65, criterion 4) |
| `Pending` | Nothing. While the first result is pending, the other lines do not move when it arrives |

**Lookup key and cache.** `Lookups::request` is keyed by repository and branch. The cache holds a result for 60 s. A request times out after 10 s. Hangar sends at least 2 s between two requests (#65, criterion 5).

**Wake, not polling.** `Lookups` takes a callback that wakes the window when a pending request is done. The window does not poll (#65, criterion 6: a slow request never blocks the window or the terminal).

**Refresh.**
- A change of branch calls `request` for the new branch (criterion 2).
- Selecting a tab calls `request` only when the cache has no entry, or the entry has expired (criterion 5).
- Lookups run only while the Inspector is open and the tab is selected. When the Inspector closes, no new requests start.

**Auth.** Hangar stores no token. It calls the user's own `gh` or `glab`, which use their own sign-in. Hangar asks `glab` whether it knows a host, and does not read the `glab` config file. The field `Settings.glab_config` goes away in that branch (#65).

**Tests.** The tests use stub `gh` and `glab` programs on `PATH`, and make no network request (#65, criterion 7).

## 4. Start Claude and session naming (#75)

### 4.1 Name proposal, first match wins

| # | Rule | Example | Data source |
|---|---|---|---|
| 1 | The tab had a session name before: use it again | `hangar:issue-74` (the tab was named this before) | `Session.session_name`, saved in `SavedTab.session_name` (`src/store.rs:133`) |
| 2 | The tab is in a linked worktree: `<workspace>:<worktree name>` | workspace `hangar`, folder `../hangar-wt/issue-74` gives `hangar:issue-74` | Worktree detection in `src/git_head.rs` (it reads `gitdir:`). Worktree name = folder name (`src/discover.rs` creates `../<repo>-wt/<name>`) |
| 3 | The workspace has no `<workspace>:console` tab yet: `<workspace>:console` | workspace `weave`, no console tab gives `weave:console` | Names of all open tabs, in all workspaces |
| 4 | Otherwise: `<workspace>:<folder or branch name>` | workspace `checkout-platform`, folder `web-checkout` gives `checkout-platform:web-checkout` | Folder name. Branch or folder: open (section 9) |

**Numbering.** If another open tab, in any workspace, already has the proposed name, a number is added: `checkout-platform:web-checkout-2`, then `-3`, and so on. The separator and the exact form are open (section 9). The numbered design is artboard `Shell/Start-claude-numbered`.

**Edit.** The user can change the name before the start. A changed name is the name that is used (criterion 3). An empty name starts Claude without `--name` (criterion 3).

**Out of scope.** Names for Codex and agy. Renaming a session that is already running.

### 4.2 Safe passing to the shell

The name is typed into the tab's PTY as one line. Quoting protects against the shell, and the rules below protect against everything else.

1. **Refuse control characters.** A line break, a carriage return or a tab in the name would send the line early or run a second command. The name field refuses these characters. Length limit: open. `src/claude_session.rs` has a private limit of 128 bytes for session ids (`MAX_SESSION_ID_LEN`); a similar limit is proposed for names.
2. **Quote in single quotes.** Inside single quotes the shell does not expand `$`, backticks, `;`, `|`, `&` or spaces. A single quote inside the name is written as `'\''`.
3. **Use `--name=` with the value attached.** A name that starts with `-` must not be read as an option. `--name=-n` gives the value `-n`. **Open:** verify that the installed `claude` accepts the `--name=VALUE` form, and that `rush` parses single-quoted strings the same way.
4. **Send one line.** The line is written to the PTY once, followed by one Enter. The name is not written in parts.

| Name typed | Line sent to the shell |
|---|---|
| `hangar:issue-74` | `claude --name='hangar:issue-74'` |
| `it's $HOME` | `claude --name='it'\''s $HOME'` |
| `a; rm -rf x` | `claude --name='a; rm -rf x'` |
| `` `id` `` | `claude --name='`id`'` |
| `-n` | `claude --name='-n'` |
| empty | `claude` |

The test in section 7 runs the built line through `sh -c` with a stub `claude` that prints its argv. It checks that each name arrives as one argument and that nothing else runs.

### 4.3 When the button is there

The button is shown only for a shell tab that shows its prompt. It does nothing when a program is running in the tab or when text is typed at the prompt (criterion 5). The prompt is known from OSC 133 `A` (section 2). Whether rush emits it, and how to see that text was typed, is open (section 9).

After the start, the panel shows the agent content, and keyboard focus goes to the terminal (criterion 6).

## 5. What is saved over a restart (#63 criterion 5, #74)

### 5.1 Today

The file is `~/Library/Application Support/hangar/workspaces.json` (README). `src/store.rs` writes it on a background thread, atomically. The version is `VERSION = 1` (`src/store.rs:19`). The saved types are:

- `Saved` (`src/store.rs:105`): selected workspace, workspaces, font size, sort order, global feature flags.
- `SavedWorkspace` (`src/store.rs:117`): name, folder, tabs, sort, pins.
- `SavedTab` (`src/store.rs:133`): `tab_id`, folder, pinned, `claude_session_id`, `session_name`, `last_status`, `task_summary`, feature overrides.

### 5.2 Planned

- **Inspector open or closed** (#63, criterion 5). A new optional field in `Saved`, `inspector_open: bool`, with `#[serde(default, skip_serializing_if = ...)]`. This follows the pattern of `workspace_sort`. Because the field is optional, the file version does not need to change.
- **Session name** is already saved (`SavedTab.session_name`). The name typed in the field before the start is not saved. This is a proposal; open in section 9.
- **Overview or Processes page** is not saved.

### 5.3 Both start paths (#74)

Every start goes through `window()` (`src/lib.rs:2285`). That function reads the saved file and calls `Hangar::restored` (`src/lib.rs:1617`, called at `src/lib.rs:2343`). The entry points are:

- `live_app_auto_daemon` (`src/lib.rs:2182`): the normal GUI path (`src/main.rs`), attached to `hangard`. The daemon also keeps its own layout (`DaemonLayout`, `src/daemon.rs:188`; `daemon_layout`, `src/lib.rs:1484`).
- `live_app_with_notifier` (`src/lib.rs:2132`): the path without the daemon. `src/main.rs` uses it for `--smoke`.

**Requirement.** The Inspector state and the session names must come back in both paths. The test in section 7 runs the save and restore through both entry points, with a temporary file and an isolated socket.

**Note on #74.** Issue #74 was not among the issues given for this document. The description above comes from the code, not from #74. This is in section 9.

## 6. Keys, focus and accessibility

### 6.1 Keys

| Key or action | Effect |
|---|---|
| `⌘I` | Opens or closes the Inspector (#63) |
| Context row button | Same as `⌘I`. Design id `inspector-toggle-btn`, label "Toggle Inspector" |
| Tab | Moves focus through the panel's controls in order: tabs, page content, buttons |
| Enter on "Start Claude" | Starts Claude (section 4) |
| Close button | Closes the panel. Design id `inspector-close-btn`, label "Close Inspector" |

Existing shortcuts are not changed. `Esc` is not used by the Inspector, because `Esc` belongs to the running program.

### 6.2 Focus

- Opening or closing the Inspector resizes the terminal and its PTY. Keyboard focus returns to the terminal (#63, criterion 4). Today the terminal already restores focus to `terminal-screen` (README).
- Focus is not moved into the Inspector when it opens, so typing still goes to the terminal.

### 6.3 Ids

Design ids from the canvas, and the ids used in code today:

| Element | Design id (canvas) | Code today | Planned |
|---|---|---|---|
| Panel | `inspector-pane` | none | `inspector-pane` |
| Overview tab | `tab-overview` | none | `inspector-tab-overview` |
| Processes tab | none | none | `inspector-tab-processes` |
| Start button | none | none | `inspector-start-claude` |
| Session name field | none | none | `inspector-session-name` |
| Pull request line | none | none | `inspector-pr-line` |
| Processes list | none | none | `inspector-processes` |
| Branch chip | none (the approved design has no id) | `info-branch` (`src/view.rs`, `context_row`) | keep |
| Agent label | none | `info-agent` | keep |
| OSC 7501 state | none | `osc7501-kind`, `osc7501-progress`, `osc7501-subtasks` (`src/view.rs:1863`, `1895`, `1917`) | keep |

The design ids and the code ids do not have to match. The Rust side uses the Surface node ids. The table only fixes the names to use.

### 6.4 Accessibility

- Icon-only buttons have an `aria-label` (toggle, close, copy).
- The status line announces a state change to screen readers. The role is open (section 9).
- The "missing tool" line is text, not an icon only.
- Text contrast follows the rule in `README.md` for the terminal colors: 4.5:1 for text.

## 7. Acceptance criteria and planned tests

No code exists yet, so every test below is **planned**. Each test is written before the code, as `AGENTS.md` asks.

| Issue | Criterion | Planned test | Level |
|---|---|---|---|
| #63 | 1. Selecting another tab or workspace changes the Inspector | `inspector_follows_selected_tab` | unit (lib state) |
| #63 | 2. OSC 7501 updates the status; no report, no invented state | `no_report_shows_no_state` (depends on section 9 decision) and `osc7501_updates_status` | unit |
| #63 | 3. Time restarts only when the state changes | `status_since_changes_only_on_status_change` | unit |
| #63 | 4. Open and close resizes the PTY and returns focus to the terminal | `toggle_resizes_pty_and_returns_focus` | integration (live app) |
| #63 | 5. Open state is kept after restart | `inspector_open_survives_restart_both_paths` | integration (store, both entry points) |
| #63 | 6. At 1280 px with a long path, branch and title, no text leaves the panel | `inspector_layout_1280_long_text` | UI layout check |
| #63 | 7. Below the minimum width the panel is hidden | `inspector_hidden_below_min_width` (needs the width, section 9) | unit |
| #63 | 8. Shell shows shell content; changes to agent content when an agent starts | `shell_content_then_agent_content` | unit |
| #64 | 1. Command started by an agent through rush appears only in its tab | `process_list_scoped_to_tab_id` | unit (fixture tree) |
| #64 | 2. Rush command shows its text when rush reports it | `rush_reported_command_text_used` | unit (fixture report) |
| #64 | 3. Detached process stays under its tab in the background group until it ends | `detached_process_remembered_until_exit` | unit (fixture tree) |
| #64 | 4. A listening TCP port is shown | `listening_port_shown` | unit (fixture socket) |
| #64 | 5. Token or password is hidden | `secrets_masked_in_args_and_env` | unit |
| #64 | 6. Ended process leaves the list at the next refresh | `ended_process_removed_next_refresh` | unit |
| #64 | 7. While the page is closed, no command text or ports are collected | `no_command_text_collected_while_closed` | unit (counter on the collector) |
| #65 | 1. GitHub and GitLab remotes recognized in SSH and HTTPS form; self-hosted GitLab | `remote_parse_github_gitlab_selfhosted` | unit |
| #65 | 2. Branch change changes the line | `branch_change_starts_new_lookup` | unit (stub `git`) |
| #65 | 3. No PR, no remote, unknown host: no line and no error | `no_pr_no_remote_unknown_host_no_line` | unit |
| #65 | 4. Missing, signed out or offline: one quiet line; rest works | `quiet_variants_one_line` (`ToolMissing`, `SignedOut`, `Offline`, `Timeout`, `Unavailable`) | unit with stub `gh`, `glab` |
| #65 | 5. Quick tab selections do not start a request each; cache is used (60 s); at least 2 s between requests | `quick_selection_uses_cache_and_spacing` | unit with stub tool that counts calls |
| #65 | 6. A slow request never blocks the window | `slow_lookup_does_not_block_window` | unit with stub that sleeps |
| #65 | 7. Tests use stub `gh` and `glab`; no network | `stub_tools_only_no_network` | unit (environment check) |
| #75 | 1. Each naming rule gives its name; first match wins | `name_rules_first_match_wins` (one case per rule) | unit |
| #75 | 2. A used name gets a number; check covers all workspaces | `name_collision_numbered_across_workspaces` | unit |
| #75 | 3. A changed name is used; empty name starts Claude without `--name` | `edited_name_used_empty_name_no_flag` | unit |
| #75 | 4. Spaces, quotes, `$`, backticks, `;`, line break: one argument; leading `-` is a value | `name_quoting_one_argument` with `sh -c` and stub `claude` | integration (shell) |
| #75 | 5. Button only at a prompt with nothing typed; does nothing otherwise | `start_button_only_at_empty_prompt` | unit |
| #75 | 6. After start: agent content; focus in terminal | `start_switches_content_and_focus` | integration |
| #75 | 7. `claude` missing: shell shows its own error; tab stays usable | `missing_claude_shows_shell_error` | integration (stub PATH) |

## 8. Out of scope

- Profiles and the sign-in method (PR #66). The Overview bottom row in #63 that holds the profile, the sign-in method and Auto-Ask is left out until #66 is merged.
- Reading agent transcripts.
- Model and context usage (Claude Code and agy status line command, later).
- Full diff, the conversation, host-wide CPU or rush statistics.
- Stopping a process from the Inspector (#64).
- Creating, merging or commenting on a pull request (#65).

## 9. Open questions

Each item is reported to `hangar:console`.

1. **No report is not Idle or Done.** #63 criterion 2 says a tab without a report shows no invented state. `shown_state` (`src/lib.rs:165`) gives `Idle` without a report, and `Done` when the process exited with success. Decide what the panel shows for each case.
2. **Label for sign-in.** `BlockKind::Auth` is labelled "Auth" (`src/terminal/status.rs:52`). #63 says "sign-in". Choose one label.
3. **Session tab in the design.** The approved Overview design (`Main-inspector`) has an Overview and a Session tab. The Session tab (agent name, branch) is not in #63. The issue names the Processes page. Keep the Session tab, replace it with Processes, or show both?
4. **Minimum width.** No minimum width constant exists in the code (search of `src/`). "Usable terminal" is not defined. The narrow artboard uses 900 px as an example only. The owner has to decide the number.
5. **Status in narrow mode.** Criterion 6 covers 1280 px. It is not decided whether the status is visible when the panel is hidden.
6. **Branch or folder in rule 4.** The issue says "folder or branch name". This document proposes the folder name. Confirm.
7. **Duplicate number format.** The design uses `-2`. Confirm the separator and whether the check is case-sensitive.
8. **Claude flags.** Verify `claude --name=VALUE` with the installed Claude Code, and that rush parses single-quoted strings with `'\''`.
9. **Shell prompt mark.** Confirm that rush emits OSC 133 `A`, and how to tell that text is typed at the prompt.
10. **Rush command report.** #64 needs rush to report `{ tab_id, command, started_at }`. This is a change in `faberline/rush`, not in this repo.
11. **Issue #57 and the stable tab id.** #64 says "#57 adds a stable tab id". The code already has `HANGAR_TAB_ID` (`src/tab_id.rs`) and `SavedTab.tab_id`. Check whether #57 is done.
12. **Issue #74.** It was not among the issues given for this document. Section 5.3 is based on the code. Check #74 against it.
13. **Pull request types.** The types in section 3.2 come from branch `feat/issue-65-pr-lookup`, which is not merged. If that branch changes them, this section changes with it.
14. **Detached-process memory.** How long a detached pid is remembered after the process ends. The pull request cache (60 s), timeout (10 s) and spacing (2 s) are set by section 3.2.
15. **Stitch to Claude Design.** Issue #63 and #75 name Stitch screens. The design moved to the Claude Design canvas (comment of 2026-12-18). Stitch is reference only.
16. **Accessibility role of the status line.** Live region or plain text.
17. **Running, done and idle designs.** The approved Overview shows only the waiting state. Running, done and idle have no artboard in the canvas. They are not in the list of new artboards, so none was added. The owner decides.

## 10. Design artboards

Canvas: "Hangar Design", https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy. The existing artboards are not changed.

Existing artboards used by this document:

- Overview of the approved panel: https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Main-inspector (port of Stitch screen `08027c0193664472bbdcceb4a710eb7c`)
- Failed agent: https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Shell-Failed-agent
- Failed agent in the main window: https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Main-agents-failed
- Shell fallback notice: https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Shell-Shell-fallback
- Shell failed to start: https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Shell-Shell-failed
- Shell exited: https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Shell-Shell-exited

New artboards, **waiting for owner approval** (added to the canvas in this PR; existing artboards are unchanged):

- Shell content with Start Claude and an editable session name: https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Shell-Start-claude
- The same with a name that got a number: https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Shell-Start-claude-numbered
- Processes page: https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Main-processes
- Pull request line in six states (approved or not, checks passing, failing, running, no checks, quiet line), and a pending card that shows nothing: https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Main-pr-line
- Narrow window with the panel hidden: https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Main-narrow
