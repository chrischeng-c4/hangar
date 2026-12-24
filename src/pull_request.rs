//! Finds the pull request (GitHub) or merge request (GitLab) of a folder's
//! branch, and the state of its checks. See `docs/pull-request-lookup.md`.
//!
//! The folder is read without running `git` and without taking
//! `.git/index.lock`. The network is reached only through the user's own `gh`
//! or `glab`, started with an argument list, on worker threads with a cache,
//! a limit on the request rate and a timeout.

use crate::names::CLI;
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::Value;

/// Largest file read from `.git` (`HEAD`, `config`, `commondir`).
const READ_LIMIT: u64 = 1 << 20;
/// Largest output kept from a started program.
const OUTPUT_LIMIT: u64 = 1 << 20;
/// Longest title kept, in characters.
const TITLE_LIMIT: usize = 200;
/// Longest link kept, in bytes.
const LINK_LIMIT: usize = 2048;
/// How often a started program is checked for an exit or a timeout.
const POLL: Duration = Duration::from_millis(5);
/// The cache is cleaned of expired entries above this size.
const CACHE_LIMIT: usize = 256;
/// The host answers are kept up to this many hosts.
const HOST_LIMIT: usize = 64;

/// The clock of the lookup. Tests replace it so that no test depends on the
/// real time.
pub trait Clock: Send + Sync {
    /// Monotonic time since an arbitrary start.
    fn now(&self) -> Duration;
}

/// The real monotonic clock.
#[derive(Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        static START: OnceLock<std::time::Instant> = OnceLock::new();
        START.get_or_init(std::time::Instant::now).elapsed()
    }
}

/// Settings of the lookup. The default uses `gh` and `glab` from `PATH`, a
/// timeout of 10 seconds, a cache time of 60 seconds and at least 2 seconds
/// between two started requests.
#[derive(Clone)]
pub struct Settings {
    /// Program used for GitHub.
    pub gh: PathBuf,
    /// Program used for GitLab, and to ask whether a self-hosted host is known.
    pub glab: PathBuf,
    /// A started program that runs longer than this is killed.
    pub timeout: Duration,
    /// How long a result stays in the cache.
    pub ttl: Duration,
    /// The least time between two started requests.
    pub min_interval: Duration,
    /// The clock used for the cache, the rate limit and the timeout.
    pub clock: Arc<dyn Clock>,
    /// Folders searched, in order, for a program given by name (`gh`, `glab`).
    /// A program given with a `/` is used as it is. The started programs get
    /// these folders in their `PATH`, followed by the system folders.
    pub search_path: Vec<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            gh: PathBuf::from("gh"),
            glab: PathBuf::from("glab"),
            timeout: Duration::from_secs(10),
            ttl: Duration::from_secs(60),
            min_interval: Duration::from_secs(2),
            clock: Arc::new(SystemClock),
            search_path: default_search_path(),
        }
    }
}

/// The `PATH` of the tool, then the folders where Homebrew and user tools live.
/// A macOS app started from Finder has only the system folders in `PATH`.
fn default_search_path() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    dirs.push(PathBuf::from("/opt/homebrew/bin"));
    dirs.push(PathBuf::from("/usr/local/bin"));
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/bin"));
    }
    dirs
}

/// The hosting service of a remote.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Provider {
    GitHub,
    GitLab,
}

/// A recognized remote. `provider` is `None` for a host other than
/// `github.com` and `gitlab.com`: `glab` decides whether it is a GitLab host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    pub provider: Option<Provider>,
    /// The lower-case host name, without a port.
    pub host: String,
    /// `owner/repo` for GitHub, the full path for GitLab.
    pub project: String,
    /// The remote URL with any user name and password removed.
    pub url: String,
}

/// The folder's repository and branch, which is the key of the lookup.
/// `provider` is `None` until `glab` has answered for a self-hosted host.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Checkout {
    pub provider: Option<Provider>,
    pub host: String,
    pub project: String,
    pub branch: String,
    /// The remote URL with any user name and password removed.
    pub remote_url: String,
}

/// The review state of a pull request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewState {
    Approved,
    ChangesRequested,
    ReviewRequired,
    /// No review is required or given.
    None,
    Unknown,
}

/// The state of the checks of a pull request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChecksState {
    /// Every check succeeded.
    Passing,
    /// At least one check failed.
    Failing,
    /// At least one check is still running, and none failed.
    Pending,
    /// The pull request has no checks.
    None,
    Unknown,
}

/// An open pull request or merge request of a branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullRequest {
    pub number: u64,
    /// Control characters removed, at most 200 characters.
    pub title: String,
    pub review: ReviewState,
    pub checks: ChecksState,
    /// Only an `https` link on the host of the remote, without user information.
    pub link: Option<String>,
}

