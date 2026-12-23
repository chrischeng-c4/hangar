//! How a worktree is made when git is slow, is stopped, or is asked twice at
//! once (#174, `docs/window-and-rustermd.md`).

use std::fs;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rusterm::discover::{ensure_worktree_within, WorktreeLayout};

const PLENTY: Duration = Duration::from_secs(40);

/// A repository with one file, and room for its worktrees.
struct Repo {
    root: PathBuf,
    main: PathBuf,
}

impl Repo {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("rt-guards-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("repo")).unwrap();
        let root = fs::canonicalize(root).unwrap();
        let repo = Self {
            main: root.join("repo"),
            root,
        };
        repo.git(&["init", "-q", "-b", "main"]);
        fs::write(repo.main.join("file"), "whole\n").unwrap();
        repo.git(&["add", "file"]);
        repo.git(&["commit", "-q", "-m", "one"]);
        repo
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut git = Command::new("git");
        git.arg("-C").arg(&self.main);
        git.args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"]);
        git.args(args).env("GIT_CONFIG_GLOBAL", "/dev/null");
        git
    }

    fn git(&self, args: &[&str]) -> String {
        let out = self.command(args).output().expect("git");
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    /// The checkout of the file runs this first.
    fn checkout_runs(&self, script: &str) {
        fs::write(self.main.join(".git/info/attributes"), "file filter=slow\n").unwrap();
        self.git(&["config", "filter.slow.smudge", &format!("{script}; cat")]);
    }

    fn checkout_is_fast(&self) {
        self.checkout_runs("true");
    }

    /// git runs this when a checkout is complete.
    fn hook(&self, script: &str) {
        let hook = self.main.join(".git/hooks/post-checkout");
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        fs::write(&hook, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn ensure(&self, limit: Duration, name: &str) -> Result<PathBuf, String> {
        ensure_worktree_within(limit, &self.main, name, None, None, WorktreeLayout::Grouped)
    }

    fn place(&self, name: &str) -> PathBuf {
        self.root.join("repo-wt").join(name)
    }

    fn listed(&self, name: &str) -> bool {
        let place = self.place(name);
        let list = self.git(&["worktree", "list", "--porcelain"]);
        list.contains(place.to_str().unwrap())
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn whole(folder: &Path) -> bool {
    fs::read_to_string(folder.join("file")).is_ok_and(|text| text == "whole\n")
}

/// Stops git in the middle. A busy machine may need longer to get there, so
/// this tries with more time until the script of the repository has run.
fn stopped_in_the_middle(repo: &Repo) -> (String, String) {
    for seconds in [2, 8, 25] {
        let name = format!("late-{seconds}");
        let start = Instant::now();
        let error = repo
            .ensure(Duration::from_secs(seconds), &name)
            .expect_err("too long");
        let took = start.elapsed();
        if repo.root.join("begun").exists() {
            assert!(took < Duration::from_secs(seconds + 20), "{took:?}");
            let limit = format!("longer than {seconds} seconds");
            assert!(error.contains(&limit), "{error}");
            return (name, error);
        }
    }
    panic!("git did not get to the script");
}

#[test]
fn a_checkout_that_takes_too_long_is_stopped_and_leaves_only_the_branch() {
    let repo = Repo::new();
    let begun = repo.root.join("begun");
    repo.checkout_runs(&format!("touch '{}'; sleep 60", begun.display()));
    let (name, error) = stopped_in_the_middle(&repo);
    assert!(error.contains(&format!("branch {name}")), "{error}");
    assert!(!repo.place(&name).exists());
    assert!(!repo.listed(&name));
    assert_eq!(
        repo.git(&["branch", "--list", "--format=%(refname:short)", &name]),
        name
    );
    // The next call uses that branch.
    repo.checkout_is_fast();
    let made = repo.ensure(PLENTY, &name).expect("made");
    assert_eq!(made, repo.place(&name));
    assert!(whole(&made));
}

/// The worktree is complete by then, so it stays and the error names it.
#[test]
fn a_hook_that_takes_too_long_is_stopped_and_the_worktree_stays() {
    let repo = Repo::new();
    let begun = repo.root.join("begun");
    repo.hook(&format!("touch '{}'; sleep 60", begun.display()));
    let (name, error) = stopped_in_the_middle(&repo);
    let place = repo.place(&name);
    assert!(error.contains(place.to_str().unwrap()), "{error}");
    assert!(whole(&place));
    assert!(repo.listed(&name));
    assert_eq!(repo.ensure(PLENTY, &name), Ok(place));
}

#[test]
fn a_worktree_that_git_did_not_finish_is_refused_and_not_touched() {
    let repo = Repo::new();
    repo.checkout_runs("sleep 60");
    let place = repo.place("half");
    let mut git = repo.command(&["worktree", "add", "-q", "-b", "half", "--"]);
    let mut git = git
        .arg(&place)
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .expect("git");
    let locked = repo.main.join(".git/worktrees/half/locked");
    let deadline = Instant::now() + PLENTY;
    while !(locked.exists() && repo.main.join(".git/worktrees/half/index.lock").exists()) {
        assert!(Instant::now() < deadline, "git did not begin");
        std::thread::sleep(Duration::from_millis(10));
    }
    // SAFETY: the group of the git that this test started and did not reap.
    unsafe { libc::kill(-(git.id() as libc::pid_t), libc::SIGKILL) };
    let _ = git.wait();
    repo.checkout_is_fast();
    assert!(place.exists() && !whole(&place));

    let error = repo.ensure(PLENTY, "half").expect_err("not complete");
    assert!(error.contains(place.to_str().unwrap()), "{error}");
    assert!(error.contains("not complete"), "{error}");
    // Agents read it, and git may still be at work there.
    assert!(error.contains("still working"), "{error}");
    assert!(!error.contains("remove"), "{error}");
    assert!(place.join(".git").exists(), "it was touched");
}

#[test]
fn two_calls_for_one_worktree_both_get_it_when_it_is_complete() {
    let repo = Repo::new();
    repo.checkout_runs("sleep 1");
    std::thread::scope(|scope| {
        let calls: Vec<_> = (0..2)
            .map(|n| {
                let repo = &repo;
                scope.spawn(move || {
                    // The second one comes in the middle of the first.
                    std::thread::sleep(Duration::from_millis(400 * n));
                    let made = repo.ensure(PLENTY, "same").expect("made");
                    assert!(whole(&made), "call {n} got it half filled");
                })
            })
            .collect();
        for call in calls {
            call.join().expect("a call");
        }
    });
}

/// The files are there before the hook runs, and an agent must not start in a
/// folder that the hook still sets up.
#[test]
fn a_new_worktree_is_not_taken_while_its_hook_runs() {
    let repo = Repo::new();
    let (begun, done) = (repo.root.join("begun"), repo.root.join("done"));
    let (first, last) = (begun.display(), done.display());
    repo.hook(&format!("touch '{first}'; sleep 2; touch '{last}'"));
    std::thread::scope(|scope| {
        let one = scope.spawn(|| repo.ensure(PLENTY, "same"));
        let deadline = Instant::now() + PLENTY;
        while !begun.exists() {
            assert!(Instant::now() < deadline, "no hook");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(repo.ensure(PLENTY, "same"), Ok(repo.place("same")));
        assert!(done.exists(), "taken before the hook was done");
        one.join().expect("a call").expect("made");
    });
}

/// git may translate the mark of an unfinished worktree. The character set of
/// the user stays, for the hooks.
#[test]
fn git_speaks_english_and_hooks_keep_their_character_set() {
    let repo = Repo::new();
    let said = repo.root.join("said");
    repo.hook(&format!(
        "echo \"$LANGUAGE/$LC_ALL\" > '{}'",
        said.display()
    ));
    repo.ensure(PLENTY, "words").expect("made");
    let mine = std::env::var("LC_ALL").unwrap_or_default();
    let said = fs::read_to_string(said).unwrap();
    assert_eq!(said.trim(), format!("C/{mine}"));
}

/// It has the output of git open, and it must not have the lock.
#[test]
fn a_program_that_a_hook_leaves_behind_stops_nobody() {
    let repo = Repo::new();
    repo.hook("sleep 60 &");
    let start = Instant::now();
    assert!(whole(&repo.ensure(PLENTY, "one").expect("made")));
    assert!(whole(&repo.ensure(PLENTY, "two").expect("made")));
    let took = start.elapsed();
    assert!(took < Duration::from_secs(55), "{took:?}");
}

#[test]
fn a_call_that_waits_too_long_for_another_one_says_so() {
    let repo = Repo::new();
    let common = fs::File::open(repo.main.join(".git")).unwrap();
    // SAFETY: the file is open.
    assert_eq!(unsafe { libc::flock(common.as_raw_fd(), libc::LOCK_EX) }, 0);
    // From the main checkout and from a linked one, it is the same lock.
    repo.git(&["worktree", "add", "-q", "-b", "linked", "../linked"]);
    for from in [&repo.main, &repo.root.join("linked")] {
        let limit = Duration::from_secs(1);
        let error = ensure_worktree_within(limit, from, "x", None, None, WorktreeLayout::Grouped)
            .expect_err("locked");
        assert!(error.contains("another worktree"), "{error}");
        assert!(!repo.place("x").exists());
    }
    drop(common);
    assert!(whole(&repo.ensure(PLENTY, "x").expect("made")));
}

/// The variables of another repository do not reach git.
#[test]
fn git_has_no_terminal_and_asks_for_nothing() {
    let repo = Repo::new();
    let seen = repo.root.join("seen");
    repo.hook(&format!(
        "(echo \"$GIT_TERMINAL_PROMPT $GIT_ASKPASS\"; tty) > '{}' 2>&1 < /dev/tty || echo none >> '{0}'",
        seen.display()
    ));
    repo.ensure(PLENTY, "quiet").expect("made");
    let seen = fs::read_to_string(seen).unwrap();
    assert!(
        seen.contains("none") || seen.contains("not a tty"),
        "{seen}"
    );
    repo.hook(&format!(
        "echo \"$GIT_TERMINAL_PROMPT $GIT_ASKPASS\" > '{}'",
        repo.root.join("asks").display()
    ));
    repo.ensure(PLENTY, "asks").expect("made");
    let asks = fs::read_to_string(repo.root.join("asks")).unwrap();
    assert_eq!(asks.trim(), "0 /usr/bin/false");
}
