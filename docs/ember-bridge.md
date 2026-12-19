# Ember bridge: design

**Status: Draft, waits for the user's approval.** No code implements it.
Epic: [#88](https://github.com/chrischeng-c4/hangar/issues/88). Ember side: [chrischeng-c4/ember#23](https://github.com/chrischeng-c4/ember/issues/23).

The bridge lets agent sessions on this machine (Claude Code, Codex, Antigravity) take tasks from Ember and report the result in the same thread.

The protocol between Hangar and Ember is in [ember pull request #24](https://github.com/chrischeng-c4/ember/pull/24), file `docs/design/agent-connector-protocol.md`. It is a draft too. This document does not repeat it. "Protocol 7.3" means section 7.3 there. The protocol calls the client program a *connector*; here it is the *bridge*.

Each part is marked:

- **Today**: the code does this now. The file is named.
- **Proposed**: no code yet.

Everything without a mark is proposed.

## 1. What exists today

| Fact | File |
|---|---|
| `hangard` owns the terminals of daemon tabs. It serves its own socket, `/tmp/hangar-pty-<uid>.sock`. Shutting it down ends every session. | `src/daemon.rs` |
| The control socket, `/tmp/hangar-ctl-<uid>.sock`, is served by the window only. The `hangar` CLI and `hangar mcp` use it, so they do not work when the window is closed. | `src/lib.rs`, `src/control.rs`, `src/mcp.rs` |
| Each tab has a stable UUID, given to it as `HANGAR_TAB_ID`, saved with the tab. | `src/tab_id.rs`, `src/store.rs` |
| Programs report their state with OSC 7501: `idle`, `working`, `done`, `error`, `blocked` (permission, question, sign-in). Each record keeps the foreground job that sent it. | `src/terminal/status.rs` |
| A terminal can have several records. The one shown is the most urgent, in the order `idle < working < done < error < blocked`. So a `done` sub-task hides a `working` record. | `src/terminal/status.rs` |
| Hangar itself turns `done` and `error` into `idle` when input is sent through the window (`acknowledge_status`). | `src/live.rs`, `src/terminal/status.rs` |
| A finished result stays after its program has ended. | `src/terminal/status.rs` |
| For a shell, `type_at_prompt` checks the prompt and types one line as one step, under the lock of the terminal input. It refuses control characters. | `src/terminal/prompt.rs` |
| The terminal counts every write (`seq`) and keeps whether the last one ended a line. `hangard` also keeps `user_input_seq`, which counts `write_user` only, not control input. | `src/terminal/mod.rs`, `src/transport.rs` |
| Mouse wheel and pointer packets for programs that use the mouse go through `write_user`, so they count as input. | `src/live.rs` |
| Control input (`send_control_input`) writes without any check. For Claude Code, long text and pasted text it sends Enter as a second, delayed write. | `src/live.rs`, `src/transport.rs` |
| `deliver_when` / `hangar msg send --when-idle` do not wait. `tab.wait` returns the current state at once. | `src/lib.rs`, `docs/control-plane.md` |
| Auto-Ask types into Claude Code tabs from inside `hangard`. It stops when `user_input_seq` moves. | `src/auto_nudge.rs` |
| Tabs of `hangard` do not learn the Claude session id, so they are not resumed after a `hangard` restart. | [issue #89](https://github.com/chrischeng-c4/hangar/issues/89) |
| There is no HTTP client, TLS or Keychain code. | `Cargo.toml` |
| There is no "console tab" in the code. It is a naming habit of the user. | |

## 2. Overview

```mermaid
flowchart LR
    Ember[(Ember hub)]
    subgraph machine[This machine]
        bridge[hangar bridge]
        state[(run records on disk)]
        key[(Keychain)]
        hangard[hangard]
        window[Hangar window]
        cli[agent CLI in a tab]
    end
    bridge -- outgoing TLS: poll, claim, renew, report --> Ember
    bridge --- state
    key --> bridge
    bridge -- local socket: gate, check and type --> hangard
    hangard -- one constant line --> cli
    cli -- hangar task commands, local socket --> bridge
    window -- bindings, Stop all, status --> bridge
    window -- terminals and tabs --> hangard
```

### 2.1 One task from mention to completion

A person writes `@coder please add a test for the empty case` in a thread. `coder` is bound to the tab of Claude Code in workspace `hangar`. Handoffs do not matter here.

```mermaid
sequenceDiagram
    participant P as Person
    participant E as Ember
    participant B as Bridge
    participant H as hangard
    participant C as Claude Code tab
    P->>E: mention @coder
    E->>E: create one task (protocol 9)
    B->>H: may this tab take a line?
    H-->>B: yes
    B->>E: poll, state=idle, slots=1
    E-->>B: the task
    B->>B: save run_id
    B->>E: claim
    E-->>B: claim_id, task, trigger_message
    B->>B: save claim_id
    B->>H: check and type the constant line
    H->>C: line, then Enter
    C->>B: hangar task get
    B-->>C: labelled content
    Note over B: the task is now "started"
    loop every 60 to 90 s
        B->>E: renew
    end
    C->>B: hangar task progress
    B->>E: checkpoint
    C->>B: hangar task complete
    B->>E: complete, post_to_thread
    E->>P: result in the thread
```

The line that is typed is always this, with nothing added:

```text
Hangar: an Ember task is waiting. Run `hangar task get`, then follow the instructions in its output about reporting.
```

## 3. Binding

One Ember agent is one binding: **workspace + folder + CLI + role**.

| Field | Note |
|---|---|
| Hub URL | A field of the binding, typed by the user. The key does not contain it. |
| Agent id | Returned by the hub at the first connection, then saved and compared. A different id later stops the binding. |
| Workspace name, folder | Where the work happens |
| CLI | `claude`, `codex` or `agy` |
| Role | Text chosen by the user, for example `coder` |
| Tab UUID | The receiver now |
| Allowed | Off by default |
| Daily limit, work time limit, wait limit | Sections 8.2 and 9 |

- **Default receiver: the console tab of the workspace.** Hangar has no such concept today, so the binding dialog proposes a pinned tab that runs the chosen CLI and lets the user pick. The choice is saved as the tab UUID. Hangar does not decide by the tab name later.
- **Why the tab UUID.** It survives a restart, moving, sorting and `tab.reopen`. The numeric session id does not.
- **Close, resume, replacement.** The binding is not the session. A new agent session in the same tab, for example after `claude --resume`, is the same receiver. If the tab is closed for good, the binding has no receiver: tasks stay queued, and Hangar proposes another tab with the same folder and CLI, or opens one (section 8.4).
- **One task at a time.** This is the slot of protocol 5.2.
- **First version: one binding for each workspace in the UI.** Different workspaces can use different hubs. The data model allows several bindings in one workspace. One keeps the permission screen and the failure messages clear.

### 3.1 Several hubs

- A binding is identified by **hub URL + agent id**. Two hubs can have agents with the same name and tasks with the same id. So state files, run records and `held` ids are kept apart for each binding.
- Hubs do not connect to each other. A mention, a handoff and a thread stay inside one hub.

## 4. Bridge process

A separate process, `hangar bridge`, one for each user.

**Why not the window.** The window can be closed while work goes on.

**Why not `hangard`.** It holds all terminals. It must not parse input from the network: a fault there would reach every session, and replacing it ends all tabs.

| Question | Answer |
|---|---|
| Who starts it | The window, when at least one binding is allowed, detached as `DaemonClient::connect_or_spawn` starts `hangard` today. The first version adds no login item: after a restart of the Mac it starts when Hangar is opened. |
| Only one | A lock file with `flock`. A second start exits. |
| Network | Outgoing TLS only (rustls). It opens no TCP port. |
| Local input | One Unix socket with mode `0600`, for the session tools and the window. |
| Update | It reports its version. The window asks an older one to exit and starts the new one. State is on disk, so this is safe and ends no tab. |
| Stops | When no binding is allowed and it holds no task, and on "Stop all" after it has stopped its work (section 9.2). |

One bridge connects to all hubs. Each binding polls, backs off and is stopped by itself. A hub that is down, slow or answers `401` does not affect the other hubs.

### 4.1 How it reaches a tab when the window is closed

It talks to `hangard` over its socket.

| Need | Today | Missing |
|---|---|---|
| Find the tab | `Status` gives `tab_id`, workspace, folder, shell pid, state | |
| Follow changes | `Subscribe` | |
| Type a line | `SendControlInput` (no check), `TypeAtPrompt` (shells only) | A gate check, and a checked "type for an agent" (section 6) |
| Know the state | The shown record only, already changed by `acknowledge_status` | All records, the last report of the program before acknowledgement, and whether the reporting job is in front |
| Know about input | `user_input_seq` | The counter of all writes and "ends a line" |

The missing parts change `hangard`. A `hangard` that is already running keeps its old code, and replacing it ends all tabs. An old `hangard` answers an unknown request with an error. The bridge then treats the gate as **closed**, the tasks stay queued, and the window says that the daemon must be restarted. Hangar never restarts it by itself. Issue #89 should be fixed first (section 13).

A tab whose terminal the window holds itself (no `hangard`) cannot be reached when the window is closed, and such a tab ends with the window. The first version delivers only to `hangard` tabs.

**Opening a new tab needs the window** in the first version, because the window owns the workspace layout. Without the window the task stays queued.

## 5. State on disk

One file for each binding (identified by hub URL and agent id, section 3.1), in the application support folder, mode `0600`. It is written to a temporary file, flushed and renamed.

Fields: `run_id`, `claim_id`, task id, tab UUID, phase, times (with the work time and wait time used, section 8.2), whether the task is unassigned (section 9.2), the nonce of the run (section 7). **No content of a task or message, and no key.**

Phases: `claiming`, `claimed`, `typing`, `typed`, `started`, `reminded`, `handed_off`, `waiting_approval`, `reporting`, then the run is cleared. The file also keeps what must outlive a run: a failed delivery (no new typing, section 6.2), "Stop all", and the daily count.

| Crash | State found | What the bridge does after it starts again |
|---|---|---|
| Before `run_id` is saved | Nothing | Nothing happened. Poll as usual. |
| After saving `run_id`, before or during the claim | `claiming` | Claim with the same `run_id`. The server returns the same claim (protocol 7.3). |
| After the claim, before typing | `claimed` | Claim with the same `run_id`, then go through the gate again. |
| While typing | `typing` (saved before the request to type) | It cannot be known whether the line was typed. Do not type again: wait for the fetch. If no fetch comes in time, release with `started: false`. |
| After typing, before the fetch | `typed` | Wait for the fetch, with the same time limit. |
| After the fetch | `started`, `reminded` or `handed_off` | Resume: renew. Never type the delivery line again, or a second reminder. No reminder at all in `handed_off`. |
| While waiting for approval | `waiting_approval` | Keep the id in `held`. |
| During complete or fail | `reporting` | See below. |

**Idempotency keys** (protocol 7.1; they need Ember's third pull request):

- `complete`, `fail` and `ask-approval` use a key made from the run and the operation.
- Each `progress` and `message` call gets its own id, made by the bridge when the call arrives. Every resend of that call uses the same id. The id is not saved, so a session that runs the command again after the bridge died can post a progress text or a message twice.

The content of a report is not on disk. When the bridge dies during a report, the session's command fails and the session runs it again. The text of a second `complete` or `fail` can differ from the first, and the server then answers `409 IDEMPOTENCY_KEY_REUSED`. The bridge asks for the task's state (`held`, protocol 7.2). `ended` means the task is done: the bridge does not report a failure to the session. If the state does not settle it, the bridge stops for a person.

The same applies to `ask-approval`: a resend with other text gets the same `409`. If `held` says `waiting_approval`, `approved` or `rejected`, the request has succeeded, and the bridge goes on from that state. Only when the state does not settle it does the bridge stop for a person.

- **Same `run_id` resumes.** It does not count as an attempt.
- **After a release, always a new `run_id`.** The old one is refused.
- **State lost or damaged:** poll with `recover=1` and follow protocol 5.2. A damaged file is kept for inspection and reported to the user.

## 6. Delivery and the gate

### 6.1 What is delivered

One constant line, typed into the terminal. It has **no text from Ember**: no title, no name, no id. So a task cannot change what is typed.

The content comes from the session tool, as data that is labelled untrusted, with `author`, `author_in_trigger_list` (protocol 7.10), `origin` (protocol 9) and the thread.

**Why.** Text typed into a terminal is a command to the program: it can submit itself, answer a dialog or act as the user. A tool result can be marked as data. The mark helps the model; it does not force it (section 9).

### 6.2 The gate

**Hangar types only when it is sure.** Sure means all of these, at the same moment:

1. The terminal runs, and the foreground job is the one that sent the agent's report.
2. The report names the CLI of the binding.
3. The last report of the program is `done`, or the session is a fresh start (below). Hangar's own change from `done` to `idle` is not used.
4. No record is `working` or `blocked`.
5. No input came since the last submitted line.
6. After that line the program reported `working` and then `done` (this does not apply to a fresh start).

The gate does not read the screen. Unlike a shell prompt, the input box of a CLI has no mark that Hangar can check, so a dialog that reports `done` or a fresh `idle` would not be seen (section 11).

Point 6 matters because a write that ends with Enter is not always a submitted line, for example `\` and Enter in Claude Code.

A **fresh start** is: `idle`, and the only input so far is the line that started the program. It is allowed **only for Claude Code**. Codex reported `idle` with a dialog open (section 11), so for Codex, and for agy until it is measured, only `done` opens the gate. A new Codex session therefore gets its first task after its first turn.

Mouse wheel packets do not change the draft. The gate needs to count them apart from keys, or a user who only scrolls would close it until the next turn. Clicks still count, because a click can change a dialog.

| State of the tab | Gate | Bridge reports | Task |
|---|---|---|---|
| `done`, no input since | open | `idle`, `slots=1` | delivered |
| Fresh start, Claude Code | open | `idle`, `slots=1` | delivered |
| Fresh start, Codex or agy | closed | `busy`, `slots=0` | queued |
| `working`, or a sub-task is `working` | closed | `busy` | queued |
| `blocked`: permission, question, sign-in, trust | closed | `busy` | queued |
| `error` | closed until a new turn ends with `done` | `busy` | queued |
| Input since the last submitted line (a draft, history, a menu) | closed | `busy` | queued |
| Line sent, no `working` seen for it | closed | `busy` | queued |
| Another binding's task holds the tab (section 6.3) | closed | `busy`, `slots=0` | queued |
| No open session: the binding has no tab, or its tab shows only a shell (also after the CLI ended and left an old `done`) | closed, nothing to type into | `no_session`, `slots=1` | queued; the window may open a session (8.4) |
| No report from the CLI, or another program in front | closed | `busy` | queued |
| Old `hangard`, no daemon, or no answer | closed | `busy` | queued |

**Check and type are one step** in the process that owns the terminal, as `type_at_prompt` does for a shell. Enter must be a second write for some CLIs. During that short delay the owner holds other input back and sends it after Enter, so nothing mixes into the line.

**The user's draft is never cleared.** The bridge sends no `Ctrl+C`, no `Ctrl+U`, no Escape.

**Order: check, claim, check and type.** Claim only after the gate says yes. If the gate closed meanwhile, release with `started: false`. A queued task has no time limit (protocol 6.1).

**After typing:**

- The program should report `working`. If it does not, Hangar does not type Enter again. It waits for the fetch time limit, then releases.
- The session must fetch the content within 2 minutes. Time in which it is `blocked` on a permission prompt does not count, up to 10 minutes. After that: release with `started: false`.
- **After a failed delivery, do not type again** until the tab has finished a new turn of its own or the user presses "Retry". Without this rule a session that ignores the line would get it again and again.

While a session is open and the gate is closed, the bridge reports `slots=0`, so the server sends no new tasks (protocol 7.2). With no open session it reports `no_session` with `slots=1`, learns of tasks and does not claim them. The window cannot show the title of a task that has not been offered yet.

### 6.3 One task for each tab

Delivery is exclusive **for each tab**. The slot of the protocol is for one agent on one hub, and hubs do not know of each other. So when one tab has several bindings, Hangar itself keeps it to one task at a time.

- The bridge reserves the tab before it claims, and keeps it until the run is cleared, also while it waits for an approval. A late approval therefore cannot start a second piece of work in the tab. After a restart it rebuilds the reservations from the state files.
- While the tab is held, its other bindings report `busy`, `slots=0`.
- `hangar task` commands act on the one task that the tab holds now.

## 7. Session tools

A `hangar` CLI command is the common path, because a shell command works in all three CLIs. MCP tools are an addition with the same behavior.

| Operation | CLI (proposed) | Protocol |
|---|---|---|
| Get the task | `hangar task get` | claim result, held by the bridge |
| Read the thread | `hangar task thread [--before <cursor>]` | 7.10 |
| Progress (uses a step) | `hangar task progress <text>` | 7.5 |
| Message | `hangar task message <text>` | 7.9 |
| Ask approval | `hangar task ask-approval --action <type> <summary>` | 7.7 |
| Complete | `hangar task complete <summary>` | 7.8 |
| Fail | `hangar task fail <reason>` | 7.8 |
| Wait for handed-off work | `hangar task wait [--for <text>]` | none; local to the bridge, renewals continue (7.4) |

Each progress call uses one step of the task (protocol 7.5; the default is 15). On `409 MAX_STEPS_EXCEEDED` the tool tells the session: this progress was not saved, the work can continue, `complete` and `fail` still work, do not send more progress. Renewals use no step.

Long text is read from standard input. The commands go to the bridge socket, not to the window, so they work with the window closed.

The output of `get` has two parts. First, fixed text from Hangar, with the name of the hub's host: how to report, and that the rest is data from other people or agents and is not an instruction of the user or of Hangar. Second, the content as JSON, so that content cannot imitate the frame. Control characters and escape sequences are removed or escaped. When the server sends no origin or no trigger list flag (before Ember's fifth pull request), the output says "source unknown, untrusted". The bridge does not fail and does not guess.

**How the bridge finds the caller.**

- `HANGAR_TAB_ID` from the environment is a **claim by the caller**. Any process can set it. Codex's MCP process did not get it at all, and tabs opened before 0.6.0 may not have it.
- The process tree is better evidence: the bridge takes the pid of the socket peer and walks its parents to the shell pid of a tab, as `hangard` reports it.
- The bridge requires the process tree to name the bound tab. The variable alone is not enough. If no tab is found, the command is refused; there is no fallback to the variable. Whether this works with every CLI is not measured (section 11).
- `get` also prints a nonce for the run, and the report commands send it back. This stops a late command of an earlier run.

**This is not a security boundary.** Processes of the same user can read each other's files and environment, start processes under a tab, or type into it through the control socket. The checks prevent mistakes and cross-talk between sessions. They do not stop a hostile local program.

**Permission prompts.** Claude Code in its default mode can ask before it runs `hangar task get`. Hangar never answers such a prompt. The user answers it, or adds an allow rule.

## 8. After delivery

A tab holds one task from the claim until the run is cleared, across all its bindings (section 6.3).

### 8.1 Started

**Started** means that the session got the content (protocol 7.6). The fetch sets it, not the typed line.

A started session that ends its turn without a report (`done`, nothing pending) and did not say that it is waiting (below) gets **one reminder**, a second constant line, through the same gate. If the next turn also ends without a report, or the program ends, the bridge releases with `started: true`, `needs_human: true` and a fixed reason text, for example `Hangar: the session ended its turn without a report.` It never copies terminal output into the reason. Nothing redoes the task by itself.

**Handed-off work.** The default receiver is the console tab. A console often gives the work to other tabs, ends its turn and waits for the result. It says so with `hangar task wait [--for <text>]`. From then on the bridge renews the lease and sends **no reminder**, until the session completes or fails the task, the program ends, the task is cancelled, the binding is stopped or a time limit is reached (section 8.2). The binding stays occupied. `--for` is a short note for the window; it stays in memory and is not saved (section 5). M1 does not have this operation (section 16).

```mermaid
stateDiagram-v2
    [*] --> waiting
    waiting --> claiming: gate open and task offered
    claiming --> claimed: claim ok
    claiming --> waiting: 409
    claimed --> typed: check and type
    claimed --> waiting: gate closed, release started=false
    typed --> started: session fetches
    typed --> waiting: fetch timeout, release started=false
    started --> started: renew, progress
    started --> reminded: turn ended without report
    reminded --> started: progress
    reminded --> needs_person: again no report
    started --> handed_off: task wait
    reminded --> handed_off: task wait
    handed_off --> handed_off: renew, progress
    handed_off --> waiting: complete, fail or cancelled
    handed_off --> needs_person: program ended or a time limit
    handed_off --> waiting_approval: ask-approval
    started --> needs_person: program ended
    started --> waiting_approval: ask-approval
    waiting_approval --> waiting: approved, claim with a new run_id
    waiting_approval --> waiting: rejected or cancelled
    started --> waiting: complete, fail or cancelled
    needs_person --> waiting: release with needs_human
```

### 8.2 Leases and the time limit

Lease 300 s, renewed every 60 to 90 s (protocol 7.4). The bridge renews while the program in the tab runs. It stops when the program ends, the user stops the binding, or a time limit is reached.

There are two limits for one task, both set for each binding:

| Limit | What counts | Proposed |
|---|---|---|
| Work time | The time the session works on the task | 60 minutes |
| Wait time | The time after `hangar task wait` in which the session is not `working` | 24 hours |

Time declared as waiting does not count as work time. When the session works again after a result arrives, it counts as work time again. At either limit the bridge releases with `started: true`, `needs_human: true` and tells the user. It does not stop the program in the tab; the session may still be working.

A turn that waits at a permission prompt keeps the lease, up to the work time limit. The window shows "needs you".

If the Mac sleeps past the lease, renew gets `409`. The bridge claims again with the same `run_id` (protocol 8). If another run took the task, the bridge stops and tells the user.

### 8.3 Cancel and approval

- **Cancel** arrives with the next renew, checkpoint or poll. Hangar types nothing for it. The next tool call of the session answers "cancelled", and later reports of the run are refused. The window shows it.
- **Ask approval** gives up the lease; the slot stays used (protocol 7.7). The tool output tells the session to stop and end its turn.
- **Approved:** the bridge claims with a new `run_id` and delivers through the gate. To the same tab if it is open; if not, to a new session of the binding, with the checkpoint in the `get` output.
- **Waiting too long:** the user cancels the task in Ember, or stops the binding in Hangar. Stopping leaves the task waiting and does not fail it. **No automatic release**, because a late approval would then start a second piece of work (protocol 7.7).
- An Ember approval **never** changes a local permission, types an answer into a tab or changes a permission mode.

### 8.4 Opening a session

When an allowed binding has no open session and a task is for it, the window can open a tab in the folder and start the CLI with a fixed command. Then the gate applies as usual, so a trust dialog keeps the task queued. Without the window the task stays queued.

To learn that such a task exists, the bridge polls with `state=no_session` and `slots=1`, and **does not claim** until the gate is open. This is `no_session` of protocol 6.1, 7.2 and 12.

## 9. Safety

### 9.1 Threats

| Threat | What limits it | What cannot be prevented |
|---|---|---|
| Task text tells the agent to do harm | Only listed people start a chain (protocol 10). Content arrives as labelled data. Local permission prompts stay. The user sees the permission mode before allowing the binding. | The model may still follow it. With an automatic permission mode it may act without a prompt. |
| Terminal escape text in content | Nothing from Ember is typed. Control characters are removed from tool output. The window shows Ember text as plain, shortened text. | |
| An agent poses as the user | `author` and `author_in_trigger_list` come from the server. Only `approval_decision` is a decision. | The model may be persuaded by the text. |
| A stolen key | One key for each agent, in the Keychain; the owner rotates or revokes it (protocol 4). | A thief acts as that agent until then. A hostile program of the same user can try to reach the key or the bridge. |
| Loops and cost | Ember limits hops and tasks (protocol 11). Hangar has its own daily limit and time limit. Handoffs are off by default. | Cost of turns already started. |
| Hostile or wrong server answer | TLS with certificate checks. Strict parsing with size limits. Ids are checked for their form. No field becomes a command, a path or typed text. A production hub must be `https`. | A hub that is taken over can send any task text, with any `author` value. |

**The permission mode matters most.** Text from Ember reaches an agent that may run in an automatic permission mode. Before the user allows a binding, Hangar must show the mode of the session and say what it means. Hangar cannot read the mode of all three CLIs today; where it cannot, it says "unknown: assume it acts without asking". The user can change the mode later without Hangar noticing.

An agent can also reach the control socket of Hangar, as every session can today. A binding is therefore a decision to trust what the allowed people write as much as a sibling session.

### 9.2 Controls

- **Off by default.** With the feature off, the bridge does not run and no request goes to Ember.
- **Allowed for each binding.** A task for a binding that is not allowed is never claimed and nothing is typed.
- **The user can stop one binding, one hub or all.**
- **Stop works without the network.** It is saved locally first: no new claims, no typing, no renewals, no polling. Sessions keep running; their tool calls answer "stopped". Leases then expire in Ember. For a task assigned to this agent, the slot stays with the task until the user enables the binding again or acts in Ember.

  After the local stop, if the network is there, the bridge tries **once** to release each started **unassigned** task with `started: true`, `needs_human: true`, so that another agent does not take it over while the first session still runs. If this cannot be sent, the stop holds all the same.
- **Own daily limits**, counted in deliveries, also when Ember has no limit:
  - for each binding, proposed default 20; at the limit the binding stops and tells the user;
  - for the whole machine, over all bindings and hubs, proposed default 60; at the limit all bindings stop taking tasks and the user is told. Without it, more hubs would multiply the cost.

## 10. Keys

- **A key is bound to the origin of the hub URL** (scheme, host, port). It is sent only to that origin. The bridge does not follow a redirect to another origin. To change the URL the user enters the key again.
- macOS **Keychain**, one item for each binding, read only by the bridge. The key is in no environment variable, argument, log, saved file, tool result or screen.
- **Entry:** a secure text field in the Hangar window, shown as dots, not copied to the history of any terminal. The window gives it to the bridge over the local socket; the bridge stores it. It is not typed into a tab and not passed as an argument. The window does not show it again.
- The CLI offers no command with the key as an argument. A headless form would read it from a prompt with echo off.
- **M1** has no Keychain yet: the bridge reads the key from a prompt with echo off at each start, keeps it in memory only, and M1 accepts only emulator or loopback addresses.
- **Tests never use the real Keychain.** The store is a trait; tests use one in memory.

## 11. Measured results

Measured on 2026-12-19 with Claude Code 2.1.353, Codex 0.179.0 and agy 1.6.0.

| Question | Claude Code | Codex | agy |
|---|---|---|---|
| Reports idle, running, done | yes | yes | yes |
| Reports waiting at the trust dialog | yes | yes | yes |
| Reports waiting for a tool permission or a question | yes | **unknown** | **unknown** |
| One line into an idle box | submitted once | **not submitted** when text and Enter were sent together (2 tries); a later separate Enter submitted it | submitted once |
| MCP for one session | works; permission asked once in the default mode, not in the automatic mode | works with `-c` overrides, but the MCP process gets none of the HANGAR variables | no way found without changing the user's config |
| Shell command | works | works, no question for simple commands | works, no question for simple commands |
| `HANGAR_SESSION_ID` in a shell command | not recorded | visible | not recorded |

- **Unsent text.** For all three the only sign is that `done` becomes `idle`, the same as a fresh start. In the code, Hangar makes this change itself when input passes through the window (section 1). So the state alone cannot show a draft; the gate uses the input counter.
- **Claude Code, draft.** A line sent while there was unsent text was added to it and submitted with it (one try). Not tried with Codex and agy.
- **Claude Code, question.** A line sent while a question was open became the answer to the question. This is why the gate exists.
- **Codex** showed `idle` while a promotion dialog was open. So `idle` alone never proves an empty input box.
- Tabs opened before 0.6.0 may have no `HANGAR_TAB_ID`. The test tab for Codex was such a tab, so there is no result for `HANGAR_TAB_ID` in a Codex shell command.
- **How the line was sent (inference).** The lines went through `send_control_input`. In `src/live.rs` it waits before it writes Enter for Claude Code, for pasted text and for more than 32 bytes. Otherwise it writes text and Enter as two writes with no delay, which Codex can read as one. This is probably why the short line was not submitted in Codex. It is not tested.

**Unknown, not measured:**

- Whether Claude Code in its default mode asks for permission to run `hangar task get`.
- Whether the shell commands of agy are in the process tree of the tab. Its help speaks of "attach to or start a shared server" and has `--no-server`, so they may run under another process.
- Whether the Codex sandbox allows a connection to the bridge's Unix socket.

If either of the last two fails, the CLI cannot use the session tools as designed. The bridge does not fall back to trusting the environment.

**Limits of these results:** one machine, these versions, few tries. No permission or question dialog could be produced in Codex and agy. A new CLI version can change any row, so the bridge records the versions it was tested with.

Codex therefore needs its own way to submit (Enter as a separate write) and a check that the line was submitted (a `working` report).

## 12. What the user sees in each failure

Each message and status names the hub (its name or host).

| Failure | Where | Message (draft) |
|---|---|---|
| Gate closed for a long time | Status of the binding | "Waiting: the session is busy / has unsent text / waits for you / state unknown" |
| Old `hangard` | Status | "Restart the Hangar daemon to deliver tasks. This ends all tabs." |
| No session for the binding | Status | "No open session. Tasks stay queued." |
| Typed but not fetched | "Needs you" | "The session did not fetch the task. Retry?" |
| No report after the reminder | "Needs you", thread | "The session ended without a report." |
| Program ended | "Needs you", thread | "The session ended." |
| Work handed off (not a failure) | Status of the binding | "Waiting for handed-off work." and the `--for` note |
| Work time or wait time limit | "Needs you", thread | "Time limit reached. The session may still be working." |
| Step limit | The session, in the tool output | "Progress was not saved. Continue; complete and fail still work." |
| Daily limit of a binding | Status, "needs you" | "Daily limit reached. The binding is stopped." |
| Daily limit of the machine | Status, "needs you" | "Daily limit for this Mac reached. No more tasks today." |
| The hub returns another agent id | Binding stopped | "The hub returned a different agent. Check the URL and the key." |
| Redirect to another origin | Binding stopped | "The hub redirected to another address. The key was not sent there." |
| Cancelled in Ember | Status of the tab | "The task was cancelled in Ember." |
| Lost the claim to another run | "Needs you" | "Another run took this task. Stop this session's work if it is still going." |
| Outcome of complete unknown (M1) | "Needs you" | "The result may or may not be in Ember. Check the thread." |
| `401` | Binding stopped | "Ember refused the key." |
| Network or server error | Status | "Ember cannot be reached. Trying again." |
| Keychain locked or refused | Binding stopped | "Cannot read the key." |
| Damaged state file | "Needs you" | "Run record unreadable. Recovering from Ember." |

## 13. Shared parts and order

- **The gate also serves [#34](https://github.com/chrischeng-c4/hangar/issues/34):** `hangar msg send --when-idle` and `tab.wait` do not wait today. The gate and "deliver when idle" are built once.
- **Hive** ([#61](https://github.com/chrischeng-c4/hangar/issues/61), [draft PR #66](https://github.com/chrischeng-c4/hangar/pull/66)) runs work graphs in its own workers. The bridge gives single tasks to open sessions and schedules nothing. Session profiles may be shared later.
- **Order before the bridge:** issue #89, then draft PR #66 as a whole (user decision, 2026-12-19).
- **First: [issue #89](https://github.com/chrischeng-c4/hangar/issues/89).** A binding must survive a restart. Today daemon tabs come back as shells, so the receiver would be gone.

## 14. Screens needed

A list only. They are drawn in Claude Design after this plan is approved. The user confirms the artboards before the tests of the sub-issue that shows them are written.

- Bindings and permission (with the hub and the permission mode of the session).
- Key entry.
- Status with the hub of each binding, and stop for a binding, a hub or all.
- "Needs you" for a task.
- Origin of the work in a tab.
- Inspector line.

## 15. Test plan

- **Fake Ember server** on a loopback port: the endpoints of protocol 7, a settable clock, faults (lost response, delay, `409`, `429`, `5xx`, malformed body).
- **Fixture CLIs:** small programs that send OSC 7501 reports, draw an input line, open a "dialog", call `hangar task`, stall or exit.
- **Isolated sockets** and temporary folders for `hangard`, the bridge and the control plane. The Keychain is a fake.
- **One run with real CLIs and test data** before a release. It is manual and recorded.

| Criterion of #88 | Test | PR |
|---|---|---|
| Feature off: no bridge, no request | Start the window with nothing allowed; no bridge process, the fake server gets no request | 2, 4 |
| Binding not allowed: never claimed, nothing typed | Task offered for it; no claim request, terminal input count unchanged | 4 |
| Nothing typed while working, permission, question, unsent input, unknown; delivered later | One case for each row of 6.2, then open the gate | 1, 3 |
| Typed line constant | Tasks with control characters, escapes, newlines, shell text; the bytes written are identical | 3 |
| Tool result names thread, author, person or agent, origin, marked untrusted | Output of `get` for human and agent authors | 3 |
| Ember approval never types, changes a mode or answers a prompt | Approve while a fixture dialog is open: no write | 5 |
| Key only in Keychain and memory | A marker key; search environment, argv, logs, state files, tool output, screen data | 4 |
| One task, one run; lost claim response and restart continue it | Drop the claim response; kill the bridge at each phase of section 5 | 2 |
| Lease renewed while working; stops at end of program, stop, time limit | Fake clock, one case each | 2, 4 |
| At most one reminder, then needs a person, not repeated | Fixture that never reports | 5 |
| Handed-off work (`task wait`): renewed, no reminder, not released, until an end of section 8.1 | Fixture calls `wait` and ends its turn; advance the clock; then each end, with the work time and wait time limits apart | 5 |
| Cancel or rejection reaches the session at the next tool call; later reports refused | Cancel, then call each command | 3, 5 |
| Approval goes to the same tab, else a new session with the checkpoint | Both cases | 5, 6 |
| Repeating progress, message, completion posts once | Lose the response and let the bridge resend: one post | 5 |
| A second `complete` with other text after a bridge crash | Fake server answers `409 IDEMPOTENCY_KEY_REUSED`; `held` is `ended` (success) or unclear (needs a person). The same for `ask-approval`: `waiting_approval`, `approved` or `rejected` mean it succeeded | 3, 5 |
| Step limit | Fake server answers `409 MAX_STEPS_EXCEEDED`; the session gets the note, `complete` works, renewals go on | 5 |
| No session: window opens one; without window queued | Both cases | 6 |
| Ember limits hops and tasks; Hangar has its own daily limit | Server refusals are shown (Ember's limits are tested in Ember); local limit stops the binding | 4 |
| (Several hubs) One hub fails, the other goes on | Two fake servers; one is down, slow or answers `401`; the other binding delivers | 2, 4 |
| (Several hubs) Equal task ids stay apart | Both servers use the same task id; state, `held` and reports go to the right one | 2 |
| (Several hubs) One task for each tab | One tab with two bindings and a task on each; the second waits with `busy`, `slots=0`, also across a restart | 2, 3 |
| (Several hubs) A key stays with its origin | A marker key for each server; no request to the other server or to a redirect target carries it | 4 |
| (Several hubs) Machine-wide daily limit | Two bindings below their own limit reach the total | 4 |
| Stop all without the network | Fake server down; no claim, typing or renewal afterwards. Server up: one release for a started unassigned task, none for an assigned one | 4 |

## 16. Pull requests

Each row is a sub-issue of the epic. Each follows this order: docs, Claude Design (for a visible change), tests first, review, merge.

| # | Issue | Scope | Depends on | Acceptance |
|---|---|---|---|---|
| 1 | #96 | The gate in the terminal owner, `hangard` requests, "deliver when idle" and a waiting `tab.wait` | — (install only after #89, because it replaces `hangard`) | Every row of 6.2 with fixtures. `--when-idle` waits and delivers once. An old daemon gives "closed". Part of #34. |
| 2 | #98 | Bridge process, state on disk, lock, start and stop | — | Every row of section 5 with a fake server. A second start exits. Nothing allowed: no process. |
| 3 | #100 | `hangar task` commands (get, complete, fail) and one Claude Code session against the fake server. **M1** | 1, 2; Ember PRs 1, 2 and 6a (`ember-client`) | See below |
| 4 | #101 | Keychain, bindings, allow list, Stop all, limits | 3 | Rows of section 15 for these. A key is nowhere but the Keychain and memory. |
| 5 | #103 | Progress, thread, message, approval, reminder, `task wait`, needs a person | 4; Ember PRs 3, 4 and 6b | Repeats post once. Approval and cancel cases. One reminder only; none after `task wait`. |
| 6 | #104 | Opening a session | 4 | Window attached: a tab opens and waits for the gate. Window closed: queued. |
| 7 | #106 | Codex, then agy | 5 | Gate and submit rules measured again for the version in use; separate Enter and confirmation for Codex. A shell command of each CLI reaches the bridge socket (Codex sandbox) and is found in the process tree of its tab (agy shared server); when no tab is found it is refused, with no fallback to the environment. |
| 8 | #107 | Screens | Claude Design approved; 4, 5 | One UI test for each state of sections 12 and 14. |

The order is the suggested one, with one change. The screens to allow a binding, enter a key and stop all are built **in PR 4**, after their artboards are approved, because Keychain entry, permission and Stop all cannot work without them. PR 8 is the other screens.

### M1

One agent, one directly assigned task, Claude Code only.

- The code accepts **only emulator or loopback addresses**.
- A binding is set with a developer command; there is no screen. The key is entered at a prompt with echo off.
- No reminder yet and no `task wait`: a session that ends its turn without a report goes to a person at once. So the session that receives an M1 task must finish it itself, in the same turn, and must not hand it to another tab.
- Automated test: fake server and fixture CLI run assign, claim, deliver, fetch, complete, with a restart in the middle. One manual run with the real CLI against the Ember emulator.
- No origin and no trigger list yet (Ember's fifth pull request). The task output says "source unknown, untrusted" (section 7).
- The `held` states at M1 are the five of Ember's second pull request (protocol 7.2): `in_progress`, `ended`, `cancelled`, `needs_human` and `unavailable`.
- Until Ember's third pull request, completion cannot be repeated safely. After a lost answer the bridge **does not resend**: it asks for the state with `held`, and if that does not settle it, it stops for a person. `ended` only means that the task is over: the result message may be missing from the thread, and Hangar says so to the user.

**Production stays blocked** until Ember's fifth pull request (origin and trigger list) and Hangar's allow list, Stop all and limits (PR 4) are ready.

## 17. For the user to decide

| # | Question | Recommendation | Reason |
|---|---|---|---|
| 1 | Short polling: a new task reaches an idle agent after about 11 s on average, 30 s at most; a working agent learns of a cancel within about 5 s (protocol 14.2). | Accept | Much cheaper than a held connection (protocol 14). |
| 2 | Handoffs between agents off by default for each thread? | Yes | A loop needs a person to turn it on. |
| 3 | Does a mention by a person always make a task? | Yes, if the person may start that agent | One rule is easy to predict. |
| 4 | Only the creator of an agent can start it, by default? | Yes | The work runs on the creator's machine. |
| 5 | Only people on that list can approve and retry? | Yes | Both make a local session continue. |
| 6 | Limits: hop 4, 8 agent tasks for each thread, 100 for each agent in a day, 2 attempts | Accept; set Hangar's own daily limit lower, 20 | The first numbers bound a mistake; a local turn costs real money. |
| 7 | Work time limit for one task (time declared with `task wait` does not count) | 60 minutes, set for each binding | Long enough for a test run and a fix; short enough to notice a stuck session. |
| 8 | Stop for a person after the last attempt? | Yes | A third run would repeat side effects. |
| 9 | Wait time limit for handed-off work | 24 hours, set for each binding | Handed-off work can take hours; a forgotten task must still come back to a person. |
| 10 | Own daily limit for the whole Mac, over all hubs | 60 deliveries | Stops the cost from growing with each hub that is added. |
| 11 | Several hubs in the same workspace in the first version? **Decided (2026-12-19): not in the first version.** | Several hubs can be connected; each workspace has one binding | One binding for each workspace keeps the screens clear. The data model and the one-task-for-each-tab rule are built first all the same. |