/// A problem that the Inspector shows in one quiet line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quiet {
    /// The `gh` or `glab` program does not exist.
    ToolMissing,
    /// The program reports that it is not signed in to the host.
    SignedOut,
    /// The host cannot be reached.
    Offline,
    /// The program did not finish in time and was killed.
    Timeout,
    /// Any other failure, or output that cannot be read.
    Unavailable,
}

/// The result of one lookup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lookup {
    Found(PullRequest),
    /// No open pull request or merge request, no remote, or a host that
    /// `glab` does not know.
    None,
    Quiet(Quiet),
}

/// What [`Lookups::request`] returns: a result that is ready, or nothing yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Ready(Lookup),
    Pending,
}

/// Removes the user name and password of a URL with a scheme. An scp-like
/// remote (`user@host:path`) has no password and is returned unchanged.
pub fn redact_url(url: &str) -> String {
    let Some(scheme_end) = url.find("://") else {
        return url.to_owned();
    };
    let (scheme, rest) = url.split_at(scheme_end + 3);
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);
    let host_part = match authority.rfind('@') {
        Some(at) => &authority[at + 1..],
        None => authority,
    };
    format!("{scheme}{host_part}{tail}")
}

/// A host name that may be passed to a program: letters, digits, `-` and `.`,
/// and no leading `-`.
fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && !host.starts_with(['-', '.'])
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
}

/// Recognizes a remote URL in SSH (`git@host:path`, `ssh://`) or HTTPS form.
/// A host other than `github.com` and `gitlab.com` is returned with no
/// provider; [`lookup`] asks `glab` about it.
pub fn parse_remote(url: &str) -> Option<Remote> {
    let url = url.trim();
    let (host_port, path) = if let Some(idx) = url.find("://") {
        let scheme = url[..idx].to_ascii_lowercase();
        if !matches!(scheme.as_str(), "https" | "http" | "ssh" | "git") {
            return None;
        }
        let rest = &url[idx + 3..];
        let auth_end = rest.find('/').unwrap_or(rest.len());
        let authority = &rest[..auth_end];
        let host_port = authority.rsplit('@').next()?;
        (host_port, rest[auth_end..].trim_start_matches('/'))
    } else {
        let (host_port, path) = url.split_once(':')?;
        if host_port.contains('/') {
            return None;
        }
        (host_port.rsplit('@').next()?, path)
    };
    let (host, port) = host_port.split_once(':').unwrap_or((host_port, ""));
    if !port.is_empty() && !port.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let host = host.to_ascii_lowercase();
    if !valid_host(&host) {
        return None;
    }
    let path = path.trim_end_matches('/');
    let path = path
        .strip_suffix(".git")
        .unwrap_or(path)
        .trim_end_matches('/');
    let segments: Vec<&str> = path.split('/').collect();
    if segments.len() < 2 || segments.iter().any(|s| s.is_empty()) {
        return None;
    }
    let provider = match host.as_str() {
        "github.com" => Some(Provider::GitHub),
        "gitlab.com" => Some(Provider::GitLab),
        _ => None,
    };
    if provider == Some(Provider::GitHub) && segments.len() != 2 {
        return None;
    }
    Some(Remote {
        provider,
        host,
        project: segments.join("/"),
        url: redact_url(url),
    })
}

/// Reads a small local file, at most [`READ_LIMIT`] bytes.
fn read_limited(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut text = String::new();
    file.take(READ_LIMIT).read_to_string(&mut text).ok()?;
    Some(text)
}

/// The Git directory of `start`: a `.git` directory, or the target of a
/// `gitdir:` file in a linked worktree.
fn find_gitdir(start: &Path) -> Option<PathBuf> {
    let mut dir = Some(start);
    while let Some(current) = dir {
        let dot_git = current.join(".git");
        if let Ok(meta) = fs::symlink_metadata(&dot_git) {
            if meta.is_dir() {
                return Some(dot_git);
            }
            if meta.is_file() {
                let text = read_limited(&dot_git)?;
                let target = text.lines().find_map(|l| l.strip_prefix("gitdir:"))?.trim();
                if target.is_empty() {
                    return None;
                }
                let path = Path::new(target);
                return Some(if path.is_absolute() {
                    path.to_path_buf()
                } else {
                    current.join(path)
                });
            }
        }
        dir = current.parent();
    }
    None
}

fn unquote(text: &str) -> String {
    text.trim().trim_matches('"').to_owned()
}

/// A list of (name, value) pairs.
type Pairs = Vec<(String, String)>;

