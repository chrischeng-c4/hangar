# A hidden window stays awake while there is work

Design for #318. Code: `src/awake.rs`.

## The problem

macOS holds an app back when another app is in front and nobody sees its window (App Nap). The priority of all its threads falls from 46 and 31 to 4, its timers come about 100 ms late and its reads are slowed down. On a Mac with free processors this is hardly noticed. On a busy one the app hardly runs at all: in a trial a piece of work of 60 ms took 14 s, and Rusterm answered no command for minutes.

`rustermd` is not an app, so macOS does not hold it back and the programs in the tabs go on. But every `rusterm` command, the MCP tools, notifications and held messages go through the window.

## What Rusterm does

It tells macOS that it is at work (`NSProcessInfo.beginActivityWithOptions`), and takes that back when it is not.

**The activity is held while**

- a program in a tab says that it works: the tab has the status Running, its shell runs, and `rustermd` can be reached. Tabs of every profile count, shown or not; or
- a control command is in work, from the moment its request is read until its caller has the answer and the window is done with it; or
- a text waits for a Claude that is still starting: `tab send` has its answer long before the text is typed;
- **and for 60 s after the last of these**, because commands come in groups.

**It is not held** for idle shells, for an agent that waits for the user, or for a tab that has not started. A window with only idle tabs saves energy as before.

It does not matter whether the window is seen: an app in front is not held back anyway, and the activity gives it nothing more.

The activity makes the threads quick again, also those that work for nobody. What a hidden window leaves out is in [window-and-rustermd](window-and-rustermd.md#a-window-that-nobody-sees-329).

## When macOS is wrong about a hidden window

While nobody sees the window it reads the screen of its tab in view once in a second. That goes by what macOS says, and a message can be late, wrong or lost: just after a start, with a change of the Space, in full screen, or when the display wakes up. In doubt the window counts as seen:

- **No message at all:** the window counts as seen from its start, and nothing is slower than before.
- **"Seen" never comes:** the window asks macOS again when it becomes the app in front. A key or the wheel in the terminal ends the wait too, and so does a click in a program that takes the mouse, whatever macOS says, until macOS says again that nobody sees the window.
- **Until then** the tab in view is slow, not stopped: its screen is at most about one second old. Commands, its state and notices do not wait for that. A paste, a click that only selects text and a Run button do not end the wait.
- **The wheel or a click can act on that old screen**, because it counts as current while nobody sees the window. When a program that takes the mouse has just ended, its mouse input can reach the shell. In a window that is seen again this cannot happen: its screen does not count as current until it is read.
- **"Not seen" never comes:** the window works for nobody, as before #329.

Any part of any window of the app counts, also a dialog. macOS counts them all together.

## The options

`NSActivityUserInitiatedAllowingIdleSystemSleep` together with `NSActivityLatencyCritical`. Measured on macOS 27.2, hidden window, busy Mac:

| Options | Priority (window / other threads) | Timer of 17 ms is late by |
|---|---|---|
| no activity | 4 / 4 | 98 ms |
| `UserInitiatedAllowingIdleSystemSleep` | 20 / 20 | 68 ms |
| `LatencyCritical` alone, or `Background` | 4 / 4 | 98 ms |
| both, as Rusterm uses it | 46 / 31, the normal values | 1 ms |

The header of the SDK keeps `LatencyCritical` for few apps. Without it macOS still slows down the processor time, the timers and the disk.

**The Mac and the display still go to sleep by themselves.** The options that prevent it (`IdleSystemSleepDisabled`, `IdleDisplaySleepDisabled`) are not in the set. A test checks these two bits.

## Why not always

The same work took about six times the energy at the normal priority in the trial. Rusterm has timers that run also when nothing happens. On a laptop with 50 idle tabs nobody would gain anything from that.

## Threads

`beginActivityWithOptions` waits for an answer of macOS: a few milliseconds, but 1.3 s was measured in an app that was held back. So **only the thread `awake` calls it**. The window and the control threads leave a note and go on. Notes are values, not a queue: when a program starts and stops while macOS is late, only the last state counts.

While a program works, this thread looks every 5 s whether `rustermd` is still there. Nothing wakes the window when `rustermd` goes away, and the tabs would keep the status Running. With only idle tabs it sleeps without a timer.

When the window closes, the thread ends the activity. macOS ends it too when the process ends.

## Limits

- A program that does not report its state ([Program Status Protocol](https://www.superlogical.com/rex/docs/build/program-status)), such as a build in a plain shell, looks like an idle one and does not hold the activity. Its `rusterm` commands do.
- The first command after a long quiet time finds a window that is held back. Taking the connection, reading the request and telling macOS all still run at the low priority. The whole of it was not measured, only the last step, once: 1.3 s. On a busy Mac the first command can take several seconds. One that timed out can still be carried out later, so look before you repeat it.
- The same holds for a program that begins to work by itself after a long quiet time, for example after an automatic nudge: the window hears of it late, and is quick from then on.
- An interactive command (`tty.run`) and the tab of a sign-in hold the activity only while they start. They have the status Running for as long as they are there, and can wait for the user for hours.
- A program that dies while it says that it works keeps its status when its shell does not mark its prompts (OSC 133). Until the tab gets another report or is closed, it holds the activity.
- A text for a program that takes no input is in work until it is written, also after its caller has given up: `tab send`, `msg send`, and a text that waited for a Claude and is being typed. There is no time limit. Closing the tab always ends it. A text that waits for its turn is dropped at once. One that is already on its way to `rustermd` is given up when the tab cannot be reopened any more, about 60 s after it was closed.
- When `rustermd` has ended and another one has taken its place, programs do not hold the activity in this window any more, because its tabs belong to the old one. Commands still do. A new window is as usual.
- `--sample`, `--smoke`, the window of a move and the one that says that a restart failed do not hold it.

## How to look at it

`ps -M -p <pid>` shows the priority of each thread in the column PRI. RunningBoard logs each change (`Set AppNap state`); `active:N` and `timer:Tier0` mean that the app is not held back:

```
log show --last 10m --predicate 'process == "runningboardd" AND eventMessage CONTAINS "Set AppNap state"'
```

## Tests

`src/awake_tests.rs` (when it begins and ends, with a stand-in) and `tests/awake.rs` (a whole window with a real `rustermd`). A test cannot show App Nap itself: a test program is not an app for macOS.
