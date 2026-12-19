//! Tests for issue #23: lock-free Git worktree diff, agent-agnostic read-only
//! code review runner, view switcher visibility, and bracketed paste to Chat.

mod support;

use std::path::Path;
use std::process::Command;

use hangar::review::{format_paste_prompt, parse_findings, ReviewAgent, ReviewState, Severity};
use hangar::worktree_diff::{inspect, DiffBase, FileStatus};
use support::*;

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("/usr/bin/git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Hangar Test")
        .env("GIT_AUTHOR_EMAIL", "test@hangar.local")
        .env("GIT_COMMITTER_NAME", "Hangar Test")
        .env("GIT_COMMITTER_EMAIL", "test@hangar.local")
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

#[test]
fn lock_free_diff_works_on_worktree_and_never_creates_or_contends_on_index_lock() {
    let scratch = Scratch::new("diff-lockfree");
    let main_repo = scratch.folder("repo");
    git(&main_repo, &["init", "-b", "main"]);
    std::fs::write(main_repo.join("lib.rs"), "fn a() {}\n").unwrap();
    git(&main_repo, &["add", "lib.rs"]);
    git(&main_repo, &["commit", "-m", "init"]);

    // Create a linked .git-file worktree on a feature branch.
    let wt = scratch.0.join("wt-feature");
    git(
        &main_repo,
        &[
            "worktree",
            "add",
            "-b",
            "feature/x",
            wt.to_str().unwrap(),
            "main",
        ],
    );
    assert!(wt.join(".git").is_file(), "worktree uses a .git file");

    // Commit one change on feature/x, plus an uncommitted edit and an untracked file.
    std::fs::write(wt.join("lib.rs"), "fn a() {}\nfn b() {}\n").unwrap();
    git(&wt, &["add", "lib.rs"]);
    git(&wt, &["commit", "-m", "add b"]);
    std::fs::write(wt.join("lib.rs"), "fn a() {}\nfn b() {}\nfn c() {}\n").unwrap();
    std::fs::write(wt.join("new.rs"), "pub const X: u8 = 1;\n").unwrap();

    // Locate the worktree's gitdir and verify inspect does not create index.lock.
    let gitdir_line = std::fs::read_to_string(wt.join(".git")).unwrap();
    let gitdir = std::path::PathBuf::from(gitdir_line.trim().strip_prefix("gitdir: ").unwrap());
    let index_lock = gitdir.join("index.lock");
    assert!(!index_lock.exists());

    let head_diff = inspect(&wt, DiffBase::Head, None).expect("HEAD diff");
    assert!(!index_lock.exists(), "inspect must never create index.lock");
    assert!(head_diff
        .files
        .iter()
        .any(|f| f.path == "lib.rs" && f.status == FileStatus::Modified));
    assert!(head_diff
        .files
        .iter()
        .any(|f| f.path == "new.rs" && f.status == FileStatus::Untracked));
    assert!(head_diff
        .diff_lines
        .iter()
        .any(|l| l.text.contains("fn c()")));
    // Counts: lib.rs has one new line against HEAD and new.rs has one line.
    assert_eq!(head_diff.files.len(), 2);
    assert_eq!(head_diff.total_additions, 2);
    assert_eq!(head_diff.total_deletions, 0);

    // Even while another agent holds .git/index.lock, lock-free inspect succeeds.
    std::fs::write(&index_lock, "held by agent").unwrap();
    let merge_diff = inspect(&wt, DiffBase::MergeBase, Some("lib.rs")).expect("merge-base diff");
    assert!(merge_diff
        .diff_lines
        .iter()
        .any(|l| l.text.contains("fn b()")));
    assert!(merge_diff
        .diff_lines
        .iter()
        .any(|l| l.text.contains("fn c()")));
    // Against main: lib.rs has the commit `fn b()` and the edit `fn c()`, new.rs one line.
    assert_eq!(merge_diff.total_additions, 3);
    assert_eq!(merge_diff.total_deletions, 0);
    let _ = std::fs::remove_file(&index_lock);
}

