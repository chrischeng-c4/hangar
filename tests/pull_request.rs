//! Tests for the pull request lookup (issue 65). The `gh` and `glab` programs
//! are stub shell scripts, the clock is a fake clock, and no test makes a
//! network request or depends on the real time.

#[path = "support/home.rs"]
mod home;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use rusterm::pull_request::{
    checkout_for, lookup, parse_remote, redact_url, Checkout, ChecksState, Clock, Lookup, Lookups,
    Provider, PullRequest, Quiet, ReviewState, Settings, Status,
};

/// A clock that moves only when the test moves it, or by `step` on every read.
struct FakeClock {
    millis: AtomicU64,
    step: AtomicU64,
    /// When set, `step` applies only once this file exists.
    gate: Mutex<Option<PathBuf>>,
}

impl FakeClock {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            millis: AtomicU64::new(1_000_000),
            step: AtomicU64::new(0),
            gate: Mutex::new(None),
        })
    }

    fn advance(&self, by: Duration) {
        self.millis
            .fetch_add(by.as_millis() as u64, Ordering::SeqCst);
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Duration {
        let gated_open = match self.gate.lock().unwrap().as_ref() {
            Some(file) => read_pid(file).is_some(),
            None => true,
        };
        let step = if gated_open {
            self.step.load(Ordering::SeqCst)
        } else {
            0
        };
        Duration::from_millis(self.millis.fetch_add(step, Ordering::SeqCst))
    }
}

/// A temporary directory that is removed when the test ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("rusterm-pr-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A stub program. Its files, in its own directory:
/// - `out`, `err`, `code`: stdout, stderr and exit code of a normal call;
/// - `auth_out`, `auth_err`, `auth_code`: the same for `auth` calls (`glab auth status`);
/// - `args`: the arguments of every call; `count`: the number of calls;
/// - `pid`: the process id of the stub; `hold`: while it exists, the stub waits
///   (at most 20 seconds); `spawn`: when it exists, the stub starts a
///   long-running child, whose id is written to `child`; `late`: when it
///   exists, both ids are written a moment after their files are made, as a
///   shell does that has to wait between the two.
struct Stub {
    dir: PathBuf,
    program: PathBuf,
}

impl Stub {
    fn new(scratch: &Scratch, name: &str) -> Self {
        let dir = scratch.path().join(format!("stub-{name}"));
        fs::create_dir_all(&dir).unwrap();
        let program = dir.join(name);
        let script = format!(
            r#"#!/bin/sh
d='{d}'
n=$(cat "$d/count" 2>/dev/null || echo 0)
echo $((n + 1)) > "$d/count"
printf '%s\n' "$@" >> "$d/args"
echo '--' >> "$d/args"
case "$1" in auth) p=auth_ ;; *) p= ;; esac
late() {{ if [ -f "$d/late" ]; then sleep 0.3; fi; }}
{{ late; echo $$; }} > "$d/pid"
printenv PATH > "$d/envpath"
if [ -f "$d/spawn" ]; then sleep 30 & {{ late; echo $!; }} > "$d/child"; fi
if [ -f "$d/session" ]; then perl -MPOSIX -e 'POSIX::setsid(); open(my $f, ">", $ARGV[0]); close $f; exec "sleep", "30"' "$d/ready" & echo $! > "$d/child"; j=0; while [ ! -f "$d/ready" ] && [ $j -lt 100 ]; do sleep 0.02; j=$((j + 1)); done; fi
i=0
while [ -f "$d/hold" ] && [ $i -lt 400 ]; do sleep 0.05; i=$((i + 1)); done
cat "$d/$p"out 2>/dev/null
cat "$d/$p"err 1>&2
exit "$(cat "$d/$p"code 2>/dev/null || echo 0)"
"#,
            d = dir.display()
        );
        fs::write(&program, script).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        Self { dir, program }
    }

    fn respond(&self, out: &str, err: &str, code: i32) {
        fs::write(self.dir.join("out"), out).unwrap();
        fs::write(self.dir.join("err"), err).unwrap();
        fs::write(self.dir.join("code"), code.to_string()).unwrap();
    }

    fn respond_auth(&self, out: &str, err: &str, code: i32) {
        fs::write(self.dir.join("auth_out"), out).unwrap();
        fs::write(self.dir.join("auth_err"), err).unwrap();
        fs::write(self.dir.join("auth_code"), code.to_string()).unwrap();
    }

    fn hold(&self) {
        fs::write(self.dir.join("hold"), "").unwrap();
    }

    fn release(&self) {
        let _ = fs::remove_file(self.dir.join("hold"));
    }

    /// The stub makes the files of its process ids before it writes them.
    fn write_ids_late(&self) {
        fs::write(self.dir.join("late"), "").unwrap();
    }

    fn spawn_child(&self) {
        fs::write(self.dir.join("spawn"), "").unwrap();
    }

    /// The stub starts a child in a new session that keeps the output open.
    fn spawn_session(&self) {
        fs::write(self.dir.join("session"), "").unwrap();
    }

    fn calls(&self) -> usize {
        fs::read_to_string(self.dir.join("count"))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0)
    }

    fn args(&self) -> String {
        fs::read_to_string(self.dir.join("args")).unwrap_or_default()
    }

    fn pid(&self) -> Option<u32> {
        read_pid(&self.dir.join("pid"))
    }

    fn child_pid(&self) -> Option<u32> {
        read_pid(&self.dir.join("child"))
    }
}

fn read_pid(path: &Path) -> Option<u32> {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| s.trim().parse().ok())
}

/// Whether a process with this id is still running. A zombie counts as gone.
fn alive(pid: u32) -> bool {
    let out = Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let stat = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    !stat.is_empty() && !stat.starts_with('Z')
}

