# The window never waits for rustermd

Design for #174. It is written before the code; each part below says which pull request brings it. The first one has the screens and the input queue: a paste, a button or a resume is only safe on a late screen when a worker looks again right before it types, and that worker is the queue. The part about GPU buffers is chrischeng-c4/surface#583 and not in here.

## The problem

One thread draws the window and takes the keys, the pointer and the control commands. Without this change this thread also asks `rustermd`, and waits for each answer:

- `Live::refresh` fetches the whole screen as JSON and parses it.
- Each key is two requests, `acknowledge_status` and `write_user`.
- Each wake of a tab asks for its state twice, and `tab list` asks twice for each tab.
- `tab open` runs git and starts the shell.

All of them share one connection, locked from the question to the answer. So the window stops for as long as `rustermd` is late: 0.5 to 4.2 s was measured on a busy Mac, and up to 10 s, twice, is possible, because a read gives up after 10 s and is tried once more.

## The rule

**After the first frame, the thread of the window makes no request to `rustermd` and runs no git.** It reads what it knows, leaves work in a queue, and hears of the result by a wake.

A build with debug assertions counts the requests that this thread makes, and the tests require that the count stays 0. What happens before the first frame may wait: there is nothing yet that could stall.

## Threads and connections

| Thread | How many | What it does |
|---|---|---|
| Window | 1 | Draws, takes input, reads the mirror of a tab, puts work in queues |
| Subscription (`rustermd-sub`, exists today) | 1 | Hears the wakes of `rustermd` and marks the tab as changed |
| Screen reader | 2 | Fetches the state and the screen of changed tabs that are shown |
| State reader | 1 | Fetches the state, without the screen, of changed tabs that are hidden |
| Tab writer (`tab-input`) | 1 for each tab with work, ends 2 s after its queue is empty | Sends the queue of one tab in order |
| Layout, Auto-Ask switches | 1 each while there is something to send | Sends the newest value; values in between are skipped |
| Control worker | 1 for each command that has to wait | `tab read`, `tab send`, `tab open` and so on |

Two screen readers, so that the tab the user switches to is fetched also while the answer for the tab before is late. A tab has at most one fetch on its way.

**Who owns a connection.** `DaemonClient` keeps a small pool. A request takes an idle connection or opens one, uses it alone, and puts it back after a complete answer. So two threads never wait for each other's answer. After an error or a timeout a connection is closed and never used again: a late answer on it could be taken for the answer to the next question. At most four idle connections are kept. An idle tab costs no thread and no connection. At most 24 writers have a request on its way at the same time; the others wait for their turn. One pair of threads and connections for each tab was rejected: a window with 137 tabs would need more files than the 256 that macOS gives an app ([open-files](open-files.md)).

`rustermd` serves each connection on a thread of its own and does not change. The fix works with a `rustermd` that already runs, so no tab has to stop for it. The protocol stays as it is.

## Screens (part 1, first pull request)

`WindowTransport` is the `SessionTransport` of a tab in the window. It holds the **mirror** of the tab: the newest screen, the exit, the reported status, the folder, the branch and the process id. `snapshot()` and `program_status()` return the mirror at once.

1. `rustermd` says that a tab changed. The subscription marks the tab.
2. A reader clears the mark, fetches, puts the result in the mirror and wakes the window.
3. A mark that is set while the fetch is on its way starts another fetch after it.

The mark is one flag, so there is no queue of screens. Screens in between are skipped. The last one is not: the flag is cleared before the question is asked, so a later change always sets it again. A fetch that fails sets the mark again and pauses first, whatever the error was; only an answer that is itself an error, as for a closed tab, does not. When `rustermd` is gone, the fetch stops, the last screen stays, and the window keeps the Claude ids of its tabs, as today.

Resizing, scrolling and clearing do not make `rustermd` send a wake. The thread that sent such a request marks the tab after the answer.

A hidden tab gets no screens. When it is shown, the window draws its last known screen at once, and the current one replaces it when it arrives. Normally that is the next frame or the one after. The screen of each tab is read once also while it is hidden, so that a tab that was never shown has one. A screen counts as current only when it was asked for after the tab was shown and nothing changed since.

