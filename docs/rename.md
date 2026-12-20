# Rename: Hangar becomes Rusterm

Epic: #145. Status: draft, waiting for the review. No code is written before it has passed. The user approved the twelve screens, all their texts and the decisions of section 9 on 2026-12-20. No question is open.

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

Each name keeps its ending; only `HANGAR_` becomes `RUSTERM_`.

| What | Names after `HANGAR_` | Who depends on it |
|---|---|---|
| Shared with rush (section 1.1) | `SESSION_ID`, `SOCKET`, `AGENT_BRIEF`, `AGENT_CONTEXT` | rush |
| Set in each tab | `WORKSPACE`, `TAB_ID`, `PTY_SOCKET`; after 0.6.2 also `PROFILE_ID`, `AUTH_SOURCE`, `TAB_SOCKET`, `TAB_PTY_SOCKET`, `CLAUDE` | Programs in old tabs keep the old values until they end |
| Set by the user | `SHELL`, `OPEN_PROGRAM`, `HIVE`, `HIVE_PREVIEW`, `HIVE_HOME`, `VERSION_SKIP_RUSH` | Shell files of the user |
| Hive worker | `HIVE_WORKER` | Nobody |
| Build | `GIT_SHA`, `RUSH_SHA`, `RUSH_TAG`, `WEAVE_VERSION`, `WEAVE_GIT_SHA`, `SURFACE_VERSION`, `SURFACE_GIT_SHA` | CI, the install script |
| Scripts | `DIR`, `TARGET_DIR`, `BIN`, `BIN_STAGE`, `REPORT`, `SIGN_IDENTITY`, `OPENSSL`, `RUSH_CACHE`, `RUSH_LOCK_WAIT` | Whoever sets them by hand |
| Tests | `TEST_ISOLATED_HOME`, `TEST_MARK`, `TEST_ENV_SECRET`, `CLEAN_ENV_CHILD`, `AUTH_TEST_CHILD`, `MARK`, `RACE_ROUNDS`, `FONT_PROBE_MODE` | Nobody |

Also: `TERM_PROGRAM=hangar` and `LC_TERMINAL=hangar`, with their version variables, become `rusterm`. Shell files and tools that compare the value depend on it; rush reads neither.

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

**API keys are not moved, and no Keychain window appears.** Rusterm uses its own service name and never asks for the old item, so macOS has nothing to ask about. The old item stays. A profile that uses an API key has none at first: Claude Code's request for the key fails, with the existing text "API key unavailable. Check Keychain or add a key in Profile settings." The user enters the key again there. The line "Sign in again in each profile that you added." does not say this exactly for an API key, but together with the existing text the user knows what to do, so there is no further text.