/// Settings that use the stubs and the fake clock.
fn settings(gh: &Stub, glab: &Stub, clock: &Arc<FakeClock>) -> Settings {
    Settings {
        gh: gh.program.clone(),
        glab: glab.program.clone(),
        timeout: Duration::from_secs(5),
        ttl: Duration::from_secs(60),
        min_interval: Duration::from_secs(2),
        clock: clock.clone(),
        search_path: Vec::new(),
    }
}

fn noop() -> Arc<dyn Fn() + Send + Sync> {
    Arc::new(|| {})
}

/// A repository folder with `HEAD` on `branch` and an `origin` remote.
fn repo_folder(scratch: &Scratch, name: &str, branch: &str, remote: &str) -> PathBuf {
    let root = scratch.path().join(name);
    let git = root.join(".git");
    fs::create_dir_all(git.join("sub")).unwrap();
    fs::write(git.join("HEAD"), format!("ref: refs/heads/{branch}\n")).unwrap();
    fs::write(
        git.join("config"),
        format!(
            "[remote \"origin\"]\n\turl = {remote}\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n"
        ),
    )
    .unwrap();
    root
}

const GH_FOUND: &str = r#"[{"number":65,"title":"Inspector: show the pull request","url":"https://github.com/owner/repo/pull/65","reviewDecision":"APPROVED","statusCheckRollup":[{"__typename":"CheckRun","status":"COMPLETED","conclusion":"SUCCESS"},{"__typename":"StatusContext","state":"SUCCESS"}]}]"#;

const GL_FOUND: &str = r#"[{"iid":7,"title":"Add lookup","web_url":"https://gitlab.example.com/team/app/-/merge_requests/7","head_pipeline":{"status":"success"}}]"#;

fn found(number: u64, review: ReviewState, checks: ChecksState) -> Lookup {
    Lookup::Found(PullRequest {
        number,
        title: "Inspector: show the pull request".to_owned(),
        review,
        checks,
        link: Some(format!("https://github.com/owner/repo/pull/{number}")),
    })
}

fn github(branch: &str) -> Checkout {
    Checkout {
        provider: Some(Provider::GitHub),
        host: "github.com".to_owned(),
        project: "owner/repo".to_owned(),
        branch: branch.to_owned(),
        remote_url: "https://github.com/owner/repo.git".to_owned(),
    }
}

fn gitlab(host: &str, project: &str, branch: &str) -> Checkout {
    Checkout {
        provider: Some(Provider::GitLab),
        host: host.to_owned(),
        project: project.to_owned(),
        branch: branch.to_owned(),
        remote_url: format!("https://{host}/{project}.git"),
    }
}

// ---- Remotes (criterion 1) -------------------------------------------------

#[test]
fn github_remotes_in_ssh_and_https_forms_are_recognized() {
    let urls = [
        "git@github.com:owner/repo.git",
        "git@github.com:owner/repo",
        "ssh://git@github.com/owner/repo.git",
        "https://github.com/owner/repo",
        "https://github.com/owner/repo.git",
        "https://github.com/owner/repo/",
    ];
    for url in urls {
        let remote = parse_remote(url).unwrap_or_else(|| panic!("not recognized: {url}"));
        assert_eq!(remote.provider, Some(Provider::GitHub), "{url}");
        assert_eq!(remote.host, "github.com", "{url}");
        assert_eq!(remote.project, "owner/repo", "{url}");
    }
}

#[test]
fn gitlab_com_remotes_in_ssh_and_https_forms_keep_nested_groups() {
    let urls = [
        "git@gitlab.com:group/sub/project.git",
        "ssh://git@gitlab.com/group/sub/project.git",
        "https://gitlab.com/group/sub/project",
        "ssh://git@gitlab.com:2222/group/sub/project.git",
    ];
    for url in urls {
        let remote = parse_remote(url).unwrap_or_else(|| panic!("not recognized: {url}"));
        assert_eq!(remote.provider, Some(Provider::GitLab), "{url}");
        assert_eq!(remote.host, "gitlab.com", "{url}");
        assert_eq!(remote.project, "group/sub/project", "{url}");
    }
}

#[test]
fn other_hosts_have_no_provider_until_glab_is_asked() {
    let remote = parse_remote("git@gitlab.example.com:team/app.git").unwrap();
    assert_eq!(remote.provider, None);
    assert_eq!(remote.host, "gitlab.example.com");
    assert_eq!(remote.project, "team/app");
    assert_eq!(
        parse_remote("https://gitlab.example.com:8443/team/app")
            .unwrap()
            .host,
        "gitlab.example.com"
    );
}

#[test]
fn incomplete_paths_and_unusable_hosts_are_not_remotes() {
    assert_eq!(parse_remote("https://github.com/owner"), None);
    assert_eq!(parse_remote("https://github.com/owner/repo/extra"), None);
    assert_eq!(parse_remote(""), None);
    assert_eq!(parse_remote("git@-evil.example:team/app.git"), None);
    assert_eq!(parse_remote("https://example.com:notaport/a/b"), None);
    assert_eq!(parse_remote("ftp://github.com/owner/repo"), None);
}

#[test]
fn credentials_are_removed_from_a_remote_url() {
    let url = "https://user:s3cret-token@github.com/owner/repo.git";
    let remote = parse_remote(url).unwrap();
    assert_eq!(remote.url, "https://github.com/owner/repo.git");
    assert_eq!(redact_url(url), "https://github.com/owner/repo.git");
    assert!(!remote.url.contains("s3cret"));
    assert!(!remote.url.contains("user:"));
}

// ---- Checkouts (criteria 2 and 3) ------------------------------------------

#[test]
fn reads_branch_and_remote_of_a_repository_folder_and_its_subfolders() {
    let scratch = Scratch::new("checkout");
    let root = repo_folder(
        &scratch,
        "repo",
        "feat/issue-65-pr-lookup",
        "git@github.com:owner/repo.git",
    );
    let expected = Checkout {
        provider: Some(Provider::GitHub),
        host: "github.com".to_owned(),
        project: "owner/repo".to_owned(),
        branch: "feat/issue-65-pr-lookup".to_owned(),
        remote_url: "git@github.com:owner/repo.git".to_owned(),
    };
    assert_eq!(checkout_for(&root), Some(expected.clone()));
    assert_eq!(checkout_for(&root.join(".git").join("sub")), Some(expected));
}