/// The remotes (name, URL) and the branch remotes (branch, remote name) of a
/// Git configuration file.
fn parse_config(text: &str) -> (Pairs, Pairs) {
    #[derive(PartialEq)]
    enum Section {
        Remote(String),
        Branch(String),
        Other,
    }
    let mut remotes = Vec::new();
    let mut branch_remotes = Vec::new();
    let mut section = Section::Other;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(inner) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            let inner = inner.trim();
            section = if let Some(rest) = inner.strip_prefix("remote") {
                Section::Remote(unquote(rest))
            } else if let Some(rest) = inner.strip_prefix("branch") {
                Section::Branch(unquote(rest))
            } else {
                Section::Other
            };
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        match &section {
            Section::Remote(name) if key == "url" => {
                remotes.push((name.clone(), unquote(value)));
            }
            Section::Branch(name) if key == "remote" => {
                branch_remotes.push((name.clone(), unquote(value)));
            }
            _ => {}
        }
    }
    (remotes, branch_remotes)
}

thread_local! {
    static CHECKOUTS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How often this thread has read the checkout of a folder, in a build with
/// debug assertions. The thread that draws the window must not: a disk can be
/// late.
#[doc(hidden)]
pub fn checkouts_read_by_this_thread() -> usize {
    CHECKOUTS_READ.get()
}

/// The repository and branch of `folder`, or `None` when the folder is not a
/// checkout with a recognized remote on a branch (not a detached HEAD). It
/// reads local files only and starts no program.
pub fn checkout_for(folder: &Path) -> Option<Checkout> {
    if cfg!(debug_assertions) {
        CHECKOUTS_READ.set(CHECKOUTS_READ.get() + 1);
    }
    let gitdir = find_gitdir(folder)?;
    let head = read_limited(&gitdir.join("HEAD"))?;
    let branch = head
        .lines()
        .next()?
        .trim()
        .strip_prefix("ref: refs/heads/")?
        .to_owned();
    if branch.is_empty() || branch.chars().any(char::is_control) {
        return None;
    }
    let common = match read_limited(&gitdir.join("commondir")) {
        Some(relative) => gitdir.join(relative.trim()),
        None => gitdir.clone(),
    };
    let config = read_limited(&common.join("config"))?;
    let (remotes, branch_remotes) = parse_config(&config);

    let mut order: Vec<String> = branch_remotes
        .iter()
        .filter(|(b, _)| *b == branch)
        .map(|(_, remote)| remote.clone())
        .collect();
    order.push("origin".to_owned());
    order.extend(remotes.iter().map(|(name, _)| name.clone()));
    for name in order {
        let Some((_, url)) = remotes.iter().find(|(n, _)| *n == name) else {
            continue;
        };
        if let Some(remote) = parse_remote(url) {
            return Some(Checkout {
                provider: remote.provider,
                host: remote.host,
                project: remote.project,
                branch: branch.clone(),
                remote_url: remote.url,
            });
        }
    }
    None
}

/// The output of a finished program.
struct Output {
    success: bool,
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// The system folders, always in the `PATH` of a started program.
const SYSTEM_DIRS: [&str; 4] = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"];

static RUN_COUNTER: AtomicUsize = AtomicUsize::new(0);

/// Removes the output files of a run, when the run ends.
struct Cleanup(Vec<PathBuf>);

impl Drop for Cleanup {
    fn drop(&mut self) {
        for path in &self.0 {
            let _ = fs::remove_file(path);
        }
    }
}

/// The program writes its output to files, not to pipes. A process that the
/// program started, and that keeps the output open, then cannot hold the result.
fn create_output_file(name: &str) -> Option<(PathBuf, File)> {
    let n = RUN_COUNTER.fetch_add(1, Ordering::SeqCst);
    let path = std::env::temp_dir().join(format!("{CLI}-pr-{}-{n}-{name}", std::process::id()));
    let file = OpenOptions::new()
        .write(true)
        .read(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .ok()?;
    Some((path, file))
}

fn read_capped(path: &Path) -> String {
    let mut buffer = Vec::new();
    if let Ok(file) = File::open(path) {
        let _ = file.take(OUTPUT_LIMIT).read_to_end(&mut buffer);
    }
    String::from_utf8_lossy(&buffer).into_owned()
}

/// Whether a file is a program that can be started.
fn is_program(path: &Path) -> bool {
    fs::metadata(path)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

/// A folder that may hold a program: absolute and not empty. An empty `PATH`
/// entry, or a relative one, would search the current folder.
fn usable_folder(dir: &Path) -> bool {
    dir.is_absolute()
}

/// The file a program name stands for: the first executable of `search`. A
/// path with a `/` is used as it is. No login shell is started.
fn resolve_program(program: &Path, search: &[PathBuf]) -> Option<PathBuf> {
    if program.components().count() > 1 {
        return Some(program.to_path_buf());
    }
    search
        .iter()
        .filter(|dir| usable_folder(dir))
        .map(|dir| dir.join(program))
        .find(|candidate| is_program(candidate))
}

/// The `PATH` of a started program: the search folders, then the system folders.
fn child_path(settings: &Settings) -> OsString {
    let dirs = settings
        .search_path
        .iter()
        .filter(|dir| usable_folder(dir))
        .cloned()
        .chain(SYSTEM_DIRS.iter().map(PathBuf::from));
    std::env::join_paths(dirs).unwrap_or_else(|_| OsString::from("/usr/bin:/bin:/usr/sbin:/sbin"))
}

/// What `waitid` reports about a child, without reaping it.
enum Waited {
    Running,
    Exited,
    Failed,
}

fn exit_state(pid: u32) -> Waited {
    // SAFETY: `info` is a writable siginfo_t. WNOWAIT leaves the child unreaped,
    // so `pid` still names this child while it is checked.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    if rc != 0 {
        Waited::Failed
    } else if info.si_pid != 0 {
        Waited::Exited
    } else {
        Waited::Running
    }
}

/// Kills the process group `pid`: the program and every program it started
/// in that group. Only call this while `pid` is not reaped.
fn kill_group(pid: u32) {
    // SAFETY: the group id is the pid of a child started with `process_group(0)`;
    // the caller keeps it unreaped, so the id is not reused.
    unsafe {
        libc::killpg(pid as i32, libc::SIGKILL);
    }
}

/// Starts `program` with `args` (never through a shell), waits up to the
/// timeout of `settings` for it to exit, and returns its output. The timeout
/// covers the whole run. When the program exits, its group is ended before it
/// is reaped; a timed-out program and its group are killed.
fn run(
    program: &Path,
    args: &[String],
    settings: &Settings,
    cancel: &AtomicBool,
) -> Result<Output, Quiet> {
    use std::os::unix::process::CommandExt;

    let Some(program) = resolve_program(program, &settings.search_path) else {
        return Err(Quiet::ToolMissing);
    };
    let mut files = Cleanup(Vec::new());
    let (out_path, out_file) = create_output_file("out").ok_or(Quiet::Unavailable)?;
    files.0.push(out_path.clone());
    let (err_path, err_file) = create_output_file("err").ok_or(Quiet::Unavailable)?;
    files.0.push(err_path.clone());

    let mut command = Command::new(&program);
    command
        .args(args)
        .env("PATH", child_path(settings))
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_PAGER", "cat")
        .env("PAGER", "cat")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::from(out_file))
        .stderr(Stdio::from(err_file))
        .process_group(0);
    let mut child = command.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Quiet::ToolMissing
        } else {
            Quiet::Unavailable
        }
    })?;
    let pid = child.id();

    let start = settings.clock.now();
    loop {
        match exit_state(pid) {
            Waited::Exited => break,
            Waited::Failed => {
                kill_group(pid);
                let _ = child.wait();
                return Err(Quiet::Unavailable);
            }
            Waited::Running => {}
        }
        if cancel.load(Ordering::SeqCst) {
            kill_group(pid);
            let _ = child.wait();
            return Err(Quiet::Unavailable);
        }
        if settings.clock.now().saturating_sub(start) >= settings.timeout {
            kill_group(pid);
            let _ = child.wait();
            return Err(Quiet::Timeout);
        }
        thread::sleep(POLL);
    }
    // The child has exited but is not reaped, so `pid` still names it: end its
    // group first, then reap it.
    kill_group(pid);
    let status = child.wait().map_err(|_| Quiet::Unavailable)?;
    Ok(Output {
        success: status.success(),
        code: status.code(),
        stdout: read_capped(&out_path),
        stderr: read_capped(&err_path),
    })
}

