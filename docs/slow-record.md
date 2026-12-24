# The record of slow moments

Rusterm writes one line when the window, a key or a picture was late (#296). It is always on, because a stall that comes now and then cannot be caught from outside: a request over the control socket sees only the window's thread, and a sample sees only its own few seconds.

## Where it is and how to read it

`slow.jsonl` in the data folder of the channel, next to `workspaces.json` (`~/Library/Application Support/rusterm/` or `rusterm-preview/`). One JSON object in each line, the newest last. At 256 KB the file becomes `slow.1.jsonl`, which replaces the one before it, so the two never take more than 512 KB. Only the user can read them. Both can be deleted at any time.

```sh
tail -f ~/Library/Application\ Support/rusterm/slow.jsonl
```

```json
{"at":"2026-12-24T16:20:57.123+08:00","stage":"turn","ms":312,"cpu":295,"waited":0,"ready":17,"looks":14,"load":74.2,"parts":{"control tab.list":250,"view":40},"rest":22}
{"at":"2026-12-24T16:20:58.004+08:00","stage":"key to rustermd","ms":420,"load":74.2,"tab":12,"before":3,"queue":0,"rustermd":417}
{"at":"2026-12-24T16:20:58.301+08:00","stage":"key to picture","ms":717,"load":74.2,"tab":12,"before":3,"queue":0,"rustermd":417,"program":20,"reader":260,"window":17}
{"at":"2026-12-24T16:21:10.950+08:00","stage":"tab to picture","ms":180,"load":70.9,"tab":7,"reader":165,"window":15}
{"at":"2026-12-24T16:22:03.400+08:00","stage":"frame waits","ms":1000,"load":71.3,"gpu":12,"drawable":981,"drawable_call":975,"configure":0,"draw":0,"rest":7,"skipped":3,"configured":0}
{"at":"2026-12-24T16:22:03.912+08:00","stage":"frame","ms":1512,"load":71.3,"gpu":12,"drawable":1489,"drawable_call":1483,"configure":0,"draw":4,"rest":7,"skipped":4,"configured":0}
```

`at` is when the late thing ended, `ms` how long it took, and the other times are parts of `ms`. `load` is the load of the last minute when the line was written. `tab` is the number that `rusterm tab list` shows. `lost` is there when lines before this one were dropped, and says how many.

**`turn`**: the window's thread was busy, from the moment when macOS woke it until it waited again. Nothing else happens in the window meanwhile. `cpu` is how long the thread really ran in that time. Near `ms`, it had much to do, and `parts` says what. Far below `ms`, it did not run. Then a part with much time is only where the thread stood, and these say why:

| Name | What it is |
| --- | --- |
| `waited` | The thread waited: for a lock, a file, another program or an answer of macOS. |
| `ready` | It could have gone on, but macOS gave the processor to others. This is what is left of `ms` without `cpu` and `waited`. |
| `looks` | How often another thread looked in that turn. |

`waited` is about right and not exact: every 20 ms another thread looks whether the thread of the window waits, and what it sees counts for the time since its last look. It looks for the first time when the turn is 20 ms old. When `looks` is much lower than `ms` divided by 25, that other thread did not get the processor either. Then `waited` and `ready` are rough, and the Mac was too busy. Without any look the three are not there.

`parts` has up to four names with the most time, each without the parts inside it, and in the same time as `ms`:

| Name | What it is |
| --- | --- |
| `control <method>` | A command over the control socket. A method that Rusterm does not know is `control other`. |
| `tab news` | Output, a report or another state of a tab. |
| `answer`, `start of a tab`, `back from a thread` | Results of work that ran on another thread. |
| `metrics`, `telemetry`, `hive`, `pull request` | News of these parts of the window. |
| `save`, `layout for rustermd` | The look whether something has to be kept. The writing is on other threads. |
| `key` | What a key or a typed text does in the terminal. |
| `view` | The build of the view. |
| `lock` | The wait for a lock that another thread held. Only the locks between the window, the readers and the queue of a tab, and that of this record, have it. A wait for any other lock is in the part around it, or in `rest`. |
| `rest` | Everything else: layout, drawing and handing over the frame in Surface, macOS itself, and what has no name here yet. |

**`key to rustermd`**: from a key to the answer of `rustermd` that its bytes are written. `before` is the time from the key press, as macOS stamped it, until the terminal got the key. More than 10 s is not believed and counts as 0: AppKit can still hand out an old event. `queue` is the wait for what was typed before, `rustermd` the time until the thread of the queue heard the answer.

**`key to picture`**: from a key to the first build of the view with another screen, asked for after everything before the key was done. `program` is the time until the program printed something, `reader` until the new screen was read from `rustermd`, `window` until the view was built with it. When the picture was there before the answer was heard, the picture counts, and `rustermd` ends when the program printed. A key that `rustermd` took late has both lines, unless the program printed something else meanwhile. A large `program` means that the program in the tab was slow, not Rusterm.

**`tab to picture`**: from the change to a tab until the view was built with its current screen.

**`frame`**: from the start of the first redraw that the picture on the screen did not have yet until the new frame was handed to macOS. Surface measures it (`HostConfig::with_late_frames`, chrischeng-c4/surface#614), Rusterm only writes it down.

**`frame waits`**: a frame that is still not handed over 1 s after it was wanted. The line comes at once when the window's thread is free. While that thread is busy or blocked, there is a `turn` line and at the end a `frame` line, and none of this stage. When the frame comes in the end, a `frame` line follows with the whole time. When the window is hidden, covered or closed before, no second line comes.

| Name | What it is |
| --- | --- |
| `gpu` | The frame was held because the GPU had not finished the ones before it. Surface looks every 4 ms, but not while the window's thread is busy, so that time can be in it. |
| `drawable` | A request for a buffer to draw into had no answer. The display, the GPU or the system can hold the buffers, or the thread that asks did not get the processor. |
| `drawable_call` | The part of `drawable` inside the call to macOS. What `drawable` has more is the time until the thread of Surface that asks (`surface-acquire`) began. That is a missing processor, not the display. When both are about the same, it is open which of the two it was. |
| `configure` | The surface was set up again for a new size, or because it was lost or out of date. |
| `draw` | Drawing, handing the work to the GPU and handing over the frame, on the window's thread. It is 0 while the frame is not there. It is not the time in which the GPU draws. |
| `rest` | None of these: layout, a window's thread that was busy or without the processor between two redraws, and the time until it took a buffer that was there. |
| `skipped` | A count: how many redraws had the layout only, because the GPU or a buffer was missing. |
| `configured` | A count: how often the surface was set up again. |

The times can overlap, for example `gpu` and `drawable` when the size changes. Then their sum is more than `ms`, and `rest` is 0.

A thread that does not get the processor makes each of these times longer. So a high `load` beside a large `gpu` or `drawable` leaves open whether they were slow or the processor was missing. `drawable` without `drawable_call`, and `ready` in a `turn` line at the same time, say more. A turn that is late before the redraw starts is not in the frame, and only the `turn` line has it.

## What it cannot say

- When the picture was visible. Both `picture` stages end when the view is built, and `frame` ends when the frame is handed to macOS. The time from there to the light on the screen is not known.
- What an action outside the terminal does, such as a click on a tab or a shortcut, has no name of its own yet. It is in `rest`, apart from the parts inside it.
- For a key, the picture is the first new screen after it. A program that prints all the time gives one at once, whether or not it is the echo.
- A key after which the program prints nothing for 2 s has no `key to picture` line. That is a password, or a program that ignores the key. Output that does not change the screen does not count. When the tab is scrolled or gets another size before the program has printed, the key is dropped, because the next screen says nothing about it.
- While one key of a tab is measured, the next ones are not. The wheel, the pointer and pasted text are not measured.
- Keys and tabs are measured only in tabs of `rustermd`, which is what the app uses. A key into a tab whose screen is not current yet is not measured, and neither is one that the tab does not take.
- A time while the Mac slept does not count: the clock stands still. Nothing is written for a moment in which nobody could see the window: hidden, minimized, fully covered, on another Space, with the screen locked or the display asleep. macOS slows such an app down. Measurements that were open then are dropped, and so is what began in the first 2 s after the screen was unlocked.

## What is never in it

Only numbers and names from a fixed list in the code. No text or title of a tab, no key, no path, no conversation id, no name of a workspace. The type of a line has no place for a text that is made at run time.

## How it works

`src/slow_record.rs` has all of it. The limit is 100 ms for each stage.

- **A turn** is measured by an observer of the run loop (`CFRunLoopObserver`), so it also covers what Surface and macOS do, without a hook in them. It starts after the wait and ends before the next one, behind the observer of winit, which draws there. winit registers its own observer when the event loop is made, before the window, and equal ones run in the order in which they were registered. The end of one run of the loop is not the end of a turn: AppKit handles an event after it. A dialog of macOS runs a loop inside the turn. Each of its turns counts for itself, and what began before it counts only from there.
- **Waited or ready** is seen by a thread of its own (`src/slow_looks.rs`), because a thread cannot say afterwards why it did not run. It asks macOS (`thread_info`), which takes about 4 µs and does not stop the window's thread. The two share only a few numbers and no lock, so the window never waits for it. It has the highest class for its work (`QOS_CLASS_USER_INTERACTIVE`), or it would miss just the moments when the Mac is busy. It wakes every 20 ms while the window has turns, asks only when a turn is 20 ms old, and sleeps when there was no turn for a second.
- **Parts** are guards on the stack (`part("view")`). On a thread without a turn they do nothing. The lock of the readers is tried first, so a free one costs nothing more.
- **Keys and tabs** have one small record in the mirror of each tab. The window, the queue and the reader each write their time into it. A key is found again by counting: the queue carries out its changes in order, so the key is done when as many changes are done as were put in up to it.
- **Writing** is on a thread of its own behind a queue of 64 lines. When it is full, lines are dropped and counted. So a disk that does not answer costs lines and never time of the window.
- **Frames** come from Surface on the window's thread, after a redraw or before the loop waits. The values go into the same queue as the other lines. The record of the thread is looked up then, so the host can be set up before the window has a file, and a window without a file writes nothing. Surface leaves out frames of a window that was hidden or covered at any time since the frame was wanted. After a sleep of the Mac it measures again from the first look on, so a picture that still stands then has a line with the time since then.
- **Hidden** is read at the end of each turn (`NSApplication.occlusionState`). A change of it wakes the loop, so the value is current.
- **Locked** is asked by the thread that writes (`CGSessionCopyCurrentDictionary`, `CGDisplayIsAsleep`), because the answer can take some milliseconds. It asks for each line. It also asks once a second while the window's thread has turns, so that a moment that began behind a locked screen and ended after it is known. A line that began up to 2 s after the last moment in which the screen was found locked is dropped. Without turns nothing is asked and the thread sleeps.

## Tests

`tests/slow_record.rs` holds up each stage with a stand-in and looks for its line: `rustermd` that answers late to a key or for a screen, a program that prints late, a window that is not served, a command that takes long. It also checks that a key without an echo gives no line, and that no text gets in. The unit tests in `src/slow_record.rs` cover the run loop, the parts, a turn that waits, one that runs and one that is ready, a turn in time, the hidden window, the locked screen, answers and screens that come in another order, the size of the files, and a disk that does not answer (a named pipe that nobody reads). `the_cost_of_a_frame` is ignored by default. It compares a window with the record and one without: in a debug build at a load of 30 to 40, both took 1.1 to 1.4 ms for a frame (median of 2000, four rounds each), and neither was faster in all of them.

The tests put the answer about the lock in from outside, so they also pass on a locked Mac. The `frame` stages are tested with times that a test makes up, because only a real window has frames, and Surface has its own tests. No test opens a real window or locks the screen, so the order behind the observer of winit is read from its source (0.30.13), and what macOS says of a hidden window and a locked screen is not tested.
