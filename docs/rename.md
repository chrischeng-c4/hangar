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
3. Otherwise the old set is used, with the rules of v0.7.0. No `RUSTERM_*` value is read then. If the old set is not complete either, rush behaves like v0.7.0 without a window: no text for the agent, and both `*_AGENT_BRIEF` variables stay as they are.
4. Both `RUSTERM_AGENT_BRIEF` and `HANGAR_AGENT_BRIEF` are removed from the environment of child programs when either set is used, and only then.
5. The number in `*_SESSION_ID` must be a whole number for the agent text. For telemetry any value that is not empty is accepted, as in v0.7.0.

The app writes the whole new set and never an old name. `rusterm` and `rustermd` remove every inherited `HANGAR_*` variable at their start, before any thread runs, and drop old shim folders from `PATH`, `RUSH_SHIM_DIR` and `CLAUDE_CODE_SHELL_PREFIX`. A Rusterm that is started from an old tab therefore gives none of it to a new tab.

### 1.3 The state of the old daemon

The **rush daemon** takes over the old state, not the app: the lock, the schema check and the atomic write are in the daemon. The **app** says where the old state is, because only the app knows which channel it replaces:

    rush --daemon --dir <new runtime folder> --import-state <folder>

- `<folder>` is an old state folder (`state.json`) or an old runtime folder that has only `stats.json`. The app gives the place that the old daemon **really uses**, derived from the runtime folder of the daemon that answers. Only when no old daemon runs it takes the newest of `~/Library/Application Support/hangar/rush/state`, `~/Library/Application Support/Rush/hangar` and `/tmp/hangar-rush-<uid>`. "The first that exists" could be an outdated one.
- The daemon imports only when its own state folder has no `state.json` and no `state.previous.json`, and its runtime folder has no `stats.json` of its own.
- It **copies**. It never writes to, renames or removes the old files. It may create the lock file that it needs there.
- The source must belong to the user, must not be a symbolic link and must not be writable for others. If not, the result is `invalid`.
- It holds the old lock while it reads (`state.lock`; for a runtime folder `daemon.lock`). If the lock is taken, the old daemon still runs.
- The history is written first and `state.json` last, as the mark that the import is complete. After an interruption the import runs again and counts nothing twice.
- An explicit `--gate-limit` wins over the imported limit.
- A problem of the **source** is not a failed start: the daemon starts with an empty state, says it once on stderr, and reports `"import":"ok" | "none" | "locked" | "invalid"` in `status`. A damaged state of its **own** still fails the start, as today.
- `locked` is final: after a start with an empty state there is a `state.json`, so nothing is imported later. To keep the records, the old daemon must stop **before** the new one starts (section 4.5).

When records are lost, the last screen of the move says it in one gray line (section 5). There is no dialog.

What is at stake is small: counters, history and the gate limit. It never blocks a tab or the move.

rush 0.7.0 ends with code 2 on an unknown option. The app passes `--import-state` only to a rush that reports version 0.7.1 or newer.

### 1.4 While both exist

- The old rush daemon **does not end with the old hangard**. Nothing in 0.6.2 stops it, and a daemon without `build` and `protocol_version` in `status` (protocol 1, "old", not an error; v0.3.3 and later have protocol 2) knows no request to stop. Section 4.5 says who stops it.
- Old and new daemon may run at the same time in different runtime folders. They never share a state folder. The limit for heavy commands then counts twice, so the time is kept short.
- The shims of old tabs are links to `~/.local/bin/rush`. After the install they run the new rush with the old set and the old daemon. This must keep working, from `/tmp/hangar-rush-<uid>` too.
- Nobody removes `/tmp/hangar-rush-<uid>` while an old tab runs.
- `rush stats` without `--dir` and `RUSH_DAEMON_DIR` looks for a live daemon in this order: its own default folder, `~/Library/Application Support/rusterm/rush`, `~/.rusterm/rush`, `/tmp/hangar-rush-<uid>`. It never reads two of them together. `~/Library/Application Support/hangar/rush` is left out on purpose: `rush stats --dir` reads it.

## 2. Inventory

"Who depends on it" names what breaks in a **running old installation**, in rush or in a running agent when the name changes. "Nobody" means that only new code reads it. `<uid>` is the user id. Each Preview name follows the same rule with `-preview`.

### 2.1 Product

