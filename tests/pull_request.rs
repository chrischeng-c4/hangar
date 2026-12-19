//! Tests for the pull request lookup (issue 65). The `gh` and `glab` programs
//! are stub shell scripts, the clock is a fake clock, and no test makes a
//! network request or depends on the real time.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use hangar::pull_request::{
    checkout_for, glab_hosts, lookup, parse_remote, redact_url, Checkout, ChecksState, Clock,
    Lookup, Lookups, Provider, PullRequest, Quiet, ReviewState, Settings, Status,
};

/// A clock that moves only when the test moves it, or by `step` on every read.
struct FakeClock {
    millis: AtomicU64,
    step: AtomicU64,
}

impl FakeClock {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            millis: AtomicU64::new(1_000_000),
            step: AtomicU64::new(0),
        })
    }

    fn advance(&self, by: Duration) {
        self.millis
            .fetch_add(by.as_millis() as u64, Ordering::SeqCst);
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Duration {
        let step = self.step.load(Ordering::SeqCst);
        Duration::from_millis(self.millis.fetch_add(step, Ordering::SeqCst))
    }
}

/// A temporary directory that is removed when the test ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "hangar-pr-{name}-{}-{n}",
            std::process::id()
        ));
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

/// A stub program. It records its arguments in `args` and its call count in
/// `count`, waits while the `hold` file exists (at most 20 seconds), writes its
/// process id to `pid`, then prints `out` to stdout, `err` to stderr and exits
/// with the code in `code`.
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
i=0
while [ -f "$d/hold" ] && [ $i -lt 400 ]; do sleep 0.05; i=$((i + 1)); done
echo $$ > "$d/pid"
cat "$d/out" 2>/dev/null
cat "$d/err" 2>/dev/null 1>&2
exit "$(cat "$d/code" 2>/dev/null || echo 0)"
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

    fn hold(&self) {
        fs::write(self.dir.join("hold"), "").unwrap();
    }

    fn release(&self) {
        let _ = fs::remove_file(self.dir.join("hold"));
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
        fs::read_to_string(self.dir.join("pid"))
            .ok()
            .and_then(|s| s.trim().parse().ok())
    }
}

/// Settings that use the stubs and the fake clock.
fn settings(scratch: &Scratch, gh: &Stub, glab: &Stub, clock: &Arc<FakeClock>) -> Settings {
    let glab_config = scratch.path().join("glab-config.yml");
    fs::write(
        &glab_config,
        "hosts:\n  gitlab.example.com:\n    api_host: gitlab.example.com\n    token: TEST-ONLY-NOT-A-TOKEN\n",
    )
    .unwrap();
    Settings {
        gh: gh.program.clone(),
        glab: glab.program.clone(),
        glab_config: Some(glab_config),
        timeout: Duration::from_secs(5),
        ttl: Duration::from_secs(60),
        min_interval: Duration::from_secs(2),
        clock: clock.clone(),
    }
}

/// A repository folder with `HEAD` on `branch` and an `origin` remote.
fn repo_folder(scratch: &Scratch, name: &str, branch: &str, remote: &str) -> PathBuf {
    let root = scratch.path().join(name);
    let git = root.join(".git");
    fs::create_dir_all(git.join("sub")).unwrap();
    fs::write(git.join("HEAD"), format!("ref: refs/heads/{branch}\n")).unwrap();
    fs::write(
        git.join("config"),
        format!("[remote \"origin\"]\n\turl = {remote}\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n"),
    )
    .unwrap();
    root
}

const GH_FOUND: &str = r#"[{"number":65,"title":"Inspector: show the pull request","url":"https://github.com/owner/repo/pull/65","reviewDecision":"APPROVED","statusCheckRollup":[{"__typename":"CheckRun","status":"COMPLETED","conclusion":"SUCCESS"},{"__typename":"StatusContext","state":"SUCCESS"}]}]"#;

fn found(number: u64, review: ReviewState, checks: ChecksState) -> Lookup {
    Lookup::Found(PullRequest {
        number,
        title: "Inspector: show the pull request".to_owned(),
        review,
        checks,
        link: Some(format!("https://github.com/owner/repo/pull/{number}")),
    })
}

