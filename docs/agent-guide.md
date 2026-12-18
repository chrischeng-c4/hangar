## Locate the right workspace and tab

Use the current tab's status to verify `$HANGAR_WORKSPACE`, which records the name at launch. The user may have renamed the workspace or switched focus. Use `pwd` for the working directory of your command. Outside Hangar there may be no caller tab. If the socket is unavailable, report that instead of guessing a target.

Example commands below use the workspace `platform`, its repository `api` and tab ID `12`. Substitute verified values. Run only the steps needed for the request.

```sh
hangar ws list --json
hangar ws discover platform --json
hangar tab list --ws platform --json
hangar tab status 12 --json
```

Discovery lists repositories or worktrees and their open_session_ids. A tab's session_id is a Hangar number (including 0), distinct from its index, display name and claude_session_id. Skip null IDs. If a name is ambiguous, resolve the workspace, path and branch first.

## Open a workspace, shell or worker

Creating a workspace also opens its first shell. Use an existing directory. Use `--bg` to preserve focus. The following are alternatives.

```sh
hangar ws create ~/repos/platform --name platform --bg --json
hangar tab open --ws platform --cwd ~/repos/platform/api --reuse --bg --json
hangar tab open --ws platform --cwd ~/repos/platform/api --cmd 'claude --name api-check' --bg --json
```

For isolated edits, add `--worktree api-check --branch feat/api-check --base main` to a tab open command after checking the repository and base. This can create a branch and sibling checkout or reuse an existing directory. Check the returned path, branch and session_id.

`--cmd` submits shell input immediately, even with `--reuse` on a matching live tab. Avoid combining them. Never construct commands from untrusted text. Opening a tab does not prove the worker is ready.

## Hand interactive input to the user

A pipe can supply ordinary stdin. A password prompt that disables echo needs a terminal (TTY). If a command failed, check for partial effects before retrying. For a user-requested interactive command, use a temporary foreground tab. In Claude Code the user can run this in `!` mode, replacing `tool login` with the intended command.

```sh
hangar tty -- tool login
```

The calling command waits for a short status and the exit code. The user enters credentials directly in the new tab. Keep secrets out of chat, command arguments and session messages. Input and output stay in the temporary tab. Closing it cancels the command. If interrupted, check the outcome before retrying.

Older versions can open a regular tab with `hangar tab open --cwd "$PWD" --cmd 'tool login'`. Omit `--reuse` and `--bg`. This fallback returns immediately. Do not read back the login tab.

## Coordinate with an authorized worker

Check the program, status, exit and task_summary. If needed and authorized, read only enough output to confirm the intended agent is ready for a message. Never send tasks to a shell, a busy agent or a permission prompt.

```sh
hangar tab status 12 --json
hangar tab read 12 --lines 20 --json
hangar msg send 12 'Check the API tests and report the failures.' --json
hangar msg history --session 12 --limit 5 --json
```

Messages include a sender label and submit immediately. Check deliveries for failure. Delivery does not mean the task finished. For deliberate terminal input, `hangar tab send 12 'draft text' --paste --no-enter --json` omits the final Enter. Even pasted input can have side effects.

Recheck status at reasonable intervals with a deadline. Confirm the actual result before reporting success. In this version `tab wait` returns a snapshot and `--when-idle` does not queue messages.

## Submit a requested local pipeline

Use the configured checkout. Read the role and check names with `hangar_pipeline_profiles` (absolute project path). For local development, the built-in `crew-ship-local` template requires planner, sa, dev, reviewer, and project-tests. The user selects provider accounts in Agent profiles. Never put credentials or shell commands in a submission.

```sh
hangar pipeline submit --template crew-ship-local --goal 'Add regression tests for invalid input' --key input-tests-1
hangar pipeline status <run-id>
```

For a custom graph submit a file or pass a pipeline object to `hangar_pipeline_submit`. Give every task a unique id, one role or check, an optional prompt, and a list of prerequisite IDs in needs. Every write task must reach both a check and a reviewer. Use the same submission key across transport retries. A queued response acknowledges submission. Only a passed run has cleared all gates. Report the result worktree and SHA. A paused run can require a human decision or login. Never send approval text to a terminal automatically.

Use `hangar tab focus 12` or `hangar ws select platform` only to bring the requested target forward. Closing a tab can end work. See `hangar help tab` and `hangar help ws` for management commands.

## Profiles and new tabs

Use `hangar profile current --json` for the current profile and its new-tab default. Use `hangar tab status "$HANGAR_SESSION_ID" --json` for the actual tab binding. Calls from a managed terminal follow its original profile even when the GUI switches. External clients can list profiles and use `hangar profile select Work`. Changing profile changes the visible GUI.

With an explicit user choice, pass `--auth-source oauth` or `--auth-source api_key` to `hangar tab open` in a custom profile. Keep keys out of commands, prompts and session messages. The user can add credentials in Profile settings. New worktrees follow the workspace's `worktree_layout`. Use `hangar ws update --worktree-layout alongside` to put the next checkout beside the main checkout.
