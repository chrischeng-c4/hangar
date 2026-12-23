# A message to a tab leaves the draft alone

Issue [#238](https://github.com/chrischeng-c4/rusterm/issues/238). `msg send` and `tab send` type into the terminal of another tab. Before this change they typed at once, so a half written draft in the input box of Claude Code was sent together with the message. Now Rusterm looks at the box first, puts a draft aside, sends the message, and sees that the draft is back. When it is not sure, it does not type and says why.

## Rules

| What the tab shows | What Rusterm does |
|---|---|
| Claude Code, empty box | Types the message, without `Ctrl+S` |
| Claude Code, a draft and nothing stashed | `Ctrl+S`, the message, Enter. Claude Code brings the draft back by itself |
| Claude Code, a draft and a stash | Does not type: there is one place for a stash, and the older one would be lost |
| Claude Code, a question that waits (permission, choice, trust of a folder), a menu, `Ctrl+R` | Does not type |
| Claude Code, shell mode with nothing after the `!` | Does not type: the message would run as a command |
| Another program that reports its state (Codex, Antigravity) | Types as before when it does not wait for an answer, and the last key that went through this window was Enter or there was none. Otherwise it does not type |
| A program that reports nothing, such as a shell | Types as before. A half written command line is not protected |

The report of a program can stay after the program has ended. So when there is no box, or for another agent, Rusterm asks `rustermd` whether the shell shows an empty prompt. If it does, the tab is a shell.

These rules hold for `msg send`, for `tab send` with a text and Enter, and for the MCP tools of both. `tab send --no-enter` and `tab send` with an empty text type exactly what they are told, on purpose.

**Auto-Ask** runs in `rustermd` and not in the queue of the window. It types only into an empty box and never presses `Ctrl+S`: with a draft in the box the user is writing already. It works like this only after `rustermd` was updated.

## How the box is read

The screen is the only sign. `src/input_box.rs` reads the cells with their colours and attributes, not only the text. What it relies on was looked at in Claude Code 2.1.357 on 2026-12-23, at 100, 50, 30 and 24 columns.

- **The box.** Its lower edge is the lowest row that is `─` over the full width. Its upper edge is the next row above that ends with `─` in the same colour; it can carry the name of the session (`──── name ─`) or `↑ 14 more` for a tall draft. The first row between them starts with `❯`, or with `!` in shell mode. Only a draft that is taller than the box has neither. The cursor is in the box. When any of this is missing, there is no box.
- **Empty.** Everything after the sign is blank or dim, and the cursor is right behind the sign. The placeholder (`Try "…"`) is dim, a draft is not.
- **Draft.** Everything else in a box: text, several lines, `[Pasted text #1 +11 lines]`, a shell command, an open `/` menu, or only blanks.
- **Stash.** The row above the box ends with `draft stashed`. Claude Code shortens the other hints in a narrow window and keeps this one whole, down to 24 columns. A box in the top row of the window has no row above it, so it counts as not readable.

The box looks the same while Claude works. With vim mode in normal mode it looks as without vim mode, and typed letters would be commands there. A bracketed paste is inserted as text in both modes, and a pasted `/help` or `!ls` still works as a command. So a message to Claude Code is always pasted.

## The steps

They are one item in the queue of the tab ([window-and-rustermd.md](window-and-rustermd.md)). Keys that the user types meanwhile stay behind it, in their order.

1. Look. With a draft: `Ctrl+S`, then look until the box is empty and the stash is there. If it is not, `Ctrl+S` may be bound to something else, and nothing more is typed.
2. Paste the message, then look until the box shows it: as text, or as `[Pasted text #2 +4 lines]` for a long one. The box was empty and the user's keys wait, so an older paste cannot be taken for the message. Then ask for the count of the writes; when another client typed too, stop. Then Enter.
3. Look until the message has left the box, and the draft is back. When the box is empty and the stash is still there, press `Ctrl+S` once and look again.

Each look has a limit of 1.5 s, the one for the draft that comes back 1 s. In the measurement each step took less than 50 ms, and a whole message 0.12 to 0.16 s.

**After a stop** Rusterm never deletes text and never presses `Ctrl+S` while the box may still receive the message: that could stash the message and lose the draft. The draft stays stashed, and the answer says so. The user gets it back with `Ctrl+S` in an empty box.

## Waiting, and the answer

When a rule says "does not type" and the state can change by itself, the item leaves the queue, so the user can finish the draft or answer the question. Rusterm looks again every 250 ms for 8 s. The wait is on a thread of its own: neither the window nor other commands wait for it. It is so short because a command has 15 s in all. `--when-idle` still changes nothing (#34).

The sender gets one of two answers when it is over:

- **Sent.** The message was in the box, and left it after the Enter. `draft` says what became of a draft: `restored`, `stashed` when it did not come back, or `unknown` when a menu or a question covers the box.
- **Not sent**, with the reason. `tab send` answers with an error, `msg send` with the status `failed` for this tab. `@all` works on all tabs at once and gives one result for each.

A sender that goes away before the first key of its message was typed takes the message with it. Once Rusterm has begun, it finishes the item.

A tab whose program reports nothing gets its text as before, and the answer comes when the text is in the queue.

| Reason | Tried again for 8 s |
|---|---|
| Claude Code waits for an answer of the user | yes |
| The input box has a draft, and another one is stashed | yes |
| The input box is in shell mode | yes |
| The input box cannot be read | yes |
| The program waits for an answer of the user | yes |
| A line may be half written in this program | yes |
| `Ctrl+S` did not put the draft aside | no |
| The message did not appear in the input box; Enter was not pressed | no |
| Something else typed into the tab; Enter was not pressed | no |
| The message is still in the input box after Enter | no |
| The program has ended, or the tab was closed | no |
| `rustermd` did not answer; it is not known what was typed | no |

## Limits

- Claude Code can change how its box looks. Then the box cannot be read, nothing is typed, and the sender is told. The tests use a stand-in and do not notice such a change.
- A question that appears between the last look and the Enter gets the Enter. That is some milliseconds. Keys of the user have the same risk.
- For Codex and Antigravity Rusterm knows only the keys that went through this window. After a restart of the window it does not know of an older half written line.
- The permission question itself was not looked at for this change. It is recognised by the state that Claude Code reports, and by the missing box; the `/model` choice was looked at and has no box and no cursor.
- A shell that does not mark its prompt (OSC 133) cannot be told from Claude Code that has ended with a result nobody has looked at. The message is not sent then, until the user has looked at the tab and the shell shows a new prompt.
- When a message stays in the box unsent, the keys that the user typed meanwhile are put behind it. They are not dropped.
- Two messages that wait for the same tab at the same time can arrive in either order.

## Tests

`src/input_box.rs` tests the reading with screens like those of the measurement. `src/deliver.rs` tests the steps against a model of the box, with each way to stop. `tests/message_draft.rs` uses the real window, control socket and `rustermd` with a stand-in for Claude Code.

On 2026-12-23 the code was also tried once by hand on the real Claude Code 2.1.357, in a test process and with an API address where nothing listens, so nothing left the Mac. Three messages in a row (short, 7 lines, 350 letters) went out alone and the draft came back each time: at 100 columns, at 40 columns with a session name and three lines of draft, and in normal mode of vim, idle and while Claude worked. With a draft and a stash nothing was typed. This try is not a part of the test suite.