fn checkout(branch: &str) -> Checkout {
    Checkout {
        provider: Provider::GitHub,
        host: "github.com".to_owned(),
        project: "owner/repo".to_owned(),
        branch: branch.to_owned(),
        remote_url: "https://github.com/owner/repo.git".to_owned(),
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
        let remote = parse_remote(url, &[]).unwrap_or_else(|| panic!("not recognized: {url}"));
        assert_eq!(remote.provider, Provider::GitHub, "{url}");
        assert_eq!(remote.host, "github.com", "{url}");
        assert_eq!(remote.project, "owner/repo", "{url}");
    }
}

#[test]
fn gitlab_remotes_in_ssh_and_https_forms_keep_nested_groups() {
    let urls = [
        "git@gitlab.com:group/sub/project.git",
        "ssh://git@gitlab.com/group/sub/project.git",
        "https://gitlab.com/group/sub/project",
        "ssh://git@gitlab.com:2222/group/sub/project.git",
    ];
    for url in urls {
        let remote = parse_remote(url, &[]).unwrap_or_else(|| panic!("not recognized: {url}"));
        assert_eq!(remote.provider, Provider::GitLab, "{url}");
        assert_eq!(remote.host, "gitlab.com", "{url}");
        assert_eq!(remote.project, "group/sub/project", "{url}");
    }
}

#[test]
fn self_hosted_gitlab_is_recognized_only_when_glab_knows_the_host() {
    let known = vec!["gitlab.example.com".to_owned()];
    let remote = parse_remote("git@gitlab.example.com:team/app.git", &known).unwrap();
    assert_eq!(remote.provider, Provider::GitLab);
    assert_eq!(remote.host, "gitlab.example.com");
    assert_eq!(remote.project, "team/app");
    assert_eq!(
        parse_remote("https://gitlab.example.com/team/app", &known)
            .unwrap()
            .provider,
        Provider::GitLab
    );
    assert_eq!(parse_remote("git@gitlab.example.com:team/app.git", &[]), None);
}

#[test]
fn unknown_hosts_and_incomplete_paths_are_not_remotes() {
    assert_eq!(parse_remote("git@bitbucket.org:owner/repo.git", &[]), None);
    assert_eq!(parse_remote("https://example.com/owner/repo", &[]), None);
    assert_eq!(parse_remote("https://github.com/owner", &[]), None);
    assert_eq!(parse_remote("", &[]), None);
}

#[test]
fn credentials_are_removed_from_a_remote_url() {
    let url = "https://user:s3cret-token@github.com/owner/repo.git";
    let remote = parse_remote(url, &[]).unwrap();
    assert_eq!(remote.url, "https://github.com/owner/repo.git");
    assert_eq!(redact_url(url), "https://github.com/owner/repo.git");
    assert!(!remote.url.contains("s3cret"));
    assert!(!remote.url.contains("user:"));
}

#[test]
fn glab_hosts_lists_only_host_names_from_the_glab_config() {
    let scratch = Scratch::new("glab-hosts");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&scratch, &gh, &glab, &clock);
    assert_eq!(glab_hosts(&settings), vec!["gitlab.example.com".to_owned()]);
}

// ---- Checkouts (criteria 2 and 3) ------------------------------------------

#[test]
fn reads_branch_and_remote_of_a_repository_folder_and_its_subfolders() {
    let scratch = Scratch::new("checkout");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&scratch, &gh, &glab, &clock);
    let root = repo_folder(
        &scratch,
        "repo",
        "feat/issue-65-pr-lookup",
        "git@github.com:owner/repo.git",
    );

    let expected = Checkout {
        provider: Provider::GitHub,
        host: "github.com".to_owned(),
        project: "owner/repo".to_owned(),
        branch: "feat/issue-65-pr-lookup".to_owned(),
        remote_url: "git@github.com:owner/repo.git".to_owned(),
    };
    assert_eq!(checkout_for(&root, &settings), Some(expected.clone()));
    assert_eq!(
        checkout_for(&root.join(".git").join("sub"), &settings),
        Some(expected)
    );
}