#[test]
fn linked_worktree_uses_its_own_head_and_the_remote_of_the_common_directory() {
    let scratch = Scratch::new("worktree");
    let main = repo_folder(
        &scratch,
        "main",
        "main",
        "https://github.com/owner/repo.git",
    );
    let wt_git = main.join(".git").join("worktrees").join("wt1");
    fs::create_dir_all(&wt_git).unwrap();
    fs::write(wt_git.join("HEAD"), "ref: refs/heads/fix/linked\n").unwrap();
    fs::write(wt_git.join("commondir"), "../..\n").unwrap();

    let wt = scratch.path().join("wt1");
    fs::create_dir_all(wt.join("src")).unwrap();
    fs::write(wt.join(".git"), format!("gitdir: {}\n", wt_git.display())).unwrap();

    let found = checkout_for(&wt.join("src")).expect("linked worktree");
    assert_eq!(found.branch, "fix/linked");
    assert_eq!(found.project, "owner/repo");
    assert_eq!(found.remote_url, "https://github.com/owner/repo.git");
}

#[test]
fn branch_remote_setting_wins_over_origin() {
    let scratch = Scratch::new("branch-remote");
    let root = repo_folder(
        &scratch,
        "repo",
        "topic",
        "https://github.com/owner/origin.git",
    );
    fs::write(
        root.join(".git").join("config"),
        "[remote \"origin\"]\n\turl = https://github.com/owner/origin.git\n\
         [remote \"upstream\"]\n\turl = https://github.com/team/upstream.git\n\
         [branch \"topic\"]\n\tremote = upstream\n",
    )
    .unwrap();
    assert_eq!(checkout_for(&root).unwrap().project, "team/upstream");
}

#[test]
fn folder_without_remote_or_on_a_detached_head_has_no_checkout() {
    let scratch = Scratch::new("no-checkout");

    let plain = scratch.path().join("plain");
    fs::create_dir_all(plain.join(".git")).unwrap();
    fs::write(plain.join(".git").join("HEAD"), "ref: refs/heads/main\n").unwrap();
    assert_eq!(checkout_for(&plain), None);

    let detached = repo_folder(
        &scratch,
        "detached",
        "main",
        "https://github.com/owner/repo.git",
    );
    fs::write(
        detached.join(".git").join("HEAD"),
        "13cd13614b983f19f32ea645799da668effaa591\n",
    )
    .unwrap();
    assert_eq!(checkout_for(&detached), None);

    assert_eq!(checkout_for(scratch.path()), None);
}

// ---- Lookups (criteria 1, 3, 4, 7) -----------------------------------------

#[test]
fn github_pull_request_is_found_with_review_checks_and_link() {
    let scratch = Scratch::new("gh-found");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&gh, &glab, &clock);
    gh.respond(GH_FOUND, "", 0);

    assert_eq!(
        lookup(&github("feat/issue-65-pr-lookup"), &settings),
        found(65, ReviewState::Approved, ChecksState::Passing)
    );
    assert_eq!(gh.calls(), 1);
    assert_eq!(glab.calls(), 0);
}

#[test]
fn checks_state_is_failing_when_any_check_failed_and_pending_while_running() {
    let scratch = Scratch::new("gh-checks");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&gh, &glab, &clock);

    let failing = r#"[{"number":3,"title":"Inspector: show the pull request","url":"https://github.com/owner/repo/pull/3","reviewDecision":"","statusCheckRollup":[{"status":"COMPLETED","conclusion":"SUCCESS"},{"status":"COMPLETED","conclusion":"FAILURE"}]}]"#;
    gh.respond(failing, "", 0);
    assert_eq!(
        lookup(&github("a"), &settings),
        found(3, ReviewState::None, ChecksState::Failing)
    );

    let running = r#"[{"number":4,"title":"Inspector: show the pull request","url":"https://github.com/owner/repo/pull/4","reviewDecision":"REVIEW_REQUIRED","statusCheckRollup":[{"status":"IN_PROGRESS","conclusion":""},{"__typename":"StatusContext","state":"PENDING"}]}]"#;
    gh.respond(running, "", 0);
    assert_eq!(
        lookup(&github("b"), &settings),
        found(4, ReviewState::ReviewRequired, ChecksState::Pending)
    );

    let no_checks = r#"[{"number":5,"title":"Inspector: show the pull request","url":"https://github.com/owner/repo/pull/5","reviewDecision":"CHANGES_REQUESTED","statusCheckRollup":[]}]"#;
    gh.respond(no_checks, "", 0);
    assert_eq!(
        lookup(&github("c"), &settings),
        found(5, ReviewState::ChangesRequested, ChecksState::None)
    );
}

#[test]
fn branch_without_pull_request_is_none_and_not_an_error() {
    let scratch = Scratch::new("gh-none");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&gh, &glab, &clock);
    gh.respond("[]", "", 0);
    assert_eq!(lookup(&github("main"), &settings), Lookup::None);
}

#[test]
fn link_on_another_host_is_not_returned_but_the_pull_request_is() {
    let scratch = Scratch::new("gh-link");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&gh, &glab, &clock);
    gh.respond(
        r#"[{"number":9,"title":"Inspector: show the pull request","url":"https://evil.example.net/owner/repo/pull/9","reviewDecision":"","statusCheckRollup":[]}]"#,
        "",
        0,
    );
    let result = lookup(&github("x"), &settings);
    let Lookup::Found(pr) = result else {
        panic!("expected a pull request, got {result:?}");
    };
    assert_eq!(pr.number, 9);
    assert_eq!(pr.link, None);
}

