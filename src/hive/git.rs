//! Git never checks out or commits in the caller's checkout. Each write worker
//! produces a commit on a detached worktree. Combine these with merge-tree, so
//! a conflict cannot leave the source checkout in the middle of a merge.
use crate::names::CLI;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use super::{error, process, Result};

fn git(cwd: &Path, args: &[&str]) -> Result<String> {
    observe(cwd, args, |_| {})
}

/// The returned text is a bounded tail. `seen` receives every stdout byte.
fn observe(cwd: &Path, args: &[&str], seen: impl FnMut(&[u8])) -> Result<String> {
    observe_in(cwd, args, &[], seen)
}

fn observe_in(
    cwd: &Path,
    args: &[&str],
    env: &[(&str, &str)],
    mut seen: impl FnMut(&[u8]),
) -> Result<String> {
    let mut cmd = process::command(Path::new("/usr/bin/git"), cwd);
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .envs(env.iter().copied())
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "commit.gpgSign=false",
            "-c",
            concat!("user.name=", crate::names::app!(), " Hive"),
            "-c",
            "user.email=hive@localhost",
            "-c",
            "gc.auto=0",
        ])
        .args(args);
    let output = process::run(
        &mut cmd,
        &[],
        Duration::from_secs(60),
        &AtomicBool::new(false),
        |stderr, bytes| {
            if !stderr {
                seen(bytes);
            }
        },
    )?;
    if !output.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args[0],
            process::excerpt(&format!("{} {}", output.stderr, output.stdout), 1024)
        ));
    }
    Ok(output.stdout.trim_end().to_owned())
}

pub fn root(path: &Path) -> Result<PathBuf> {
    if !path.is_absolute() {
        return Err("Expected an absolute project path".into());
    }
    let path = path.canonicalize().map_err(error)?;
    PathBuf::from(git(&path, &["rev-parse", "--show-toplevel"])?)
        .canonicalize()
        .map_err(error)
}

pub fn head(cwd: &Path) -> Result<String> {
    git(cwd, &["rev-parse", "--verify", "HEAD^{commit}"])
}

/// The lock of the worktree commands of one repository, by the real path of
/// its common Git folder.
fn worktree_lock(project: &Path) -> Result<Arc<Mutex<()>>> {
    static LOCKS: Mutex<BTreeMap<PathBuf, Arc<Mutex<()>>>> = Mutex::new(BTreeMap::new());
    let common = git(project, &["rev-parse", "--git-common-dir"])?;
    let common = project.join(common).canonicalize().map_err(error)?;
    let mut locks = LOCKS.lock().unwrap_or_else(PoisonError::into_inner);
    Ok(Arc::clone(locks.entry(common).or_default()))
}

/// The pauses before a worktree command is tried again, 750 ms in all.
const RETRY_PAUSES: [u64; 4] = [50, 100, 200, 400];

/// Runs `git worktree …`. Git reads the entries of all worktrees for `add` and
/// `remove`, and fails while another command has made a `commondir` and not yet
/// written it. So the commands of this process wait for each other, and one
/// that meets a git of somebody else is tried again a few times. `unchanged`
/// says that the failed command left nothing behind.
fn worktree(project: &Path, args: &[&str], unchanged: impl Fn() -> bool) -> Result<()> {
    let lock = worktree_lock(project)?;
    let mut pauses = RETRY_PAUSES.iter();
    loop {
        let held = lock.lock().unwrap_or_else(PoisonError::into_inner);
        // `LC_ALL`: the message below must not depend on the language.
        let result = observe_in(project, args, &[("LC_ALL", "C")], |_| {});
        drop(held);
        let Err(why) = result else {
            return Ok(());
        };
        match pauses.next() {
            Some(&pause) if half_written(&why) && unchanged() => {
                std::thread::sleep(Duration::from_millis(pause));
            }
            _ => return Err(why),
        }
    }
}

fn half_written(why: &str) -> bool {
    why.contains("fatal: failed to read ") && why.contains("/commondir: ")
}

pub fn checkout(project: &Path, dir: &Path, base: &str) -> Result<()> {
    let path = dir.to_str().ok_or("Non UTF-8 worktree path")?;
    if dir.try_exists().map_err(error)? {
        return Err(format!("Refusing to reuse existing worktree {path}"));
    }
    worktree(
        project,
        &["worktree", "add", "--quiet", "--detach", path, base],
        || !dir.exists(),
    )
}

