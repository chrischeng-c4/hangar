//! Tests for the pull request line of the Inspector (issue 65, window part).
//! The `gh` and `glab` programs are stub shell scripts, the clock is a fake
//! clock, and no test makes a network request. The helpers are the same as in
//! `tests/pull_request.rs`.

#[path = "support/home.rs"]
mod home;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rusterm::pull_line::{
    found_words, line_for, quiet_words, replace_line, safe_link, title_line, PullLines, QUIET_WIDTH,
};
use rusterm::pull_request::{
    checkouts_read_by_this_thread, ChecksState, Clock, Lookup, Provider, PullRequest, Quiet,
    ReviewState, Settings,
};
use surface::TextMeasurer as _;
use surface_wgpu::TextSystem;

struct FakeClock {
    millis: AtomicU64,
}

impl FakeClock {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            millis: AtomicU64::new(1_000_000),
        })
    }

    fn advance(&self, by: Duration) {
        self.millis
            .fetch_add(by.as_millis() as u64, Ordering::SeqCst);
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Duration {
        Duration::from_millis(self.millis.load(Ordering::SeqCst))
    }
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("rusterm-pl-{name}-{}-{n}", std::process::id()));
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

/// A stub program. Its files, in its own directory: `out`, `err`, `code` for a
/// normal call, `auth_*` for `auth` calls, `args` and `count` for every call,
/// and `hold` which makes the stub wait (at most 20 seconds) while it exists.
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
echo $$ > "$d/pid"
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

    fn hold(&self) {
        fs::write(self.dir.join("hold"), "").unwrap();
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
}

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

fn wake() -> Arc<dyn Fn() + Send + Sync> {
    Arc::new(|| {})
}

/// A repository folder with `HEAD` on `branch` and an `origin` remote.
fn repo_folder(scratch: &Scratch, name: &str, branch: &str) -> PathBuf {
    let root = scratch.path().join(name);
    let git = root.join(".git");
    fs::create_dir_all(&git).unwrap();
    fs::write(git.join("HEAD"), format!("ref: refs/heads/{branch}\n")).unwrap();
    fs::write(
        git.join("config"),
        "[remote \"origin\"]\n\turl = https://github.com/owner/repo.git\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n",
    )
    .unwrap();
    root
}

fn set_branch(folder: &Path, branch: &str) {
    fs::write(
        folder.join(".git/HEAD"),
        format!("ref: refs/heads/{branch}\n"),
    )
    .unwrap();
}

const GH_FOUND: &str = r#"[{"number":65,"title":"Inspector: show the pull request","url":"https://github.com/owner/repo/pull/65","reviewDecision":"APPROVED","statusCheckRollup":[{"__typename":"CheckRun","status":"COMPLETED","conclusion":"SUCCESS"}]}]"#;

fn pr(number: u64, title: &str, link: Option<&str>) -> PullRequest {
    PullRequest {
        number,
        title: title.to_owned(),
        review: ReviewState::Approved,
        checks: ChecksState::Passing,
        link: link.map(str::to_owned),
    }
}

// ---- Words of the line -------------------------------------------------------

#[test]
fn found_words_say_checks_and_review_in_words_for_every_state() {
    let checks = [
        (ChecksState::Passing, "Checks passing"),
        (ChecksState::Failing, "Checks failing"),
        (ChecksState::Pending, "Checks running"),
        (ChecksState::None, "No checks"),
        (ChecksState::Unknown, "Checks unknown"),
    ];
    for (state, words) in checks {
        let mut item = pr(482, "Fix", None);
        item.checks = state;
        assert!(
            found_words(&item).state.starts_with(words),
            "{state:?} must say {words:?}, got {:?}",
            found_words(&item).state
        );
    }
    let review = [
        (ReviewState::Approved, "Approved"),
        (ReviewState::ChangesRequested, "Changes requested"),
        (ReviewState::ReviewRequired, "Review required"),
        (ReviewState::None, "No review"),
        (ReviewState::Unknown, "Review unknown"),
    ];
    for (state, words) in review {
        let mut item = pr(482, "Fix", None);
        item.review = state;
        assert!(
            found_words(&item).state.ends_with(words),
            "{state:?} must say {words:?}, got {:?}",
            found_words(&item).state
        );
    }
}