#[test]
fn title_is_cleaned_of_control_characters_and_limited_in_length() {
    let scratch = Scratch::new("gh-title");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&gh, &glab, &clock);
    let long = "a".repeat(300);
    gh.respond(
        &format!(
            r#"[{{"number":1,"title":"bad\u001b[31m\u0007 {long}","url":"https://github.com/owner/repo/pull/1","reviewDecision":"","statusCheckRollup":[]}}]"#
        ),
        "",
        0,
    );
    let Lookup::Found(pr) = lookup(&github("x"), &settings) else {
        panic!("expected a pull request");
    };
    assert!(!pr.title.chars().any(char::is_control), "{:?}", pr.title);
    assert!(pr.title.chars().count() <= 200);
    assert!(pr.title.starts_with("bad"));
}

#[test]
fn branch_name_starting_with_dash_or_with_shell_characters_is_only_a_value() {
    let scratch = Scratch::new("gh-argv");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&gh, &glab, &clock);
    gh.respond("[]", "", 0);

    let marker = scratch.path().join("PWNED");
    let branch = format!(
        "-x; touch {} #$(touch {})",
        marker.display(),
        marker.display()
    );
    assert_eq!(lookup(&github(&branch), &settings), Lookup::None);

    let args = gh.args();
    assert!(
        args.lines()
            .any(|l| l.starts_with("--head=") && l.contains("-x;")),
        "{args}"
    );
    assert!(
        !args
            .lines()
            .any(|l| l.starts_with('-') && !l.starts_with("--") && !l.is_empty()),
        "{args}"
    );
    assert!(!marker.exists(), "a shell ran the branch name");
}

#[test]
fn gitlab_merge_request_is_found_through_glab_api_with_encoded_path_and_branch() {
    let scratch = Scratch::new("glab-found");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&gh, &glab, &clock);
    glab.respond(
        r#"[{"iid":7,"title":"Add lookup","web_url":"https://gitlab.example.com/group/sub/proj/-/merge_requests/7","head_pipeline":{"status":"success"}}]"#,
        "",
        0,
    );
    assert_eq!(
        lookup(
            &gitlab("gitlab.example.com", "group/sub/proj", "feat/x"),
            &settings
        ),
        Lookup::Found(PullRequest {
            number: 7,
            title: "Add lookup".to_owned(),
            review: ReviewState::Unknown,
            checks: ChecksState::Passing,
            link: Some("https://gitlab.example.com/group/sub/proj/-/merge_requests/7".to_owned()),
        })
    );
    let args = glab.args();
    assert!(args.contains("--hostname=gitlab.example.com"), "{args}");
    assert!(
        args.contains("projects/group%2Fsub%2Fproj/merge_requests"),
        "{args}"
    );
    assert!(args.contains("source_branch=feat%2Fx"), "{args}");
    assert_eq!(gh.calls(), 0);
}

// ---- Self-hosted hosts, decided by glab (criteria 1 and 3) -----------------

#[test]
fn self_hosted_host_known_to_glab_is_asked_once_and_then_queried() {
    let scratch = Scratch::new("self-known");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let lookups = Lookups::new(settings(&gh, &glab, &clock), noop());
    let folder = repo_folder(
        &scratch,
        "repo",
        "feat/x",
        "git@gitlab.example.com:team/app.git",
    );
    glab.respond_auth("", "", 0);
    glab.respond(GL_FOUND, "", 0);

    assert_eq!(lookups.request(&folder), Status::Pending);
    lookups.settle();
    assert_eq!(
        lookups.request(&folder),
        Status::Ready(Lookup::Found(PullRequest {
            number: 7,
            title: "Add lookup".to_owned(),
            review: ReviewState::Unknown,
            checks: ChecksState::Passing,
            link: Some("https://gitlab.example.com/team/app/-/merge_requests/7".to_owned()),
        }))
    );
    lookups.settle();
    assert_eq!(glab.calls(), 2, "one question for the host, one query");
    let args = glab.args();
    assert!(args.contains("--hostname=gitlab.example.com"), "{args}");
    assert!(!args.contains("show-token"), "{args}");
    assert!(!args.contains("--show-token"), "{args}");
}

#[test]
fn host_glab_does_not_know_gives_no_line_and_no_error() {
    let scratch = Scratch::new("self-unknown");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let lookups = Lookups::new(settings(&gh, &glab, &clock), noop());
    let folder = repo_folder(
        &scratch,
        "repo",
        "feat/x",
        "git@bitbucket.org:owner/repo.git",
    );
    glab.respond_auth(
        "",
        "ERROR  X bitbucket.org has not been authenticated with glab\n",
        1,
    );

    assert_eq!(lookups.request(&folder), Status::Pending);
    lookups.settle();
    assert_eq!(lookups.request(&folder), Status::Ready(Lookup::None));

    // The answer for the host is kept: another branch on it asks nothing.
    fs::write(folder.join(".git").join("HEAD"), "ref: refs/heads/other\n").unwrap();
    assert_eq!(lookups.request(&folder), Status::Ready(Lookup::None));
    lookups.settle();
    assert_eq!(glab.calls(), 1, "only the question; no pull request query");
    assert!(!glab.args().contains("projects/"), "{}", glab.args());
}

#[test]
fn glab_missing_for_a_self_hosted_host_gives_no_line_and_no_error() {
    let scratch = Scratch::new("self-no-glab");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let mut settings = settings(&gh, &glab, &clock);
    settings.glab = scratch.path().join("no-such-glab");
    assert_eq!(
        lookup(
            &checkout_for_test(&scratch, "git@gitlab.example.com:team/app.git"),
            &settings
        ),
        Lookup::None
    );
    assert_eq!(gh.calls(), 0);
}

fn checkout_for_test(scratch: &Scratch, remote: &str) -> Checkout {
    let root = repo_folder(scratch, "probe-repo", "feat/x", remote);
    checkout_for(&root).expect("checkout")
}

