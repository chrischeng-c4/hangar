# Rename: Hangar becomes Rusterm

Epic: #145. Status: design, not approved. No code is written before the approval.

The app becomes **Rusterm**, the command **`rusterm`**, the background program **`rustermd`**. The old command gets no alias. The first version is 0.7.1, together with rush 0.7.1.

## 1. Names shared with rush

This section is the contract between this repository and rush ([rush#157](https://github.com/chrischeng-c4/rush/issues/157)). Both sides use exactly these names.

### 1.1 Names

| What | Old | New | Who writes it | Who reads it |
|---|---|---|---|---|
| Session number | `HANGAR_SESSION_ID` | `RUSTERM_SESSION_ID` | app | rush, CLI |
| Control socket | `HANGAR_SOCKET` | `RUSTERM_SOCKET` | app | rush (only: is it set), CLI |
| Text for the agent | `HANGAR_AGENT_BRIEF` | `RUSTERM_AGENT_BRIEF` | app | rush |
| Switch that turns the text off (`0`) | `HANGAR_AGENT_CONTEXT` | `RUSTERM_AGENT_CONTEXT` | user | rush |
| Runtime folder, `--dir` and `RUSH_DAEMON_DIR` | `/tmp/hangar-rush-<uid>` (before 0.6.0), `~/Library/Application Support/hangar/rush` (from 0.6.0) | `~/Library/Application Support/rusterm/rush` | app | rush |
| The same, when the socket path is longer than 103 bytes | `~/.hangar/rush` | `~/.rusterm/rush` | app | rush |
| Shims, `RUSH_SHIM_DIR` | `<old runtime folder>/shims` | `~/Library/Application Support/rusterm/rush/shims` | app | rush, Claude Code |
| State folder of the daemon | `~/Library/Application Support/Rush/hangar` (for the `/tmp` folder), `<runtime folder>/state` (for all others) | `<runtime folder>/state`, so `~/Library/Application Support/rusterm/rush/state` | rush daemon | rush daemon |
| Preview channel | `hangar-preview` in the paths above | `rusterm-preview` in the paths above | app | rush |

Not changed: `RUSH_DAEMON_DIR`, `RUSH_SHIM_DIR`, `RUSH_LOGIN_SHELL`, `CLAUDE_CODE_SHELL_PREFIX`, `SHELL`, the names of the four shims, the files in the runtime folder, `protocol_version` 2 and the state schema 1.

**Two names are deliberately not created:** `/tmp/rusterm-rush-<uid>` and `Application Support/Rush/rusterm`. The app has passed its own `--dir` since 0.6.0, and rush then keeps the state in `<dir>/state`. A new special case in rush would be a second place for the same data. rush knows the old `/tmp` name only to serve an old installation.

### 1.2 Which set rush uses

1. The new set is **complete** when `RUSTERM_SESSION_ID` and `RUSTERM_SOCKET` are both set and not empty. The other two are optional, as today: without a brief rush uses its built-in text, without the switch the text is on.
2. A complete new set is used alone. No `HANGAR_*` value is read, not even for a missing optional one.
3. Otherwise the old set is used, with the rules of v0.7.0. No `RUSTERM_*` value is read then.
4. Both `RUSTERM_AGENT_BRIEF` and `HANGAR_AGENT_BRIEF` are removed from the environment of child programs when either set is used.
5. The number in `*_SESSION_ID` must be a whole number for the agent text. For telemetry any value that is not empty is accepted, as in v0.7.0.

The app writes the whole new set and never an old name. `rusterm` and `rustermd` remove every inherited `HANGAR_*` variable at their start, before any thread runs, and drop old shim folders from `PATH`, `RUSH_SHIM_DIR` and `CLAUDE_CODE_SHELL_PREFIX`. A Rusterm that is started from an old tab therefore gives none of it to a new tab.

### 1.3 The state of the old daemon

The **rush daemon** takes over the old state, not the app: the lock, the schema check and the atomic write are in the daemon. The **app** says where the old state is, because only the app knows which channel it replaces:

    rush --daemon --dir <new runtime folder> --import-state <folder>

- `<folder>` is an old state folder (`state.json`) or an old runtime folder that has only `stats.json`. The app gives the first that exists: `~/Library/Application Support/hangar/rush/state`, `~/Library/Application Support/Rush/hangar`, `/tmp/hangar-rush-<uid>`.
- The daemon reads it only when its own state folder has no `state.json`. It **copies**. It never writes to, renames or removes the old folder, with one exception: it may create the lock file it needs there.
- It holds the old lock while it reads (`state.lock`; for a runtime folder `daemon.lock`). If the lock is taken, the old daemon still runs.
- A taken lock, a missing folder, a damaged file or an unknown schema is not a failed start. The daemon starts with an empty state, says it once on stderr, and reports `"import":"ok" | "none" | "locked" | "invalid"` in `status`.
- The new state is written once, complete, with the existing atomic write. A crash before that leaves no `state.json`, so the next start imports again.

What is at stake is small: counters, history and the gate limit. It never blocks a tab.

rush 0.7.0 ends with code 2 on an unknown option. The app passes `--import-state` only to a rush that reports version 0.7.1 or newer.

### 1.4 While both exist

- The old rush daemon **does not end with the old hangard**. Nothing in 0.6.2 stops it, and a daemon without `build` and `protocol_version` in `status` (protocol 1, "old", not an error; v0.3.3 and later have protocol 2) knows no request to stop. Section 4 says who stops it.
- Old and new daemon may run at the same time in different runtime folders. They never share a state folder. The limit for heavy commands then counts twice, so the time is kept short.
- The shims of old tabs are links to `~/.local/bin/rush`. After the install they run the new rush with the old set and the old daemon. This must keep working, from `/tmp/hangar-rush-<uid>` too.
- Nobody removes `/tmp/hangar-rush-<uid>` while an old tab runs.
- `rush stats` without `--dir` and `RUSH_DAEMON_DIR` looks for a live daemon in this order: its own default folder, `~/Library/Application Support/rusterm/rush`, `~/.rusterm/rush`, `/tmp/hangar-rush-<uid>`. It never reads two of them together.