#[test]
fn linked_worktree_uses_its_own_head_and_the_remote_of_the_common_directory() {
    let scratch = Scratch::new("worktree");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&scratch, &gh, &glab, &clock);

    let main = repo_folder(&scratch, "main", "main", "https://github.com/owner/repo.git");
    let wt_git = main.join(".git").join("worktrees").join("wt1");
    fs::create_dir_all(&wt_git).unwrap();
    fs::write(wt_git.join("HEAD"), "ref: refs/heads/fix/linked\n").unwrap();
    fs::write(wt_git.join("commondir"), "../..\n").unwrap();

    let wt = scratch.path().join("wt1");
    fs::create_dir_all(wt.join("src")).unwrap();
    fs::write(wt.join(".git"), format!("gitdir: {}\n", wt_git.display())).unwrap();

    let found = checkout_for(&wt.join("src"), &settings).expect("linked worktree");
    assert_eq!(found.branch, "fix/linked");
    assert_eq!(found.project, "owner/repo");
    assert_eq!(found.remote_url, "https://github.com/owner/repo.git");
}

#[test]
fn branch_remote_setting_wins_over_origin() {
    let scratch = Scratch::new("branch-remote");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&scratch, &gh, &glab, &clock);
    let root = repo_folder(&scratch, "repo", "topic", "https://github.com/owner/origin.git");
    fs::write(
        root.join(".git").join("config"),
        "[remote \"origin\"]\n\turl = https://github.com/owner/origin.git\n\
         [remote \"upstream\"]\n\turl = https://github.com/team/upstream.git\n\
         [branch \"topic\"]\n\tremote = upstream\n",
    )
    .unwrap();
    assert_eq!(checkout_for(&root, &settings).unwrap().project, "team/upstream");
}

#[test]
fn folder_without_remote_or_on_a_detached_head_has_no_checkout() {
    let scratch = Scratch::new("no-checkout");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&scratch, &gh, &glab, &clock);

    let plain = scratch.path().join("plain");
    fs::create_dir_all(plain.join(".git")).unwrap();
    fs::write(plain.join(".git").join("HEAD"), "ref: refs/heads/main\n").unwrap();
    assert_eq!(checkout_for(&plain, &settings), None);

    let detached = repo_folder(&scratch, "detached", "main", "https://github.com/owner/repo.git");
    fs::write(
        detached.join(".git").join("HEAD"),
        "13cd13614b983f19f32ea645799da668effaa591\n",
    )
    .unwrap();
    assert_eq!(checkout_for(&detached, &settings), None);

    let unknown = repo_folder(&scratch, "unknown", "main", "git@bitbucket.org:owner/repo.git");
    assert_eq!(checkout_for(&unknown, &settings), None);

    assert_eq!(checkout_for(scratch.path(), &settings), None);
}

// ---- Lookups (criteria 1, 3, 4, 7) -----------------------------------------

#[test]
fn github_pull_request_is_found_with_review_checks_and_link() {
    let scratch = Scratch::new("gh-found");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&scratch, &gh, &glab, &clock);
    gh.respond(GH_FOUND, "", 0);

    assert_eq!(
        lookup(&checkout("feat/issue-65-pr-lookup"), &settings),
        found(65, ReviewState::Approved, ChecksState::Passing)
    );
    assert_eq!(gh.calls(), 1);
}

#[test]
fn checks_state_is_failing_when_any_check_failed_and_pending_while_running() {
    let scratch = Scratch::new("gh-checks");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&scratch, &gh, &glab, &clock);

    let failing = r#"[{"number":3,"title":"t","url":"https://github.com/owner/repo/pull/3","reviewDecision":"","statusCheckRollup":[{"status":"COMPLETED","conclusion":"SUCCESS"},{"status":"COMPLETED","conclusion":"FAILURE"}]}]"#;
    gh.respond(failing, "", 0);
    assert_eq!(
        lookup(&checkout("a"), &settings),
        found(3, ReviewState::None, ChecksState::Failing)
    );

    let running = r#"[{"number":4,"title":"t","url":"https://github.com/owner/repo/pull/4","reviewDecision":"REVIEW_REQUIRED","statusCheckRollup":[{"status":"IN_PROGRESS","conclusion":""},{"__typename":"StatusContext","state":"PENDING"}]}]"#;
    gh.respond(running, "", 0);
    assert_eq!(
        lookup(&checkout("b"), &settings),
        found(4, ReviewState::ReviewRequired, ChecksState::Pending)
    );

    let no_checks = r#"[{"number":5,"title":"t","url":"https://github.com/owner/repo/pull/5","reviewDecision":"CHANGES_REQUESTED","statusCheckRollup":[]}]"#;
    gh.respond(no_checks, "", 0);
    assert_eq!(
        lookup(&checkout("c"), &settings),
        found(5, ReviewState::ChangesRequested, ChecksState::None)
    );
}