The subscription can break while `rustermd` runs: it drops a subscriber that does not read for 2 s, for example on a Mac that slept. The window then subscribes again and marks all tabs. It takes `rustermd` for ended only when it said so, when it cannot be reached, or when another process answers at its socket.

### What a screen that is late does

| What | Behaviour |
|---|---|
| Selection | Its positions count from the oldest line, not from the top of the view, so a late screen does not move it. A new size and Clear drop the selection and the gesture at once, and again when their screen arrives: the lines are at other places by then, and ⌘C would copy other text. |
| Drag over the edge | The view scrolls later. When the new screen arrives, the selection is extended to the last place of the pointer, without scrolling again. |
| Copy | The text is asked for in the background, and the clipboard is set when it arrives. The copies of all tabs are numbered, and an older one that arrives later does not replace a newer one. The copy buttons (`! <cmd>`, a failed link, the resume notice, Hive) are numbered too. A copy in a text field of the window or in another app is not known here, so a late ⌘C can still replace it. |
| Paste after a copy that is late | The paste first asks whether a copy is late, and only then reads the clipboard. It types the text of that copy, in whatever tab it was pressed, also when that tab is hidden by then. What is typed after it waits behind it. When the copy fails, nothing is typed: the clipboard still has an older text. A copy of nothing leaves the clipboard as it is, and that is typed. |
| Paste, `tab send` | The writer reads the screen and the status right before it types, so the paste marks fit the program as it is then. |
| Word, line and link under the pointer | Read from the shown screen, which also holds the rows of a wrapped line outside the view. |
| Mouse reports | Encoded with the mode and the cell of the screen that the user sees. In a tab that was just shown a press, the wheel and a move of the pointer do nothing until its current screen is there: the program that wanted them may have ended, and they would be typed at the prompt. The lines of the wheel do not add up in this time. |
| A key after scrolling | The view goes back to the bottom also when the scrolled screen has not arrived yet. |
| Cursor and key modes | From the newest screen in the window. In a tab without a current screen the writer reads the modes before it sends the key. A program that has just changed a mode gets a key in the old form until its screen arrives, as today between two wakes. |
| `! <cmd>` buttons, `⌘+Click` on a command | The writer reads the screen right before it types, and types nothing when the command is gone from it or when there is no answer. A ⌘+Click compares with the screen of the release. A command that left the screen between the press and the release is typed as it was seen at the press, without its Enter ([terminal input](terminal-input-and-rendering.md)). |
| `⌘+Click` on a link or a file | Does nothing while the old screen of a tab that was just shown is in view. |
| Search | The answer already comes from another thread. The jump to a match becomes a request with a later answer, and an answer for an older query is dropped. |

## Keys (part 2, first pull request)

Each tab has one queue for everything that changes it: keys, pastes, mouse reports, text of control commands, size, scrolling, clearing, the acknowledgement, and the checked line of the resume guard. One writer sends them one after the other and waits for each answer. So the order is the order in which the window took them, across all these kinds.

- Two sizes in a row become the last one. Two scrolls in the same direction become their sum. Writes are never joined: Claude Code tells a paste from an Enter by the separate write.
- The queue holds at most `INPUT_LIMIT` (16 MB) of input, the limit of the terminal itself. More is refused, as today.
- The delays before an Enter are part of the queue, so a key typed in between cannot get in front of it.

This queue also corrects three faults that `main` has today:

| Fault | Test in `tests/window_input.rs` |
|---|---|
| A key is typed twice when the connection breaks after it arrived (`abbc`) | `a_connection_that_breaks_neither_loses_nor_repeats_a_key` |
| A key gets in front of the delayed Enter of a `tab send` | `a_key_does_not_get_in_front_of_an_enter_that_waits` |
| Each key stops the window for 4 s when `rustermd` takes 2 s for an answer | `keys_a_paste_a_size_and_scrolling_do_not_wait` |

**Nothing twice, nothing lost.** Today a write is sent again when its answer takes longer than 10 s, although the first one is still on its way. That types it twice. New rules for a write:

