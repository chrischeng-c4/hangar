//! Finds the pull request (GitHub) or merge request (GitLab) of a folder's
//! branch, and the state of its checks. See `docs/pull-request-lookup.md`.
//!
//! The folder is read without running `git` and without taking
//! `.git/index.lock`. The network is reached only through the user's own `gh`
//! or `glab`, started with an argument list, on worker threads with a cache,
//! a limit on the request rate and a timeout.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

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
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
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
    /// Program used for GitLab.
    pub glab: PathBuf,
    /// The `glab` configuration file, which lists the self-hosted GitLab hosts.
    /// `None` uses the default location of `glab`.
    pub glab_config: Option<PathBuf>,
    /// A started program that runs longer than this is killed.
    pub timeout: Duration,
    /// How long a result stays in the cache.
    pub ttl: Duration,
    /// The least time between two started requests.
    pub min_interval: Duration,
    /// The clock used for the cache, the rate limit and the timeout.
    pub clock: Arc<dyn Clock>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            gh: PathBuf::from("gh"),
            glab: PathBuf::from("glab"),
            glab_config: None,
            timeout: Duration::from_secs(10),
            ttl: Duration::from_secs(60),
            min_interval: Duration::from_secs(2),
            clock: Arc::new(SystemClock),
        }
    }
}

/// The hosting service of a remote.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Provider {
    GitHub,
    GitLab,
}

/// A recognized remote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    pub provider: Provider,
    /// The lower-case host name, without a port.
    pub host: String,
    /// `owner/repo` for GitHub, the full path for GitLab.
    pub project: String,
    /// The remote URL with any user name and password removed.
    pub url: String,
}

/// The folder's repository and branch, which is the key of the lookup.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Checkout {
    pub provider: Provider,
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
    /// No open pull request or merge request, no remote, or an unknown host.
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
    let _ = url;
    unimplemented!("redact_url")
}

/// Recognizes a remote URL. `gitlab_hosts` lists the self-hosted GitLab hosts
/// that `glab` knows; `gitlab.com` is always GitLab.
pub fn parse_remote(url: &str, gitlab_hosts: &[String]) -> Option<Remote> {
    let _ = (url, gitlab_hosts);
    unimplemented!("parse_remote")
}

/// The self-hosted GitLab host names listed in the `glab` configuration file.
/// Only the host names are kept; no other value of that file is stored.
pub fn glab_hosts(settings: &Settings) -> Vec<String> {
    let _ = settings;
    unimplemented!("glab_hosts")
}

/// The repository and branch of `folder`, or `None` when the folder is not a
/// checkout with a recognized remote on a branch (not a detached HEAD).
pub fn checkout_for(folder: &Path, settings: &Settings) -> Option<Checkout> {
    let _ = (folder, settings);
    unimplemented!("checkout_for")
}

/// Runs the lookup for `checkout` now, on the current thread, with the timeout
/// of `settings`.
pub fn lookup(checkout: &Checkout, settings: &Settings) -> Lookup {
    let _ = (checkout, settings);
    unimplemented!("lookup")
}

/// The lookups of all folders, with the cache, the request limit and the
/// worker threads.
pub struct Lookups {
    settings: Settings,
}

impl Lookups {
    pub fn new(settings: Settings) -> Self {
        Self { settings }
    }

    /// Returns the result for `folder` if it is cached, or starts a background
    /// request and returns [`Status::Pending`]. Never waits for a program.
    pub fn request(&self, folder: &Path) -> Status {
        let _ = (folder, &self.settings);
        unimplemented!("Lookups::request")
    }

    /// Waits until the started background requests have finished.
    pub fn settle(&self) {
        unimplemented!("Lookups::settle")
    }
}