pub fn diff(dir: &Path, base: &str) -> Result<String> {
    let stat = git(
        dir,
        &["diff", "--stat", "--no-ext-diff", base, "HEAD", "--"],
    )?;
    // Keep the start of the patch. A tail would begin inside an unnamed hunk.
    let mut patch = Vec::new();
    let mut total = 0;
    observe(
        dir,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--no-renames",
            "--submodule=short",
            base,
            "HEAD",
            "--",
        ],
        |bytes| {
            total += bytes.len();
            let room = PATCH_LIMIT - patch.len();
            patch.extend_from_slice(&bytes[..bytes.len().min(room)]);
        },
    )?;
    let shown = process::excerpt_code(&String::from_utf8_lossy(&patch), PATCH_LIMIT);
    let mut result = format!("{}\n{shown}", process::excerpt(&stat, 2000));
    if total > PATCH_LIMIT || shown.len() >= PATCH_LIMIT {
        let mut names = Vec::new();
        observe(
            dir,
            &[
                "diff",
                "--name-only",
                "-z",
                "--no-renames",
                base,
                "HEAD",
                "--",
            ],
            |bytes| names.extend_from_slice(bytes),
        )?;
        let names = String::from_utf8_lossy(&names);
        // Both commands use the same file order. The last visible file may
        // have been cut, so list it with the files that are missing.
        let complete = shown
            .lines()
            .filter(|l| l.starts_with("diff --git "))
            .count()
            .saturating_sub(1);
        let missing: Vec<_> = names
            .split('\0')
            .filter(|n| !n.is_empty())
            .skip(complete)
            .map(|n| format!("- {}", n.escape_debug()))
            .collect();
        result.push_str(&format!(
            "\n\nPATCH TRUNCATED. {} files are cut or missing above. Read each of them in this checkout before accepting:\n{}",
            missing.len(),
            process::excerpt(&missing.join("\n"), 8000)
        ));
    }
    Ok(result)
}

const PATCH_LIMIT: usize = 20_000;

/// Whitespace style is for the project's own checks to decide. Only refuse
/// changes that still contain an unresolved merge.
fn has_conflict_markers(dir: &Path) -> Result<bool> {
    let mut found = false;
    // Only the beginning of a line matters, however long that line is.
    let mut line = Vec::new();
    observe(
        dir,
        &[
            "diff",
            "--cached",
            "--unified=0",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
        ],
        |bytes| {
            for b in bytes {
                if *b == b'\n' {
                    line.clear();
                } else if line.len() < 9 {
                    line.push(*b);
                    found |= line == b"+<<<<<<< " || line == b"+>>>>>>> ";
                }
            }
        },
    )?;
    Ok(found)
}

/// A check may leave reports in its disposable worktree. Tracked files must
/// stay intact, or the check did not test the commit that will be delivered.
pub fn finish_check(dir: &Path, start: &str) -> Result<String> {
    if head(dir)? != start {
        return Err("Check changed Git HEAD. Inspect its worktree.".into());
    }
    if !git(dir, &["status", "--porcelain", "--untracked-files=no"])?.is_empty() {
        return Err("Check modified tracked files. Inspect its worktree.".into());
    }
    // Without this, releasing the worktree would refuse to remove it.
    git(dir, &["clean", "-fdq"])?;
    Ok(start.to_owned())
}

pub fn finish(dir: &Path, start: &str, write: bool, task: &str) -> Result<String> {
    if head(dir)? != start {
        return Err("Worker changed Git HEAD. Inspect its worktree.".into());
    }
    let dirty = !git(dir, &["status", "--porcelain", "--untracked-files=normal"])?.is_empty();
    if !write {
        return if dirty {
            Err("Read-only task modified its worktree".into())
        } else {
            Ok(start.to_owned())
        };
    }
    if !dirty {
        return Err("Write task returned no changes".into());
    }
    git(dir, &["add", "--all", "--", "."])?;
    if has_conflict_markers(dir)? {
        return Err("Changes contain unresolved conflict markers".into());
    }
    git(
        dir,
        &[
            "commit",
            "--quiet",
            "--no-verify",
            "-m",
            &format!("Hive: {task}"),
        ],
    )?;
    head(dir)
}