#[test]
fn unknown_checks_are_never_shown_as_passed() {
    let mut item = pr(482, "Fix", None);
    item.checks = ChecksState::Unknown;
    item.review = ReviewState::Unknown;
    let words = found_words(&item);
    assert!(!words.state.contains("passing"), "{words:?}");
    assert!(!words.state.contains("Approved"), "{words:?}");
}

#[test]
fn found_line_starts_with_the_number() {
    let words = found_words(&pr(482, "Fix rounding", None));
    assert!(words.heading.starts_with("#482 "), "{words:?}");
}

#[test]
fn each_quiet_kind_is_one_plain_line_without_error_words() {
    let kinds = [
        Quiet::ToolMissing,
        Quiet::SignedOut,
        Quiet::Offline,
        Quiet::Timeout,
        Quiet::Unavailable,
    ];
    for kind in kinds {
        for provider in [Provider::GitHub, Provider::GitLab] {
            let text = quiet_words(kind, provider);
            assert!(!text.is_empty(), "{kind:?}");
            assert!(!text.contains('\n'), "{kind:?}: {text:?}");
            let lower = text.to_lowercase();
            assert!(!lower.contains("error"), "{kind:?}: {text:?}");
            assert!(!lower.contains("failed"), "{kind:?}: {text:?}");
        }
    }
    assert_eq!(
        quiet_words(Quiet::ToolMissing, Provider::GitHub),
        "gh is not installed. Pull request status is unavailable."
    );
    assert!(quiet_words(Quiet::ToolMissing, Provider::GitLab).starts_with("glab is not installed"));
    assert_ne!(
        quiet_words(Quiet::SignedOut, Provider::GitHub),
        quiet_words(Quiet::Offline, Provider::GitHub)
    );
}

#[test]
fn a_very_long_title_is_one_line_cut_by_width_with_an_ellipsis() {
    let long = "word ".repeat(200);
    let line = title_line(&long, 240.0, 13.0);
    assert!(!line.contains('\n'));
    assert!(line.ends_with('…'), "{line:?}");
    assert!(line.chars().count() < 60, "{line:?}");
    // A short title is kept as it is.
    assert_eq!(title_line("Fix rounding", 240.0, 13.0), "Fix rounding");
}

#[test]
fn a_title_with_control_characters_is_one_line_without_them() {
    let title = "Fix\u{1b}[31m red\nsecond line\t\u{7}\u{202e}end";
    let line = title_line(title, 400.0, 13.0);
    assert!(!line.chars().any(char::is_control), "{line:?}");
    assert!(!line.contains('\u{202e}'), "{line:?}");
    assert!(!line.contains('\n'), "{line:?}");
    assert!(line.contains("second line"), "{line:?}");
}

#[test]
fn a_link_is_a_button_only_when_it_is_https_on_the_remote_host() {
    let host = "github.com";
    assert_eq!(
        safe_link(Some("https://github.com/owner/repo/pull/65"), host).as_deref(),
        Some("https://github.com/owner/repo/pull/65")
    );
    // Another scheme on the same host.
    assert_eq!(
        safe_link(Some("http://github.com/owner/repo/pull/65"), host),
        None
    );
    assert_eq!(safe_link(Some("file:///etc/passwd"), host), None);
    assert_eq!(safe_link(Some("javascript:alert(1)"), host), None);
    // Another host.
    assert_eq!(
        safe_link(Some("https://evil.example/owner/repo/pull/65"), host),
        None
    );
    assert_eq!(
        safe_link(Some("https://github.com.evil.example/x"), host),
        None
    );
    // User information in the link.
    assert_eq!(
        safe_link(Some("https://user@github.com/owner/repo"), host),
        None
    );
    // No link at all, or whitespace in it.
    assert_eq!(safe_link(None, host), None);
    assert_eq!(safe_link(Some("https://github.com/a b"), host), None);
}

// ---- The window's lookups ----------------------------------------------------

#[test]
fn branch_change_asks_for_the_new_branch() {
    let scratch = Scratch::new("branch");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    gh.respond(GH_FOUND, "", 0);
    let folder = repo_folder(&scratch, "repo", "feature-a");
    let mut pulls = PullLines::start(settings(&gh, &glab, &clock), wake());

    assert!(pulls.ask(&folder, Some("feature-a")).is_none());
    pulls.settle();
    assert!(pulls.ask(&folder, Some("feature-a")).is_some());

    set_branch(&folder, "feature-b");
    clock.advance(Duration::from_secs(3));
    assert!(pulls.ask(&folder, Some("feature-b")).is_none());
    pulls.settle();
    assert!(gh.args().contains("--head=feature-b"), "{}", gh.args());
    let line = pulls.ask(&folder, Some("feature-b")).expect("ready");
    assert_eq!(line.branch.as_deref(), Some("feature-b"));
}