/// Asks `glab` whether it knows `host`. `glab auth status --hostname` answers
/// from its own configuration for a host it does not know ("has not been
/// authenticated"), and it does not print a token here. A host that `glab`
/// knows but cannot reach counts as known: the pull request request then
/// reports the network problem.
fn probe_host(host: &str, settings: &Settings, cancel: &AtomicBool) -> Result<bool, Quiet> {
    let args = vec![
        "auth".to_owned(),
        "status".to_owned(),
        format!("--hostname={host}"),
    ];
    match run(&settings.glab, &args, settings, cancel) {
        Err(Quiet::ToolMissing) => Ok(false),
        Err(quiet) => Err(quiet),
        Ok(output) => {
            let unknown = format!("{}{}", output.stdout, output.stderr)
                .to_ascii_lowercase()
                .contains("has not been authenticated");
            Ok(output.success || !unknown)
        }
    }
}

/// Removes control characters and limits the length of text from outside.
fn clean_text(text: &str, limit: usize) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(limit)
        .collect()
}

/// Returns `url` only when it is an `https` link on `host`, without user
/// information, whitespace or control characters.
fn valid_link(url: Option<&str>, host: &str) -> Option<String> {
    let url = url?;
    if url.len() > LINK_LIMIT || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let rest = url.strip_prefix("https://")?;
    let authority = rest.split('/').next()?;
    if authority.contains('@') {
        return None;
    }
    let link_host = authority.split(':').next()?;
    link_host.eq_ignore_ascii_case(host).then(|| url.to_owned())
}