pub fn integrate(project: &Path, current: &str, start: &str, commit: &str) -> Result<String> {
    if start == commit {
        return Ok(current.to_owned());
    }
    if current == start {
        return Ok(commit.to_owned());
    }
    let tree = git(project, &["merge-tree", "--write-tree", current, commit])?;
    git(
        project,
        &[
            "commit-tree",
            &tree,
            "-p",
            current,
            "-p",
            commit,
            "-m",
            "Hive: combine parallel work",
        ],
    )
}

/// Pin combined commits before retiring their detached worktrees. The ref
/// provides a stable local handoff and protects paused runs from Git GC.
///
/// The ref moves before the run is saved, so an interruption can leave it one
/// integration ahead of `head`. Only this run writes the ref. Accept a value
/// that descends from the saved head, and refuse anything else.
pub fn pin(project: &Path, run: &str, base: &str, head: &str, commit: &str) -> Result<()> {
    let reference = format!("refs/{CLI}/hive/{run}");
    let expected = if head == base { "" } else { head };
    let Err(reason) = git(project, &["update-ref", &reference, commit, expected]) else {
        return Ok(());
    };
    let Ok(current) = git(project, &["rev-parse", "--verify", "--quiet", &reference]) else {
        return Err(reason);
    };
    if git(project, &["merge-base", "--is-ancestor", head, &current]).is_err() {
        return Err(reason);
    }
    git(project, &["update-ref", &reference, commit, &current])?;
    Ok(())
}

