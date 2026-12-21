# Recordings of the old versions (rename, issue #154)

What Hangar 0.6.2 (tag `v0.6.2`) and the background program 0.3.0 (commit
`147a9cc`) really do. `scripts/try-rename.sh <work> tests/fixtures/rename/recorded`
makes them again.

## How it runs

- The old programs run below a new folder in `/private/tmp`, with their own
  `HOME` and sockets, from an empty environment, under `sandbox.sb`: writes
  and Unix sockets only in that folder, of the terminals only those the trial
  makes, signals only inside the sandbox, no
  service of the system (keychain, clipboard, window server, preferences),
  nothing of the real home folder and none of the temporary folders of the app.
  This is needed because 0.3.0 has a fixed rush folder
  (`/tmp/hangar-rush-<uid>`); it also gets no `rush` program.
- `probe.py` shows the rules before anything old is started: with made-up names
  on a made-up home folder, then on the real path of `HOME`, where it only asks
  for the refusal and tries to make files with invented names.
- After an error, Ctrl-C or `SIGTERM` the script ends its own processes and
  removes what it made (`guards.sh`). `sweep.py` ends what still works in the
  trial folder, also what left its parent. `KEEP_TRIAL=1` keeps the folder.
- `scripts/try-rename.sh <work> <record> old` makes only the recordings, and
  `… move` runs only the move (below).
- The network is needed once, for the clone of rush from GitHub.
- A clone in the work folder is used only when it is a clone of this repository
  and has no changes. `tests/rename_trial.rs` covers these guards, and
  `tests/rename_recordings.rs` what the recordings say.
- The window of 0.6.2 is its library in the `Harness` of Weave
  (`record_window.rs`). No window is opened.
- `claude` is a stand-in. `workspaces-v1.json` has invented names and folders:
  40 tabs, 8 pinned, 4 workspaces, 30 conversations.

In the recordings `@CASE@` and `@ROOT@` stand for folders of the run. Process
ids, tab ids made by the run and times differ from run to run.

## The move (`move_trial.py`)

The real old programs with 40 tabs are moved by the real code of this checkout:
`tests/trial_move.rs`, built with the stop points. It presses the buttons, and
then opens the first window of Rusterm in the `Harness` of Weave, on the real
rustermd. It sees only the processes that work in the folder of its case.

Each case runs with 0.6.2 and with the background program 0.3.0. At its end
`compare.py` finds no difference, each conversation was resumed once and never
while it was open, the old file and each file that the old app wrote later still
have their bytes, and the shell and agent files of the home folder are the same.
After an interruption before the stop is sent, the old background program and
all 30 claudes still run.

| Cases | What happens |
| --- | --- |
| `whole`, `release`, `slow` | No interruption; a release build, which has no stop points; a claude that needs 5 s to save |
| `<step>-before`, `<step>-after` | The move ends at that step and is started again |
| `killed-…` | The same with `SIGKILL` from outside, also in the restore, the way back and the later move |
| `opened-…` | 0.6.2 is opened after the interruption. After the stop it makes an empty tab, which is moved too |
| `second-<step>` | The same, and the round that moves this tab is interrupted at that step |
| `restored-…` | The old file is being put back when the next interruption comes; then 0.6.2 is opened |
| `open` | 0.6.2 is open when Rusterm starts: nothing changes |
| `profile`, `profile-…` | A file with a second profile, whose folder is copied; also interrupted |
| `back`, `back-…` | The way back, also interrupted; 0.6.2 is used, and the move again |
| `later`, `later-…` | "Start without them", and the move later, also interrupted |
| `silent`, `damaged`, `lost` | The old program does not answer; `move.json` is cut off; the file that was set aside is gone |
| `programs` | Programs that ignore `SIGHUP` end, background jobs go on |
| `background-…` | A conversation in the background is resumed only when its process has ended |
| `rush-<version>…` | An old rush daemon runs, and the move ends before or after its stop |
| `sandboxed-agent` | rush 0.7.1 runs a command that may not reach its daemon |

A rush daemon of protocol 1 cannot say who uses it. While any service of Claude
Code runs on the Mac, also outside of the trial, the move leaves it running and
says so. The result of those cases then has a note.

The other cases of the state machine run in `tests/move_in.rs`, with a machine
that is made up.

