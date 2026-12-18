//! Git never checks out or commits in the caller's checkout. Each write worker
//! produces a commit on a detached worktree. Combine these with merge-tree, so
//! a conflict cannot leave the source checkout in the middle of a merge.
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use super::{error, process, Result};

fn git(cwd: &Path, args: &[&str]) -> Result<String> {
    let mut cmd = process::command(Path::new("/usr/bin/git"), cwd);
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "user.name=Hangar Hive",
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
        |_, _| {},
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

pub fn checkout(project: &Path, dir: &Path, base: &str) -> Result<()> {
    let path = dir.to_str().ok_or("Non UTF-8 worktree path")?;
    if dir.try_exists().map_err(error)? {
        return Err(format!("Refusing to reuse existing worktree {path}"));
    }
    git(
        project,
        &["worktree", "add", "--quiet", "--detach", path, base],
    )?;
    Ok(())
}

pub fn diff(dir: &Path, base: &str) -> Result<String> {
    let stat = git(
        dir,
        &["diff", "--stat", "--no-ext-diff", base, "HEAD", "--"],
    )?;
    let patch = git(
        dir,
        &["diff", "--no-ext-diff", "--no-textconv", base, "HEAD", "--"],
    )?;
    Ok(format!(
        "{}\n{}",
        process::excerpt(&stat, 2000),
        process::excerpt(&patch, 20000)
    ))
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
    git(dir, &["diff", "--cached", "--check"])?;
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
pub fn pin(project: &Path, run: &str, previous: Option<&str>, commit: &str) -> Result<()> {
    let reference = format!("refs/hangar/hive/{run}");
    git(
        project,
        &["update-ref", &reference, commit, previous.unwrap_or("")],
    )?;
    Ok(())
}

/// Never force removal. Preserve failed or locally modified work for inspection.
pub fn release(project: &Path, dir: &Path) {
    if let Some(path) = dir.to_str() {
        let _ = git(project, &["worktree", "remove", path]);
    }
}