#[test]
fn review_runner_adapters_parse_findings_and_archive_rounds() {
    let (cmd, args) = ReviewAgent::Claude.command_spec("review this");
    assert_eq!(cmd, "claude");
    assert_eq!(args, ["-p", "review this"]);

    let (cmd, args) = ReviewAgent::Codex.command_spec("review this");
    assert_eq!(cmd, "codex");
    assert_eq!(
        args,
        [
            "exec",
            "--ephemeral",
            "--sandbox",
            "read-only",
            "review this"
        ]
    );

    let (cmd, args) = ReviewAgent::Agy.command_spec("review this");
    assert_eq!(cmd, "agy");
    assert_eq!(args, ["-p", "review this"]);

    let raw_json = r#"```json
[
  {
    "severity": "high",
    "file": "src/auth.rs",
    "line": 42,
    "title": "Unchecked token expiry",
    "rationale": "Expired tokens are accepted when exp is missing.",
    "prompt": "Reject tokens without an exp claim in src/auth.rs:42."
  },
  {
    "severity": "low",
    "file": "src/lib.rs",
    "title": "Redundant clone",
    "rationale": "Pass by slice instead of cloning.",
    "prompt": "Avoid cloning in src/lib.rs."
  }
]
```"#;
    let mut next_id = 1;
    let findings = parse_findings(raw_json, &mut next_id);
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0].severity, Severity::High);
    assert_eq!(findings[0].file, "src/auth.rs");
    assert_eq!(findings[0].line, Some(42));
    assert_eq!(findings[1].severity, Severity::Low);

    let paste = format_paste_prompt(&findings[0]);
    assert!(paste.contains("src/auth.rs:42"));
    assert!(paste.contains("Unchecked token expiry"));
    assert!(paste.contains("Reject tokens without an exp claim"));

    let mut state = ReviewState::default();
    state.replace_round(findings);
    assert_eq!(state.active_findings().len(), 2);
    assert_eq!(state.archived_count(), 0);
    state.archive(1);
    assert_eq!(state.active_findings().len(), 1);
    assert_eq!(state.archived_count(), 1);

    // Markdown fallback parser.
    let md = "- [Medium] src/view.rs:10 - Missing aria label: Add accessible name.";
    let md_findings = parse_findings(md, &mut next_id);
    assert_eq!(md_findings.len(), 1);
    assert_eq!(md_findings[0].severity, Severity::Medium);
    assert_eq!(md_findings[0].file, "src/view.rs");
    assert_eq!(md_findings[0].line, Some(10));
    state.replace_round(md_findings);
    assert_eq!(state.active_findings().len(), 1);
    assert_eq!(state.archived_count(), 2);
}

#[test]
fn a_git_checkout_tab_has_no_view_switcher_and_always_shows_the_terminal() {
    // A folder that is not a checkout ("/") has none of the controls either.
    let window = Window::sh("read x");
    for id in ["view-chat", "view-diff", "view-review"] {
        assert!(!window.has(id), "{id} must not exist outside a checkout");
    }

    // A Git checkout with changes: no Chat | Diff | Review control, and the
    // terminal is the only body of the tab.
    let scratch = Scratch::new("ui-no-views");
    let repo = scratch.folder("git-tab");
    git(&repo, &["init", "-b", "main"]);
    std::fs::write(repo.join("hello.txt"), "one\n").unwrap();
    git(&repo, &["add", "hello.txt"]);
    git(&repo, &["commit", "-m", "init"]);
    std::fs::write(repo.join("hello.txt"), "one\ntwo\n").unwrap();

    let mut opts = sh("stty -echo -icanon; printf '\\033[?2004h'; echo ready; exec cat -v");
    opts.cwd = repo;
    let mut window = Window::open(Ok(opts));
    window.see("ready");
    for id in ["view-chat", "view-diff", "view-review"] {
        assert!(!window.has(id), "{id} must not exist in a checkout");
    }
    assert!(!window.has("worktree-diff-pane"));
    assert!(!window.has("worktree-review-pane"));
    assert!(window.has("terminal-grid-0"));
    assert!(window.texts().contains("ready"));
}