#[test]
fn a_known_host_that_cannot_be_reached_is_offline() {
    let scratch = Scratch::new("self-offline");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&gh, &glab, &clock);
    let offline = "dial tcp: lookup gitlab.example.com: no such host\n";
    glab.respond_auth("", offline, 1);
    glab.respond("", offline, 1);
    assert_eq!(
        lookup(
            &checkout_for_test(&scratch, "git@gitlab.example.com:team/app.git"),
            &settings
        ),
        Lookup::Quiet(Quiet::Offline)
    );
}

#[test]
fn the_host_answer_is_cached_per_host() {
    let scratch = Scratch::new("self-cache");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let lookups = Lookups::new(settings(&gh, &glab, &clock), noop());
    let folder = repo_folder(
        &scratch,
        "repo",
        "feat/one",
        "git@gitlab.example.com:team/app.git",
    );
    glab.respond_auth("", "", 0);
    glab.respond(GL_FOUND, "", 0);

    assert_eq!(lookups.request(&folder), Status::Pending);
    lookups.settle();
    assert_eq!(glab.calls(), 2);

    // Another branch on the same host, after the request interval.
    clock.advance(Duration::from_secs(2));
    fs::write(
        folder.join(".git").join("HEAD"),
        "ref: refs/heads/feat/two\n",
    )
    .unwrap();
    assert_eq!(lookups.request(&folder), Status::Pending);
    lookups.settle();
    assert_eq!(glab.calls(), 3, "the host is not asked again");
}

// ---- Quiet problems (criterion 4) ------------------------------------------

#[test]
fn missing_program_is_a_quiet_tool_missing() {
    let scratch = Scratch::new("missing");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let mut settings = settings(&gh, &glab, &clock);
    settings.gh = scratch.path().join("no-such-gh");
    assert_eq!(
        lookup(&github("x"), &settings),
        Lookup::Quiet(Quiet::ToolMissing)
    );
}

#[test]
fn signed_out_is_quiet_for_both_programs() {
    let scratch = Scratch::new("signed-out");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&gh, &glab, &clock);
    gh.respond(
        "",
        "To get started with GitHub CLI, please run:  gh auth login\n",
        4,
    );
    assert_eq!(
        lookup(&github("x"), &settings),
        Lookup::Quiet(Quiet::SignedOut)
    );

    glab.respond(
        "",
        "You are not logged in to any GitLab hosts. To log in, run: glab auth login\n",
        1,
    );
    assert_eq!(
        lookup(&gitlab("gitlab.com", "team/app", "x"), &settings),
        Lookup::Quiet(Quiet::SignedOut)
    );
}

#[test]
fn offline_is_quiet() {
    let scratch = Scratch::new("offline");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&gh, &glab, &clock);
    gh.respond(
        "",
        "error connecting to api.github.com\ncheck your internet connection: dial tcp: lookup api.github.com: no such host\n",
        1,
    );
    assert_eq!(
        lookup(&github("x"), &settings),
        Lookup::Quiet(Quiet::Offline)
    );
}

#[test]
fn other_failures_and_unreadable_output_are_quiet_unavailable() {
    let scratch = Scratch::new("unavailable");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&gh, &glab, &clock);
    gh.respond("", "something odd\n", 1);
    assert_eq!(
        lookup(&github("x"), &settings),
        Lookup::Quiet(Quiet::Unavailable)
    );
    gh.respond("not json at all", "", 0);
    assert_eq!(
        lookup(&github("x"), &settings),
        Lookup::Quiet(Quiet::Unavailable)
    );
}

#[test]
fn a_program_that_runs_too_long_is_killed_with_what_it_started() {
    let scratch = Scratch::new("timeout");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let mut settings = settings(&gh, &glab, &clock);
    // Every read of the clock moves it 1 second on, so a 2.5 second limit is
    // reached after a few polls without waiting for real time.
    clock.step.store(1_000, Ordering::SeqCst);
    // The clock starts to move only when the stub has written the id of its
    // child, so the timeout cannot end the stub before that.
    *clock.gate.lock().unwrap() = Some(gh.dir.join("child"));
    settings.timeout = Duration::from_millis(2_500);
    gh.respond(GH_FOUND, "", 0);
    gh.spawn_child();
    gh.write_ids_late();
    gh.hold();

    assert_eq!(
        lookup(&github("x"), &settings),
        Lookup::Quiet(Quiet::Timeout)
    );

    let pid = gh.pid().expect("the stub started");
    let child = gh.child_pid().expect("the stub started a child");
    for pid in [pid, child] {
        let mut waited = 0;
        while alive(pid) && waited < 100 {
            std::thread::sleep(Duration::from_millis(20));
            waited += 1;
        }
        assert!(
            !alive(pid),
            "process {pid} is still running after the timeout"
        );
    }
    gh.release();
}

// ---- Background lookups (criteria 5 and 6) ---------------------------------

#[test]
fn folder_without_a_checkout_is_ready_at_once_and_starts_no_program() {
    let scratch = Scratch::new("bg-none");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let lookups = Lookups::new(settings(&gh, &glab, &clock), noop());
    assert_eq!(lookups.request(scratch.path()), Status::Ready(Lookup::None));
    let plain = scratch.path().join("plain");
    fs::create_dir_all(plain.join(".git")).unwrap();
    fs::write(plain.join(".git").join("HEAD"), "ref: refs/heads/main\n").unwrap();
    assert_eq!(lookups.request(&plain), Status::Ready(Lookup::None));
    lookups.settle();
    assert_eq!(gh.calls(), 0);
    assert_eq!(glab.calls(), 0);
}

#[test]
fn a_slow_program_never_blocks_the_caller() {
    let scratch = Scratch::new("bg-slow");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let lookups = Lookups::new(settings(&gh, &glab, &clock), noop());
    let folder = repo_folder(&scratch, "repo", "feat/x", "git@github.com:owner/repo.git");
    gh.respond(GH_FOUND, "", 0);
    gh.hold();

    assert_eq!(lookups.request(&folder), Status::Pending);
    gh.release();
    lookups.settle();
    assert_eq!(
        lookups.request(&folder),
        Status::Ready(found(65, ReviewState::Approved, ChecksState::Passing))
    );
    assert_eq!(gh.calls(), 1);
}

