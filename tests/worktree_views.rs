//! Tests for the lock-free Git change counts that the Inspector uses, and for
//! the tab view: a Git checkout tab shows the terminal and no view switcher.

mod support;

use std::path::Path;
use std::process::Command;

use rusterm::worktree_diff::{inspect, DiffBase, FileStatus};
use support::*;

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("/usr/bin/git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Rusterm Test")
        .env("GIT_AUTHOR_EMAIL", "test@rusterm.local")
        .env("GIT_COMMITTER_NAME", "Rusterm Test")
        .env("GIT_COMMITTER_EMAIL", "test@rusterm.local")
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

    let head_diff = inspect(&wt, DiffBase::Head).expect("HEAD diff");
    assert!(!index_lock.exists(), "inspect must never create index.lock");
    assert!(head_diff
        .files
        .iter()
        .any(|f| f.path == "lib.rs" && f.status == FileStatus::Modified));
    assert!(head_diff
        .files
        .iter()
        .any(|f| f.path == "new.rs" && f.status == FileStatus::Untracked));
    // Counts: lib.rs has one new line against HEAD and new.rs has one line.
    assert_eq!(head_diff.files.len(), 2);
    assert_eq!(head_diff.total_additions, 2);
    assert_eq!(head_diff.total_deletions, 0);

    // Even while another agent holds .git/index.lock, lock-free inspect succeeds.
    std::fs::write(&index_lock, "held by agent").unwrap();
    let merge_diff = inspect(&wt, DiffBase::MergeBase).expect("merge-base diff");
    // Against main: lib.rs has the commit `fn b()` and the edit `fn c()`, new.rs one line.
    assert_eq!(merge_diff.total_additions, 3);
    assert_eq!(merge_diff.total_deletions, 0);
    let _ = std::fs::remove_file(&index_lock);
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
