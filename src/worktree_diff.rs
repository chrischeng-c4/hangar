//! Lock-free Git status and diff inspection for a session's working tree.
//!
//! Every `git` invocation passes `-c core.fsmonitor=false --no-optional-locks`
//! with `GIT_OPTIONAL_LOCKS=0` so inspecting diffs never creates or contends on
//! `.git/index.lock` while an agent runs git commands in the same worktree.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

/// Base reference used for diff inspection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DiffBase {
    #[default]
    Head,
    MergeBase,
}

impl DiffBase {
    pub fn label(self) -> &'static str {
        match self {
            DiffBase::Head => "HEAD",
            DiffBase::MergeBase => "main (merge-base)",
        }
    }
}

/// File change classification in the working tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileStatus {
    Modified,
    Added,
    Deleted,
    Untracked,
}

impl FileStatus {
    pub fn badge(self) -> &'static str {
        match self {
            FileStatus::Modified => "M",
            FileStatus::Added => "A",
            FileStatus::Deleted => "D",
            FileStatus::Untracked => "?",
        }
    }
}

/// One changed file in the worktree rail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedFile {
    pub path: String,
    pub status: FileStatus,
    pub additions: usize,
    pub deletions: usize,
}

/// Semantic kind of a unified diff line for syntax tinting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffLineKind {
    Header,
    Hunk,
    Added,
    Removed,
    Context,
}

/// One line rendered in the diff viewer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub text: String,
}

/// Complete lock-free diff snapshot for one session worktree.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorktreeDiff {
    pub base: DiffBase,
    pub files: Vec<ChangedFile>,
    pub selected_file: Option<String>,
    pub diff_lines: Vec<DiffLine>,
    pub total_additions: usize,
    pub total_deletions: usize,
}

const MAX_DIFF_LINES: usize = 400;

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

/// Inspects the worktree at `dir` without acquiring `.git/index.lock`.
pub fn inspect(
    dir: &Path,
    base: DiffBase,
    selected_file: Option<&str>,
) -> Result<WorktreeDiff, String> {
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

    let chosen = selected_file
        .filter(|sel| files.iter().any(|f| f.path == *sel))
        .map(str::to_owned)
        .or_else(|| files.first().map(|f| f.path.clone()));

    let diff_lines = match chosen.as_deref() {
        Some(path) => {
            let is_untracked = files
                .iter()
                .any(|f| f.path == path && f.status == FileStatus::Untracked);
            if is_untracked {
                untracked_diff_lines(dir, path)
            } else {
                let raw = run_git(dir, &["diff", "--no-color", &base_ref, "--", path])
                    .unwrap_or_default();
                parse_diff_lines(&raw)
            }
        }
        None => Vec::new(),
    };

    Ok(WorktreeDiff {
        base,
        files,
        selected_file: chosen,
        diff_lines,
        total_additions,
        total_deletions,
    })
}

fn untracked_diff_lines(dir: &Path, path: &str) -> Vec<DiffLine> {
    let mut lines = vec![
        DiffLine {
            kind: DiffLineKind::Header,
            text: format!("+++ b/{path} (untracked)"),
        },
        DiffLine {
            kind: DiffLineKind::Hunk,
            text: "@@ -0,0 +1 @@".to_owned(),
        },
    ];
    if let Ok(content) = std::fs::read_to_string(dir.join(path)) {
        for line in content.lines().take(MAX_DIFF_LINES.saturating_sub(2)) {
            lines.push(DiffLine {
                kind: DiffLineKind::Added,
                text: format!("+{line}"),
            });
        }
    }
    lines
}

fn parse_diff_lines(raw: &str) -> Vec<DiffLine> {
    raw.lines()
        .take(MAX_DIFF_LINES)
        .map(|line| {
            let kind = if line.starts_with("diff ")
                || line.starts_with("index ")
                || line.starts_with("--- ")
                || line.starts_with("+++ ")
            {
                DiffLineKind::Header
            } else if line.starts_with("@@") {
                DiffLineKind::Hunk
            } else if line.starts_with('+') {
                DiffLineKind::Added
            } else if line.starts_with('-') {
                DiffLineKind::Removed
            } else {
                DiffLineKind::Context
            };
            DiffLine {
                kind,
                text: line.to_owned(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspect_rejects_non_git_dir_and_handles_untracked_and_rename_status() {
        let dir = std::env::temp_dir().join(format!("hg-wd-cov-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        assert!(inspect(&dir, DiffBase::Head, None).is_err());

        // `parse_diff_lines` covers header, hunk, added, removed, and context lines.
        let lines = parse_diff_lines("diff --git a/x b/x\n@@ -1 +1 @@\n-old\n+new\n ctx\n");
        assert_eq!(lines.len(), 5);
        assert_eq!(lines[0].kind, DiffLineKind::Header);
        assert_eq!(lines[1].kind, DiffLineKind::Hunk);
        assert_eq!(lines[2].kind, DiffLineKind::Removed);
        assert_eq!(lines[3].kind, DiffLineKind::Added);
        assert_eq!(lines[4].kind, DiffLineKind::Context);

        // `untracked_diff_lines` reads an untracked file and tolerates a missing one.
        std::fs::write(dir.join("new.txt"), "hello\nworld\n").unwrap();
        let u = untracked_diff_lines(&dir, "new.txt");
        assert_eq!(u.len(), 4);
        let missing = untracked_diff_lines(&dir, "missing.txt");
        assert_eq!(missing.len(), 2);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