#[test]
fn quick_repeated_selections_start_one_request_and_then_use_the_cache() {
    let scratch = Scratch::new("bg-cache");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let lookups = Lookups::new(settings(&gh, &glab, &clock), noop());
    let folder = repo_folder(&scratch, "repo", "feat/x", "git@github.com:owner/repo.git");
    gh.respond(GH_FOUND, "", 0);
    gh.hold();

    for _ in 0..10 {
        assert_eq!(lookups.request(&folder), Status::Pending);
    }
    gh.release();
    lookups.settle();
    for _ in 0..10 {
        assert_eq!(
            lookups.request(&folder),
            Status::Ready(found(65, ReviewState::Approved, ChecksState::Passing))
        );
    }
    lookups.settle();
    assert_eq!(gh.calls(), 1, "one request for one key");
}

#[test]
fn cached_result_expires_after_its_time_to_live() {
    let scratch = Scratch::new("bg-expiry");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let lookups = Lookups::new(settings(&gh, &glab, &clock), noop());
    let folder = repo_folder(&scratch, "repo", "feat/x", "git@github.com:owner/repo.git");
    gh.respond("[]", "", 0);

    assert_eq!(lookups.request(&folder), Status::Pending);
    lookups.settle();
    assert_eq!(lookups.request(&folder), Status::Ready(Lookup::None));

    clock.advance(Duration::from_secs(59));
    assert_eq!(lookups.request(&folder), Status::Ready(Lookup::None));
    assert_eq!(gh.calls(), 1);

    clock.advance(Duration::from_secs(2));
    assert_eq!(lookups.request(&folder), Status::Pending);
    lookups.settle();
    assert_eq!(gh.calls(), 2);
}

#[test]
fn request_rate_is_limited_and_a_changed_branch_is_a_new_key() {
    let scratch = Scratch::new("bg-rate");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let lookups = Lookups::new(settings(&gh, &glab, &clock), noop());
    let folder = repo_folder(
        &scratch,
        "repo",
        "branch-one",
        "git@github.com:owner/repo.git",
    );
    gh.respond("[]", "", 0);

    assert_eq!(lookups.request(&folder), Status::Pending);
    lookups.settle();

    // The user switches the branch at once: the new key waits for the interval.
    fs::write(
        folder.join(".git").join("HEAD"),
        "ref: refs/heads/branch-two\n",
    )
    .unwrap();
    assert_eq!(lookups.request(&folder), Status::Pending);
    lookups.settle();
    assert_eq!(
        gh.calls(),
        1,
        "the second branch must wait for the interval"
    );

    clock.advance(Duration::from_secs(2));
    assert_eq!(lookups.request(&folder), Status::Pending);
    lookups.settle();
    assert_eq!(gh.calls(), 2);
    assert!(gh.args().contains("--head=branch-two"), "{}", gh.args());
}

#[test]
fn finish_callback_runs_once_per_request_and_a_request_inside_it_is_ready() {
    let scratch = Scratch::new("bg-callback");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let folder = repo_folder(&scratch, "repo", "feat/x", "git@github.com:owner/repo.git");
    gh.respond(GH_FOUND, "", 0);

    let slot: Arc<OnceLock<Lookups>> = Arc::new(OnceLock::new());
    let finished = Arc::new(AtomicUsize::new(0));
    let inside: Arc<Mutex<Vec<Status>>> = Arc::new(Mutex::new(Vec::new()));
    let (slot_in, finished_in, inside_in, folder_in) = (
        slot.clone(),
        finished.clone(),
        inside.clone(),
        folder.clone(),
    );
    let on_ready: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        finished_in.fetch_add(1, Ordering::SeqCst);
        if let Some(lookups) = slot_in.get() {
            let status = lookups.request(&folder_in);
            inside_in.lock().unwrap().push(status);
        }
    });
    slot.set(Lookups::new(settings(&gh, &glab, &clock), on_ready))
        .ok()
        .expect("set once");
    let lookups = slot.get().unwrap();

    assert_eq!(lookups.request(&folder), Status::Pending);
    lookups.settle();
    assert_eq!(
        finished.load(Ordering::SeqCst),
        1,
        "one request, one callback"
    );
    assert_eq!(
        inside.lock().unwrap().clone(),
        vec![Status::Ready(found(
            65,
            ReviewState::Approved,
            ChecksState::Passing
        ))]
    );

    // A cached answer starts no request, so no callback.
    assert_eq!(
        lookups.request(&folder),
        Status::Ready(found(65, ReviewState::Approved, ChecksState::Passing))
    );
    lookups.settle();
    assert_eq!(finished.load(Ordering::SeqCst), 1);
}

// ---- Round 2: waiting requests, search path, forks, sessions ----------------

fn counting_on_ready() -> (Arc<dyn Fn() + Send + Sync>, Arc<AtomicUsize>) {
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    (
        Arc::new(move || {
            seen.fetch_add(1, Ordering::SeqCst);
        }),
        count,
    )
}

#[test]
fn a_waiting_request_starts_by_itself_when_the_interval_has_passed() {
    let scratch = Scratch::new("defer-start");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let (on_ready, finished) = counting_on_ready();
    let lookups = Lookups::new(settings(&gh, &glab, &clock), on_ready);
    let folder = repo_folder(
        &scratch,
        "repo",
        "branch-one",
        "git@github.com:owner/repo.git",
    );
    gh.respond("[]", "", 0);

    assert_eq!(lookups.request(&folder), Status::Pending);
    lookups.settle();
    assert_eq!(finished.load(Ordering::SeqCst), 1);

    fs::write(
        folder.join(".git").join("HEAD"),
        "ref: refs/heads/branch-two\n",
    )
    .unwrap();
    assert_eq!(lookups.request(&folder), Status::Pending);
    assert_eq!(gh.calls(), 1, "rate limited: not started yet");

    // No further request from the caller: the lookup starts it by itself.
    clock.advance(Duration::from_secs(2));
    lookups.settle();
    assert_eq!(gh.calls(), 2, "the waiting request started by itself");
    assert!(gh.args().contains("--head=branch-two"), "{}", gh.args());
    assert_eq!(
        finished.load(Ordering::SeqCst),
        2,
        "on_ready for the finished request"
    );
    assert_eq!(lookups.request(&folder), Status::Ready(Lookup::None));
}