#[test]
fn branch_without_pull_request_is_none_and_not_an_error() {
    let scratch = Scratch::new("gh-none");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&scratch, &gh, &glab, &clock);
    gh.respond("[]", "", 0);
    assert_eq!(lookup(&checkout("main"), &settings), Lookup::None);
}

#[test]
fn link_on_another_host_is_not_returned_but_the_pull_request_is() {
    let scratch = Scratch::new("gh-link");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&scratch, &gh, &glab, &clock);
    gh.respond(
        r#"[{"number":9,"title":"t","url":"https://evil.example.net/owner/repo/pull/9","reviewDecision":"","statusCheckRollup":[]}]"#,
        "",
        0,
    );
    let result = lookup(&checkout("x"), &settings);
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
    let settings = settings(&scratch, &gh, &glab, &clock);
    let long = "a".repeat(300);
    gh.respond(
        &format!(
            r#"[{{"number":1,"title":"bad\u001b[31m\u0007 {long}","url":"https://github.com/owner/repo/pull/1","reviewDecision":"","statusCheckRollup":[]}}]"#
        ),
        "",
        0,
    );
    let Lookup::Found(pr) = lookup(&checkout("x"), &settings) else {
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
    let settings = settings(&scratch, &gh, &glab, &clock);
    gh.respond("[]", "", 0);

    let marker = scratch.path().join("PWNED");
    let branch = format!("-x; touch {} #$(touch {})", marker.display(), marker.display());
    assert_eq!(lookup(&checkout(&branch), &settings), Lookup::None);

    let args = gh.args();
    assert!(args.lines().any(|l| l.starts_with("--head=") && l.contains("-x;")), "{args}");
    assert!(
        !args.lines().any(|l| l.starts_with('-') && !l.starts_with("--") && !l.is_empty()),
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
    let settings = settings(&scratch, &gh, &glab, &clock);
    glab.respond(
        r#"[{"iid":7,"title":"Add lookup","web_url":"https://gitlab.example.com/group/sub/proj/-/merge_requests/7","head_pipeline":{"status":"success"}}]"#,
        "",
        0,
    );
    let gitlab_checkout = Checkout {
        provider: Provider::GitLab,
        host: "gitlab.example.com".to_owned(),
        project: "group/sub/proj".to_owned(),
        branch: "feat/x".to_owned(),
        remote_url: "https://gitlab.example.com/group/sub/proj.git".to_owned(),
    };
    assert_eq!(
        lookup(&gitlab_checkout, &settings),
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
    assert!(args.contains("projects/group%2Fsub%2Fproj/merge_requests"), "{args}");
    assert!(args.contains("source_branch=feat%2Fx"), "{args}");
    assert_eq!(gh.calls(), 0);
}

// ---- Quiet problems (criterion 4) ------------------------------------------

#[test]
fn missing_program_is_a_quiet_tool_missing() {
    let scratch = Scratch::new("missing");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let mut settings = settings(&scratch, &gh, &glab, &clock);
    settings.gh = scratch.path().join("no-such-gh");
    assert_eq!(
        lookup(&checkout("x"), &settings),
        Lookup::Quiet(Quiet::ToolMissing)
    );
}

#[test]
fn signed_out_is_quiet_for_both_programs() {
    let scratch = Scratch::new("signed-out");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&scratch, &gh, &glab, &clock);
    gh.respond(
        "",
        "To get started with GitHub CLI, please run:  gh auth login\n",
        4,
    );
    assert_eq!(lookup(&checkout("x"), &settings), Lookup::Quiet(Quiet::SignedOut));

    let gitlab_checkout = Checkout {
        provider: Provider::GitLab,
        host: "gitlab.example.com".to_owned(),
        project: "team/app".to_owned(),
        branch: "x".to_owned(),
        remote_url: "https://gitlab.example.com/team/app.git".to_owned(),
    };
    glab.respond("", "You are not logged in to any GitLab hosts. To log in, run: glab auth login\n", 1);
    assert_eq!(
        lookup(&gitlab_checkout, &settings),
        Lookup::Quiet(Quiet::SignedOut)
    );
}

#[test]
fn offline_is_quiet() {
    let scratch = Scratch::new("offline");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&scratch, &gh, &glab, &clock);
    gh.respond("", "error connecting to api.github.com\ncheck your internet connection: dial tcp: lookup api.github.com: no such host\n", 1);
    assert_eq!(lookup(&checkout("x"), &settings), Lookup::Quiet(Quiet::Offline));
}