`TRIAL_ONLY=whole,back` runs only these cases. All cases together use up to 200
terminals; the Mac has 511 for all programs, and a case waits until 150 stay
free for the user.

## The old rush daemons (`recorded/rush/`)

`rush_trial.py` starts an old daemon with its folder below the trial folder,
gives it some calls and a gate limit, stops it, and lets rush 0.7.1 import its
records. `protocol-1` is commit `69cce19`, the last one before
`status` got `build`: a daemon of that age can still run after many installs.
Its version, 0.2.0, is from the `Cargo.toml` of the commit; the recording has
no version of the daemon, because its `status` says none.

| | protocol-1 | 0.3.2, 0.3.3, 0.7.0 |
| --- | --- | --- |
| `status.build.protocol_version` | no `build` | 2 |
| `prepare_upgrade` | refused | accepted after 10 s without work |
| Records | `stats.json` in the runtime folder | `state/` |
| Import while it runs | `locked` | `locked` |
| Import after its stop | `ok` | `ok` |

So what counts is `status`, not the version number. Section 4.5 of
`docs/rename.md` says that protocol 2 begins with v0.3.3; 0.3.2 has it too.

## What a move changed

`compare.py <before> <after>` names each difference in tabs, pins, order,
workspaces, settings and conversation ids between two `workspaces.json`, and
with the log of the stand-in each conversation that was resumed twice, or while
a process still had it open. It exits with 1 when there is one.
`tests/rename_compare.rs` covers it.

## The old file (`*-daemon-*-file-*.json`)

The same for the background program 0.3.0 and 0.6.2, with the window of 0.6.2:

| Background program | Old file | `--resume` typed | New file |
| --- | --- | --- | --- |
| runs | in place | none | complete |
| runs | renamed or missing | none | 40 tabs and 30 ids, no pins, no tab settings |
| stopped | in place | each of the 30 ids once | complete |
| stopped | renamed or missing | none | one empty tab |

With 0.3.0 the layout and the sessions have no `tab_id`, so the tabs of a new
file get new ids. With 0.6.2 the ids of the tabs stay.

## How the tabs end (`*-shutdown`, `*-sigterm`, `*-close`)

The request `Shutdown` answers `shutdown_ack`, and `SIGTERM` does the same work.
The socket and the process are gone after some tens of milliseconds.

**No `SIGKILL` is sent then.** The code plans it 500 ms after `SIGHUP`, but the
process ends before. These still ran after 10 seconds: a program that ignores
`SIGHUP`, as the program of a tab or as the foreground job of its shell; a
background job in its own group, also one that does not ignore `SIGHUP`; a
process with its own session and no terminal. Closing one tab
(`close_session`), while the background program goes on, does kill a program
that ignores `SIGHUP`, after about 500 ms.

Section 4.2 of `docs/rename.md` said otherwise when this was recorded; it was
corrected in #165. `main` had the same mistake (#164).

## A claude that saves before it ends (`*-slow-claude`)

A stand-in in the foreground of `/bin/sh -i` takes 2 seconds after `SIGHUP` to
save. With `Shutdown`, the shell and the background program are gone after some
tens of milliseconds, and the stand-in saves and ends about 2 seconds later.
So the end of the tab program does not mean that its job has ended. With
`close_session` it gets `SIGKILL` after about 500 ms and does not save.

## The foreground group of a tab (`*-groups`)

Read with libproc (`proc_pidinfo`, `PROC_PIDTBSDINFO`) of the tab program,
whose `pid` is in `Status`: `e_tpgid` is the foreground group of its terminal.
1000 reads in each case gave one value: at a prompt, with `claude`, with a
pipeline, with a shell in a shell, with only a background job, and with a tab
program that is no shell. All members of the group are on the terminal of the
tab. A background job is not in that group.

## What is left after the stop (`before` and `survivors`)

A process that lived on has parent 1 and keeps its process group and session.
A foreground or background job of a shell has **no terminal any more**, and its
`tpgid` reads as 100000: which tab it came from can only be recorded before the
stop. A tab program that lived on keeps its terminal. The detached process
never had one.

## Not measured

- The window that is really open, and its quit dialog.
- A real Claude Code and a real shell of a user (zsh, rush): what they do on
  `SIGHUP`, and which groups they make.
- The window of the move and `open -n`: the trial presses the buttons in the
  state machine (`Mover`). `tests/move_in.rs` covers the window.
