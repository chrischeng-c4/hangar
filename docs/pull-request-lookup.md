# Pull request lookup

`src/pull_request.rs` finds the pull request (GitHub) or merge request (GitLab)
of a folder's branch, and the state of its checks. It is the lookup part of
issue 65. The Inspector line that shows the result comes later (issue 63), so
nothing in the app calls this module yet. The module is public so that the
Inspector can use it.

## What it reads

- The folder's Git metadata, without running `git` and without taking
  `.git/index.lock`. The module walks up to `.git` (a directory, or a `gitdir:`
  file in a linked worktree), reads `HEAD`, and reads the `config` file of the
  common directory (`commondir` for a worktree). Only small local files are read.
- The branch name comes from `HEAD`. A detached `HEAD` has no pull request
  here, so the result is `None` without a request.
- The remote is the one set by `branch.<name>.remote`, then `origin`, then the
  first remote whose host is known.

## Hosts

| Form | Result |
|---|---|
| `git@github.com:owner/repo.git` | GitHub |
| `ssh://git@github.com/owner/repo.git` | GitHub |
| `https://github.com/owner/repo(.git)` | GitHub |
| `gitlab.com` in SSH or HTTPS form | GitLab |
| Self-hosted GitLab | GitLab only when the host is listed under `hosts:` in the `glab` config file |
| Any other host | Unknown: no line, no error (`None`) |

GitHub is recognized for `github.com` only. Group paths of any depth are
accepted for GitLab.

## Credentials

A user name and password in a remote URL (`https://user:token@host/...`) are
removed before the URL is shown or stored. The module never reads a token,
never reads `gh` or `glab` credential files, and never logs or returns the
output of `gh` or `glab` on stderr.

## Requests

- GitHub: `gh pr list --repo=OWNER/REPO --state=open --head=BRANCH --limit=5 --json=number,title,url,reviewDecision,statusCheckRollup`.
- GitLab: `glab api --hostname=HOST` with an endpoint that lists open merge
  requests whose `source_branch` is the branch. The project path and the branch
  are percent-encoded in the endpoint.

Each program is started with an argument list, never through a shell. A branch
name is always sent as part of an `--flag=value` argument or a URL-encoded
endpoint, so a branch that starts with `-` or contains shell characters cannot
become an option or a command. The program runs in the folder with
`GIT_OPTIONAL_LOCKS=0` and prompts disabled.

## Results

- `Found`: number, title, review state, checks state, and a link.
  - Title: control characters are removed and the text is cut to 200 characters.
  - Review state: `Approved`, `ChangesRequested`, `ReviewRequired`, `None`
    or `Unknown`. For GitLab it is `Unknown` unless the merge request reports an
    approval state.
  - Checks state: `Passing` (all checks succeeded), `Failing` (any check failed),
    `Pending` (any check still running), `None` (no checks) or `Unknown`.
  - Link: only an `https` link on the same host as the remote, without user
    information, is returned. Any other link gives `None`, and the pull
    request is still shown.
- `None`: the branch has no open pull request or merge request, the folder has
  no remote, or the host is unknown.
- `Quiet`: a problem that the Inspector shows in one quiet line:
  - `ToolMissing`: the `gh` or `glab` program does not exist.
  - `SignedOut`: the program reports that it is not signed in to the host.
  - `Offline`: the host cannot be reached.
  - `Timeout`: the program did not finish in time. It is killed.
  - `Unavailable`: any other failure, or output that cannot be read.

## Background work

`Lookups` runs the requests on worker threads:

- A cache by repository and branch. An entry is used until it expires (the
  time to live, 60 seconds by default). Quiet results are cached too.
- At most one request for each key at a time. Asking again for a key that is
  running or cached starts nothing.
- A minimum interval between two started requests (2 seconds by default). A
  request that comes too soon is not started; the caller gets `Pending` and
  asks again later.
- `request` never waits for a program. A slow request does not block the caller.
- The time, the timeout, the interval and the program paths can be set through
  `Settings`, so that tests do not depend on the real time or on the real
  `gh` and `glab`.

## Tests

`tests/pull_request.rs` uses stub `gh` and `glab` programs and a fake clock.
It makes no network request. Acceptance criteria 1 to 7 of issue 65 are covered
as far as they apply without the window. Criteria 4 (the rest of the Inspector
still works) and the visible line of criterion 2 wait for issue 63.