/// Each file of the folder can be late, so an answer does not read them again
/// for its host and its time.
#[test]
fn one_answer_reads_the_folder_once() {
    let scratch = Scratch::new("once");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    gh.respond(GH_FOUND, "", 0);
    let folder = repo_folder(&scratch, "repo", "main");
    let start = clock.now();
    let mut pulls = PullLines::start(settings(&gh, &glab, &clock), wake());
    pulls.ask(&folder, Some("main"));
    pulls.settle();

    let before = checkouts_read_by_this_thread();
    let line = pulls.ask(&folder, Some("main")).expect("ready");
    assert_eq!(checkouts_read_by_this_thread() - before, 1);
    assert_eq!(line.provider, Some(Provider::GitHub));
    assert_eq!(line.host, "github.com");
    assert_eq!(pulls.next_expiry(), Some(start + Duration::from_secs(60)));
}

#[test]
fn a_result_is_returned_only_for_the_folder_it_was_asked_for() {
    let scratch = Scratch::new("late");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    gh.respond(GH_FOUND, "", 0);
    let tab_a = repo_folder(&scratch, "tab-a", "main");
    let tab_b = repo_folder(&scratch, "tab-b", "main");
    let mut pulls = PullLines::start(settings(&gh, &glab, &clock), wake());

    // The user selects A, then B before A's answer is in.
    assert!(pulls.ask(&tab_a, Some("main")).is_none());
    clock.advance(Duration::from_secs(3));
    assert!(pulls.ask(&tab_b, Some("main")).is_none());
    pulls.settle();

    // A's answer is there, but B is the selected tab: asking for B never returns A.
    let for_b = pulls.ask(&tab_b, Some("main")).expect("B is ready");
    assert_eq!(for_b.folder, tab_b);
    let for_a = pulls.ask(&tab_a, Some("main"));
    assert!(for_a.is_none() || for_a.unwrap().folder == tab_a);
}

#[test]
fn fast_selection_of_many_tabs_starts_one_request_for_the_last_one() {
    let scratch = Scratch::new("fast");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    gh.respond("[]", "", 0);
    // Each tab is another repository, so each one needs its own request.
    let tabs: Vec<PathBuf> = (0..10)
        .map(|n| {
            let folder = repo_folder(&scratch, &format!("tab-{n}"), "main");
            let config = folder.join(".git/config");
            let text = fs::read_to_string(&config).unwrap();
            fs::write(
                &config,
                text.replace("owner/repo", &format!("owner/repo-{n}")),
            )
            .unwrap();
            folder
        })
        .collect();
    let mut pulls = PullLines::start(settings(&gh, &glab, &clock), wake());

    for tab in &tabs {
        assert!(pulls.ask(tab, Some("main")).is_none());
    }
    pulls.settle();
    clock.advance(Duration::from_secs(3));
    pulls.settle();
    // The first selection started one request; the last one waited and started
    // when the interval passed. The tabs in between started nothing.
    assert_eq!(gh.calls(), 2, "calls: {}", gh.calls());
    assert!(pulls.ask(tabs.last().unwrap(), Some("main")).is_some());
}

#[test]
fn a_slow_program_does_not_block_the_caller_and_closing_does_not_wait_for_it() {
    let scratch = Scratch::new("slow");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    gh.respond(GH_FOUND, "", 0);
    gh.hold();
    let folder = repo_folder(&scratch, "repo", "main");
    let mut pulls = PullLines::start(settings(&gh, &glab, &clock), wake());

    let started = Instant::now();
    for _ in 0..20 {
        assert!(pulls.ask(&folder, Some("main")).is_none());
    }
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "the caller waited"
    );

    // The terminal keeps taking input: the window thread is free while the
    // stub holds. Dropping the lookups cancels the program at once.
    let closing = Instant::now();
    drop(pulls);
    assert!(
        closing.elapsed() < Duration::from_secs(3),
        "the drop waited for gh"
    );
}