#[test]
fn other_failures_and_unreadable_output_are_quiet_unavailable() {
    let scratch = Scratch::new("unavailable");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let settings = settings(&scratch, &gh, &glab, &clock);
    gh.respond("", "something odd\n", 1);
    assert_eq!(
        lookup(&checkout("x"), &settings),
        Lookup::Quiet(Quiet::Unavailable)
    );
    gh.respond("not json at all", "", 0);
    assert_eq!(
        lookup(&checkout("x"), &settings),
        Lookup::Quiet(Quiet::Unavailable)
    );
}

#[test]
fn a_program_that_runs_too_long_is_killed_and_reported_as_timeout() {
    let scratch = Scratch::new("timeout");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let mut settings = settings(&scratch, &gh, &glab, &clock);
    // Every read of the clock moves it 1 second on, so a 2.5 second limit is
    // reached after a few polls without waiting for real time.
    clock.step.store(1_000, Ordering::SeqCst);
    settings.timeout = Duration::from_millis(2_500);
    gh.respond(GH_FOUND, "", 0);
    gh.hold();

    assert_eq!(lookup(&checkout("x"), &settings), Lookup::Quiet(Quiet::Timeout));

    let pid = gh.pid().expect("the stub started");
    let alive = Command::new("kill")
        .arg("-0")
        .arg(pid.to_string())
        .output()
        .unwrap()
        .status
        .success();
    assert!(!alive, "the timed-out program is still running");
    gh.release();
}

// ---- Background lookups (criteria 5 and 6) ---------------------------------

#[test]
fn folder_without_a_checkout_is_ready_at_once_and_starts_no_program() {
    let scratch = Scratch::new("bg-none");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let lookups = Lookups::new(settings(&scratch, &gh, &glab, &clock));
    assert_eq!(lookups.request(scratch.path()), Status::Ready(Lookup::None));
    let unknown = repo_folder(&scratch, "unknown", "main", "git@bitbucket.org:owner/repo.git");
    assert_eq!(lookups.request(&unknown), Status::Ready(Lookup::None));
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
    let lookups = Lookups::new(settings(&scratch, &gh, &glab, &clock));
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
    let lookups = Lookups::new(settings(&scratch, &gh, &glab, &clock));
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
    let lookups = Lookups::new(settings(&scratch, &gh, &glab, &clock));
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
    let lookups = Lookups::new(settings(&scratch, &gh, &glab, &clock));
    let folder = repo_folder(&scratch, "repo", "branch-one", "git@github.com:owner/repo.git");
    gh.respond("[]", "", 0);

    assert_eq!(lookups.request(&folder), Status::Pending);
    lookups.settle();

    // The user switches the branch at once: the new key waits for the interval.
    fs::write(folder.join(".git").join("HEAD"), "ref: refs/heads/branch-two\n").unwrap();
    assert_eq!(lookups.request(&folder), Status::Pending);
    lookups.settle();
    assert_eq!(gh.calls(), 1, "the second branch must wait for the interval");

    clock.advance(Duration::from_secs(2));
    assert_eq!(lookups.request(&folder), Status::Pending);
    lookups.settle();
    assert_eq!(gh.calls(), 2);
    assert!(gh.args().contains("--head=branch-two"), "{}", gh.args());
}
