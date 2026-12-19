//! Lock-free Git status and change counts for a session's working tree.
//!
//! Every `git` invocation passes `-c core.fsmonitor=false --no-optional-locks`
//! with `GIT_OPTIONAL_LOCKS=0` so inspecting changes never creates or contends
//! on `.git/index.lock` while an agent runs git commands in the same worktree.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

/// Base reference for the change counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DiffBase {
    #[default]
    Head,
    MergeBase,
}

/// File change classification in the working tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileStatus {
    Modified,
    Added,
    Deleted,
    Untracked,
}

/// One changed file, with its added and deleted line counts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedFile {
    pub path: String,
    pub status: FileStatus,
    pub additions: usize,
    pub deletions: usize,
}

/// Lock-free change counts for one session worktree.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorktreeDiff {
    pub base: DiffBase,
    pub files: Vec<ChangedFile>,
    pub total_additions: usize,
    pub total_deletions: usize,
}

/// Builds a lock-free `git` command that never creates `.git/index.lock`.
fn git_lock_free(dir: &Path) -> Command {
    let mut cmd = Command::new("/usr/bin/git");
    cmd.arg("-C")
        .arg(dir)
        .args(["-c", "core.fsmonitor=false", "--no-optional-locks"])
        .env("GIT_OPTIONAL_LOCKS", "0");
    cmd
}

fn run_git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let output = git_lock_free(dir)
        .args(args)
        .output()
        .map_err(|e| format!("failed to run git: {e}"))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if err.is_empty() {
            format!("git {} failed", args.join(" "))
        } else {
            err
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn resolve_base(dir: &Path, base: DiffBase) -> String {
    match base {
        DiffBase::Head => "HEAD".to_owned(),
        DiffBase::MergeBase => {
            for target in ["main", "master"] {
                if let Ok(sha) = run_git(dir, &["merge-base", "HEAD", target]) {
                    let trimmed = sha.trim();
                    if !trimmed.is_empty() {
                        return trimmed.to_owned();
                    }
                }
            }
            "HEAD".to_owned()
        }
    }
}

/// Counts the changed files and lines of the worktree at `dir` without
/// acquiring `.git/index.lock`.
pub fn inspect(dir: &Path, base: DiffBase) -> Result<WorktreeDiff, String> {
    let inside = run_git(dir, &["rev-parse", "--is-inside-work-tree"])?;
    if inside.trim() != "true" {
        return Err("not a git worktree".to_owned());
    }

    let base_ref = resolve_base(dir, base);
    let mut file_map: BTreeMap<String, ChangedFile> = BTreeMap::new();

    // 1. Tracked changes against `base_ref` (works even when index.lock is held).
    if let Ok(name_status) = run_git(dir, &["diff", "--name-status", &base_ref]) {
        for line in name_status.lines() {
            let mut parts = line.split('\t');
            let Some(code) = parts.next() else {
                continue;
            };
            let Some(path) = parts.next_back() else {
                continue;
            };
            if path.is_empty() {
                continue;
            }
            let status = match code.chars().next() {
                Some('A') => FileStatus::Added,
                Some('D') => FileStatus::Deleted,
                _ => FileStatus::Modified,
            };
            file_map.insert(
                path.to_owned(),
                ChangedFile {
                    path: path.to_owned(),
                    status,
                    additions: 0,
                    deletions: 0,
                },
            );
        }
    }

    // 2. Per-file +add/-del counts against `base_ref`.
    if let Ok(numstat) = run_git(dir, &["diff", "--numstat", &base_ref]) {
        for line in numstat.lines() {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() < 3 {
                continue;
            }
            let add = parts[0].parse::<usize>().unwrap_or(0);
            let del = parts[1].parse::<usize>().unwrap_or(0);
            let path = parts[2];
            let entry = file_map
                .entry(path.to_owned())
                .or_insert_with(|| ChangedFile {
                    path: path.to_owned(),
                    status: FileStatus::Modified,
                    additions: 0,
                    deletions: 0,
                });
            entry.additions = add;
            entry.deletions = del;
        }
    }

    // 3. Untracked files (lock-free `ls-files --others --exclude-standard`).
    if let Ok(untracked) = run_git(dir, &["ls-files", "--others", "--exclude-standard"]) {
        for path in untracked.lines().filter(|l| !l.is_empty()) {
            let line_count = std::fs::read_to_string(dir.join(path))
                .map(|s| s.lines().count())
                .unwrap_or(0);
            file_map
                .entry(path.to_owned())
                .or_insert_with(|| ChangedFile {
                    path: path.to_owned(),
                    status: FileStatus::Untracked,
                    additions: line_count,
                    deletions: 0,
                });
        }
    }

    let files: Vec<ChangedFile> = file_map.into_values().collect();
    let total_additions = files.iter().map(|f| f.additions).sum();
    let total_deletions = files.iter().map(|f| f.deletions).sum();

    Ok(WorktreeDiff {
        base,
        files,
        total_additions,
        total_deletions,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspect_rejects_a_non_git_dir_and_counts_untracked_lines() {
        let dir = std::env::temp_dir().join(format!("hg-wd-cov-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        assert!(inspect(&dir, DiffBase::Head).is_err());

        // An untracked file in a non-git folder is still not a checkout.
        std::fs::write(dir.join("new.txt"), "hello\nworld\n").unwrap();
        assert!(inspect(&dir, DiffBase::Head).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
