# The window never waits for rustermd

Design for #174, steps 1 and 2. It is written before the code; each part below says which pull request brings it. The part about GPU buffers is chrischeng-c4/surface#583 and not in here.

## The problem

One thread draws the window and takes the keys, the pointer and the control commands. Up to 0.8.0 this thread also asks `rustermd`, and waits for each answer:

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
| Tab writer | 1 for each tab with work, ends when its queue is empty | Sends the queue of one tab in order |
| Control worker | 1 for each command that has to wait | `tab read`, `tab send`, `tab open` and so on |

Two screen readers, so that the tab the user switches to is fetched also while the answer for the tab before is late. A tab has at most one fetch on its way.

**Who owns a connection.** `DaemonClient` keeps a small pool. A request takes an idle connection or opens one, uses it alone, and puts it back after a complete answer. So two threads never wait for each other's answer. After an error or a timeout a connection is closed and never used again: a late answer on it could be taken for the answer to the next question. At most four idle connections are kept. An idle tab costs no thread and no connection. One pair of threads and connections for each tab was rejected: a window with 137 tabs would need more files than the 256 that macOS gives an app ([open-files](open-files.md)).

`rustermd` serves each connection on a thread of its own and does not change. The fix works with a `rustermd` that already runs, so no tab has to stop for it. The protocol stays as it is.

## Screens (first pull request)

`WindowTransport` is the `SessionTransport` of a tab in the window. It holds the **mirror** of the tab: the newest screen, the exit, the reported status, the folder, the branch and the process id. `snapshot()` and `program_status()` return the mirror at once.

1. `rustermd` says that a tab changed. The subscription marks the tab.
2. A reader clears the mark, fetches, puts the result in the mirror and wakes the window.
3. A mark that is set while the fetch is on its way starts another fetch after it.

The mark is one flag, so there is no queue of screens. Screens in between are skipped. The last one is not: the flag is cleared before the question is asked, so a later change always sets it again. A fetch that times out sets the mark again. When `rustermd` is gone, the fetch stops, the last screen stays, and the window keeps the Claude ids of its tabs, as today.

Resizing, scrolling and clearing do not make `rustermd` send a wake. The thread that sent such a request marks the tab after the answer.

A hidden tab gets no screens. When it is shown, the window draws its last known screen at once, and the current one replaces it when it arrives. Normally that is the next frame or the one after. A tab that was never shown starts empty.

### What a screen that is late does

| What | Behaviour |
|---|---|
| Selection | Its positions count from the oldest line, not from the top of the view, so a late screen does not move it. A screen of another size drops the selection and the gesture. Today this happens in `fit`, before the new size is there. |
| Drag over the edge | The view scrolls later. When the new screen arrives, the selection is extended to the last place of the pointer, without scrolling again. |
| Copy | The text is asked for in the background, and the clipboard is set when it arrives. A paste that comes in between waits for it. |
| Word, line and link under the pointer | Read from the shown screen, which also holds the rows of a wrapped line outside the view. |
| Mouse reports | Encoded with the mode and the cell of the screen that the user sees. |
| Cursor, bracketed paste, key modes | From the newest screen in the window. A program that has just changed a mode gets a key in the old form until its screen arrives. This is so today between two wakes; a late `rustermd` makes the time longer. |
| `! <cmd>` buttons | Run only what is still on the newest screen in the window. |
| A tab that was hidden and printed since | Its old screen is shown until the current one arrives. Until then a press on a `! <cmd>` button and a `⌘+Click` do nothing, because the text may be gone. |
| Search | The answer already comes from another thread. The jump to a match becomes a request with a later answer, and an answer for an older query is dropped. |

## Keys (second pull request)

Each tab has one queue for everything that changes it: keys, pastes, mouse reports, text of control commands, size, scrolling, clearing, the acknowledgement, and the checked line of the resume guard. One writer sends them one after the other and waits for each answer. So the order is the order in which the window took them, across all these kinds.

- Two sizes in a row become the last one. Two scrolls in the same direction become their sum. Writes are never joined: Claude Code tells a paste from an Enter by the separate write.
- The queue holds at most `INPUT_LIMIT` (16 MB) of input, the limit of the terminal itself. More is refused, as today.
- The delays before an Enter are part of the queue, so a key typed in between cannot get in front of it.

**Nothing twice, nothing lost.** Today a write is sent again when its answer takes longer than 10 s, although the first one is still on its way. That types it twice. New rules for a write:

