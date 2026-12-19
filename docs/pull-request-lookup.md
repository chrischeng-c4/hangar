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
  This step starts no program and makes no network request.
- The branch name comes from `HEAD`. A detached `HEAD` has no pull request
  here, so the result is `None` without a request.
- The remote is the one set by `branch.<name>.remote`, then `origin`, then the
  first remote whose URL is recognized.
- The Git configuration file is not the glab configuration file. The module
  never opens the `glab` configuration file, because it holds tokens.

## Hosts

| Form | Result |
|---|---|
| `git@github.com:owner/repo.git` | GitHub |
| `ssh://git@github.com/owner/repo.git` | GitHub |
| `https://github.com/owner/repo(.git)` | GitHub |
| `gitlab.com` in SSH or HTTPS form | GitLab |
| Any other valid host name | Asked of `glab` (see below) |

GitHub is recognized for `github.com` only. Group paths of any depth are
accepted for GitLab. A host name is accepted only when it has letters, digits,
`-` and `.`, with an optional port, and does not start with `-`.

### Self-hosted GitLab

`glab` decides whether another host is a GitLab host. The worker runs
`glab auth status --hostname=<host>` with the same timeout as a pull request
request:

- The answer "has not been authenticated" means the host is unknown. The result
  is `None`: no line and no error. A missing `glab` is also `None` for such a host.
- Any other answer means the host is known. A host that `glab` knows but cannot
  reach is then reported as `Offline` by the pull request request.

The answer is cached for each host for the cache time. The command is run without
`--show-token`, and its output is read only to tell these answers apart.

## Credentials

A user name and password in a remote URL (`https://user:token@host/...`) are
removed before the URL is shown or stored. The module never reads a token,
never reads `gh` or `glab` credential files, and never returns the output of
`gh` or `glab`. Their stderr is used only to tell the quiet problems apart.

## Requests

- GitHub: `gh pr list --repo=HOST/OWNER/REPO --state=open --head=BRANCH --limit=5 --json=number,title,url,reviewDecision,statusCheckRollup`.
- GitLab: `glab api --hostname=HOST` with the endpoint
  `projects/<project path, encoded>/merge_requests?state=opened&source_branch=<branch, encoded>&per_page=5`.

Each program is started with an argument list, never through a shell. A branch
name is always sent as part of an `--flag=value` argument or a URL-encoded
endpoint, so a branch that starts with `-` or contains shell characters cannot
become an option or a command.

Each program runs:

- in its own process group. When the timeout ends it, the whole group is killed,
  including the programs that it started. The group is also killed after a normal
  exit, so that nothing it started keeps the output open.
- with stdin closed, so that a prompt cannot wait for input;
- with `GH_PROMPT_DISABLED=1`, `GH_PAGER=cat`, `PAGER=cat`, `NO_COLOR=1`,
  `GIT_TERMINAL_PROMPT=0` and `GIT_OPTIONAL_LOCKS=0`. Whether `glab` has an
  environment setting for prompts is not verified here; stdin is closed, which
  covers it.

## Results

- `Found`: number, title, review state, checks state, and a link.
  - Title: control characters are removed and the text is cut to 200 characters.
  - Review state: `Approved`, `ChangesRequested`, `ReviewRequired`, `None`
    or `Unknown`. For GitLab it is always `Unknown`, because the merge request
    list does not give the approval state.
  - Checks state: `Passing` (all checks succeeded), `Failing` (any check failed),
    `Pending` (any check still running), `None` (no checks) or `Unknown`.
  - Link: only an `https` link on the same host as the remote, without user
    information, is returned. Any other link gives `None`, and the pull
    request is still shown.
- `None`: the branch has no open pull request or merge request, the folder has
  no remote, or the host is one that `glab` does not know.
- `Quiet`: a problem that the Inspector shows in one quiet line:
  - `ToolMissing`: the `gh` or `glab` program does not exist (for a known host).
  - `SignedOut`: the program reports that it is not signed in to the host.
  - `Offline`: the host cannot be reached.
  - `Timeout`: the program did not finish in time. It and its group are killed.
  - `Unavailable`: any other failure, or output that cannot be read.

## Background work

`Lookups::new(settings, on_ready)` runs the requests on worker threads:

- A cache by host, repository and branch. An entry is used until it expires (the
  time to live, 60 seconds by default). Quiet results are cached too.
- At most one request for each key at a time. Asking again for a key that is
  running or cached starts nothing.
- A minimum interval between two started requests (2 seconds by default). A
  request that comes too soon is not started; the caller gets `Pending` and
  asks again later.
- `request` never waits for a program. A slow request does not block the caller.
  `request` on a folder with no checkout, or on a host that `glab` does not
  know, returns `Ready(None)` at once.
- `on_ready` is called on the worker thread once for each finished request. It
  runs after the result is in the cache and with no lock held, so it may call
  `request`. The Inspector uses it to redraw when a `Pending` result is ready.
- The time, the timeout, the interval and the program paths can be set through
  `Settings`, so that tests do not depend on the real time or on the real
  `gh` and `glab`.

## Tests

`tests/pull_request.rs` uses stub `gh` and `glab` programs and a fake clock.
It makes no network request. Acceptance criteria 1 to 7 of issue 65 are covered
as far as they apply without the window. Criterion 4 (the rest of the Inspector
still works) and the visible line of criterion 2 wait for issue 63.