| What | Old | New | Who depends on it |
|---|---|---|---|
| App | `Hangar.app`, `Hangar Preview.app` in `~/Applications` | `Rusterm.app`, `Rusterm Preview.app` | The old app stays in its place during the move. The link of the old command points into it |
| Bundle id | `com.faberline.hangar`, `….hangar.preview` | `com.faberline.rusterm`, `….rusterm.preview` | macOS privacy grants (section 3) |
| Icon | a prompt sign and three dots | unchanged: it has no letters | Nobody |
| Texts: app menu, window titles, dialogs, notices, errors of the command, notification titles | Hangar, hangard | Rusterm, rustermd | Nobody. The screens of section 5 name Hangar on purpose |
| DMG name | `Hangar…` | `Rusterm…` | Nobody |

### 2.2 Programs

| What | Old | New | Who depends on it |
|---|---|---|---|
| Program and command | `hangar`, `hangar-preview` (the file name selects the channel) | `rusterm`, `rusterm-preview` | Scripts and agents that type `hangar`. There is no alias |
| Link | `~/.local/bin/hangar` | `~/.local/bin/rusterm` | Tabs of the old app, until they stop |
| Background program | `hangard` (a name only: `hangar daemon serve`) | `rustermd` (`rusterm daemon serve`) | Old tabs run in the old one until the move |
| MCP server name | `hangar` | `rusterm` | Registrations that the user made in Claude Code, Codex or agy |
| MCP tools | `hangar_*` (27), `hangar_pipeline_*` (7) | `rusterm_*`, `rusterm_pipeline_*` | Permission lists that name a tool |
| Subcommands | `hangar tty`, `hangar hive`, `hangar msg`, `hangar tab`, … | the same words after `rusterm` | Scripts, agent instructions |
| `--version --json` | `"name":"hangar"`, `hangard_protocol` | `"name":"rusterm"`, `rustermd_protocol` | The install script. The new one reads both |
| Hive test program | `hangar-hive`, `scripts/hive-preview` | `rusterm-hive` | Nobody |

### 2.3 Data

| What | Old | New | Who depends on it |
|---|---|---|---|
| Workspaces, tabs, settings | `~/Library/Application Support/hangar/workspaces.json` (0.6.2: version 1, later builds: version 2) | `…/rusterm/workspaces.json` | The old app, for the way back |
| Files of the restart | `restart.lock`, `restart.json`, `dismissed-build.json` there | the same names in `…/rusterm/` | Nobody. Not copied |
| Profile folders | `~/.hangar/profiles/<id>/{claude,bin}` | `~/.rusterm/profiles/<id>/{claude,bin}` | Running agents of a profile: settings, sign-in and conversations are below `claude` |
| API key of a profile | Keychain, service `com.faberline.hangar.claude-api` | `com.faberline.rusterm.claude-api` | Nobody after the move. Section 3 |
| Preview command folder | `~/.hangar/preview-bin` | `~/.rusterm/preview-bin` | Nobody. Made again |
| Hive storage | `…/hangar/hive`, refs `refs/hangar/hive/<run>` in the user's repositories, worktrees with absolute paths | `…/rusterm/hive`, `refs/rusterm/hive/<run>` | Unfinished Hive runs. Not copied, see below |
| Caches | `~/Library/Caches/hangar/rush` | `~/Library/Caches/rusterm/rush` | Nobody. Made again |
| rush: runtime folder, shims, state | section 1.1 | section 1.1 | rush, old tabs |

0.6.2 has no profiles, no Preview channel, no API keys and no Hive. Only builds that were made after it from `main` have them. The move must still handle them.

**Hive is not copied.** It is off by default, and its database, worktrees and refs contain absolute old paths that the user's repositories know. Rusterm starts with an empty Hive. The old storage and refs stay until the user removes them.

### 2.4 Sockets and temporary folders

| What | Old | New | Who depends on it |
|---|---|---|---|
| Background program | `/tmp/hangar-pty-<uid>.sock` | `/tmp/rusterm-pty-<uid>.sock` | Old app, old CLI. Rusterm connects to the old one only for the move |
| Control of the window | `/tmp/hangar-ctl-<uid>.sock` | `/tmp/rusterm-ctl-<uid>.sock` | Commands in old tabs |
| Old rush folder | `/tmp/hangar-rush-<uid>` | none, section 1.1 | Old tabs: `PATH` points to its shims |
| Build and test folders | `/tmp/hangar-bundle.*`, `/tmp/cargo-target/hangar-*` | `rusterm` in the same place | Nobody |