enum Check {
    Pass,
    Fail,
    Pending,
    Unknown,
}

fn github_check(item: &Value) -> Check {
    if let Some(state) = item.get("state").and_then(Value::as_str) {
        // A commit status (StatusContext).
        return match state {
            "SUCCESS" => Check::Pass,
            "FAILURE" | "ERROR" => Check::Fail,
            "PENDING" | "EXPECTED" => Check::Pending,
            _ => Check::Unknown,
        };
    }
    // A check run (CheckRun).
    match item.get("status").and_then(Value::as_str).unwrap_or("") {
        "COMPLETED" => match item.get("conclusion").and_then(Value::as_str).unwrap_or("") {
            "SUCCESS" | "NEUTRAL" | "SKIPPED" => Check::Pass,
            "FAILURE" | "TIMED_OUT" | "CANCELLED" | "ACTION_REQUIRED" | "STARTUP_FAILURE"
            | "STALE" => Check::Fail,
            _ => Check::Unknown,
        },
        "QUEUED" | "IN_PROGRESS" | "PENDING" | "WAITING" | "REQUESTED" => Check::Pending,
        _ => Check::Unknown,
    }
}

fn summarize(checks: impl Iterator<Item = Check>) -> ChecksState {
    let mut any = false;
    let mut pending = false;
    let mut unknown = false;
    for check in checks {
        any = true;
        match check {
            Check::Fail => return ChecksState::Failing,
            Check::Pending => pending = true,
            Check::Unknown => unknown = true,
            Check::Pass => {}
        }
    }
    if !any {
        ChecksState::None
    } else if pending {
        ChecksState::Pending
    } else if unknown {
        ChecksState::Unknown
    } else {
        ChecksState::Passing
    }
}

fn parse_github(stdout: &str, host: &str) -> Lookup {
    let Ok(value) = serde_json::from_str::<Value>(stdout) else {
        return Lookup::Quiet(Quiet::Unavailable);
    };
    let Some(items) = value.as_array() else {
        return Lookup::Quiet(Quiet::Unavailable);
    };
    // A pull request from a fork can have the same branch name: skip it.
    let found = items
        .iter()
        .find(|item| item.get("isCrossRepository").and_then(Value::as_bool) != Some(true));
    let Some(first) = found else {
        return Lookup::None;
    };
    let Some(number) = first.get("number").and_then(Value::as_u64) else {
        return Lookup::Quiet(Quiet::Unavailable);
    };
    let review = match first.get("reviewDecision").and_then(Value::as_str) {
        Some("APPROVED") => ReviewState::Approved,
        Some("CHANGES_REQUESTED") => ReviewState::ChangesRequested,
        Some("REVIEW_REQUIRED") => ReviewState::ReviewRequired,
        Some("") | None => ReviewState::None,
        Some(_) => ReviewState::Unknown,
    };
    let checks = match first.get("statusCheckRollup").and_then(Value::as_array) {
        Some(items) if !items.is_empty() => summarize(items.iter().map(github_check)),
        _ => ChecksState::None,
    };
    Lookup::Found(PullRequest {
        number,
        title: clean_text(
            first.get("title").and_then(Value::as_str).unwrap_or(""),
            TITLE_LIMIT,
        ),
        review,
        checks,
        link: valid_link(first.get("url").and_then(Value::as_str), host),
    })
}