- No answer yet: go on waiting on the same connection. It is not sent again.
- The request could not be written completely: `rustermd` does not carry out a line without its end, so it is sent again on a new connection.
- The connection ended after the request: it is not known whether it arrived. `rustermd` counts the writes of a tab (`user_input_seq`). The writer asks for the count on a new connection. Unchanged: it is sent again. Higher by exactly this write: it arrived. Anything else is not known, because another client, an older window or `rustermd` itself may have written too.
- When it is not known whether it arrived, the write is not repeated and counts as failed. A key that is missing can be typed again; a command that ran twice cannot be taken back.
- After a write that failed, the input that waits behind it is dropped, whatever the reason was. Otherwise a command that lost a part would run with the Enter behind it. Sizes, scrolling and Clear stay. The same holds when the connection ends during a scroll, a size or a Clear.
- The questions for the screen and the status before a paste change nothing, so they are asked once more on a new connection.

**Input that is lost is written to the log**, one line for each loss, with the tab and about how many bytes, and never with the text: it can be a password. The same is said once when a tab starts to refuse input.

**The start of a shell** is asked for once too, or a second shell would run without a tab. When the connection ends before the answer, the shell is looked up in the list of `rustermd` by the id of its tab, and only when it is not there the request is sent once more. When there is no answer in time, it is not sent again: the caller hears of an error, or goes on waiting when it is not the thread of the window. The list is asked once and may take 2 s. In `src/sessions.rs` the start has three steps: `prepare_spawn` and `attach_spawned` belong to the thread of the window, and the request between them to any thread.