#[test]
fn a_missing_tool_gives_a_quiet_line_and_no_error() {
    let scratch = Scratch::new("missing");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let folder = repo_folder(&scratch, "repo", "main");
    let mut settings = settings(&gh, &glab, &clock);
    settings.gh = scratch.path().join("no-such-dir/gh");
    let mut pulls = PullLines::start(settings, wake());

    assert!(pulls.ask(&folder, Some("main")).is_none());
    pulls.settle();
    let line = pulls.ask(&folder, Some("main")).expect("ready");
    assert_eq!(line.lookup, Lookup::Quiet(Quiet::ToolMissing));
    assert_eq!(line.provider, Some(Provider::GitHub));
}

#[test]
fn signed_out_and_offline_are_quiet_lines() {
    let scratch = Scratch::new("quiet");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    gh.respond(
        "",
        "To get started with GitHub CLI, please run:  gh auth login\n",
        4,
    );
    let folder = repo_folder(&scratch, "repo", "main");
    let mut pulls = PullLines::start(settings(&gh, &glab, &clock), wake());
    pulls.ask(&folder, Some("main"));
    pulls.settle();
    assert_eq!(
        pulls.ask(&folder, Some("main")).unwrap().lookup,
        Lookup::Quiet(Quiet::SignedOut)
    );

    gh.respond(
        "",
        "error connecting to api.github.com\ncheck your internet connection: dial tcp: no such host\n",
        1,
    );
    clock.advance(Duration::from_secs(61));
    pulls.ask(&folder, Some("main"));
    pulls.settle();
    assert_eq!(
        pulls.ask(&folder, Some("main")).unwrap().lookup,
        Lookup::Quiet(Quiet::Offline)
    );
}

#[test]
fn a_cached_answer_expires_and_is_asked_again_after_its_time_to_live() {
    let scratch = Scratch::new("expire");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    gh.respond(GH_FOUND, "", 0);
    let folder = repo_folder(&scratch, "repo", "main");
    let mut pulls = PullLines::start(settings(&gh, &glab, &clock), wake());
    pulls.ask(&folder, Some("main"));
    pulls.settle();
    clock.advance(Duration::from_secs(3));
    assert!(pulls.ask(&folder, Some("main")).is_some());
    assert_eq!(gh.calls(), 1);

    clock.advance(Duration::from_secs(61));
    assert!(
        pulls.ask(&folder, Some("main")).is_none(),
        "expired answer reused"
    );
    pulls.settle();
    assert_eq!(gh.calls(), 2);
    assert!(pulls.ask(&folder, Some("main")).is_some());
}

#[test]
fn a_folder_without_a_checkout_has_no_line_and_no_request() {
    let scratch = Scratch::new("nocheckout");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let plain = scratch.path().join("plain");
    fs::create_dir_all(&plain).unwrap();
    let mut pulls = PullLines::start(settings(&gh, &glab, &clock), wake());
    assert_eq!(
        pulls.ask(&plain, None).map(|l| l.lookup),
        Some(Lookup::None)
    );
    assert_eq!(gh.calls(), 0);
}

#[test]
fn a_link_on_another_scheme_or_host_is_not_a_button_in_the_window() {
    let scratch = Scratch::new("links");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    let folder = repo_folder(&scratch, "repo", "main");
    let mut pulls = PullLines::start(settings(&gh, &glab, &clock), wake());
    for link in [
        "http://github.com/owner/repo/pull/65",
        "https://example.com/owner/repo/pull/65",
    ] {
        let body = format!(
            r#"[{{"number":65,"title":"Inspector","url":"{link}","reviewDecision":"","statusCheckRollup":[]}}]"#
        );
        gh.respond(&body, "", 0);
        clock.advance(Duration::from_secs(61));
        pulls.ask(&folder, Some("main"));
        pulls.settle();
        let line = pulls.ask(&folder, Some("main")).expect("ready");
        let Lookup::Found(found) = &line.lookup else {
            panic!("expected a found pull request, got {:?}", line.lookup);
        };
        assert_eq!(found.link, None, "{link}");
        assert_eq!(safe_link(found.link.as_deref(), &line.host), None);
    }
}