fn parse_gitlab(stdout: &str, host: &str) -> Lookup {
    let Ok(value) = serde_json::from_str::<Value>(stdout) else {
        return Lookup::Quiet(Quiet::Unavailable);
    };
    let Some(items) = value.as_array() else {
        return Lookup::Quiet(Quiet::Unavailable);
    };
    // A merge request from another project can have the same branch name: skip it.
    let found = items.iter().find(|item| {
        match (item.get("source_project_id"), item.get("target_project_id")) {
            (Some(source), Some(target)) => source == target,
            _ => true,
        }
    });
    let Some(first) = found else {
        return Lookup::None;
    };
    let Some(number) = first.get("iid").and_then(Value::as_u64) else {
        return Lookup::Quiet(Quiet::Unavailable);
    };
    let checks = match first.get("head_pipeline") {
        Some(pipeline) if pipeline.is_object() => {
            match pipeline.get("status").and_then(Value::as_str) {
                Some("success") => ChecksState::Passing,
                Some("failed") | Some("canceled") => ChecksState::Failing,
                Some(
                    "running"
                    | "pending"
                    | "created"
                    | "preparing"
                    | "waiting_for_resource"
                    | "scheduled",
                ) => ChecksState::Pending,
                Some("skipped" | "manual") => ChecksState::None,
                _ => ChecksState::Unknown,
            }
        }
        _ => ChecksState::None,
    };
    Lookup::Found(PullRequest {
        number,
        title: clean_text(
            first.get("title").and_then(Value::as_str).unwrap_or(""),
            TITLE_LIMIT,
        ),
        // The merge request list does not give the approval state.
        review: ReviewState::Unknown,
        checks,
        link: valid_link(first.get("web_url").and_then(Value::as_str), host),
    })
}

fn classify(output: &Output) -> Quiet {
    let text = format!("{}{}", output.stdout, output.stderr).to_ascii_lowercase();
    if output.code == Some(4)
        || [
            "auth login",
            "not logged in",
            "unauthenticated",
            "authentication required",
            "401 unauthorized",
        ]
        .iter()
        .any(|p| text.contains(p))
    {
        return Quiet::SignedOut;
    }
    if [
        "no such host",
        "could not resolve",
        "dial tcp",
        "network is unreachable",
        "connection refused",
        "i/o timeout",
        "check your internet",
        "no route to host",
    ]
    .iter()
    .any(|p| text.contains(p))
    {
        return Quiet::Offline;
    }
    Quiet::Unavailable
}

/// The pull request query of a checkout whose provider is known.
fn query(checkout: &Checkout, settings: &Settings, cancel: &AtomicBool) -> Lookup {
    let Some(provider) = checkout.provider else {
        return Lookup::None;
    };
    let (program, args) = match provider {
        // Each value is a separate argument, and a value starts after `=`, so
        // a branch that starts with `-` is never read as an option.
        Provider::GitHub => (
            &settings.gh,
            vec![
                "pr".to_owned(),
                "list".to_owned(),
                format!("--repo={}/{}", checkout.host, checkout.project),
                "--state=open".to_owned(),
                format!("--head={}", checkout.branch),
                "--limit=20".to_owned(),
                "--json=number,title,url,reviewDecision,statusCheckRollup,isCrossRepository"
                    .to_owned(),
            ],
        ),
        Provider::GitLab => (
            &settings.glab,
            vec![
                "api".to_owned(),
                format!("--hostname={}", checkout.host),
                format!(
                    "projects/{}/merge_requests?state=opened&source_branch={}&per_page=20",
                    encode(&checkout.project),
                    encode(&checkout.branch)
                ),
            ],
        ),
    };
    let output = match run(program, &args, settings, cancel) {
        Ok(output) => output,
        Err(quiet) => return Lookup::Quiet(quiet),
    };
    if !output.success {
        return Lookup::Quiet(classify(&output));
    }
    match provider {
        Provider::GitHub => parse_github(&output.stdout, &checkout.host),
        Provider::GitLab => parse_gitlab(&output.stdout, &checkout.host),
    }
}

/// Percent-encodes everything but the unreserved characters, so that `/` in a
/// path or a branch becomes `%2F`.
fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Runs the lookup for `checkout` now, on the current thread, with the timeout
/// of `settings`. A host with no provider is asked about with `glab` first.
pub fn lookup(checkout: &Checkout, settings: &Settings) -> Lookup {
    if checkout.provider.is_some() {
        return query(checkout, settings, &AtomicBool::new(false));
    }
    match probe_host(&checkout.host, settings, &AtomicBool::new(false)) {
        Ok(true) => {
            let mut resolved = checkout.clone();
            resolved.provider = Some(Provider::GitLab);
            query(&resolved, settings, &AtomicBool::new(false))
        }
        Ok(false) => Lookup::None,
        Err(quiet) => Lookup::Quiet(quiet),
    }
}

type Key = (String, String, String);

fn key_of(checkout: &Checkout) -> Key {
    (
        checkout.host.clone(),
        checkout.project.clone(),
        checkout.branch.clone(),
    )
}

/// How often the scheduler checks the clock while a request waits. When nothing
/// waits, the scheduler sleeps without a time limit until it is notified.
const WAIT_POLL: Duration = Duration::from_millis(5);

#[derive(Default)]
struct State {
    cache: HashMap<Key, (Duration, Lookup)>,
    hosts: HashMap<String, (Duration, bool)>,
    inflight: HashSet<Key>,
    last_start: Option<Duration>,
    /// The last request that waits for the interval. Only one waits.
    waiting: Option<Checkout>,
    /// Workers that may still run. Finished ones are dropped when a new one starts.
    workers: Vec<JoinHandle<()>>,
    shutdown: bool,
}