### 2.5 Environment

| What | Old | New | Who depends on it |
|---|---|---|---|
| Shared with rush | section 1.1 | section 1.1 | rush |
| Set in each tab | `HANGAR_{WORKSPACE,TAB_ID,PROFILE_ID,AUTH_SOURCE,PTY_SOCKET,TAB_SOCKET,TAB_PTY_SOCKET,CLAUDE}` | `RUSTERM_*` | Programs in old tabs keep the old values until they end |
| Set by the user | `HANGAR_{SHELL,OPEN_PROGRAM,HIVE,HIVE_PREVIEW,HIVE_HOME,VERSION_SKIP_RUSH}` | `RUSTERM_*` | Shell files of the user |
| Hive worker | `HANGAR_HIVE_WORKER` | `RUSTERM_HIVE_WORKER` | Nobody |
| Terminal name | `TERM_PROGRAM=hangar`, `LC_TERMINAL=hangar` and their versions | `rusterm` | Shell files and tools that compare the value. rush reads neither |
| Build and scripts | `HANGAR_{GIT_SHA,WEAVE_*,SURFACE_*,RUSH_*,SIGN_IDENTITY,…}` | `RUSTERM_*` | CI, local scripts |

### 2.6 Files of other programs

The app writes **no** setting, hook or shell file of Claude Code, Codex, agy or the shell. The helper for an API key goes to Claude Code on the command line (`--settings`), not to a file. So the rename has nothing to repair there, and what the user wrote is changed by hand (section 6).

### 2.7 Code, scripts and documents

| What | New | Note |
|---|---|---|
| Crate and library `hangar` | `rusterm` | Every integration test imports it |
| Types and modules: `Hangar`, `hangard` in names, comments and test names | `Rusterm`, `rustermd` | About 2000 lines in `src` and 1000 in `tests` |
| `scripts/*.sh`, `scripts/hive-preview`, `scripts/rush-migrate.py`, CI job, `rush.pair` | new names | `rush.pair` must be v0.7.1 |
| Signing identity `Hangar Local Signing` | **proposal: keep** | It also signs rush. A new certificate would change the signature of rush and lose its grants too. Nobody sees the name except in the keychain |
| `README.md`, `AGENTS.md`, `docs/`, `skills/hangar/` | new names, `skills/rusterm/` | The history stays: closed issues, tags, commit messages |
| `design/*.html`, canvas "Hangar Design" | canvas title "Rusterm Design" | The link stays. Old artboards are not rewritten |
| Repository address | `chrischeng-c4/rusterm` | By the user at the release. GitHub redirects the old address as long as no new repository takes the name |

A test keeps the rename complete: it searches all tracked files for the old name and fails outside a short list (the reader of an old installation, this document, the history).

## 3. What macOS asks again

macOS records the **designated requirement** of an app when the user grants a privacy permission, and compares later versions with it ([TN3127](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements)). The requirement of the installed app contains the bundle id and the certificate. With a new bundle id, Rusterm is a different app for macOS, also with the same certificate. An entry of Hangar stays in System Settings and gives Rusterm nothing.