- No answer yet: go on waiting on the same connection. It is not sent again.
- The request could not be written completely: `rustermd` does not carry out a line without its end, so it is sent again on a new connection.
- The connection ended after the request: it is not known whether it arrived. `rustermd` counts the writes of a tab (`user_input_seq`). The writer asks for the count on a new connection. Unchanged: it is sent again. Higher by exactly this write: it arrived. Anything else is not known, because another client, an older window or `rustermd` itself may have written too.
- When it is not known whether it arrived, the write is not repeated and counts as failed. A key that is missing can be typed again; a command that ran twice cannot be taken back.

**What the user sees while a write waits:** as today, the typed text does not appear, but the window goes on. When it has waited for more than a few seconds, Rusterm writes one line to its log. A hint in the window would need an approved design, so it is a separate issue and not part of 0.8.1.

**Closing a tab** removes what is still in its queue, ends a write that waits, and then closes the tab in `rustermd`. **`rustermd` gone**: the queue fails, and further input is refused. A key does nothing then, and a control command answers `failed to write to terminal: …`, as today.

**The resume guard** asks `rustermd` for this count on a worker right before it types, so it also sees keys of another client that no read has brought yet. Without an answer it does not type. If the window was busy and the answer is older than 250 ms, it asks again. It compares the count of user input before and after its check, and types only when it did not change. In the window this count includes the keys that are in the queue, so a key that `rustermd` has not confirmed yet also stops the guard. The line that the guard types at an empty prompt goes through the same queue, behind those keys.

## Control commands (third pull request)

A command has up to three steps. The window thread finds the tab and checks the rights, a worker asks `rustermd` or runs git, and the window thread applies the result. Commands that need no worker (`tab list`, `tab status`, `workspace list` and the like) answer from the mirror at once, with no request.

- Answers and errors keep their text.
- Commands of one connection stay in order, because its thread waits for each answer. Text for one tab is ordered by its queue.
- The third step looks the workspace and the tab up again by their ids, as they may have moved or closed in the meantime.
- **A caller that gave up** after 15 s: input that is still in the queue is taken out and never typed. Input that was already sent cannot be taken back, and the error then says that it may still arrive.

## Every call from the window thread to rustermd or git

| Call | Where it comes from | New way | PR |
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
| `write_user` | `tab send`, `msg send`, `tab open --cmd` | queue, the answer is sent when it is written | 3 |
| `tail_lines` | `tab read` | control worker | 3 |
| `ensure_worktree`, `discover_workspace` | `tab open --worktree`, `ws discover`, tab picker | worker | 3 |
| `spawn_session` | `tab open`, `ws create`, `tab reopen`, a command for a tab without a shell | control worker, then attached | 3 |
| `spawn_session` | new tab, new workspace, reopening, starting again, a saved tab that is shown | worker; the tab appears when its shell runs | 4 |
| `save_layout`, `set_auto_nudge` | every change of the tabs | one background thread, only the newest value | 4 |
| `set_telemetry_open`, `set_gate`, `set_debug`, `reset_stats` | telemetry panel | the same thread, in order | 4 |
| `pipeline` (`CheckIdle`) | removing a profile | worker | 4 |
| `shutdown` | Stop all | worker | 4 |
| `hello`, `status`, `subscribe`, the first `save_layout` | start of the window | stay: before the first frame | – |
| `spawn_session` for saved tabs | start of the window | stays: before the first frame. #217 changes it. | – |

## Shutdown of the window

Closing the window does not stop `rustermd`. What is in the queues is still written, for at most one second. After that the window ends and the rest is lost; the last keys before a quit then get lost only when `rustermd` is late by more than that. The readers hold nothing that has to be saved.

## Tests

A stand-in passes each request on to a real `rustermd` in the test, and the test sets how long each kind of request is held. No test makes real load.

- Every request takes 2 s: a control question, a key and showing another tab each take less than 100 ms, and the window thread made no request.
- Many changes during one fetch: one more fetch, and the last screen is shown.
- Keys, pastes, a control command, a size and scrolling in one queue arrive in order.
- The connection ends before, during and after a write: each byte arrives once.
- A tab is closed while a write waits: the rest is not written, and nothing hangs.
- Output and a new size together: the last screen has the new size and the last output.
- The resume guard does not type when a key is still in the queue.
- Find, Next and Clear with late answers; an answer for an older query is dropped.