/// The state that the caller, the scheduler and the workers share.
#[derive(Default)]
struct Shared {
    /// Changed only under `state`, so that a notification is never lost.
    state: Mutex<State>,
    wake: Condvar,
    /// Set by a drop: running programs are killed and no result is stored.
    cancel: AtomicBool,
    /// Held while `on_ready` runs. A drop waits for it, so no call starts after the drop began.
    gate: Mutex<()>,
}

fn lock(shared: &Shared) -> MutexGuard<'_, State> {
    shared.state.lock().unwrap_or_else(PoisonError::into_inner)
}

fn rate_allows(state: &State, now: Duration, min_interval: Duration) -> bool {
    match state.last_start {
        None => true,
        Some(last) => now.saturating_sub(last) >= min_interval,
    }
}

/// The answer that is already known for `checkout`: a fresh cache entry, or a
/// host that `glab` does not know.
fn known_answer(
    state: &State,
    checkout: &Checkout,
    now: Duration,
    ttl: Duration,
) -> Option<Lookup> {
    if let Some((at, result)) = state.cache.get(&key_of(checkout)) {
        if now.saturating_sub(*at) < ttl {
            return Some(result.clone());
        }
    }
    if checkout.provider.is_none() {
        if let Some((at, false)) = state.hosts.get(&checkout.host) {
            if now.saturating_sub(*at) < ttl {
                return Some(Lookup::None);
            }
        }
    }
    None
}

/// The answer for a host, from the cache or from `glab`.
fn cached_host(
    shared: &Shared,
    host: &str,
    settings: &Settings,
    cancel: &AtomicBool,
) -> Result<bool, Quiet> {
    let now = settings.clock.now();
    if let Some((at, known)) = lock(shared).hosts.get(host) {
        if now.saturating_sub(*at) < settings.ttl {
            return Ok(*known);
        }
    }
    let known = probe_host(host, settings, cancel)?;
    let mut state = lock(shared);
    if state.hosts.len() >= HOST_LIMIT {
        state.hosts.clear();
    }
    state
        .hosts
        .insert(host.to_owned(), (settings.clock.now(), known));
    Ok(known)
}

/// Starts the request for `checkout` on a worker thread. The caller holds the lock.
fn start(
    shared: &Arc<Shared>,
    state: &mut State,
    settings: &Settings,
    on_ready: &Arc<dyn Fn() + Send + Sync>,
    checkout: Checkout,
    now: Duration,
) {
    let key = key_of(&checkout);
    state.inflight.insert(key.clone());
    state.last_start = Some(now);
    state.workers.retain(|worker| !worker.is_finished());
    let (shared_w, settings_w, on_ready_w) = (shared.clone(), settings.clone(), on_ready.clone());
    let worker = thread::spawn(move || {
        let cancel = &shared_w.cancel;
        let result = match checkout.provider {
            Some(_) => query(&checkout, &settings_w, cancel),
            None => match cached_host(&shared_w, &checkout.host, &settings_w, cancel) {
                Ok(true) => {
                    let mut resolved = checkout.clone();
                    resolved.provider = Some(Provider::GitLab);
                    query(&resolved, &settings_w, cancel)
                }
                Ok(false) => Lookup::None,
                Err(quiet) => Lookup::Quiet(quiet),
            },
        };
        if cancel.load(Ordering::SeqCst) {
            return;
        }
        {
            let mut state = lock(&shared_w);
            state.inflight.remove(&key);
            let at = settings_w.clock.now();
            if state.cache.len() >= CACHE_LIMIT {
                let ttl = settings_w.ttl;
                state.cache.retain(|_, (t, _)| at.saturating_sub(*t) < ttl);
            }
            state.cache.insert(key, (at, result));
        }
        shared_w.wake.notify_all();
        let _gate = shared_w.gate.lock().unwrap_or_else(PoisonError::into_inner);
        if !cancel.load(Ordering::SeqCst) {
            on_ready_w();
        }
    });
    state.workers.push(worker);
}

/// The scheduler: starts the waiting request once the interval has passed.
/// It runs on its own thread, so no caller has to ask again.
fn schedule(shared: Arc<Shared>, settings: Settings, on_ready: Arc<dyn Fn() + Send + Sync>) {
    let mut state = lock(&shared);
    loop {
        if state.shutdown {
            return;
        }
        let now = settings.clock.now();
        let waiting = state.waiting.is_some();
        if waiting && rate_allows(&state, now, settings.min_interval) {
            if let Some(checkout) = state.waiting.take() {
                let key = key_of(&checkout);
                let known = known_answer(&state, &checkout, now, settings.ttl).is_some();
                if !known && !state.inflight.contains(&key) {
                    start(&shared, &mut state, &settings, &on_ready, checkout, now);
                }
            }
            shared.wake.notify_all();
            continue;
        }
        state = if waiting {
            shared
                .wake
                .wait_timeout(state, WAIT_POLL)
                .unwrap_or_else(PoisonError::into_inner)
                .0
        } else {
            shared
                .wake
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner)
        };
    }
}

