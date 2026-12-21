//! Zero-spawn Git branch detection by walking upward to `.git` (directory or
//! worktree `gitdir:` file) and reading `HEAD` with `(dev, ino, mtime)` caching.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

/// Maximum bytes read from `.git` or `HEAD` files.
const READ_LIMIT: u64 = 4096;
/// Bound cache growth over long-lived sessions.
const CACHE_LIMIT: usize = 512;

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileKey {
    dev: u64,
    ino: u64,
    mtime: i64,
    mtime_nsec: i64,
}

impl FileKey {
    fn of(meta: &fs::Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            mtime: meta.mtime(),
            mtime_nsec: meta.mtime_nsec(),
        }
    }
}

struct CachedHead {
    key: FileKey,
    branch: Option<String>,
}

fn cache() -> &'static Mutex<HashMap<PathBuf, CachedHead>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedHead>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Returns the current Git branch name (or 7-char short hash on detached HEAD)
/// for `cwd`, or `None` if `cwd` is not inside a Git checkout.
pub(crate) fn branch_for(cwd: &Path) -> Option<String> {
    let head = find_head(cwd)?;
    let meta = fs::metadata(&head).ok()?;
    if !meta.is_file() {
        return None;
    }
    let key = FileKey::of(&meta);
    {
        let guard = cache().lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = guard.get(&head) {
            if entry.key == key {
                return entry.branch.clone();
            }
        }
    }
    let branch = read_head(&head);
    let mut guard = cache().lock().unwrap_or_else(PoisonError::into_inner);
    if guard.len() >= CACHE_LIMIT && !guard.contains_key(&head) {
        guard.clear();
    }
    guard.insert(
        head,
        CachedHead {
            key,
            branch: branch.clone(),
        },
    );
    branch
}

fn find_head(start: &Path) -> Option<PathBuf> {
    let mut dir = Some(start);
    while let Some(current) = dir {
        let dot_git = current.join(".git");
        if let Ok(meta) = fs::symlink_metadata(&dot_git) {
            if meta.is_dir() {
                return Some(dot_git.join("HEAD"));
            }
            if meta.is_file() {
                let text = read_small(&dot_git)?;
                for line in text.lines() {
                    if let Some(rest) = line.strip_prefix("gitdir:") {
                        let target = rest.trim();
                        if target.is_empty() {
                            return None;
                        }
                        let path = Path::new(target);
                        let gitdir = if path.is_absolute() {
                            path.to_path_buf()
                        } else {
                            current.join(path)
                        };
                        return Some(gitdir.join("HEAD"));
                    }
                }
                return None;
            }
        }
        dir = current.parent();
    }
    None
}

fn read_small(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut buf = String::new();
    file.take(READ_LIMIT).read_to_string(&mut buf).ok()?;
    Some(buf)
}

fn read_head(path: &Path) -> Option<String> {
    let content = read_small(path)?;
    let line = content.lines().next()?.trim();
    if line.is_empty() {
        return None;
    }
    let raw = if let Some(branch) = line.strip_prefix("ref: refs/heads/") {
        branch
    } else if let Some(reference) = line.strip_prefix("ref: ") {
        reference.strip_prefix("refs/").unwrap_or(reference)
    } else if line.len() >= 7 && line.bytes().all(|b| b.is_ascii_hexdigit()) {
        &line[..7]
    } else {
        return None;
    };
    let clean = raw.trim().replace(char::is_control, "?");
    (!clean.is_empty()).then_some(clean)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("rusterm-git-head-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn reads_branch_from_repo_root_and_nested_subdir() {
        let root = scratch("standard");
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(
            root.join(".git/HEAD"),
            "ref: refs/heads/feat/jwt-rotation\n",
        )
        .unwrap();
        let nested = root.join("src/deep/nested");
        fs::create_dir_all(&nested).unwrap();

        assert_eq!(branch_for(&root).as_deref(), Some("feat/jwt-rotation"));
        assert_eq!(branch_for(&nested).as_deref(), Some("feat/jwt-rotation"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn reads_branch_from_worktree_gitdir_file_absolute_and_relative() {
        let root = scratch("worktree");
        let real_git = root.join("main/.git/worktrees/wt1");
        fs::create_dir_all(&real_git).unwrap();
        fs::write(
            real_git.join("HEAD"),
            "ref: refs/heads/spawn_hundreds_agents\n",
        )
        .unwrap();

        // Absolute gitdir
        let wt_abs = root.join("wt-abs");
        fs::create_dir_all(wt_abs.join("sub")).unwrap();
        fs::write(
            wt_abs.join(".git"),
            format!("gitdir: {}\n", real_git.display()),
        )
        .unwrap();
        assert_eq!(
            branch_for(&wt_abs.join("sub")).as_deref(),
            Some("spawn_hundreds_agents")
        );

        // Relative gitdir
        let wt_rel = root.join("wt-rel");
        fs::create_dir_all(&wt_rel).unwrap();
        fs::write(wt_rel.join(".git"), "gitdir: ../main/.git/worktrees/wt1\n").unwrap();
        assert_eq!(
            branch_for(&wt_rel).as_deref(),
            Some("spawn_hundreds_agents")
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn detached_head_returns_short_seven_char_hash() {
        let root = scratch("detached");
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(
            root.join(".git/HEAD"),
            "13cd13614b983f19f32ea645799da668effaa591\n",
        )
        .unwrap();
        assert_eq!(branch_for(&root).as_deref(), Some("13cd136"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn detects_branch_change_when_head_is_replaced() {
        let root = scratch("update");
        fs::create_dir_all(root.join(".git")).unwrap();
        let head = root.join(".git/HEAD");
        fs::write(&head, "ref: refs/heads/main\n").unwrap();
        assert_eq!(branch_for(&root).as_deref(), Some("main"));

        // Git updates HEAD atomically via rename, changing inode/mtime.
        let tmp = root.join(".git/HEAD.lock");
        fs::write(&tmp, "ref: refs/heads/fix/hot-path\n").unwrap();
        fs::rename(&tmp, &head).unwrap();
        assert_eq!(branch_for(&root).as_deref(), Some("fix/hot-path"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn non_git_directory_returns_none() {
        let root = scratch("nogit");
        assert_eq!(branch_for(&root), None);
        let _ = fs::remove_dir_all(root);
    }
}