#[test]
fn a_fast_walk_keeps_only_the_last_waiting_folder() {
    let scratch = Scratch::new("defer-walk");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let lookups = Lookups::new(settings(&gh, &glab, &clock), noop());
    let folders: Vec<PathBuf> = (0..4)
        .map(|i| {
            repo_folder(
                &scratch,
                &format!("tab{i}"),
                &format!("b{i}"),
                "git@github.com:owner/repo.git",
            )
        })
        .collect();
    gh.respond("[]", "", 0);

    assert_eq!(lookups.request(&folders[0]), Status::Pending);
    for folder in &folders[1..] {
        assert_eq!(lookups.request(folder), Status::Pending);
    }
    lookups.settle();
    assert_eq!(gh.calls(), 1, "only the first folder was started");

    clock.advance(Duration::from_secs(2));
    lookups.settle();
    assert_eq!(
        gh.calls(),
        2,
        "one request for the waiting walk, not one per tab"
    );
    let args = gh.args();
    assert!(args.contains("--head=b3"), "{args}");
    assert!(
        !args.contains("--head=b1") && !args.contains("--head=b2"),
        "{args}"
    );
}

#[test]
fn dropping_lookups_joins_its_workers_and_drops_the_waiting_request() {
    let scratch = Scratch::new("defer-drop");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let folder_one = repo_folder(&scratch, "one", "b1", "git@github.com:owner/repo.git");
    let folder_two = repo_folder(&scratch, "two", "b2", "git@github.com:owner/repo.git");
    gh.respond("[]", "", 0);
    gh.hold();

    let lookups = Lookups::new(settings(&gh, &glab, &clock), noop());
    assert_eq!(lookups.request(&folder_one), Status::Pending);
    assert_eq!(lookups.request(&folder_two), Status::Pending);
    // The first program must have started before it is released and the lookup dropped.
    wait_for_pid(&gh.dir.join("pid"));
    gh.release();
    drop(lookups);
    assert_eq!(gh.calls(), 1, "the waiting request never started");
}

#[test]
fn a_program_given_by_name_is_found_in_the_search_path_and_the_child_gets_that_path() {
    let scratch = Scratch::new("search-found");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let mut settings = settings(&gh, &glab, &clock);
    settings.gh = PathBuf::from("gh");
    settings.search_path = vec![gh.dir.clone()];
    gh.respond(GH_FOUND, "", 0);

    assert_eq!(
        lookup(&github("x"), &settings),
        found(65, ReviewState::Approved, ChecksState::Passing)
    );
    let envpath = fs::read_to_string(gh.dir.join("envpath")).unwrap();
    assert!(
        envpath
            .trim_end()
            .split(':')
            .any(|d| Path::new(d) == gh.dir),
        "{envpath}"
    );
}

#[test]
fn a_program_not_in_the_search_path_is_a_quiet_tool_missing() {
    let scratch = Scratch::new("search-missing");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let empty = scratch.path().join("empty");
    fs::create_dir_all(&empty).unwrap();
    let mut settings = settings(&gh, &glab, &clock);
    settings.gh = PathBuf::from("gh");
    settings.search_path = vec![empty];
    assert_eq!(
        lookup(&github("x"), &settings),
        Lookup::Quiet(Quiet::ToolMissing)
    );
    assert_eq!(gh.calls(), 0);
}

#[test]
fn pull_requests_from_forks_are_skipped_on_github() {
    let scratch = Scratch::new("gh-forks");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&gh, &glab, &clock);
    gh.respond(
        r#"[{"number":1,"title":"fork","url":"https://github.com/owner/repo/pull/1","reviewDecision":"","statusCheckRollup":[],"isCrossRepository":true},{"number":2,"title":"Inspector: show the pull request","url":"https://github.com/owner/repo/pull/2","reviewDecision":"","statusCheckRollup":[],"isCrossRepository":false}]"#,
        "",
        0,
    );
    assert_eq!(
        lookup(&github("main"), &settings),
        found(2, ReviewState::None, ChecksState::None)
    );
    let args = gh.args();
    assert!(args.contains("--limit=20"), "{args}");
    assert!(args.contains("isCrossRepository"), "{args}");
}

#[test]
fn a_github_result_that_is_only_a_fork_is_none() {
    let scratch = Scratch::new("gh-only-fork");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&gh, &glab, &clock);
    gh.respond(
        r#"[{"number":1,"title":"fork","url":"https://github.com/owner/repo/pull/1","reviewDecision":"","statusCheckRollup":[],"isCrossRepository":true}]"#,
        "",
        0,
    );
    assert_eq!(lookup(&github("main"), &settings), Lookup::None);
}

#[test]
fn gitlab_merge_requests_from_other_projects_are_skipped() {
    let scratch = Scratch::new("glab-forks");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&gh, &glab, &clock);
    glab.respond(
        r#"[{"iid":3,"title":"fork","web_url":"https://gitlab.example.com/team/app/-/merge_requests/3","head_pipeline":null,"source_project_id":42,"target_project_id":7},{"iid":4,"title":"Inspector: show the pull request","web_url":"https://gitlab.example.com/team/app/-/merge_requests/4","head_pipeline":null,"source_project_id":7,"target_project_id":7}]"#,
        "",
        0,
    );
    assert_eq!(
        lookup(&gitlab("gitlab.example.com", "team/app", "x"), &settings),
        Lookup::Found(PullRequest {
            number: 4,
            title: "Inspector: show the pull request".to_owned(),
            review: ReviewState::Unknown,
            checks: ChecksState::None,
            link: Some("https://gitlab.example.com/team/app/-/merge_requests/4".to_owned()),
        })
    );
    assert!(glab.args().contains("per_page=20"), "{}", glab.args());
}