A tab that has no shell yet and is shown, or starts with the window, takes these steps on three threads (#217): the window prepares the request, a thread `tab-start` waits for `rustermd`, and the window attaches the answer to the tab with this tab id. It gives up only when the window ends. See [restart-window.md](restart-window.md).

Two rare cases are left:

- After the time limit of 10 s the list is asked once. A shell that `rustermd` starts later than that runs without a tab until the next window attaches it. When the tab was closed and opened again, or started again, meanwhile, there are two shells with one tab id, and the next window can take the late, unused one. So a caller that waits on a thread of its own does not give up while the window runs.
- A tab that was closed and opened again keeps its id. When there is no answer in time or the answer is lost, and the new shell was not started, the lookup can find the old one that is still ending.

**What the user sees while a write waits:** as today, the typed text does not appear, but the window goes on. When it has waited for more than a few seconds, Rusterm writes one line to its log. A hint in the window would need an approved design, so it is a separate issue and not part of 0.8.1.

**Closing a tab** with ⌘W keeps its shell for the undo time. The input that was not sent yet is dropped at once, also a copy that a paste waits for and the Enter of a long command, and it stays dropped when the tab is opened again. A write that was already sent cannot be taken back. **When the tab ends**, at the end of the undo time or at once with `--force`, the queue is emptied, a write that waits is given up, and the tab is closed in `rustermd`. **`rustermd` gone**: the queue fails, and further input is refused. A key does nothing then, and a control command answers `failed to write to terminal: …`, as today.

**A message of another tab** is one item too: a look at the input box, `Ctrl+S`, the message and the Enter, with nothing in between ([message-and-draft.md](message-and-draft.md)).

**The resume guard** compares the count of user input from before its check with the count when it is the turn of its line. The writer asks for the count, and types the line at once when it did not change. So each tab is asked on its own, right before its own line, however many tabs are resumed; keys that the window took earlier are sent first and stop the guard; and keys of another client stop it too. Without an answer nothing is typed. The window marks the tab as resuming only when it hears that the line was typed.

## Control commands (part 3)

A command has up to three steps. The window thread finds the tab and checks the rights, a worker asks `rustermd` or runs git, and the window thread applies the result. Commands that need no worker (`tab list`, `tab status`, `workspace list` and the like) answer from the mirror at once, with no request.

- Answers and errors keep their text.
- Commands of one connection stay in order, because its thread waits for each answer. Text for one tab is ordered by its queue.
- The third step looks the workspace and the tab up again by their ids, as they may have moved or closed in the meantime.
- **A caller that gave up**, after 15 s or because it ended: a command that has not begun is not carried out, and text that still waits in the queue is not typed. What has begun is finished. The error after 15 s says which of the two it is: "nothing was done" (for a text "nothing was typed") or "it may still be carried out". A caller has to keep its connection open until the answer.

There are two pull requests:

- **A: commands that need no third step.** `tab read`, `ws discover` and `tab send`. `tab send` answers when the text is written, also without Enter; before, it answered when the text was in the queue. When the text is lost on the way, the answer is the error `failed to write to terminal: ...`, and it says whether a part may have arrived.
- **B: commands that start a shell or make a worktree**, and the tab picker. They need the third step. Details follow.

### Commands that start a shell or make a worktree

`tab open`, `ws create`, `tab reopen`, the new shell after `tab close` closed the last tab of a workspace, and a command for a plain shell tab that has no shell.

1. **Window:** the checks, the profile, the workspace, and what `rustermd` is asked for (`prepare_spawn`).
2. **Worker:** the folders, git, the look for a tab that can be used again, and the start of the shell. It waits for `rustermd` as long as the window runs.
3. **Window:** the profile and the workspace by their ids, then the tab (`attach_spawned`). A line of `--cmd` goes into the queue of the tab, and the answer comes when it is written.

A tab with a Claude conversation and no shell is never given a plain shell, or its conversation would be lost. It starts only in the way that resumes it (#217). `tab open --reuse` does the same when no other tab there runs: it answers at once, with the tab id and without a number, and refuses `--cmd`. A command that needs a running tab is refused with `has not started`.

A workspace has an id for this. It is a number that is used once in a run. It is not saved, is another one after a restart, and never goes out over the control socket. The profile that is shown does not change between the steps.

| In the meantime | What happens |
|---|---|
| The workspace was moved or renamed | The tab goes to that workspace |
| The workspace or the profile was closed | The new shell is closed, and the answer is an error |
| The caller was told of the time-out | A shell that was not asked for is not started. One that has no tab yet is closed; nobody can have used it. A tab that is there stays. `tab close` leaves the tab open, and the tab of `tab reopen` is back in the list |
| The caller closed its connection | Everything is finished and the tab stays, so a script that sends and leaves gets its tab |
| Another call with `--reuse` opened the tab | The new shell is closed, and that tab is the answer |
| `rustermd` says why the shell does not start, such as a folder that is gone | `tab open` and `ws create` answer with the error and leave no tab. `tab reopen` opens the tab with its name and its conversation, and the tab says why; back in the list, it would hide the older ones. `tab close` closes the tab, and the new tab of the workspace says why |
| The connection is lost, or no thread can be started | The answer is an error. A tab that `tab reopen` took is back in its place in the list. `tab close` closes the tab all the same when only the new shell is missing |
| A dialog or a private sign-in opened | The tab opens without focus |

The error after 15 s says what is true then. As long as the third step has not begun, that step will not be done: no tab opens, and the error says so and names the worktree on which git still works. After that it says that the command may still be carried out. For `tab reopen` it says to look at `tab closed` first, because a second try during the first one takes the next older tab. Rusterm removes no worktree and no branch.

**git** runs with the guards of [`wt new`](new-work.md#branch-and-base) and has 60 s for all its calls in one command. The caller hears after 15 s that git still works. At the limit the process group gets SIGTERM and 3 s later SIGKILL. After SIGTERM git removes a worktree that it has not finished; only the branch stays, and the next call uses it. After SIGKILL a folder that is not complete can stay. git marks it (`locked` holds "initializing"), and a later call refuses it and names the folder. The same mark is there while git still works, so the error says both and names no command: an agent that reads it could remove a checkout that is being made. When no git works on it any more, `git worktree remove -f -f <folder>` removes it. git runs with `LANGUAGE=C`, because some builds translate the mark; `LC_ALL` stays, as the hooks of the user need its character set. Rusterm deletes only what git made in this call, and leaves that to git.

**One worktree at a time** is made in each repository, or a second call would find the folder of the first one half filled and start a shell in it. The lock is a `flock` on the common git folder, so it writes no file and holds between processes, also for `wt new`. A worktree that is there is taken without the lock, but not when it is less than two minutes old: its `post-checkout` hook can still run, and then the lock is held. The wait for it counts into the 60 s, and its error says that another worktree of this repository is being made. The descriptor is close-on-exec: a program that a hook leaves behind must not keep the lock. git that somebody runs by hand does not take it.

### The tab picker

It opens at once, with its text field and what the window knows: the last result for this workspace, or the folders of its tabs. A saved Claude tab that has not started counts as open there, and its entry shows that tab. A worker looks at the disk when a workspace is shown for the first time and each time the picker opens. An entry that is still there keeps its place, new ones come at the end, and one whose folder is gone leaves the list. The focus stays on its entry, and what was typed stays too. While the kind of the folder is not known, the text field is there; when the folder is no repository, it goes away. The path under the field comes from the result and not from the disk.

While a worktree is made, a second Enter does nothing. Escape closes the picker, git goes on, and no tab opens after that.

## New tabs by mouse and key (part 4, B2: a plan, no code yet)

This is what is left of #174 after B1. It builds on the state "starting" of [#217](restart-window.md#resume-a-tab-when-it-is-first-shown-217), so it comes after #254. Whether 0.8.1 waits for it is open.

### What still stops the window

These are the limits in the code, for a `rustermd` or a disk that does not answer, and not measured times. With a `rustermd` that answers at once none of them is noticed.

| What the user does | Request | Stops the window for at most | Without B2 the user notices |
|---|---|---|---|
| New tab (⌘T, `+`, with another sign-in), a tab picked in the tab picker | `spawn_session` | about 12 s: 10 s for the shell, 2 s for the list | Nothing moves in any tab; then the tab is there, or says why its shell did not start |
| Closing the last tab of a workspace with ⌘W | `spawn_session` | about 12 s | The same; the old tab stays in view meanwhile |
| New workspace, "Create" | `spawn_session` | about 12 s | The dialog hangs |
| ⌘⇧T when the shell of the tab has ended | `spawn_session` | about 12 s | As a new tab. A tab closed less than 60 s ago has its shell still and does not wait |
| Start again, Try again | `spawn_session` | about 12 s | As a new tab. After #254, Try again in a saved Claude tab does not wait |
| The end of a private sign-in tab that was the last one of its workspace | `spawn_session` | about 12 s | Rare |
| Telemetry panel: open and close (also with Esc), gate, debug, reset | `set_telemetry_open`, `set_gate`, `set_debug`, `reset_stats` | about 20 s for each press: 10 s, and once more on a new connection | The panel opens or closes late |
| Removing a profile | `pipeline` (`CheckIdle`) | 10 s; it is not sent again | The dialog hangs |
| `workspace list` and the other `workspace` commands that answer with a workspace | none; `workspace_kind` reads the folder | no limit, as long as the disk needs | The window hangs when a folder is on a disk that does not answer, such as a network drive |
| Workspace settings, while they are open | none; `worktree_preview` reads the folder each time the dialog is drawn | no limit | The same |

**Stop all does not belong here any more.** With `rustermd` it runs on a thread, and the dialog says that it can take up to 30 seconds. Only a window with shells of its own waits for them.

**The worst case for the keys** is not the wait. macOS keeps the keys that are typed meanwhile, and the window takes them after the new tab has the focus (from the code, not tried in the app). B2 must not be worse than that: when the tab appears at once, the keys have to be kept until its shell runs.

### Two steps

**B2a: the small ones.** Nothing new is seen.

- Telemetry: one background thread that sends in order. For open, gate and debug of one tab only the newest value counts; a reset is never left out and never moves before or behind another change.
- Removing a profile: a worker asks, and the window removes the profile in a third step. It looks at the profile again then: a tab can have been opened. A second press does nothing meanwhile.
- `kind` in the answers of the `workspace` commands is read by the worker of B1. The path in the workspace settings comes from the last look at the folder, as in the tab picker, and is missing until there is one.
- `workspace update` with a new folder looks at that folder in the window. It needs the third step of B1 and comes when both are in.

**B2b: the tabs.** The tab is there at once with `starting`, and `Sessions::start_off_thread` asks for its shell.

| Topic | Plan |
|---|---|
| What is shown | `Starting this tab…`, as #217 shows for a plain shell while it is asked for |
| Keys | A new tab, a plain shell and a tab that is started again keep them. A tab that resumes a conversation drops them, as approved for #217: a key before the resume line would stop the resume |
| How they are kept | In order with pastes, for each tab, and at most as much as the queue of a tab takes. They are made into bytes when the shell runs and not before: whether a paste needs brackets is known only then |
| Input method | The field that takes the keys must be the same one before and after the shell is there. Today its name has the session number, which a tab that starts does not have. Otherwise Chinese text that is being composed would be lost. This is the part with the most risk |
| Several ⌘T at once | One tab for each press, in that order. The keys belong to the tab that is in view when they are typed |
| ⌘W while it starts | The tab closes, its keys are dropped, and `close_unused` closes the shell when it arrives |
| The shell does not start | The tab says why, as today. The keys are dropped and are not typed after Try again |
| Closing the last tab | The new tab is there at once, starting |
| New workspace | The dialog closes at once, and the workspace has a tab that starts |
| ⌘⇧T | With a conversation as #217 does it, without one as a new tab |
| Commands | `tab list` says `starting`. `tab send` and `tab read` wait for the shell that is on its way and do not start a second one |
| Quit while it starts | The shell runs in `rustermd` with the id of its tab, and the next window attaches it. The keys are lost |

**Tests**, with a `rustermd` that takes 2 s: each row of the first table answers in less than 100 ms, and the window thread made no request. Keys, a paste and Enter right after ⌘T arrive once and in order, and in no other tab. Text is composed while the shell arrives. ⌘W, ⌘⇧T and Start again while it starts leave one shell for each tab. A held telemetry switch: the newest value arrives, and the reset is in its place.

### Size

| Step | Files | Size | Design step |
|---|---|---|---|
| B2a | `sessions.rs`, `lib.rs`, `profile_view.rs`, `dialog.rs` | Small. One pull request, independent of #254 | No |
| B2b | `start_on_show.rs`, `sessions.rs`, `lib.rs`, `view.rs`, `tab_input.rs` | Middle, smaller than #254 or B1, because the state and the start on a thread are there. The field for the keys is the unknown part, so it is tried first | To decide, see below |

### To decide by the user

1. **Does 0.8.1 wait for B2?** Proposal: no, unless the trial shows a hang at ⌘T. B1 and #254 remove the starts that came many at a time, from agents and at the start of the app. What is left is one wait for one press, and only when `rustermd` is late. B2a can go into 0.8.1 by itself.
2. **`Starting this tab…` for a new tab.** When the shell comes at once, the text would only flash. Proposal: an empty terminal for the first moments and the text after that. This is a change to the approved design, so it needs an artboard.

## Every call from the window thread to rustermd or git

| Call | Where it comes from | New way | Part |
|---|---|---|---|
| `snapshot` | wake, showing a tab, scrolling, resizing, search, `! <cmd>` buttons | mirror | 1 |
| `program_status` for exit, status, folder, branch, pid | wake, `tab list`, `tab status`, closing, parking, quit question, process list | mirror | 1 |
| `text_between` | copy | asked for in the background | 1 |
| `text_between` | double click, links | the shown screen, which has the rest of a wrapped line | 1 |
| `snapshot`, `program_status` when a tab is attached | start, new tab, reopen | the answer of the start or of the list has the state; the screen comes from the reader | 1 |
| `search` | Find | in the background already | – |
| `write_user`, `acknowledge_status` | keys, paste, mouse, buttons, resume | queue of the tab | 2 |
| `resize`, `scroll`, `scroll_to_bottom`, `scroll_to_match`, `clear_scrollback` | layout, wheel, Find, Clear | queue of the tab | 2 |
| `user_input_seq` | resume guard | mirror and queue | 2 |
| `close_session` | closing a tab, end of the undo time | queue of the tab, as its last item | 2 |
| `write_user` | `tab send`, `msg send` | queue, the answer is sent when it is written | 3 A |
| `write_user` | `tab open --cmd` | the same | 3 B |
| `tail_lines` | `tab read` | control worker | 3 A |
| `discover_workspace`, which only reads files | `ws discover` | control worker | 3 A |
| `ensure_worktree`, which runs git, and `discover_workspace` | `tab open --worktree`, tab picker | worker | 3 B |
| `spawn_session` | `tab open`, `ws create`, `tab reopen`, a command for a tab without a shell | control worker, then attached | 3 B |
| `spawn_session` | new tab, new workspace, reopening, starting again, a saved tab that is shown | worker; the tab appears at once in a state "starting" and keeps what is typed until its shell runs. Otherwise the keys right after ⌘T would go into the old tab | 4 |
| `save_layout`, `set_auto_nudge` | every change of tab, every change of the status of an agent | a background thread for each, only the newest value | 1 |
| `set_telemetry_open`, `set_gate`, `set_debug`, `reset_stats` | telemetry panel | a background thread, in order | 4 |
| `pipeline` (`CheckIdle`) | removing a profile | worker | 4 |
| `shutdown` | Stop all | in the background already; a window without `rustermd` ends its own shells itself | – |
| `hello`, `status`, `subscribe`, the first `save_layout` | start of the window | stay: before the first frame | – |
| `spawn_session` for saved tabs | start of the window, and a saved tab that is shown | a thread for each tab (#217) | – |

## The layout and the Auto-Ask switches

`rustermd` keeps the layout of the tabs for the next window. The window sends all of it with each change of tab and each change of the status of an agent, so with many agents this is the most frequent request. Each of the two has a place for one value that waits. A newer value takes the place of the one before, and the next is sent only after the answer for the last one, however long that takes. So an older value never replaces a newer one.

The switches also name the tabs that were closed with ⌘W and whose shell still runs, as off: nobody sees such a tab, so nothing may be typed into it. Without that, "off" for a tab that is closed right after it could be skipped, because the newest value no longer had the tab. A tab that is opened again gets its own switch back.

`rustermd` has the layout only in memory. A stop of `rustermd` therefore waits for no layout: the tabs come back from `workspaces.json`, which has a writer of its own.

## Frames without a visible change (#234)

A value that reaches the window costs a rebuild of the view and a frame, also when it changes nothing: Surface asks for the frame when the wake arrives, before a receiver has run. A frame can make the window's thread wait for the display, up to 33 ms at 30 Hz. So what changes nothing must not be sent to the window, and this is decided on the thread that has the answer, not on the window's thread.

| What arrives | When the window hears of it |
|---|---|
| The first answer for a tab | Always |
| The state of the shown tab | When the exit, the report, the folder, the branch or the process is another one than before |
| The state of a hidden tab | The same. But when only the title, the message, the progress or the number of subtasks of the report is another one, it waits, see below |
| The screen of the shown tab | When it differs from the last one |
| The first current screen of a tab that was just shown | Always: until then the wheel and the pointer do nothing |
| `rustermd` is gone, or is there again | Always; when it is there again, every tab is read again and tells the window |
| A state that was read for the resume guard | When it is another one, also when only the details of a hidden tab are |
| An answer of a search, a jump, Clear or a copy | Always; it has its own wake |

**Reports of a hidden tab.** Only the Inspector shows the title, the message, the progress and the subtasks of a report, and it shows the tab in view. Go to tab, the tab list, the sidebar, tooltips and Auto-Ask do not use them. A notice has the summary in its text, but it is made only when the state changes, and that wakes the window at once. So for a hidden tab they do not wake the window by themselves. The window takes them

- with the next value of any tab or of the system metrics,
- at once when the tab is shown,
- 5 s after the first of them at the latest, with one wake for all tabs,
- before it ends, so `workspaces.json` has the newest summary. After a crash the summary there can be up to 5 s older than before this change.

`tab list`, `tab status` and MCP read the newest state themselves and are never late. A view that will show one of these values for a hidden tab has to change this rule.

A redraw that is missing is worse than one too many. In doubt the window is woken.

A wake of a hidden tab also did other work, which must go on without it: the search for the Claude session of the tab is asked for by the reader thread, for every answer, also for one that wakes nobody.

**Measured** (`numbers` in `tests/window_redraws.rs`; each tab gets 19 lines in a second for 2 s; "same" are the frames that look exactly like the one before; the wakes of the system metrics are counted too):

| Tabs | Frames before | Same | Frames after | Same |
|---|---|---|---|---|
| Quiet window, 4 s | 2 | 0 | 2 | 0 |
| Shown tab, output (38 lines) | 39 | 0 | 39 | 0 |
| Shown tab, the same line each time (38 lines) | 39 | 15 | 39 | 15 |
| Shown tab, a line with a report of the progress (37 or 38 lines) | 59 | 35 | 38 | 14 |
| 8 hidden tabs, output | 4 | 3 | 1 | 0 |
| 8 hidden tabs, reports of the progress | 43 | 41 | 3 | 0 |
| Subscription broke, 9 tabs read again | 4 | 3 | 1 | 0 |

The same line each time still gives a frame: the text moves up by a line, and the positions of a selection and of the scrollback move with it. So the screen is another one, although it looks the same.

Plain output already cost one frame for the shown tab and nearly none for a hidden one: a terminal announces output once until its screen is read, and nobody reads the screen of a hidden tab. `rustermd` also announces a report only when it differs from the last one. What was left were reports: in the shown tab the report and the output of one line were announced apart, and in a hidden tab the progress, the title, the message and the number of subtasks change nothing that the window shows.

**Counting.** `src/redraws.rs` counts the frames and the values by their source, in a build with debug assertions. `RUSTERM_COUNT_REDRAWS=1` has such a build print the counts every 10 s. They hold no text of a terminal. Frames are counted where Surface starts to lay one out, so the count is right for the real window too. The test harness draws once for each wake; the real window draws once for all wakes in one frame time. So the numbers of a test are the most that the real window draws for these wakes. They do not show how long a frame waits for the display.

## Shutdown of the window

Closing the window does not stop `rustermd`. The input in the queues, the last layout and the end of tabs that were just closed are still sent, for at most one second in all. After that the window ends and the rest is lost; the last keys before a quit then get lost only when `rustermd` is late by more than that. The readers hold nothing that has to be saved.

## Tests

A stand-in passes each request on to a real `rustermd` in the test, and the test sets how long each kind of request is held. No test makes real load.

- Every request takes 2 s: a control question, a key and showing another tab each take less than 100 ms, and the window thread made no request.
- Many changes during one fetch: one more fetch, and the last screen is shown.
- Keys, pastes, a control command, a size and scrolling in one queue arrive in order.
- The connection ends before, during and after a write: each byte arrives once.
- A tab is closed while a write waits: the rest is not written, and nothing hangs. The same for a tab that is closed with ⌘W and opened again.
- A write of which nobody knows whether it arrived: what waits behind it is not typed.
- The layout is held: a change of tab does not wait, and the last layout arrives, also at a quit.
- The wheel and the pointer on the old screen of a program that ended type nothing.
- Output and a new size together: the last screen has the new size and the last output.
- The resume guard does not type when a key came first, from this window or from another client.
- A paste, a send and a button on a screen that is late or was never read; a copy in one tab and a paste in another; a subscription that broke (`tests/window_late.rs`).
- Control commands with late answers: `tab read`, `ws discover` and `tab send` do not stop the window, a text is "sent" only when it is written, and what a caller gave up is not carried out later (`tests/control_waits.rs`).
- Commands that start a shell, and the tab picker, with a `rustermd` and a git that take 2 s: the window goes on, and each row of the table above (`tests/control_starts.rs`). A hook that sleeps, one that leaves a program behind, and two worktrees with one name at once (`tests/worktree_guards.rs`).
- Find, Next and Clear with late answers; an answer for an older query is dropped.
- An equal answer, and a report of a hidden tab that the window does not show, give no frame; the newest one is there when the tab is shown, after 5 s and at a quit (`tests/window_redraws.rs`, `src/window_transport.rs`).