/// What [`Lookups::look`] found with one read of a folder.
pub struct Look {
    pub checkout: Option<Checkout>,
    pub status: Status,
    /// The clock time at which the cached answer was stored, when the cache
    /// holds one. It expires after the time to live.
    pub stored_at: Option<Duration>,
}

/// The lookups of all folders, with the cache, the request limit and the
/// worker threads.
pub struct Lookups {
    settings: Settings,
    on_ready: Arc<dyn Fn() + Send + Sync>,
    shared: Arc<Shared>,
    scheduler: Option<JoinHandle<()>>,
}

impl Lookups {
    /// `on_ready` is called on the worker thread once for each finished request,
    /// after its result is in the cache and no lock is held. It may call
    /// [`Lookups::request`]. A request that waits for the interval is started by
    /// the lookup itself when the interval has passed.
    pub fn new(settings: Settings, on_ready: Arc<dyn Fn() + Send + Sync>) -> Self {
        let shared = Arc::new(Shared::default());
        let scheduler = {
            let (shared, settings, on_ready) = (shared.clone(), settings.clone(), on_ready.clone());
            thread::spawn(move || schedule(shared, settings, on_ready))
        };
        Self {
            settings,
            on_ready,
            shared,
            scheduler: Some(scheduler),
        }
    }

    /// Returns the result for `folder` if it is cached, or starts a background
    /// request and returns [`Status::Pending`]. Never waits for a program. It
    /// reads the checkout of the folder, and a disk can be late.
    pub fn request(&self, folder: &Path) -> Status {
        self.look(folder).status
    }

    /// As [`Self::request`], with what one read of the folder also gives.
    pub fn look(&self, folder: &Path) -> Look {
        let checkout = checkout_for(folder);
        let (status, stored_at) = match &checkout {
            Some(checkout) => self.look_up(checkout),
            None => (Status::Ready(Lookup::None), None),
        };
        Look {
            checkout,
            status,
            stored_at,
        }
    }

    fn look_up(&self, checkout: &Checkout) -> (Status, Option<Duration>) {
        let now = self.settings.clock.now();
        let mut state = lock(&self.shared);
        if let Some(result) = known_answer(&state, checkout, now, self.settings.ttl) {
            let stored_at = state.cache.get(&key_of(checkout)).map(|(at, _)| *at);
            return (Status::Ready(result), stored_at);
        }
        if state.shutdown || state.inflight.contains(&key_of(checkout)) {
            return (Status::Pending, None);
        }
        if rate_allows(&state, now, self.settings.min_interval) {
            start(
                &self.shared,
                &mut state,
                &self.settings,
                &self.on_ready,
                checkout.clone(),
                now,
            );
        } else {
            // Only the last folder waits: a walk over many tabs starts one request.
            state.waiting = Some(checkout.clone());
            self.shared.wake.notify_all();
        }
        (Status::Pending, None)
    }

    /// Waits until the started requests have finished, and the waiting request,
    /// if any, has been started and has finished.
    pub fn settle(&self) {
        let mut state = lock(&self.shared);
        loop {
            let due = state.waiting.is_some()
                && rate_allows(
                    &state,
                    self.settings.clock.now(),
                    self.settings.min_interval,
                );
            if state.inflight.is_empty() && !due {
                break;
            }
            state = self
                .shared
                .wake
                .wait_timeout(state, WAIT_POLL)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        let workers = std::mem::take(&mut state.workers);
        drop(state);
        for worker in workers {
            let _ = worker.join();
        }
    }
}

impl Drop for Lookups {
    /// Cancels the running programs, ends the scheduler and joins the workers.
    /// No result is stored and no `on_ready` call starts after this begins.
    fn drop(&mut self) {
        let workers = {
            let mut state = lock(&self.shared);
            state.shutdown = true;
            state.waiting = None;
            std::mem::take(&mut state.workers)
        };
        self.shared.cancel.store(true, Ordering::SeqCst);
        self.shared.wake.notify_all();
        // A callback in progress finishes first; none starts after the cancel.
        drop(
            self.shared
                .gate
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        if let Some(scheduler) = self.scheduler.take() {
            let _ = scheduler.join();
        }
        for worker in workers {
            let _ = worker.join();
        }
    }
}