#[test]
fn a_child_in_its_own_session_that_keeps_the_output_open_does_not_hold_the_result() {
    let scratch = Scratch::new("session-child");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&gh, &glab, &clock);
    gh.respond("[]", "", 0);
    gh.spawn_session();

    assert_eq!(lookup(&github("x"), &settings), Lookup::None);
    let child = gh.child_pid().expect("the stub started a child");
    // The child is still running: the result did not wait for it to end.
    assert!(
        alive(child),
        "the child ended first, so the lookup waited for it"
    );
    let _ = Command::new("kill")
        .arg("-9")
        .arg(child.to_string())
        .status();
}

#[test]
fn programs_started_by_the_tool_end_when_it_exits_normally() {
    let scratch = Scratch::new("normal-exit-kill");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&gh, &glab, &clock);
    gh.respond("[]", "", 0);
    gh.spawn_child();

    assert_eq!(lookup(&github("x"), &settings), Lookup::None);
    let child = gh.child_pid().expect("the stub started a child");
    let mut waited = 0;
    while alive(child) && waited < 100 {
        std::thread::sleep(Duration::from_millis(20));
        waited += 1;
    }
    assert!(!alive(child), "the child outlived the tool's program");
}

#[test]
fn glab_unauthenticated_output_is_signed_out() {
    let scratch = Scratch::new("glab-unauth");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&gh, &glab, &clock);
    glab.respond("Unauthenticated.\n", "", 1);
    assert_eq!(
        lookup(&gitlab("gitlab.com", "team/app", "x"), &settings),
        Lookup::Quiet(Quiet::SignedOut)
    );
}

// ---- Round 3: cancel on drop, search folders, private output files ---------

/// Waits, in real time, until a stub has written its process id to `path`. Used
/// only to know that it has started; the clock of the lookup is not involved.
/// The file alone is no sign: a shell makes it before it writes the number.
fn wait_for_pid(path: &Path) -> u32 {
    for _ in 0..500 {
        if let Some(pid) = read_pid(path) {
            return pid;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("no process id in {}", path.display());
}

#[test]
fn drop_cancels_a_running_program_and_returns_at_once() {
    let scratch = Scratch::new("drop-cancel");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let (on_ready, finished) = counting_on_ready();
    let folder = repo_folder(&scratch, "repo", "feat/x", "git@github.com:owner/repo.git");
    gh.respond(GH_FOUND, "", 0);
    gh.write_ids_late();
    gh.hold();

    let lookups = Lookups::new(settings(&gh, &glab, &clock), on_ready);
    assert_eq!(lookups.request(&folder), Status::Pending);
    let pid = wait_for_pid(&gh.dir.join("pid"));

    // The fake clock never moves, so only a cancelled run can end here. The
    // stub holds for 20 seconds; drop must not wait for that.
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        drop(lookups);
        let _ = done_tx.send(());
    });
    done_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("drop waited for the running program");

    let mut waited = 0;
    while alive(pid) && waited < 100 {
        std::thread::sleep(Duration::from_millis(20));
        waited += 1;
    }
    assert!(!alive(pid), "the program is still running after the drop");
    assert_eq!(
        finished.load(Ordering::SeqCst),
        0,
        "no result after the drop began"
    );
}

#[test]
fn empty_and_relative_search_folders_are_ignored_for_the_search_and_the_child_path() {
    let scratch = Scratch::new("search-clean");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let mut settings = settings(&gh, &glab, &clock);
    settings.gh = PathBuf::from("gh");
    settings.search_path = vec![
        PathBuf::from(""),
        PathBuf::from("relative-bin"),
        gh.dir.clone(),
    ];
    gh.respond(GH_FOUND, "", 0);

    assert_eq!(
        lookup(&github("x"), &settings),
        found(65, ReviewState::Approved, ChecksState::Passing)
    );
    let envpath = fs::read_to_string(gh.dir.join("envpath")).unwrap();
    for entry in envpath.trim_end().split(':') {
        assert!(
            Path::new(entry).is_absolute(),
            "not an absolute folder in PATH: {entry:?}"
        );
    }
}

#[test]
fn a_program_only_in_an_empty_or_relative_folder_is_not_started() {
    let scratch = Scratch::new("search-only-relative");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let mut settings = settings(&gh, &glab, &clock);
    settings.gh = PathBuf::from("gh");
    settings.search_path = vec![PathBuf::from(""), PathBuf::from("relative-bin")];
    assert_eq!(
        lookup(&github("x"), &settings),
        Lookup::Quiet(Quiet::ToolMissing)
    );
    assert_eq!(gh.calls(), 0);
}

#[test]
fn output_files_are_readable_only_by_the_user() {
    let scratch = Scratch::new("output-mode");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&gh, &glab, &clock);
    gh.respond("[]", "", 0);
    gh.hold();
    let checkout = github("x");
    let running = std::thread::spawn(move || lookup(&checkout, &settings));
    wait_for_pid(&gh.dir.join("pid"));

    // While the program runs, its output files exist in the temporary folder.
    let prefix = format!("rusterm-pr-{}-", std::process::id());
    let files: Vec<PathBuf> = fs::read_dir(std::env::temp_dir())
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(&prefix))
        })
        .collect();
    gh.release();
    assert_eq!(running.join().unwrap(), Lookup::None);

    assert!(!files.is_empty(), "no output file was seen");
    for file in files {
        let Ok(meta) = fs::metadata(&file) else {
            continue; // removed after the run; the check above covers the others
        };
        assert_eq!(
            meta.permissions().mode() & 0o777,
            0o600,
            "{}",
            file.display()
        );
    }
}