| Permission | What happens | Basis |
|---|---|---|
| Files and folders (Desktop, Documents, Downloads, other volumes) | macOS asks at the first access, also for a program in a tab | TN3127; [folder access](https://developer.apple.com/documentation/bundleresources/information-property-list/nsdesktopfolderusagedescription) |
| Full Disk Access | Never asked. If the user gave it to Hangar, they add Rusterm by hand in System Settings | TN3127 for the grant. That it is never asked is general knowledge, not checked for this document |
| Automation (a program in a tab controls another app) | Asked again for each controlled app | TN3127; [Apple events](https://developer.apple.com/documentation/bundleresources/information-property-list/nsappleeventsusagedescription) |
| Notifications | Nothing new. The app shows them through `osascript`, not under its own bundle id (`src/notify.rs`) | Code |
| Folder picker | Nothing new. `osascript` shows it and controls no other app (`src/sessions.rs`) | Code |
| Changing or deleting other apps ("App Management") | Could be asked if Rusterm itself removed `Hangar.app`. The recommended way avoids it (section 4.8) | [NSUpdateSecurityPolicy](https://developer.apple.com/documentation/bundleresources/information-property-list/nsupdatesecuritypolicy), not tried |
| API key of a profile in the Keychain | The old item trusts the old app. If Rusterm reads it, macOS asks for the user's consent | [Access control lists](https://developer.apple.com/documentation/security/access-control-lists) |

**API keys are not moved.** Rusterm does not read the old item. The profile shows its existing state "no key", and the user enters the key again. No window of macOS appears in the middle of the move.

**Sign-in of a profile: not measured.** Third-party tools report that Claude Code stores the sign-in under a Keychain name with a hash of its settings folder ([one implementation](https://docs.rs/crate/ai-usagebar/0.21.0/source/src/anthropic/keychain.rs)). Bug reports describe other behavior. If it is true, a copied profile folder has a new path, and the user signs in once more for **each custom profile**. The Default profile uses `~/.claude` and is not affected. The trial (section 8) measures it with a test profile.

## 4. The update, step by step

Starting point: app 0.6.2 and its hangard (protocol 1) with many tabs, some pinned, most with a Claude conversation, some conversations in the background. The programs in the tabs have the old variables, shims and command.

### 4.1 Rules

1. Before the user confirms, nothing of the old installation changes and nothing stops.
2. Everything that can fail without stopping a tab happens before the first tab stops.
3. Data is copied, not moved. No content of an old file is changed.
4. Rusterm does not start rustermd and does not open a normal window before the old hangard is gone.
5. A conversation is resumed only when no other process has it open.
6. The old installation is not removed in the same step as the move.

### 4.2 Steps

| # | Step | Detail |
|---|---|---|
| 1 | Install | The script puts `Rusterm.app` and the link `rusterm` beside the old ones, and rush 0.7.1. It does not touch `Hangar.app`, the link `hangar` or the old data. Old tabs then use the new rush with the old set (section 1.4) |
| 2 | First start | Rusterm removes the inherited `HANGAR_*` values (section 1.1). It takes `move.lock` in its data folder. If it has no `workspaces.json`, it looks for the old one and for the old hangard, and shows "Rusterm found your Hangar tabs" |
| 3 | Old window | If the old control socket answers, the Hangar window is open. The button stays off until it is closed, because an open window writes the old file. The user closes it and keeps the tabs |
| 4 | Press "Stop all and move…" | Rusterm copies the old file to `incoming/` in its own folder, converts the copy to version 2 there, and compares the tabs with what hangard reports. A live tab that the file does not have is added |
| 5 | Check the conversations | The existing check (`save_claude_ids`) runs against the old hangard but writes to the **copy**. The result is in the dialog |
| 6 | Confirm | The user presses "Stop 9 tabs and move". The check runs again; if its answer changed, the dialog shows it and nothing stops |
| 7 | Copy profiles | Copied as clones, so they need almost no space. Copied files are synced, read back and compared. This first copy finds problems early; it is not final, because agents still write |
| 8 | Set the old file aside | `workspaces.json` of the old folder gets the name `workspaces.json.moved-to-rusterm`, with the same content. **Needs a decision, question 1** |
| 9 | Stop the old hangard | `Shutdown` over its socket, as the approved upgrade does, up to 30 s. Then: the socket does not answer, the process is gone, the programs of the tabs are gone |
| 10 | Stop the old rush daemon | Section 4.5. A failure here does not stop the move |
| 11 | Commit | The programs of the tabs have ended, so the profile folders are compared again and files that changed since step 7 are copied. If a background process still writes in a profile, that is said on the last screen and its files are not used for a resume. Then `incoming/workspaces.json` is renamed to `workspaces.json`. From here on, the data of Rusterm counts |
| 12 | Start | rustermd starts, the new rush daemon imports the records, the tabs open with the same order and pins, and `claude --resume` runs where it is allowed (section 4.6) |
| 13 | Report | "Your tabs are now in Rusterm", with what was not resumed |

Steps 4 to 11 each write their name to `move.json` (atomic, synced) **before** they begin.

If no old tab runs, steps 3, 5, 6, 9 and 10 have nothing to do, and the first screen has other texts (section 5).

**If nobody sets the old file aside**, opening Hangar after the move is dangerous: 0.6.2 starts a new hangard when none runs, and types `claude --resume` in each tab with a saved id. Every conversation would be open in both apps. 0.6.2 is released and cannot be taught anything. A file that it does not find is the only way to stop it without changing the app. It then opens one empty window.

### 4.3 When something is interrupted

Loss of power, a crash or a forced quit. "Tabs" are the programs in the old hangard; a loss of power ends them in every case.

| Interrupted | On disk | Next start of Rusterm | Next start of Hangar 0.6.2 |
|---|---|---|---|
| Steps 1 to 3 | Old data complete, nothing new | First screen again | As before |
| Steps 4 to 7 | Old data complete, `incoming/` not complete | Deletes `incoming/`, first screen again | As before. Tabs still run |
| Step 8, before the rename | The same | The same | The same |
| Step 8 done, 9 not done | Old file under the other name, `incoming/` complete | Old hangard lives: gives the old file its name back, first screen again. Old hangard gone: goes on with step 10 | Old hangard lives: attaches to the running tabs through their layout, without resuming. Gone: one empty window |
| Steps 9 to 10 | The same | The same | The same |
| Step 11 | The rename is atomic: either the line above or the line below | | |
| Step 12 | New data complete | Normal start: attaches to rustermd, or opens the saved tabs again | One empty window |
| rustermd does not start | New data complete, old file under the other name | Screen "The move did not finish" | After "Open Hangar": as before, with its tabs opened again |

Rusterm decides by what it finds (files, sockets, processes), and uses `move.json` only to know which step to look at. A second Rusterm does not get `move.lock` and brings the first one to the front.

**Remaining gap:** a user who opens Hangar during steps 9 to 11 gets an empty window that starts a hangard. Rusterm checks the old socket again before step 11. If it answers, it does not commit and shows the failure screen.

### 4.4 Where Rusterm was opened

- **Finder, Spotlight, Dock:** the parent is launchd. Nothing special.
- **An old tab, with `open`:** the same parent, but the variables of the tab are inherited (`man open`). Rusterm removes them.
- **An old tab, as a direct command:** Rusterm is a child of the old hangard and would end with the tab. It finds the old hangard among its parents, starts itself again with `open -n`, and ends.

### 4.5 The old rush daemon

It does not end with hangard. Rusterm stops it between steps 9 and 11:

1. The old hangard is gone, so it cannot start the daemon again. All old tabs are gone, because a write in progress is not waited for.
2. No other program uses it: `status` shows no running command, and no process outside the old tabs has the old runtime folder as `RUSH_DAEMON_DIR`. If that cannot be read, it counts as used.
3. Rusterm connects to the old `rpc.sock` and reads the process id of the other side (`LOCAL_PEERPID`). It must be equal to `daemon_pid` in `status` and to `daemon.pid`, and the process must belong to the same user.
4. Protocol 2 (v0.3.3 and later): `prepare_upgrade` and `shutdown_for_upgrade` with the process id. They need 10 s without work. If they fail, and always for protocol 1: `SIGTERM`. Never `SIGKILL`. The program file is not compared.
5. Rusterm waits until the process is gone and `daemon.lock` is free. Then the new daemon starts and imports.

If one of these does not match, **no signal is sent**. The old daemon stays, the new one starts with an empty state, and the last screen says it. rush measured step 4 for protocol 1 in a temporary folder: it ended in about 0.1 s and the counters were saved.

`/tmp/hangar-rush-<uid>` is not removed by the move. After a restart of the Mac it is gone.

### 4.6 Conversations in the background

Claude Code can move a conversation to the background. Seen on one machine, read only: the process `claude daemon` is a child of a `claude` in a tab, and the background processes are its children. They have their own process group and no terminal. hangard sends its signal to the process groups of the tab.

So they **probably go on after the old hangard has stopped. This was not measured**, and the trial must.

Before Rusterm types `claude --resume <id>`, it looks for a living process that has this conversation (process id **and** start time, from the session files that the app reads today, in `~/.claude` and in each profile). It waits up to 10 s for processes that are ending. If one remains:

- the tab opens as a plain shell in the same folder and keeps the saved id;
- the last screen counts it;
- Rusterm does not end the background process. Its work belongs to the user.

If the check cannot be done, the conversation is not resumed, for the same reason.

### 4.7 The way back to 0.6.2

As long as the old installation is there:

1. The user closes all tabs in Rusterm ("Quit", "Stop all"), so that no conversation stays open.
2. `rusterm move-back` checks that rustermd is gone, sets the Rusterm file aside as `workspaces.json.returned-to-hangar`, and gives the old file its name back.
3. The user opens Hangar. It opens the tabs of the moment of the move.

The button "Open Hangar" on the failure screen does steps 2 and 3. rush 0.7.1 serves 0.6.2 with the old set, so rush is not changed back.

**What is lost:** tabs, pins and workspaces that were made in Rusterm do not appear in Hangar. Conversations are not lost: they are files of Claude Code, and `claude --resume` finds them. Conversation ids that only the check of step 5 found are in the copy, not in the old file. `move-back` lists them, so that the user can resume them by hand.

After a return, the next start of Rusterm shows the first screen again and copies anew.

### 4.8 Removing the old installation

Not in the move, and not by the app. The user runs one command when they are satisfied:

    ./scripts/remove-hangar.sh

It refuses while the old hangard, an old window or a Rusterm without a finished move exists. It puts `Hangar.app` in a ZIP in the new data folder (so Spotlight shows one app), then removes the app, its registration, the link `hangar`, `~/Library/Caches/hangar` and `/tmp/hangar-*`. It shows the list first and asks.

It **keeps** and only names: the old data folder, `~/.hangar`, Keychain items, the Hive storage with its refs and worktrees, and `~/Library/Application Support/Rush`, which can hold files of other origin.

Until then the epic's criterion "one app in Spotlight, no command `hangar`" is not met. That is intended: the way back needs the old app.

## 5. Screens

Canvas "Hangar Design", page "Rename to Rusterm". Status: waiting for the approval of the user. The screens are in English like the upgrade screens of today.

| Artboard | When it appears |
|---|---|
| [Rename-found](https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Rename-found) | First start, old tabs run |
| [Rename-found-hangar-open](https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Rename-found-hangar-open) | The same, and the Hangar window is open |
| [Rename-checking](https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Rename-checking) | Steps 4 and 5 |
| [Rename-confirm](https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Rename-confirm) | Step 6 |
| [Rename-progress](https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Rename-progress) | Steps 7 to 12 |
| [Rename-done](https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Rename-done) | Step 13 |
| [Rename-failed-before](https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Rename-failed-before) | A failure in steps 4 to 8. All tabs run |
| [Rename-failed-after](https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Rename-failed-after) | A failure in steps 9 to 12. The tabs were stopped |
| [Rename-main](https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Rename-main) | Normal use with the new name |

Variants that have no artboard, with proposed texts:

- **No old tab runs.** Title "Rusterm found your Hangar workspaces". Green line: "**No tabs are running.** Nothing has to stop." Button "Move to Rusterm". There is no confirmation, because nothing stops.
- **The old hangard does not stop in 30 s** (step 9). Title "Your tabs were not moved". Text: "The service that runs your tabs in Hangar (hangard) did not stop. Some tabs may have ended." Buttons "Close window", "Try again". The old file gets its name back.
- **The check fails or finds no id.** The approved lines of [restart-window.md](restart-window.md), with Rusterm as the name.
- **A custom profile must sign in again**, if the trial confirms it: one gray line on the last screen, "Sign in again in each profile that you added."

## 6. What the user or the console changes by hand

The app does not change these. The release notes list them:

- Shell files that use `HANGAR_*`, `TERM_PROGRAM` or `LC_TERMINAL` with the old name.
- Scripts, aliases and scheduled jobs that call `hangar`.
- MCP registrations in Claude Code, Codex and agy: remove the old server, add `rusterm mcp`.
- Permission lists that name `hangar_*` tools or `hangar` commands.
- Instructions and rules for agents that name the command, the app, the repository or the title of a session.
- Links to the skill folder `skills/hangar`.
- Other repositories: documents, scripts and CI that name Hangar, and rush.
- Privacy grants in System Settings, and API keys of profiles (section 3).
- Entries in the Dock and in login items.
- Git remotes of local clones. The redirect of GitHub works meanwhile.

## 7. Small pull requests

Tests come first in each one. "Alone" means that no other pull request is open at the same time.

| # | Content | Depends on | Tests |
|---|---|---|---|
| 1 | All names in one module, `src/names.rs`. The values are still the old ones. No visible change | none | Existing tests stay green. Each path, socket and variable comes from the module |
| 2 | `src/old_install.rs`: finds the old file, hangard, window, rush daemon. Reads only | 1 | Files of a 0.6.2 installation; version 1 and 2; damaged and newer files; silent socket; foreign owner |
| 3 | `src/move_in.rs`: the steps 4 to 11 and `move-back`, without a window | 2 | An interruption before and after **each** step, then both next starts of 4.3; full disk; copy differs; a profile file that changes between the first copy and the stop; second Rusterm |
| 4 | `src/old_rush.rs`: section 4.5 and `--import-state` | 2 | A stand-in daemon with protocol 1 and 2; process ids that do not match; lock taken; rush 0.7.0 gets no new option |
| 5 | Resume guard: no second process for one conversation (section 4.6) | 1 | Living, ended and reused process id; background process; unreadable session files |
| 6 | **The new names**: values, crate, types, tests, command, MCP, protocol fields | 1 to 5, **alone** | The search for the old name; a tab has the whole new set and no old name; start from an old tab |
| 7 | Screens of section 5, wired to 3 to 5 | 6, approved design | Each screen and button in the harness, compared with the artboards |
| 8 | Scripts, CI, DMG, signing, `remove-hangar.sh`, skill folder | 6 | Install beside an old app; the removal refuses in each forbidden case |
| 9 | README, AGENTS, docs | 6 | The search for the old name |
| 10 | Trial of section 8 as a script, and its report | 7, 8, rush 0.7.1 | Section 8 |

At the same time without a common file: 2 and 5; then 3 and 4; then 7, 8 and 9. Number 6 is large but mechanical. It waits for everything that is open, so that nobody has to merge into it.

Between 1 and 6, `main` still builds an app with the old name. It can be used, but it is not released.

## 8. Trial with a copy of an installation

Everything runs in temporary folders with its own `HOME`, sockets and runtime folders, without a window, and never against the real app, hangard, rush daemon or Claude. The programs take the base folder and the sockets as settings for this; a guard in the script ends the trial if a path is not below the temporary folder.

1. Build 0.6.2 from its tag. Start its hangard in the temporary home with a copy of a `workspaces.json` with about 40 tabs, 8 pins and several workspaces. Names and paths are replaced.
2. A stand-in for `claude` writes session files, accepts `--resume`, notes each start, and can leave a background process.
3. Run the move. Compare tabs, pins, order, workspaces, settings and ids. Each id was resumed at most once, and never while the first process lived.
4. Repeat with an interruption at each step of 4.3, and start both apps afterwards.
5. The way back, and then the move again.
6. rush 0.3.2, 0.3.3 and 0.7.0 as the old daemon.
7. **An agent in a sandbox**, for example Codex, may not write to `~/Library` and may not reach the daemon there. A command must still run. Record whether the gate and the telemetry work.

A stand-in cannot answer three questions. They need a test account and the user's permission for the run, before the real update:

- Does a real background conversation go on when hangard stops?
- Does a copied profile folder need a new sign-in?
- What does macOS ask at the first start of the new bundle id?

## 9. Open questions

| # | Question | Recommendation |
|---|---|---|
| 1 | May Rusterm rename one old file (`workspaces.json`) in its folder, with the same content, so that opening Hangar by mistake cannot resume the conversations twice? The epic says that the old data is untouched | **Yes.** It is the only protection that works with 0.6.2. Without it there is only a warning on the screen |
| 2 | Who removes the old app, and when? | The user, with one command, after some days of use (4.8). Not the app, and not in the move |
| 3 | Custom profiles: copy them to `~/.rusterm` and perhaps sign in once more, or leave them in `~/.hangar`? | Copy. The old name would stay in the system otherwise |
| 4 | Keep the certificate `Hangar Local Signing`? | Keep. A change also affects rush and brings nothing visible |

Decided here, and easy to change: API keys are entered again (section 3), Hive starts empty (2.3), and the MCP tools get the new name because there is no alias (2.2).

## 10. Biggest risks

1. **One conversation in two processes.** Old app opened by mistake, or a background process that goes on. Measures: question 1 and section 4.6. The behavior of background processes is not measured.
2. **All tabs stop once**, and unsaved work in running programs is lost. The user decides the moment.
3. **The pull request with the new names is large.** Measures: the names module first, and nothing else open at the same time.
4. **Scripts and agents that still call `hangar`** fail after the removal. Section 6 lists the kinds. Nothing can find all of them.
5. **Privacy grants are asked again**, perhaps in the middle of an agent's work. The last screen says it.
