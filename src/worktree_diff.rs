//! Lock-free Git status and change counts for a session's working tree.
//!
//! Inspecting never creates or contends on `.git/index.lock` while an agent
//! runs git commands in the same worktree, and git runs without external
//! helpers: the folder can be written by others, so nothing that its own
//! configuration names is started.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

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

/// How long [`inspect`] may take, all its `git` calls together.
pub const TIME_LIMIT: Duration = Duration::from_secs(10);

/// The most output of one `git` call that is read.
const MOST_OUTPUT: u64 = 8 * 1024 * 1024;

/// An untracked file that is larger is counted as a file, not by its lines.
const MOST_FILE: u64 = 1024 * 1024;

/// A folder to read without any program that its own configuration names.
struct Repo<'a> {
    dir: &'a Path,
    deadline: Instant,
    /// Configuration that switches the filters of the repository off.
    overrides: Vec<(String, &'static str)>,
}

impl<'a> Repo<'a> {
    fn open(dir: &'a Path, limit: Duration) -> Result<Self, String> {
        let mut repo = Self {
            dir,
            deadline: Instant::now() + limit,
            overrides: Vec::new(),
        };
        repo.overrides = repo.filters_off()?;
        Ok(repo)
    }

    /// A filter that the configuration of the repository defines runs when
    /// `git diff` reads a file, so each one is set to nothing. A filter of
    /// the user's own configuration stays as it is.
    fn filters_off(&self) -> Result<Vec<(String, &'static str)>, String> {
        let args = [
            "config",
            "--includes",
            "--show-scope",
            "--name-only",
            "-z",
            "--get-regexp",
            "^filter\\.",
        ];
        // `git config` ends with 1 when nothing matches.
        let listed = self.output(&args, &[0, 1])?;
        let mut names = BTreeSet::new();
        let mut fields = listed.split('\0');
        while let (Some(scope), Some(key)) = (fields.next(), fields.next()) {
            if !matches!(scope, "local" | "worktree") {
                continue;
            }
            let inner = key.strip_prefix("filter.").and_then(|k| k.rsplit_once('.'));
            if let Some((name, _)) = inner {
                names.insert(name.to_owned());
            }
        }
        Ok(names
            .into_iter()
            .flat_map(|name| {
                [
                    ("clean", ""),
                    ("smudge", ""),
                    ("process", ""),
                    ("required", "false"),
                ]
                .map(|(key, value)| (format!("filter.{name}.{key}"), value))
            })
            .collect())
    }

    /// `git` with no lock, no pager, no prompt, no hook, no monitor, no
    /// transport and no input.
    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new("/usr/bin/git");
        cmd.arg("-C")
            .arg(self.dir)
            .args(["--no-pager", "--no-optional-locks"])
            .args(["-c", "core.fsmonitor=false"])
            .args(["-c", "core.hooksPath=/dev/null"])
            .args(args)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_PAGER", "cat")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_ALLOW_PROTOCOL", "none")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_EXTERNAL_DIFF")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped());
        // By environment and not by `-c`, so that a `=` in a name is kept.
        cmd.env("GIT_CONFIG_COUNT", self.overrides.len().to_string());
        for (index, (key, value)) in self.overrides.iter().enumerate() {
            cmd.env(format!("GIT_CONFIG_KEY_{index}"), key)
                .env(format!("GIT_CONFIG_VALUE_{index}"), value);
        }
        cmd
    }

    fn output(&self, args: &[&str], ok: &[i32]) -> Result<String, String> {
        let failed = || format!("git {} failed", args.join(" "));
        let mut child = self
            .command(args)
            .spawn()
            .map_err(|e| format!("failed to run git: {e}"))?;
        let pipe = child.stdout.take().ok_or_else(failed)?;
        let reader = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let mut pipe = pipe.take(MOST_OUTPUT);
            pipe.read_to_end(&mut bytes).map(|_| bytes)
        });
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < self.deadline => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("git took too long".to_owned());
                }
            }
        };
        let bytes = reader.join().map_err(|_| failed())?.map_err(|_| failed())?;
        if !status.code().is_some_and(|code| ok.contains(&code)) {
            return Err(failed());
        }
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn run(&self, args: &[&str]) -> Result<String, String> {
        self.output(args, &[0])
    }

    fn diff(&self, kind: &str, base: &str) -> Result<String, String> {
        self.run(&[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=dirty",
            kind,
            base,
            "--",
        ])
    }

    /// The lines of an untracked file. A link, a pipe and a large file have
    /// none.
    fn lines_of(&self, path: &str) -> usize {
        let file = self.dir.join(path);
        let small = std::fs::symlink_metadata(&file)
            .is_ok_and(|meta| meta.is_file() && meta.len() <= MOST_FILE);
        if !small || Instant::now() >= self.deadline {
            return 0;
        }
        std::fs::read_to_string(file).map_or(0, |text| text.lines().count())
    }
}

fn resolve_base(repo: &Repo, base: DiffBase) -> String {
    match base {
        DiffBase::Head => "HEAD".to_owned(),
        DiffBase::MergeBase => {
            for target in ["main", "master"] {
                if let Ok(sha) = repo.run(&["merge-base", "HEAD", target]) {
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
    inspect_within(dir, base, TIME_LIMIT)
}

/// [`inspect`] that gives up after `limit`.
pub fn inspect_within(dir: &Path, base: DiffBase, limit: Duration) -> Result<WorktreeDiff, String> {
    let repo = Repo::open(dir, limit)?;
    let inside = repo.run(&["rev-parse", "--is-inside-work-tree"])?;
    if inside.trim() != "true" {
        return Err("not a git worktree".to_owned());
    }

    let base_ref = resolve_base(&repo, base);
    let mut file_map: BTreeMap<String, ChangedFile> = BTreeMap::new();

    // 1. Tracked changes against `base_ref` (works even when index.lock is held).
    if let Ok(name_status) = repo.diff("--name-status", &base_ref) {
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
    if let Ok(numstat) = repo.diff("--numstat", &base_ref) {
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
    if let Ok(untracked) = repo.run(&["ls-files", "--others", "--exclude-standard"]) {
        for path in untracked.lines().filter(|l| !l.is_empty()) {
            let line_count = repo.lines_of(path);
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
    fn a_time_limit_that_is_over_ends_the_count() {
        let dir = std::env::temp_dir();
        assert!(inspect_within(&dir, DiffBase::Head, Duration::ZERO).is_err());
    }

    #[test]
    fn inspect_rejects_a_non_git_dir_even_with_untracked_files() {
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