/// Never force removal. Preserve failed or locally modified work for inspection.
pub fn release(project: &Path, dir: &Path) {
    if let Some(path) = dir.to_str() {
        let _ = worktree(project, &["worktree", "remove", path], || dir.exists());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Repo(PathBuf);
    impl Repo {
        fn new() -> (Self, String) {
            let dir = std::env::temp_dir().join(super::super::new_key().unwrap());
            fs::create_dir(&dir).unwrap();
            let repo = Self(dir);
            git(&repo.0, &["init", "-q"]).unwrap();
            let base = repo.commit("base.txt", "base\n");
            (repo, base)
        }
        fn commit(&self, name: &str, text: &str) -> String {
            fs::write(self.0.join(name), text).unwrap();
            git(&self.0, &["add", "--all"]).unwrap();
            git(&self.0, &["commit", "-q", "-m", name]).unwrap();
            head(&self.0).unwrap()
        }
    }
    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn whitespace_is_accepted_but_unresolved_merges_are_not() {
        let (r, base) = Repo::new();
        fs::write(r.0.join("a.md"), "break  \ncrlf\r\nTitle\n=======\n").unwrap();
        let next = finish(&r.0, &base, true, "dev").unwrap();
        assert_ne!(next, base);
        fs::write(
            r.0.join("b"),
            "<<<<<<< ours\na\n=======\nb\n>>>>>>> theirs\n",
        )
        .unwrap();
        assert!(finish(&r.0, &next, true, "dev")
            .unwrap_err()
            .contains("conflict markers"));
    }

    #[test]
    fn checks_may_leave_reports_but_not_edit_tracked_files() {
        let (r, base) = Repo::new();
        fs::write(r.0.join("coverage.xml"), "report").unwrap();
        assert!(finish(&r.0, &base, false, "read").is_err());
        assert_eq!(finish_check(&r.0, &base).unwrap(), base);
        assert!(!r.0.join("coverage.xml").exists());
        fs::write(r.0.join("base.txt"), "edited").unwrap();
        assert!(finish_check(&r.0, &base).unwrap_err().contains("tracked"));
    }

    #[test]
    fn a_large_diff_starts_at_the_first_file_and_names_the_rest() {
        let (r, base) = Repo::new();
        r.commit("a.go", "func a() {\n\treturn\n}\n");
        let small = diff(&r.0, &base).unwrap();
        assert!(small.contains("+\treturn") && !small.contains("TRUNCATED"));
        r.commit("b.txt", &"a long line\n".repeat(20_000));
        r.commit("c.txt", "last\n");
        let text = diff(&r.0, &base).unwrap();
        assert!(text.contains("diff --git a/a.go") && text.contains("+\treturn"));
        let (_, missing) = text.split_once("PATCH TRUNCATED. 2 files").unwrap();
        assert!(missing.contains("- b.txt\n- c.txt") && !missing.contains("a.go"));
    }

    #[test]
    fn pin_recovers_its_own_unsaved_result_only() {
        let (r, base) = Repo::new();
        let lost = r.commit("lost", "1");
        pin(&r.0, "run", &base, &base, &lost).unwrap();
        // The daemon stopped here. The saved run still has head == base.
        git(&r.0, &["checkout", "-q", "--detach", &base]).unwrap();
        let retry = r.commit("retry", "2");
        pin(&r.0, "run", &base, &base, &retry).unwrap();
        let ahead = r.commit("ahead", "3");
        pin(&r.0, "run", &base, &retry, &ahead).unwrap();
        let newer = r.commit("newer", "4");
        pin(&r.0, "run", &base, &retry, &newer).unwrap();
        assert_eq!(
            git(&r.0, &["rev-parse", "refs/rusterm/hive/run"]).unwrap(),
            newer
        );
        // `lost` is on another branch, so the ref was not written by this run.
        assert!(pin(&r.0, "run", &base, &lost, &ahead).is_err());
        assert_eq!(
            git(&r.0, &["rev-parse", "refs/rusterm/hive/run"]).unwrap(),
            newer
        );
    }

    /// A worktree entry as another `git worktree add` leaves it for a moment:
    /// `commondir` is there and still empty. Git then refuses every `add` and
    /// `remove` of the repository.
    fn half_written_entry(repo: &Path) -> PathBuf {
        let entry = repo.join(".git/worktrees/half");
        fs::create_dir_all(&entry).unwrap();
        fs::write(entry.join("gitdir"), "/nowhere/.git\n").unwrap();
        fs::write(entry.join("commondir"), "").unwrap();
        entry
    }

    fn gone_after(entry: PathBuf, wait: Duration) -> std::thread::JoinHandle<()> {
        std::thread::spawn(move || {
            std::thread::sleep(wait);
            fs::remove_dir_all(entry).unwrap();
        })
    }

    #[test]
    fn a_half_written_entry_of_another_git_is_waited_out() {
        let (r, base) = Repo::new();
        let out = Repo::new().0;
        let dir = out.0.join("tree");
        let other = gone_after(half_written_entry(&r.0), Duration::from_millis(200));
        checkout(&r.0, &dir, &base).unwrap();
        other.join().unwrap();
        assert_eq!(head(&dir).unwrap(), base);

        let other = gone_after(half_written_entry(&r.0), Duration::from_millis(200));
        release(&r.0, &dir);
        other.join().unwrap();
        assert!(!dir.exists(), "the worktree was not removed");
    }

    #[test]
    fn a_half_written_entry_that_stays_is_reported_in_a_bounded_time() {
        let (r, base) = Repo::new();
        let out = Repo::new().0;
        let dir = out.0.join("tree");
        half_written_entry(&r.0);
        let start = std::time::Instant::now();
        let why = checkout(&r.0, &dir, &base).unwrap_err();
        assert!(why.contains("half/commondir"), "{why}");
        assert!(start.elapsed() < Duration::from_secs(10), "waited too long");
        assert!(!dir.exists());
    }

    #[test]
    fn worktree_commands_of_one_repository_wait_for_each_other() {
        let (r, base) = Repo::new();
        let out = Repo::new().0;
        let linked = out.0.join("linked");
        checkout(&r.0, &linked, &base).unwrap();
        // The main checkout and a linked one are one repository.
        let lock = worktree_lock(&linked).unwrap();
        let held = lock.lock().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let (repo, dir, start) = (r.0.clone(), out.0.join("tree"), base.clone());
        let waiting = std::thread::spawn(move || {
            tx.send(checkout(&repo, &dir, &start)).unwrap();
        });
        assert!(
            rx.recv_timeout(Duration::from_millis(500)).is_err(),
            "a worktree was added while the lock was held"
        );
        // Another repository does not wait.
        let (elsewhere, its_base) = Repo::new();
        checkout(&elsewhere.0, &out.0.join("other"), &its_base).unwrap();
        drop(held);
        rx.recv_timeout(Duration::from_secs(30)).unwrap().unwrap();
        waiting.join().unwrap();
    }

    #[test]
    fn workers_that_start_together_all_get_their_worktree() {
        let (r, base) = Repo::new();
        let out = Repo::new().0;
        for round in 0..20 {
            std::thread::scope(|scope| {
                for n in 0..4 {
                    let dir = out.0.join(format!("{round}-{n}"));
                    let (repo, base) = (&r.0, &base);
                    scope.spawn(move || {
                        checkout(repo, &dir, base).unwrap();
                        release(repo, &dir);
                        assert!(!dir.exists());
                    });
                }
            });
        }
    }
}