#[test]
fn an_answer_is_shown_only_for_the_selected_folder_and_branch() {
    let scratch = Scratch::new("filter");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    gh.respond(GH_FOUND, "", 0);
    let tab_a = repo_folder(&scratch, "tab-a", "main");
    let tab_b = repo_folder(&scratch, "tab-b", "main");
    let mut pulls = PullLines::start(settings(&gh, &glab, &clock), wake());
    pulls.ask(&tab_a, Some("main"));
    pulls.settle();
    let answer = pulls.ask(&tab_a, Some("main"));
    assert!(answer.is_some());

    // A's answer is kept, but it is not shown for B, for another branch of A,
    // or when no tab is selected.
    assert!(line_for(answer.as_ref(), Some(&tab_a), Some("main")).is_some());
    assert!(line_for(answer.as_ref(), Some(&tab_b), Some("main")).is_none());
    assert!(line_for(answer.as_ref(), Some(&tab_a), Some("other")).is_none());
    assert!(line_for(answer.as_ref(), None, None).is_none());
    assert!(line_for(None, Some(&tab_a), Some("main")).is_none());
}

#[test]
fn an_expiry_counts_from_when_the_answer_came_in_not_from_the_next_ask() {
    let scratch = Scratch::new("fetched");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    gh.respond(GH_FOUND, "", 0);
    let folder = repo_folder(&scratch, "repo", "main");
    let start = clock.now();
    let mut pulls = PullLines::start(settings(&gh, &glab, &clock), wake());
    pulls.ask(&folder, Some("main"));
    pulls.settle();
    // The answer came in at `start`. The tab is left and selected again 50 s later.
    clock.advance(Duration::from_secs(50));
    assert!(pulls.ask(&folder, Some("main")).is_some());
    assert_eq!(pulls.next_expiry(), Some(start + Duration::from_secs(60)));
}

#[test]
fn a_refresh_keeps_the_shown_line_only_for_the_same_folder_and_branch() {
    let scratch = Scratch::new("refresh");
    let gh = Stub::new(&scratch, "gh");
    let glab = Stub::new(&scratch, "glab");
    let clock = FakeClock::new();
    gh.respond(GH_FOUND, "", 0);
    let tab_a = repo_folder(&scratch, "tab-a", "main");
    let tab_b = repo_folder(&scratch, "tab-b", "main");
    let mut pulls = PullLines::start(settings(&gh, &glab, &clock), wake());
    pulls.ask(&tab_a, Some("main"));
    pulls.settle();
    let shown = pulls.ask(&tab_a, Some("main"));
    assert!(shown.is_some());

    // A refresh of the same folder and branch is pending: the shown line stays.
    clock.advance(Duration::from_secs(61));
    let pending = pulls.ask(&tab_a, Some("main"));
    assert!(pending.is_none());
    let kept = replace_line(shown.clone(), Some(&tab_a), Some("main"), pending.clone());
    assert_eq!(kept, shown);

    // Another folder, or another branch, shows nothing until its own answer is in.
    assert_eq!(
        replace_line(shown.clone(), Some(&tab_b), Some("main"), pending.clone()),
        None
    );
    assert_eq!(
        replace_line(shown.clone(), Some(&tab_a), Some("other"), pending.clone()),
        None
    );

    // A new answer replaces the shown line.
    pulls.settle();
    let fresh = pulls.ask(&tab_a, Some("main"));
    assert!(fresh.is_some());
    assert_eq!(
        replace_line(shown, Some(&tab_a), Some("main"), fresh.clone()),
        fresh
    );
}

#[test]
fn every_quiet_line_fits_in_two_lines_at_the_real_font() {
    let mut fonts = TextSystem::default();
    for font in rusterm::fonts() {
        fonts.add_font(font);
    }
    // The style of the quiet line: the UI font at 11 px, as the panel draws it.
    let style = surface::Style::default()
        .font_family(surface::FontFamily::Named("Roboto Flex".to_owned()))
        .font_size(11.)
        .text_style();
    let line_height = fonts.measure_text("Ag", &style, None).1;
    let kinds = [
        Quiet::ToolMissing,
        Quiet::SignedOut,
        Quiet::Offline,
        Quiet::Timeout,
        Quiet::Unavailable,
    ];
    for kind in kinds {
        for provider in [Provider::GitHub, Provider::GitLab] {
            let words = quiet_words(kind, provider);
            let (_, height) = fonts.measure_text(&words, &style, Some(QUIET_WIDTH));
            assert!(
                height <= 2.0 * line_height + 0.5,
                "{kind:?} {provider:?} needs {height} px for {words:?}"
            );
        }
    }
}
