# Pull request lookup

`src/pull_request.rs` finds the pull request (GitHub) or merge request (GitLab)
of a folder's branch, and the state of its checks. It is the lookup part of
issue 65. The window part is `src/pull_line.rs`: it asks this lookup for the
selected tab only, keeps the answer for that tab, and draws the section of the
Inspector (`docs/inspector.md`, 3.2). The window asks again when the folder or
branch changes, when a request finishes, and when an answer expires.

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

## Programs

`gh` and `glab` are found by name in `Settings.search_path`: the `PATH` of the
tool, then `/opt/homebrew/bin`, `/usr/local/bin` and `~/.local/bin`. The first
executable file wins. A macOS app started from Finder has only the system folders
in its `PATH`, so these folders are needed. No login shell is started. A program
given with a `/` is used as it is.

Only absolute, non-empty folders are used. An empty `PATH` entry, or a relative
one, would search the current folder, so such entries are ignored, both for the
search and for the `PATH` of a started program.

A started program gets the search folders and the system folders
(`/usr/bin:/bin:/usr/sbin:/sbin`) in its `PATH`, because `gh` may start `git`.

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
  Checked with the real `glab` for a host under `.invalid`: the text is
  "X <host> has not been authenticated with glab; run `glab auth login ...`", and
  the exit code is 1. No token is printed, and the configuration is not changed.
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

- GitHub: `gh pr list --repo=HOST/OWNER/REPO --state=open --head=BRANCH --limit=20 --json=number,title,url,reviewDecision,statusCheckRollup,isCrossRepository`.
- GitLab: `glab api --hostname=HOST` with the endpoint
  `projects/<project path, encoded>/merge_requests?state=opened&source_branch=<branch, encoded>&per_page=20`.

Forks: a pull request from a fork can have the same branch name. On GitHub,
entries with `isCrossRepository` set are skipped. On GitLab, merge requests whose
`source_project_id` differs from `target_project_id` are skipped. The first entry
that is left is the result, so the list is asked for 20 entries.

Each program is started with an argument list, never through a shell. A branch
name is always sent as part of an `--flag=value` argument or a URL-encoded
endpoint, so a branch that starts with `-` or contains shell characters cannot
become an option or a command.

Each program runs:

- with its output in two temporary files, not in pipes. A process that the program
  started, and that keeps an output open, cannot hold the result. The files are
  created with mode `0600`, so that only the user can read them, and they are
  removed when the run ends.
- in its own process group. The whole timeout covers the run. When the program
  exits, its group is killed before the program is reaped, so the group id still
  names it; then the output is read. A timed-out program and its group are killed.
  A child that moved into a new session is not in the group and is not killed,
  but it does not hold the result either.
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
  - `SignedOut` also covers `glab`'s "Unauthenticated." text.

## Background work

`Lookups::new(settings, on_ready)` runs the requests on worker threads, and one
scheduler thread:

- A cache by host, repository and branch. An entry is used until it expires (the
  time to live, 60 seconds by default). Quiet results are cached too.
- At most one request for each key at a time. Asking again for a key that is
  running or cached starts nothing.
- A minimum interval between two started requests (2 seconds by default). A
  request that comes too soon waits: the caller gets `Pending`, and the scheduler
  starts the request by itself when the interval has passed. Only the last folder
  waits, so a fast walk over many tabs starts one request, not one for each tab.
  The caller does not have to ask again.
- `request` never waits for a program. A slow request does not block the caller.
  `request` on a folder with no checkout, or on a host that `glab` does not
  know, returns `Ready(None)` at once.
- Dropping the `Lookups` (for example when the window closes) cancels the work.
  A running program is killed and reaped at once; the drop does not wait for its
  timeout. No result is stored, and `on_ready` is not called after the drop
  begins. A callback that is already running finishes first.
- `on_ready` is called on the worker thread once for each finished request. It
  runs after the result is in the cache and with no lock held, so it may call
  `request`. The Inspector uses it to redraw when a `Pending` result is ready.
- Finished workers are dropped from the list when a new one starts. Dropping the
  `Lookups` ends the scheduler and joins the workers, so no thread is left behind.
- The scheduler sleeps without a time limit when no request waits, and a new
  waiting request or a drop wakes it. The state is changed under the lock, so a
  wake-up is not lost. Only while a request waits does it check the clock, in
  short steps, for at most the interval.
- The time, the timeout, the interval, the program paths and the search folders
  can be set through `Settings`, so that tests do not depend on the real time or
  on the real `gh` and `glab`.

### The window does not read the checkout itself (#298)

`request` never waits for a program, but it reads `.git`, `HEAD`, `commondir` and
`config` of the folder. One small file can take most of a second on a busy Mac.
The window asked on each switch to a tab of an agent and each time an answer came
in or expired, and with an answer in the cache it read all of that three times.

Now one thread reads for the window (`PullWorker` in `src/pull_line.rs`):

- The window names the folder and the branch that it shows, and goes on. While a
  read is on its way only the newest name waits, so a disk that does not answer
  holds one thread, and a fast walk over many tabs reads the first and the last.
- One answer needs one read of the folder.
- The answer that the lookup gave is kept for as long as the cache of the lookup
  keeps it. So a tab that is shown again within that time has its line in the
  first frame, without the disk. The folder is read again behind it, and the line
  changes only when the answer is another one. An answer that was read
  while the folder was on another branch than the window named is not shown again
  in this way.
- Until there is an answer the window shows what it shows while `gh` runs: the
  line of the same folder and branch if it has one, and else nothing.
- A request that finished, and an answer that expired, go to the thread and not
  to the window. The window is woken when there is another line to show.
- An answer that comes for a tab that is not shown any more is not shown. The
  cache of the lookup has it, so the line comes after one read of the folder when
  the tab is shown again.
- A window that closes ends the lookup as before, and running programs with it.
  When the disk holds the read at that moment, the window does not wait for it,
  and the thread ends the lookup when the disk answers. If the whole app has quit
  by then, a `gh` that ran is not stopped and ends by itself. It only reads.

No text, color or place changes.

## Tests

`tests/pull_request.rs` uses stub `gh` and `glab` programs and a fake clock.
It makes no network request. Acceptance criteria 1 to 7 of issue 65 are covered
as far as they apply without the window.

The window part is tested in `tests/pull_line.rs` (words of every state and every
quiet kind, a long title and control characters, the link check, the branch
change, a result for another tab, many quick selections, a slow program while the
caller keeps going and the drop, the expiry of an answer) and in
`tests/inspector_pull_request.rs` (an agent tab in the real window with a stub
`gh` on `PATH`).