**The sign-in of a custom profile belongs to its folder.** A profile runs Claude Code with `CLAUDE_CONFIG_DIR` set to its folder (`src/auth.rs`). Claude Code ties the Keychain entry to that directory, and a session with a different directory reads a different entry ([credential management](https://code.claude.com/docs/en/authentication#credential-management)). A copied profile folder has a new path, so the user signs in once more. The Default profile uses `~/.claude` and is not affected. Section 4.9 says what happens to the conversations.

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
| 5 | Check the conversations | The existing check (`save_claude_ids`) runs against the old hangard but writes to the **copy**. The result is in the dialog. The copy is then synced and read back |
| 6 | Confirm | The user presses "Stop 9 tabs and move". The check runs again; if its answer changed, the dialog shows it and nothing stops |
| 7 | Copy profiles | Only profiles that the old file names. Copied as clones, so they need almost no space. Copied files are synced, read back and compared. This first copy finds problems early; it is not final, because agents still write |
| 8 | Set the old file aside | Only when the copy with the ids and the profile folders are on the disk and compared, and before the first tab stops. `workspaces.json` in the old folder gets the name `workspaces.json.moved-to-rusterm`, with the same content, and the folder is synced. Approved by the user on 2026-12-20 |
| 9 | Stop the old hangard | `Shutdown` over its socket, as the approved upgrade does, up to 30 s. Then: the socket does not answer, the process is gone, the programs of the tabs are gone |
| 10 | Stop the old rush daemon | Section 4.5. A failure here does not stop the move |
| 11 | Commit | The programs of the tabs have ended, so the profile folders are compared again and files that changed since step 7 are copied. If a background process still writes in a profile, that is said on the last screen and its files are not used for a resume. Then `incoming/workspaces.json` is renamed to `workspaces.json`. From here on, the data of Rusterm counts |
| 12 | Start | rustermd starts, the new rush daemon imports the records, the tabs open with the same order and pins, and `claude --resume` runs where it is allowed (section 4.6) |
| 13 | Report | "Your tabs are now in Rusterm", with what was not resumed |

Steps 4 to 11 each write their name to `move.json` (atomic, synced) **before** they begin.

Other starting points:

- **No old tab runs:** steps 5, 6 and 9 have nothing to do, and the first screen has other texts. An old window must still be closed.
- **The old window runs its tabs itself**, because it got no hangard: closing it ends the tabs, and the screen says so. Then it is the case above.
- **The old hangard is there but does not answer, or the socket is not the user's:** nothing is copied, started or stopped.
- **The old file is damaged or has an unknown version:** it is not changed. The user can start with an empty Rusterm; the old tabs go on.
- **Rusterm has its own `workspaces.json`:** normal start. It does not ask, and it does not merge. This is also so after "Start without them". Section 4.10 says how to move later.

**Why the old file is set aside.** 0.6.2 is released and cannot be changed. From its code (`src/lib.rs`, `src/store.rs`, read, not run):

| Hangar 0.6.2 is opened | Old file in its place | Old file set aside |
|---|---|---|
| Old hangard runs with tabs | Attaches to the running tabs | Attaches to them through the layout that hangard keeps. Types no `--resume`, because the ids were only in the file. Pins and tab settings are missing, and it **writes a new, incomplete `workspaces.json`** |
| No hangard runs | Starts one and types `claude --resume` in **each** tab with a saved id: every conversation would be open in both apps | One empty tab, and it writes a new default `workspaces.json` |

It reads only the name `workspaces.json`. It never looks for a backup (`.v1.bak`, `.damaged-…`, `.moved-to-rusterm`), so it cannot find the ids in one.

### 4.3 When something is interrupted

Loss of power, a crash or a forced quit. "Tabs" are the programs in the old hangard; a loss of power ends them in every case.

| Interrupted | On disk | Next start of Rusterm | Next start of Hangar 0.6.2 |
|---|---|---|---|
| Steps 1 to 3 | Old data complete, nothing new | First screen | As before |
| Steps 4 to 7 | Old data complete; `incoming/` may be incomplete | Deletes `incoming/`, first screen | As before. Tabs still run |
| Between 8 and 9 (file set aside, nothing stopped) | Old file under the other name; `incoming/` complete | Hangard runs: **restores** the old file (below), first screen. Hangard is gone, for example after a loss of power: goes on with step 10 | Hangard runs: attaches to the tabs without pins and writes a new file. Gone: one empty tab and a new file. No conversation is resumed in either case |
| In step 9 (some tabs have ended) | The same | Hangard still answers: restores the old file and says that some tabs may have ended. Gone: goes on with step 10 | The same |
| Steps 10 and 11, before the rename | The same, no hangard | Goes on with step 10 | One empty tab and a new file |
| Step 11, the rename | Atomic: the line above or the line below | | |
| Step 12 | New data complete | Normal start: attaches to rustermd, or opens the saved tabs | One empty tab and a new file |
| rustermd does not start | New data complete, old file under the other name | "The move did not finish" | After "Open Hangar": its old tabs, opened again |

"Goes on" needs no new confirmation: the user confirmed the stop, and the tabs are gone. Rusterm decides by what it finds (files, sockets, processes) and uses `move.json` only to know where to look. A second Rusterm does not get `move.lock` and brings the first one to the front.

**Restoring the old file**, the same code for every case:

1. The Hangar window must be closed; it would write over the restored file. If it is open, the screen asks the user to close it.
2. If a `workspaces.json` is in the way, it was written by 0.6.2 in the meantime. It gets the name `workspaces.json.hangar-<time>`. It is never overwritten and never deleted. It does not stop the restore.
3. `workspaces.json.moved-to-rusterm` gets the name `workspaces.json`. The folder is synced.

An interruption between 2 and 3 leaves no `workspaces.json`, and the next start does 3.

**If the user opens Hangar during steps 9 to 11:** it has one empty tab and a new hangard. Rusterm checks the old sockets again right before the rename of step 11. If something answers, it does not commit, and the failure screen asks the user to close Hangar.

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

Claude Code can move a conversation to the background. A supervisor process runs it, and it keeps working after its terminal is closed. When the supervisor itself is ended from outside, the conversations stop unless a new supervisor connects within about a minute ([the supervisor process](https://code.claude.com/docs/en/agent-view#the-supervisor-process)).

Seen on one machine, read only: the process `claude daemon` is a child of a `claude` in a tab, and the background processes are its children, with their own process groups and no terminal. hangard signals the process group and the foreground job of each tab, so it probably does not reach them. **This is not measured.** Both results, and an end some time later, must be handled.

After step 9, and for each saved id directly before `claude --resume <id>` is typed, Rusterm looks for a living process that has this conversation: process id **and** start time, from the session files that the app reads today, in `~/.claude` and in each profile. It waits up to 10 s for processes that are ending.

| Result | Tab | Last screen |
|---|---|---|
| No such process | The conversation is resumed as usual | Counts as resumed. No line about the background, also when the confirmation had named it |
| It lives | Plain shell in the same folder, with the same name and pin; the id is kept | "… still runs in the background. It was not opened a second time." |
| It lives, and ends later | The same. Rusterm types nothing into a tab that the user may be using | Unchanged; it said what was true at that moment |
| The check was not possible | Plain shell; the id is kept | Counts among "may not be resumed automatically" |

Rusterm never ends a background process. Its work belongs to the user. The numbers on the last screen come from this check, not from the one before the confirmation.

**How the id is kept.** Today the app clears the saved id of a tab as soon as it sees a plain shell there (`resolved_session_update` in `src/lib.rs`). A conversation that was not resumed would lose its id within seconds, and the next start would not find it. So a saved tab gets one more optional field, `waiting_claude_session_id`:

- The move writes **every** saved id there, also for the tabs that it resumes.
- It is cleared only when the app has seen this conversation running in a tab, or when the tab is closed. A plain shell, a failed `claude --resume` or another conversation in the tab does not clear it.
- At each cold start, a tab without a `claude_session_id` is checked again with its waiting id: no process has it, so it is resumed; a process has it, so it waits further. A tab with both resumes its newer `claude_session_id` and keeps the waiting one.
- The rule "one conversation, one tab" covers both fields.
- `rusterm tab list --json` shows it.

**How the user gets it back earlier:** in the tab, `claude --resume <id>`, which opens the running session (Claude Code 2.1.285 and later), or `claude agents`, which lists all background sessions. The README says it.

Since Claude Code 2.1.285, `claude --resume` on a conversation that runs in the background opens the running session and no second copy ([resume a running background session](https://code.claude.com/docs/en/sessions#resume-a-running-background-session)). That is a second safety net. The check stays, because Rusterm does not know which version runs.

### 4.7 The way back to 0.6.2

Possible as long as the old app and the old folder are there. The button "Open Hangar" on the failure screen and the command `rusterm move-back` do the same:

1. The tabs in Rusterm must be stopped ("Quit", "Stop all"), and rustermd gone.
2. The old window must be closed. An old hangard that was started in the meantime must be gone too: if it has tabs, 0.6.2 shows those and not the ones of the file. Rusterm names its tabs and stops nothing by itself.
3. Rusterm's file becomes `workspaces.json.returned-to-hangar`.
4. The old file is restored (4.3).
5. The user opens Hangar. It opens the tabs of the moment of the move.

After a return, the next start of Rusterm shows the first screen and copies anew.

**By hand, when Rusterm does not open at all.** For the stable channel; the first command names what runs, the second stops the tabs of an old hangard, if there are any:

    ~/Applications/Hangar.app/Contents/MacOS/hangar daemon status
    ~/Applications/Hangar.app/Contents/MacOS/hangar daemon stop
    ~/Applications/Rusterm.app/Contents/MacOS/rusterm daemon stop
    cd ~/Library/Application\ Support/hangar
    test ! -e workspaces.json || mv -n workspaces.json workspaces.json.hangar-by-hand
    test ! -e workspaces.json && mv -n workspaces.json.moved-to-rusterm workspaces.json

Both windows are closed first. If Rusterm's program does not run at all, a restart of the Mac ends rustermd as well. Then Hangar is opened, and Rusterm is not opened again before the problem is solved: with its own file still there, it would resume the same conversations. To be sure, `workspaces.json` in `~/Library/Application Support/rusterm` is renamed too.

**What is lost:** tabs, pins and workspaces that were made in Rusterm do not appear in Hangar. Conversations are not lost: they are files of Claude Code, and `claude --resume` finds them. Ids that only the check of step 5 found are in the copy, not in the old file. `move-back` lists them.

### 4.8 Removing the old installation

Approved by the user on 2026-12-20: the app has no function for this. After the user has checked the tabs, the console removes the old installation by hand, with the user's permission for that moment.

Checked first:

- [ ] `rusterm daemon status` shows the expected number of tabs; pins, order and workspaces are right; the user has looked at the conversations
- [ ] No old window, no old hangard, no process with an old program path or `HANGAR_*` variables
- [ ] No old rush daemon with running commands
- [ ] `move.json` says that the move is finished, and `workspaces.json.moved-to-rusterm` is readable
- [ ] No unfinished Hive run, and no Hive worktree with changes
- [ ] Nothing in `~/.hangar/profiles` is still used; a profile that the old file does not name was **not** copied
- [ ] The places of section 6 are changed

Then, in this order:

1. `Hangar.app` goes into a ZIP in a private folder that Spotlight does not show (`ditto -c -k --sequesterRsrc --keepParent`). The ZIP is tested.
2. The app's registration and the app are removed, so that one app appears in Spotlight.
3. The link `~/.local/bin/hangar` is removed, so that no command `hangar` is left.
4. `~/Library/Caches/hangar` and what is left of `/tmp/hangar-*` are removed.
5. The old entry in the macOS privacy settings is removed by the user, if they want.

Kept until the user decides about each: the old data folder with the set-aside file, `~/.hangar`, Keychain items, Hive storage with its refs. Never touched: `~/Library/Application Support/Rush`, which can hold files of other origin.

The way back ends with step 2. Before that, the epic's criterion "one app in Spotlight, no command `hangar`" is not met, and that is intended.

### 4.9 Conversations of a custom profile

Claude Code keeps the conversations below the configuration directory, at `projects/<project>/<id>.jsonl`, where `<project>` comes from the working folder ([where transcripts are stored](https://code.claude.com/docs/en/sessions#where-transcripts-are-stored)). The copy has the same files below the new directory, and the working folder of a tab does not change. So `claude --resume <id>` finds the conversation there. A test compares, for each saved id of a profile, that its file exists in the copy; if one is missing, the move fails before a tab stops.

Before the new sign-in, Claude Code shows `Not logged in · Please run /login` ([errors](https://code.claude.com/docs/en/errors#not-logged-in)). When the user signs in from another window with the same configuration directory, the session goes on by itself; before 2.1.286 on macOS it has to be started again. "Sign in" in the profile settings uses the same directory. **Not known:** whether Claude Code shows the conversation or first its sign-in screen, and whether it ends when the user cancels there.

Whatever it does, the id is safe: it is in `waiting_claude_session_id` until the conversation was seen. If the resume did not work, the next cold start tries again.

### 4.10 Moving later, or again

"Start without them" gives Rusterm its own data, so it does not ask again. After the user has repaired the old file, or put `workspaces.json.v1.bak` or `workspaces.json.damaged-…` in its place:

1. Stop all tabs in Rusterm and quit it.
2. Run `rusterm move-in`. It checks that rustermd and the window are gone and that the old file can be read. If not, it says why and changes nothing.
3. It sets Rusterm's own file aside as `workspaces.json.before-move-<time>`. Nothing is merged: the tabs that were made in Rusterm are in that file, and the command says so and asks first.
4. The next start shows the first screen.

The same command serves a user who comes back from Hangar with data in both places. `move-in` and `move-back` never delete a file.

## 5. Screens

Canvas "Hangar Design", page "Rename to Rusterm". The user approved all twelve screens and the texts below on 2026-12-20. The screens are in English like the upgrade screens of today.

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

Other states of the first start:

| Artboard | When it appears |
|---|---|
| [Rename-found-no-tabs](https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Rename-found-no-tabs) | First start, old data, no old tab runs |
| [Rename-cannot-reach](https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Rename-cannot-reach) | The old hangard does not answer. The approved screen "Cannot reach hangard", with the new name in the title |
| [Rename-file-unreadable](https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Rename-file-unreadable) | The old file is damaged or has an unknown version |

Other texts in the same layouts, approved on the same day:

- **The old hangard does not stop in 30 s**, on Rename-failed-before. Second line, existing text: "Could not stop hangard: it is still running. Try again." Green line, new: "Some tabs may have ended. The others are still running in Hangar."
- **The old window runs its tabs itself**, on Rename-found-hangar-open: "**Hangar is still open.** Quit it first. Its tabs end when it closes."
- **A custom profile was copied**, gray line on Rename-done: "Sign in again in each profile that you added."

The lines of the check (no saved id, may not be resumed, could not check) are the approved ones of [restart-window.md](restart-window.md), with Rusterm as the name.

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

Tests come first in each one. New logic and mechanical renaming are never in the same pull request. The new files get the old and the new names as constants, so they can be written and tested before anything is renamed.

| # | Kind | Content | Files it changes | Depends on |
|---|---|---|---|---|
| 1 | Refactor | One module with all names: paths, sockets, variables, bundle ids, services. The values stay old | new `src/names.rs`; each place that has such a value today, among them `src/lib.rs`, `main.rs`, `auth.rs`, `profiles.rs`, `restart_window.rs`, `rush_bridge.rs`, `terminal/pty.rs`, `sessions.rs`, `cli.rs`, `mcp.rs`, `hive/` | none, **alone** |
| 2 | New logic | Find the old installation. Reads only | new `src/old_install.rs`, `tests/old_install.rs` | 1 |
| 3 | New logic | Resume guard and the waiting id (4.6) | new `src/resume_guard.rs`; `src/claude_session.rs`, `src/resume_once.rs`, `src/store.rs`, `src/lib.rs` | 1 |
| 4 | New logic | The move without a window: steps 4 to 11, restore, `move-in`, `move-back` | new `src/move_in.rs`, `tests/move_in.rs`; `src/claude_scan.rs`, `src/cli.rs` | 2, 3 |
| 5 | New logic | The old rush daemon (4.5) and `--import-state` | new `src/old_rush.rs`; `src/rush_supervisor.rs` | 2 |
| 6 | Mechanical | Crate, library, types, modules, comments, test names. **No value and no visible text changes** | nearly all of `src/` and `tests/`, `Cargo.toml`, `Cargo.lock`, `build.rs` | 1 to 5, **alone** |
| 7 | Values | The new values in `names.rs`, visible texts, MCP names, protocol fields, program name; removal of inherited old variables; the search for the old name as a test | `src/names.rs`, `main.rs`, `mcp.rs`, `cli.rs`, `dialog.rs`, texts in the views and their tests | 6, **alone** |
| 8 | New logic | The screens, wired to 3, 4 and 5; start from an old tab (4.4) | new `src/move_view.rs`, `src/move_view_tests.rs`; `src/lib.rs`, `main.rs`, `daemon_upgrade.rs` | 7, approved screens |
| 9 | Scripts | Install, DMG, signing, Hive test script, CI, `rush.pair` | `scripts/`, `.github/workflows/`, `rush.pair`, `tests/bundle_signing.rs` and the other script tests | 7 |
| 10 | Documents | README, AGENTS, skill folder, other documents | `README.md`, `AGENTS.md`, `docs/`, `skills/`, `design/` | 7 |
| 11 | Trial | Section 8 as a script, and its report | new `scripts/try-rename.sh`, new `tests/` helpers | 8, 9, rush 0.7.1 |

**At the same time:** 2 with 3. Then 4 with 5. Then 8, 9 and 10. Within each group no file appears twice; a new `mod` line in `src/lib.rs` is the only common line, and 1 adds all of them with empty modules to avoid it.

What the tests must show:

- **1:** the existing tests stay green, and each path, socket and variable comes from the module.
- **2:** the files of a 0.6.2 installation; version 1 and 2; damaged and newer files; a silent socket; another owner; an old window without hangard.
- **3:** a living, an ended and a reused process id; a process that ends during the wait; unreadable session files; the waiting id survives a plain shell, a failed resume and a restart, and is cleared when the conversation was seen; a 0.6.2 file without the field.
- **4:** an interruption before and after **each** step, then the next start of both apps as in 4.3; a new `workspaces.json` in the way of the restore; a full disk; a copy that differs; a profile file that changes between the first copy and the stop; a conversation file that is missing in the copy; `move-in` after "Start without them"; a second Rusterm.
- **5:** a stand-in daemon with protocol 1 and 2; process ids that do not match (no signal); a taken lock; rush 0.7.0 gets no new option.
- **6:** no test changes its meaning. The reviewer compares the diff with one documented list of replacements.
- **7:** a tab has the whole new set and no old name, also when Rusterm was opened from an old tab.
- **8:** each screen and button in the harness, compared with the artboards.
- **9:** an install beside an old app changes nothing of it.

Until 7 is merged, `main` builds an app with the old name. It is not released.

### Acceptance criteria of the epic

| Criterion (#145) | Pull requests | Tests |
|---|---|---|
| An update from 0.6.2 keeps tabs, pins, order, workspaces, profiles, settings and conversation ids; tested with files of an existing installation | 2, 3, 4, 8, 11 | `tests/old_install.rs`, `tests/move_in.rs`: saved state before and after is equal; the waiting id; trial steps 1 to 3 |
| A failed or interrupted move, also after a loss of power, leaves the old data untouched, and the old version still starts | 4, 8, 11 | Interruption before and after each step; the content of the old file is the same byte for byte; restore with a new file in the way; trial step 4 with the real 0.6.2 |
| Old and new app never on the same data; no conversation resumed in both | 3, 4, 8, 11 | Resume guard; 0.6.2 started in each line of 4.3 types no `--resume`; the stand-in counts the starts for each id |
| The old background program stops only after the ids are saved and the user confirmed | 4, 8 | The order of steps 5 to 9, with a failing save and with Cancel; no `Shutdown` without the press |
| Only one app in Spotlight for each channel, no command `hangar` left | 9, and the removal by hand (4.8) | Install beside an old app changes nothing of it; the two checks of 4.8 after the removal. **Not true between the update and the removal**, by decision |
| No visible text and no internal name uses the old name, except the reader of an old installation and the history | 6, 7, 9, 10 | The search of all tracked files against the short list |
| Settings of the user are not changed without being asked | 4, 7, 11 | The trial compares the shell and agent files of the temporary home before and after |

"Untouched" in the second line: the old `workspaces.json` gets another name and keeps its content, by the decision of the user in section 9.

## 8. Trial with a copy of an installation

Everything runs in temporary folders with its own `HOME`, sockets and runtime folders, without a window, and never against the real app, hangard, rush daemon or Claude. The programs take the base folder and the sockets as settings for this; a guard in the script ends the trial if a path is not below the temporary folder.

1. Build 0.6.2 from its tag. Start its hangard in the temporary home with a copy of a `workspaces.json` with about 40 tabs, 8 pins and several workspaces. Names and paths are replaced.
2. A stand-in for `claude` writes session files, accepts `--resume`, notes each start, and can leave a background process in its own process group, without a terminal.
   Measured for both results: the process **lives on** (not opened again, named on the last screen) and the process **ends with the stop or during the wait** (resumed as usual, not named). Also: it ends after the last screen.
3. Run the move. Compare tabs, pins, order, workspaces, settings and ids. Each id was resumed at most once, and never while the first process lived.
4. Repeat with an interruption at each step of 4.3, and start both apps afterwards.
5. The way back, and then the move again.
6. rush 0.3.2, 0.3.3 and 0.7.0 as the old daemon.
7. **An agent in a sandbox**, for example Codex, may not write to `~/Library` and may not reach the daemon there. A command must still run. Record whether the gate and the telemetry work.

A stand-in cannot answer three questions. They need a test account and the user's permission, or stay open until the real update:

- Which processes a real Claude Code leaves behind when hangard stops. The trial covers both results with stand-ins, so the answer is not needed for correct behavior. No real background conversation is stopped for a test.
- Whether files below a copied profile folder contain its old absolute path, for example for plugins.
- What Claude Code shows for `--resume` in a profile that is not signed in (4.9).
- What macOS asks at the first start of the new bundle id.

## 9. Decisions

By the user, 2026-12-20:

| Decision | Reason |
|---|---|
| The old `workspaces.json` is set aside under another name before the tabs stop (4.2) | The only protection that works with the released 0.6.2 |
| The app has no function to remove the old installation. The console does it by hand after the tabs were checked (4.8) | The way back needs the old app |
| Custom profiles are copied to `~/.rusterm/profiles`, and the user signs in again in each (3, 4.9) | Profiles that stay below `~/.hangar` would lose their conversations and sign-in, late and without a warning, when somebody deletes that folder; and two places would have to be supported for good |
| The twelve screens and their texts (5) | |

No release has custom profiles. Only who used a build from `main` after 0.6.2 is affected. 0.6.2 does not write a version 2 file, so it does not lose the profiles in one; it also does not show them.

By this document, easy to change: the certificate `Hangar Local Signing` stays (2.7), API keys are entered again (3), Hive starts empty (2.3), and the MCP tools get the new name, because there is no alias (2.2).

## 10. Biggest risks

1. **One conversation in two processes.** Old app opened by mistake, or a background process that goes on. Measures: the old file is set aside (4.2) and the resume guard (4.6).
2. **All tabs stop once**, and unsaved work in running programs is lost. The user decides the moment.
3. **The mechanical pull request is large.** Measures: the names module first, no behavior in it, and nothing else open at the same time.
4. **Scripts and agents that still call `hangar`** fail after the removal. Section 6 lists the kinds. Nothing can find all of them.
5. **Privacy grants are asked again**, perhaps in the middle of an agent's work. The last screen says it.
