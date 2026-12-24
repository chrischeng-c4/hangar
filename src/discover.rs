//! Zero-spawn workspace structure discovery and sibling git worktree helpers.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::git_head;
use crate::git_run::{self, Limit};

/// Maximum bytes read from `.git`, `commondir`, or `gitdir` metadata files.
const READ_LIMIT: u64 = 4096;

/// Folders directly under `$HOME` that macOS guards with TCC prompts.
const GUARDED: [&str; 7] = [
    "desktop",
    "documents",
    "downloads",
    "library",
    "movies",
    "music",
    "pictures",
];

/// How long git may work for one command.
pub(crate) const GIT_LIMIT: Duration = Duration::from_secs(60);
/// A worktree that is younger than this can still have its hook running. An
/// older one is taken for done: longer than [`GIT_LIMIT`], but `wt new` and git
/// by hand have no limit, so a very slow hook can still run in it.
const NEW: Duration = Duration::from_secs(10 * 60);

/// Structural discovery result for a workspace root directory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Discovery {
    /// `"repo"`, `"group"`, or `"folder"`.
    pub kind: String,
    /// Canonicalized root path (or original path if canonicalization fails).
    pub root: PathBuf,
    /// Main checkout and linked worktrees when `kind == "repo"`.
    pub worktrees: Vec<WorktreeEntry>,
    /// Direct child git repositories when `kind == "group"`.
    pub repos: Vec<RepoEntry>,
}

/// One git worktree (main checkout or linked worktree) belonging to a repo workspace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeEntry {
    pub name: String,
    pub path: PathBuf,
    pub branch: Option<String>,
    pub is_main: bool,
    pub open_session_ids: Vec<u64>,
    /// The saved Claude tabs there that have not started, by tab id.
    #[serde(default)]
    pub not_started_tab_ids: Vec<String>,
}

/// One direct child git repository inside a group workspace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoEntry {
    pub name: String,
    pub path: PathBuf,
    pub branch: Option<String>,
    pub open_session_ids: Vec<u64>,
    /// The saved Claude tabs there that have not started, by tab id.
    #[serde(default)]
    pub not_started_tab_ids: Vec<String>,
}

thread_local! {
    static LOOKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How often this thread has looked at a folder in a build with debug
/// assertions. The thread that draws the window must not: a disk can be late.
#[doc(hidden)]
pub fn looks_of_this_thread() -> usize {
    LOOKS.get()
}

fn note_look() {
    if cfg!(debug_assertions) {
        LOOKS.set(LOOKS.get() + 1);
    }
}

/// Fast zero-spawn classification of `root` as `"repo"`, `"group"`, or `"folder"`.
pub fn workspace_kind(root: &Path) -> &'static str {
    note_look();
    let root_canon = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    if has_dot_git(&root_canon) {
        return "repo";
    }
    let home = resolved_home();
    let Ok(entries) = fs::read_dir(&root_canon) else {
        return "folder";
    };
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().into_string().ok() else {
            continue;
        };
        if name.starts_with('.') || name.contains(char::is_control) {
            continue;
        }
        if let Some(child_path) = accessible_child_dir(&entry, home.as_deref()) {
            if has_dot_git(&child_path) {
                return "group";
            }
        }
    }
    "folder"
}

/// Zero-spawn workspace structure discovery.
///
/// - If `root/.git` exists (directory or worktree file): `kind = "repo"`,
///   listing the main checkout and all linked git worktrees discovered from
///   `<common_git_dir>/worktrees/*/gitdir`.
/// - Else if one or more direct non-hidden subdirectories contain `.git`:
///   `kind = "group"`, listing each child repo with its path and branch.
/// - Else: `kind = "folder"`.
pub fn discover_workspace(root: &Path) -> Discovery {
    note_look();
    let root_canon = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    if let Some((main_checkout, common_git_dir)) = resolve_repo_dirs(&root_canon) {
        let worktrees = discover_worktrees(&root_canon, main_checkout.as_deref(), &common_git_dir);
        return Discovery {
            kind: "repo".to_owned(),
            root: root_canon,
            worktrees,
            repos: Vec::new(),
        };
    }

    let home = resolved_home();
    let mut repos = Vec::new();
    if let Ok(entries) = fs::read_dir(&root_canon) {
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if name.starts_with('.') || name.contains(char::is_control) {
                continue;
            }
            let Some(child_path) = accessible_child_dir(&entry, home.as_deref()) else {
                continue;
            };
            if has_dot_git(&child_path) {
                let canon = fs::canonicalize(&child_path).unwrap_or(child_path);
                let branch = git_head::branch_for(&canon);
                repos.push(RepoEntry {
                    name,
                    path: canon,
                    branch,
                    open_session_ids: Vec::new(),
                    not_started_tab_ids: Vec::new(),
                });
            }
        }
    }
    repos.sort_by(|a, b| (a.name.to_lowercase(), &a.name).cmp(&(b.name.to_lowercase(), &b.name)));

    if !repos.is_empty() {
        Discovery {
            kind: "group".to_owned(),
            root: root_canon,
            worktrees: Vec::new(),
            repos,
        }
    } else {
        Discovery {
            kind: "folder".to_owned(),
            root: root_canon,
            worktrees: Vec::new(),
            repos: Vec::new(),
        }
    }
}

/// Where new worktrees are placed relative to the primary checkout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorktreeLayout {
    #[default]
    Grouped,
    Alongside,
}

impl WorktreeLayout {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "grouped" => Ok(Self::Grouped),
            "alongside" => Ok(Self::Alongside),
            _ => Err("worktree_layout must be grouped or alongside".into()),
        }
    }
}

/// The name of the folder above, for a folder that is named `main`.
fn above_main(folder: &Path) -> Option<&OsStr> {
    (folder.file_name()? == "main").then(|| folder.parent()?.file_name())?
}

/// The name of a workspace on `folder` that the user gave none
/// (`docs/worktree-layout.md`). It reads only the path.
pub fn default_name(folder: Option<&Path>) -> String {
    let name = folder.map_or_else(String::new, |folder| {
        above_main(folder)
            .or(folder.file_name())
            .unwrap_or(folder.as_os_str())
            .to_string_lossy()
            .replace(char::is_control, "?")
    });
    if name.is_empty() {
        "~".to_owned()
    } else {
        name
    }
}

/// [`default_name`] of the folder that `folder` leads to: its symlinks are
/// followed on the disk.
pub(crate) fn real_name(folder: &Path) -> String {
    note_look();
    let real = fs::canonicalize(folder);
    default_name(Some(real.as_deref().unwrap_or(folder)))
}

/// The layout that a new workspace on `folder` starts with: that of its main
/// checkout, which it looks for on the disk. A bare repository has none, and
/// the worktree `main` beside this one takes its place.
pub fn default_layout(folder: &Path) -> WorktreeLayout {
    match main_checkout(folder) {
        Ok(main) => layout_of_main(&main_of_bare(&main).unwrap_or(main)),
        Err(_) => layout_of_main(&fs::canonicalize(folder).unwrap_or_else(|_| folder.into())),
    }
}

/// The worktree `main` beside the worktree `checkout` of a bare repository,
/// when it is of the same one.
fn main_of_bare(checkout: &Path) -> Option<PathBuf> {
    let bare = |dir: &Path| match resolve_repo_dirs(dir)? {
        (None, common) => Some(common),
        _ => None,
    };
    let common = bare(checkout)?;
    let beside = checkout.parent()?.join("main");
    (bare(&beside)? == common).then_some(beside)
}

/// [`default_layout`] for a folder that is its own main checkout. It reads
/// only the path.
pub(crate) fn layout_of_main(main: &Path) -> WorktreeLayout {
    match above_main(main) {
        Some(_) => WorktreeLayout::Alongside,
        None => WorktreeLayout::Grouped,
    }
}

/// The main checkout of the repository that holds `folder`. For a worktree of
/// a bare repository it is that worktree.
pub(crate) fn main_checkout(folder: &Path) -> Result<PathBuf, String> {
    note_look();
    let canon_input = fs::canonicalize(folder).map_err(|err| {
        format!(
            "repository path {} is not accessible: {err}",
            folder.display()
        )
    })?;
    let checkout_root = find_checkout_root(&canon_input)
        .ok_or_else(|| format!("{} is not inside a git repository", canon_input.display()))?;
    match resolve_repo_dirs(&checkout_root) {
        Some((Some(main), _)) => Ok(main),
        Some((None, _)) => Ok(checkout_root),
        None => Err(format!("{} is not a git repository", canon_input.display())),
    }
}

/// The preview and creation paths must agree even from a linked checkout.
pub fn worktree_target(
    repo_root: &Path,
    name: &str,
    layout: WorktreeLayout,
) -> Result<(PathBuf, PathBuf), String> {
    validate_worktree_name(name)?;
    let base_repo = main_checkout(repo_root)?;
    let place = worktree_place(&base_repo, name, layout)
        .ok_or_else(|| format!("invalid repository directory: {}", base_repo.display()))?;
    Ok((base_repo, place))
}

/// Where the worktree `name` of the main checkout `main` goes. It does not look
/// at the disk, so the thread of the window can ask.
pub(crate) fn worktree_place(main: &Path, name: &str, layout: WorktreeLayout) -> Option<PathBuf> {
    validate_worktree_name(name).ok()?;
    let parent = main.parent()?;
    let repo_name = main.file_name()?.to_str().filter(|s| !s.is_empty())?;
    let root = match layout {
        WorktreeLayout::Grouped => parent.join(format!("{repo_name}-wt")),
        WorktreeLayout::Alongside => parent.to_owned(),
    };
    Some(root.join(name))
}

pub fn ensure_sibling_worktree(
    repo_root: &Path,
    name: &str,
    branch: Option<&str>,
    base: Option<&str>,
) -> Result<PathBuf, String> {
    ensure_worktree(repo_root, name, branch, base, WorktreeLayout::Grouped)
}

pub fn ensure_worktree(
    repo_root: &Path,
    name: &str,
    branch: Option<&str>,
    base: Option<&str>,
    layout: WorktreeLayout,
) -> Result<PathBuf, String> {
    ensure_worktree_within(GIT_LIMIT, repo_root, name, branch, base, layout)
}

/// [`ensure_worktree`] with `limit` for all that git does and for the wait
/// until it may begin.
pub fn ensure_worktree_within(
    limit: Duration,
    repo_root: &Path,
    name: &str,
    branch: Option<&str>,
    base: Option<&str>,
    layout: WorktreeLayout,
) -> Result<PathBuf, String> {
    let limit = Limit::of(limit);
    if let Some(br) = branch {
        validate_git_ref("branch", br)?;
    }
    if let Some(b) = base {
        validate_git_ref("base", b)?;
    }
    let (base_repo, wt_path) = worktree_target(repo_root, name, layout)?;
    // One that is there does not wait for another one that is being made. A new
    // one may be that other one: its files are there before its hook runs.
    if let Ok(Some(there)) = existing_worktree(&base_repo, &wt_path, branch) {
        if !is_new(&there) {
            return Ok(there);
        }
    }
    let common = common_git_dir(&base_repo)
        .ok_or_else(|| format!("{} is not a git repository", base_repo.display()))?;
    let _making = git_run::one_worktree_at_a_time(&common, limit)?;
    if let Some(there) = existing_worktree(&base_repo, &wt_path, branch)? {
        return Ok(there);
    }

    let wt_parent = wt_path.parent().expect("a worktree has a parent");
    fs::create_dir_all(wt_parent).map_err(|err| {
        format!(
            "failed to create worktree directory {}: {err}",
            wt_parent.display()
        )
    })?;

    let target_branch = branch.unwrap_or(name);
    let git = |args: &[&OsStr], limit| git_run::git(&[], &base_repo, args, Some(limit));
    let full = format!("refs/heads/{target_branch}");
    let show = ["show-ref", "--verify", "--quiet", &full].map(OsStr::new);
    let had_branch = git(&show, limit).is_ok();

    let mut args = ["worktree", "add"].map(OsStr::new).to_vec();
    if had_branch {
        args.extend([
            OsStr::new("--"),
            wt_path.as_os_str(),
            OsStr::new(target_branch),
        ]);
    } else {
        args.extend(["-b", target_branch, "--"].map(OsStr::new));
        args.push(wt_path.as_os_str());
        args.extend(base.map(OsStr::new));
    }
    git(&args, limit).map_err(|why| {
        let mut error = format!("git worktree add failed: {why}");
        if wt_path.exists() {
            error.push_str(&format!("\nLeft in place: {}.", wt_path.display()));
        }
        // The limit is over, and this takes no time.
        if !had_branch && git(&show, Limit::of(Duration::from_secs(5))).is_ok() {
            error.push_str(&format!("\nLeft in place: branch {target_branch}."));
        }
        error
    })?;

    fs::canonicalize(&wt_path).map_err(|err| {
        format!(
            "worktree created at {} but could not be canonicalized: {err}",
            wt_path.display()
        )
    })
}

/// The worktree at `wt_path`, `None` when nothing is there, and an error when
/// it cannot be used.
fn existing_worktree(
    base_repo: &Path,
    wt_path: &Path,
    branch: Option<&str>,
) -> Result<Option<PathBuf>, String> {
    let wt_parent = wt_path.parent().expect("a worktree has a parent");
    if wt_parent.is_symlink() || wt_path.is_symlink() {
        return Err("Refusing to follow a symlink at the worktree destination".into());
    }
    if !wt_path.try_exists().map_err(|e| e.to_string())? {
        return Ok(None);
    }
    let valid = discover_workspace(base_repo)
        .worktrees
        .into_iter()
        .any(|w| {
            !w.is_main && w.path == wt_path && branch.is_none_or(|b| w.branch.as_deref() == Some(b))
        });
    let common = common_git_dir(wt_path);
    if !valid || common.is_none() || common != common_git_dir(base_repo) {
        return Err(format!("target path {} already exists and is not a git worktree of this repository with the requested branch",wt_path.display()));
    }
    if is_unfinished(wt_path) {
        return Err(format!(
            "the worktree {} is not complete: it is locked and has no index. git can still be at work there; otherwise it was stopped. Nothing was changed. Look into the folder before you remove it: what somebody put there goes with it.",
            wt_path.display()
        ));
    }
    Ok(Some(wt_path.to_path_buf()))
}

/// The git folder that all checkouts of the repository at `checkout` share.
pub(crate) fn common_git_dir(checkout: &Path) -> Option<PathBuf> {
    resolve_repo_dirs(checkout).map(|(_, common)| common)
}

/// Whether the worktree is complete, and is taken only when no worktree of its
/// repository is being made.
pub(crate) fn is_there_but_new(base_repo: &Path, wt_path: &Path, branch: Option<&str>) -> bool {
    let there = existing_worktree(base_repo, wt_path, branch);
    matches!(there, Ok(Some(there)) if is_new(&there))
}

/// Whether git made the worktree a short time ago. It writes the file `.git`
/// once. In doubt it is new.
fn is_new(worktree: &Path) -> bool {
    let made = fs::metadata(worktree.join(".git")).and_then(|file| file.modified());
    let age = made.ok().and_then(|made| made.elapsed().ok());
    age.is_none_or(|age| age < NEW)
}

/// git locks a worktree with a reason while it makes it, and writes its index
/// when the files are there. The words of the reason are translated, so they
/// are not looked at. A lock of a user is on a worktree that has its index.
fn is_unfinished(worktree: &Path) -> bool {
    let own = read_small(&worktree.join(".git"))
        .and_then(|text| Some(worktree.join(text.lines().next()?.strip_prefix("gitdir:")?.trim())));
    own.is_some_and(|own| {
        !own.join("index").exists()
            && read_small(&own.join("locked")).is_some_and(|why| !why.trim().is_empty())
    })
}

pub(crate) fn validate_worktree_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("worktree name must not be empty".to_owned());
    }
    if name.starts_with('-') {
        return Err(format!("worktree name must not start with '-': {name:?}"));
    }
    if name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
        || name.contains(char::is_control)
    {
        return Err(format!("invalid worktree name: {name:?}"));
    }
    let mut components = Path::new(name).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => Ok(()),
        _ => Err(format!(
            "worktree name must be a single path component: {name:?}"
        )),
    }
}

pub(crate) fn validate_git_ref(label: &str, value: &str) -> Result<(), String> {
    if value.is_empty() {
        return Err(format!("{label} must not be empty"));
    }
    if value.starts_with('-') {
        return Err(format!("{label} must not start with '-': {value:?}"));
    }
    if value.contains('\0') || value.contains(char::is_control) {
        return Err(format!("invalid {label}: {value:?}"));
    }
    Ok(())
}

fn has_dot_git(dir: &Path) -> bool {
    fs::symlink_metadata(dir.join(".git")).is_ok()
}

fn find_checkout_root(start: &Path) -> Option<PathBuf> {
    let mut current = Some(start);
    while let Some(dir) = current {
        if has_dot_git(dir) {
            return Some(dir.to_path_buf());
        }
        current = dir.parent();
    }
    None
}

fn read_small(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut buf = String::new();
    file.take(READ_LIMIT).read_to_string(&mut buf).ok()?;
    Some(buf)
}

/// Resolves `(main_checkout, common_git_dir)` if `dir` has a `.git` entry
/// (either a normal `.git/` directory or a linked worktree `.git` file).
fn resolve_repo_dirs(dir: &Path) -> Option<(Option<PathBuf>, PathBuf)> {
    let dot_git = dir.join(".git");
    let meta = fs::symlink_metadata(&dot_git).ok()?;
    if meta.is_dir() {
        let common = fs::canonicalize(&dot_git).unwrap_or(dot_git);
        return Some((Some(dir.to_path_buf()), common));
    }
    if meta.is_file() {
        let text = read_small(&dot_git)?;
        let raw_gitdir = text
            .lines()
            .find_map(|line| line.strip_prefix("gitdir:").map(str::trim))
            .filter(|s| !s.is_empty())?;
        let gitdir_path = Path::new(raw_gitdir);
        let gitdir = if gitdir_path.is_absolute() {
            gitdir_path.to_path_buf()
        } else {
            dir.join(gitdir_path)
        };
        let gitdir = fs::canonicalize(&gitdir).unwrap_or(gitdir);

        let common_git_dir = if let Some(commondir_text) = read_small(&gitdir.join("commondir")) {
            let trimmed = commondir_text.lines().next().unwrap_or("").trim();
            if !trimmed.is_empty() {
                let p = Path::new(trimmed);
                let resolved = if p.is_absolute() {
                    p.to_path_buf()
                } else {
                    gitdir.join(p)
                };
                fs::canonicalize(&resolved).unwrap_or(resolved)
            } else {
                fallback_common_git_dir(&gitdir)
            }
        } else {
            fallback_common_git_dir(&gitdir)
        };

        let main_checkout = if common_git_dir.file_name().and_then(|s| s.to_str()) == Some(".git") {
            common_git_dir
                .parent()
                .map(|p| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()))
        } else {
            None
        };
        return Some((main_checkout, common_git_dir));
    }
    None
}

fn fallback_common_git_dir(gitdir: &Path) -> PathBuf {
    if let Some(parent) = gitdir.parent() {
        if parent.file_name().and_then(|s| s.to_str()) == Some("worktrees") {
            if let Some(common) = parent.parent() {
                return fs::canonicalize(common).unwrap_or_else(|_| common.to_path_buf());
            }
        }
    }
    gitdir.to_path_buf()
}

fn discover_worktrees(
    root_canon: &Path,
    main_checkout: Option<&Path>,
    common_git_dir: &Path,
) -> Vec<WorktreeEntry> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();

    if let Some(main_path) = main_checkout {
        let canon = fs::canonicalize(main_path).unwrap_or_else(|_| main_path.to_path_buf());
        if canon.is_dir() && seen.insert(canon.clone()) {
            let name = dir_label(&canon);
            let branch = git_head::branch_for(&canon);
            result.push(WorktreeEntry {
                name,
                path: canon,
                branch,
                is_main: true,
                open_session_ids: Vec::new(),
                not_started_tab_ids: Vec::new(),
            });
        }
    }

    let mut linked = Vec::new();
    let worktrees_dir = common_git_dir.join("worktrees");
    if let Ok(entries) = fs::read_dir(&worktrees_dir) {
        for entry in entries.flatten() {
            let entry_path = entry.path();
            let Some(gitdir_text) = read_small(&entry_path.join("gitdir")) else {
                continue;
            };
            let raw = gitdir_text.lines().next().unwrap_or("").trim();
            if raw.is_empty() {
                continue;
            }
            let dot_git_path = {
                let p = Path::new(raw);
                if p.is_absolute() {
                    p.to_path_buf()
                } else {
                    entry_path.join(p)
                }
            };
            let Some(wt_dir) = dot_git_path.parent() else {
                continue;
            };
            let Ok(canon) = fs::canonicalize(wt_dir) else {
                continue;
            };
            if !canon.is_dir() || !seen.insert(canon.clone()) {
                continue;
            }
            let name = dir_label(&canon);
            let branch = git_head::branch_for(&canon);
            linked.push(WorktreeEntry {
                name,
                path: canon,
                branch,
                is_main: false,
                open_session_ids: Vec::new(),
                not_started_tab_ids: Vec::new(),
            });
        }
    }
    linked.sort_by(|a, b| (a.name.to_lowercase(), &a.name).cmp(&(b.name.to_lowercase(), &b.name)));
    result.extend(linked);

    // Ensure the inspected root itself appears if it wasn't registered under `worktrees/`.
    if seen.insert(root_canon.to_path_buf()) {
        let name = dir_label(root_canon);
        let branch = git_head::branch_for(root_canon);
        result.push(WorktreeEntry {
            name,
            path: root_canon.to_path_buf(),
            branch,
            is_main: main_checkout.is_none(),
            open_session_ids: Vec::new(),
            not_started_tab_ids: Vec::new(),
        });
    }

    result
}

fn dir_label(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .replace(char::is_control, "?")
}

fn resolved_home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(|h| fs::canonicalize(&h).unwrap_or_else(|_| PathBuf::from(h)))
}

/// Returns the child directory path if `entry` is an accessible, non-guarded directory.
fn accessible_child_dir(entry: &fs::DirEntry, home: Option<&Path>) -> Option<PathBuf> {
    let kind = entry.file_type().ok()?;
    let path = entry.path();
    if kind.is_dir() {
        if is_guarded(&path, home) {
            return None;
        }
        Some(path)
    } else if kind.is_symlink() {
        let target = fs::canonicalize(&path).ok()?;
        if !target.is_dir() || is_guarded(&target, home) {
            return None;
        }
        Some(target)
    } else {
        None
    }
}

fn is_guarded(folder: &Path, home: Option<&Path>) -> bool {
    let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    let folder = lower(folder);
    if folder.parent() == Some(Path::new("/volumes")) {
        return true;
    }
    let Some(home) = home else {
        return false;
    };
    let Ok(rest) = folder.strip_prefix(lower(home)) else {
        return false;
    };
    let Some(first) = rest
        .components()
        .next()
        .and_then(|c| c.as_os_str().to_str())
    else {
        return false;
    };
    let depth = rest.components().count();
    GUARDED.contains(&first) && (depth == 1 || first == "library")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn scratch(name: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rusterm-discover-{name}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::canonicalize(&dir).unwrap()
    }

    fn run_git(dir: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git runs");
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn init_repo(dir: &Path, branch: &str) {
        fs::create_dir_all(dir).unwrap();
        run_git(dir, &["init", "-b", branch]);
        fs::write(dir.join("README.md"), "hello\n").unwrap();
        run_git(dir, &["add", "README.md"]);
        run_git(
            dir,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-m",
                "init",
            ],
        );
    }

    #[test]
    fn discovers_plain_folder() {
        let root = scratch("folder");
        fs::create_dir_all(root.join("notes")).unwrap();
        fs::write(root.join("file.txt"), "hi").unwrap();

        let d = discover_workspace(&root);
        assert_eq!(d.kind, "folder");
        assert_eq!(d.root, root);
        assert!(d.worktrees.is_empty());
        assert!(d.repos.is_empty());
        assert_eq!(workspace_kind(&root), "folder");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn discovers_group_with_child_git_repos() {
        let root = scratch("group");
        init_repo(&root.join("beta-api"), "main");
        init_repo(&root.join("Alpha-web"), "develop");
        fs::create_dir_all(root.join("docs")).unwrap();
        fs::create_dir_all(root.join(".hidden/.git")).unwrap();

        let d = discover_workspace(&root);
        assert_eq!(d.kind, "group");
        assert_eq!(workspace_kind(&root), "group");
        assert!(d.worktrees.is_empty());
        assert_eq!(d.repos.len(), 2);
        assert_eq!(d.repos[0].name, "Alpha-web");
        assert_eq!(d.repos[0].branch.as_deref(), Some("develop"));
        assert_eq!(d.repos[1].name, "beta-api");
        assert_eq!(d.repos[1].branch.as_deref(), Some("main"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn discovers_single_repo_and_sibling_worktree_from_both_main_and_worktree() {
        let base = scratch("repo-wt");
        let repo = base.join("sample-chain-platform");
        init_repo(&repo, "main");

        let wt = ensure_sibling_worktree(&repo, "m3-inventory", None, None).unwrap();
        assert_eq!(wt, base.join("sample-chain-platform-wt/m3-inventory"));
        assert!(wt.join(".git").is_file());

        // Idempotent second call returns the same path without error.
        let wt2 = ensure_sibling_worktree(&repo, "m3-inventory", None, None).unwrap();
        assert_eq!(wt2, wt);

        // Discovery from main checkout finds both main and linked worktree.
        let from_main = discover_workspace(&repo);
        assert_eq!(from_main.kind, "repo");
        assert_eq!(workspace_kind(&repo), "repo");
        assert_eq!(from_main.worktrees.len(), 2);
        assert_eq!(from_main.worktrees[0].path, repo);
        assert!(from_main.worktrees[0].is_main);
        assert_eq!(from_main.worktrees[0].branch.as_deref(), Some("main"));
        assert_eq!(from_main.worktrees[1].path, wt);
        assert!(!from_main.worktrees[1].is_main);
        assert_eq!(
            from_main.worktrees[1].branch.as_deref(),
            Some("m3-inventory")
        );

        // Discovery from the linked worktree itself also finds both!
        let from_wt = discover_workspace(&wt);
        assert_eq!(from_wt.kind, "repo");
        assert_eq!(from_wt.worktrees.len(), 2);
        assert_eq!(from_wt.worktrees[0].path, repo);
        assert!(from_wt.worktrees[0].is_main);
        assert_eq!(from_wt.worktrees[1].path, wt);
        assert!(!from_wt.worktrees[1].is_main);

        // Creating a second worktree from an existing local branch checks it out cleanly.
        run_git(&repo, &["branch", "feat/existing-br"]);
        let wt_existing =
            ensure_sibling_worktree(&repo, "existing-wt", Some("feat/existing-br"), None).unwrap();
        assert_eq!(
            git_head::branch_for(&wt_existing).as_deref(),
            Some("feat/existing-br")
        );

        // Creating a third worktree while passing a linked worktree as repo_root
        // still creates a sibling under `<main>-wt/<name>`.
        let wt_from_wt =
            ensure_sibling_worktree(&wt, "from-wt", Some("feat/from-wt"), Some("main")).unwrap();
        assert_eq!(wt_from_wt, base.join("sample-chain-platform-wt/from-wt"));
        assert_eq!(
            git_head::branch_for(&wt_from_wt).as_deref(),
            Some("feat/from-wt")
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn alongside_preserves_main_and_rejects_other_repositories() {
        let base = scratch("alongside");
        let repo = base.join("main");
        init_repo(&repo, "main");
        let add = |path: &Path, name: &str, br| {
            ensure_worktree(path, name, br, None, WorktreeLayout::Alongside)
        };
        let wt = add(&repo, "wt-probe", None).unwrap();
        assert_eq!(wt, base.join("wt-probe"));
        assert_eq!(add(&wt, "second", None).unwrap(), base.join("second"));
        assert_eq!(add(&repo, "wt-probe", None).unwrap(), wt);
        assert!(add(&repo, "wt-probe", Some("wrong")).is_err());
        assert!(add(&repo, "main", None).is_err());
        init_repo(&base.join("other"), "main");
        assert!(add(&repo, "other", None).is_err());
        std::os::unix::fs::symlink(&wt, base.join("alias")).unwrap();
        assert!(add(&repo, "alias", None).is_err());
        assert!(!base.join("main-wt").exists());
        let _ = fs::remove_dir_all(base);
    }

    /// A bare repository `<root>/<bare>` with a linked worktree for each name.
    fn bare_with(root: &Path, bare: &str, worktrees: &[&str]) {
        let seed = root.join("seed");
        init_repo(&seed, "seed");
        let bare = root.join(bare);
        run_git(root, &["clone", "--bare", "seed", bare.to_str().unwrap()]);
        for name in worktrees {
            let branch = name.replace('/', "-");
            let place = root.join(name);
            run_git(
                &bare,
                &["worktree", "add", "-b", &branch, place.to_str().unwrap()],
            );
        }
    }

    #[test]
    fn a_worktree_beside_main_of_a_bare_repository_starts_alongside() {
        let root = scratch("bare-main");
        bare_with(&root, "repo/.bare", &["repo/main", "repo/feat"]);
        let inside = root.join("repo/feat/docs");
        fs::create_dir(&inside).unwrap();
        for folder in ["repo/main", "repo/feat", "repo/feat/docs"] {
            let folder = root.join(folder);
            let layout = default_layout(&folder);
            assert_eq!(layout, WorktreeLayout::Alongside, "{}", folder.display());
            let (_, place) = worktree_target(&folder, "new", layout).unwrap();
            assert_eq!(place, root.join("repo/new"));
        }
        // A workspace that exists keeps its layout, and its places do not move.
        let (from, place) =
            worktree_target(&root.join("repo/feat"), "new", WorktreeLayout::Grouped).unwrap();
        assert_eq!(from, root.join("repo/feat"));
        assert_eq!(place, root.join("repo/feat-wt/new"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_link_to_a_folder_named_main_without_a_repository_starts_alongside() {
        let root = scratch("link-main");
        fs::create_dir_all(root.join("notes/main")).unwrap();
        std::os::unix::fs::symlink(root.join("notes/main"), root.join("link")).unwrap();
        let layout = default_layout(&root.join("link"));
        assert_eq!(layout, WorktreeLayout::Alongside);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn other_folders_of_a_bare_repository_start_grouped() {
        let root = scratch("bare-other");
        bare_with(
            &root,
            "repo/.bare",
            &["repo/trunk", "repo/feat", "away/feat"],
        );
        // `main` beside this one is of another repository.
        init_repo(&root.join("away/main"), "main");
        // The folder of the worktrees may say where the bare repository is.
        fs::write(root.join("repo/.git"), "gitdir: ./.bare\n").unwrap();
        for folder in ["repo/trunk", "repo/feat", "away/feat", "repo"] {
            let layout = default_layout(&root.join(folder));
            assert_eq!(layout, WorktreeLayout::Grouped, "{folder}");
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_invalid_worktree_names() {
        let base = scratch("invalid-wt");
        let repo = base.join("repo");
        init_repo(&repo, "main");

        for bad in [
            "",
            ".",
            "..",
            "a/b",
            "a\\b",
            "-flag",
            "bad\0name",
            "bad\nname",
        ] {
            assert!(
                ensure_sibling_worktree(&repo, bad, None, None).is_err(),
                "expected error for {bad:?}"
            );
        }
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn discover_edge_cases_guarded_symlinks_and_worktree_errors() {
        // fallback_common_git_dir resolves `<common>/worktrees/<name>` back to `<common>`.
        let base = scratch("edge");
        let common = base.join("repo.git");
        let wt_gitdir = common.join("worktrees/feat-a");
        fs::create_dir_all(&wt_gitdir).unwrap();
        assert_eq!(
            fallback_common_git_dir(&wt_gitdir),
            fs::canonicalize(&common).unwrap()
        );
        assert_eq!(fallback_common_git_dir(&common), common);

        // is_guarded checks `/Volumes/*` and `~/Library/...`, `~/Desktop`.
        let fake_home = Path::new("/Users/tester");
        assert!(is_guarded(Path::new("/Volumes/External"), Some(fake_home)));
        assert!(is_guarded(
            Path::new("/Users/tester/Library/Caches"),
            Some(fake_home)
        ));
        assert!(is_guarded(
            Path::new("/Users/tester/Desktop"),
            Some(fake_home)
        ));
        assert!(!is_guarded(
            Path::new("/Users/tester/Desktop/subdir"),
            Some(fake_home)
        ));
        assert!(!is_guarded(Path::new("/tmp/foo"), None));
        assert!(!is_guarded(fake_home, Some(fake_home)));

        // Symlink child pointing to a git repo inside a group folder is discovered.
        let group = base.join("grp");
        let real_repo = base.join("target-repo");
        fs::create_dir_all(&group).unwrap();
        init_repo(&real_repo, "main");
        std::os::unix::fs::symlink(&real_repo, group.join("linked-repo")).unwrap();
        let file_target = base.join("plain-file");
        fs::write(&file_target, "hi").unwrap();
        std::os::unix::fs::symlink(&file_target, group.join("linked-file")).unwrap();
        let ws = discover_workspace(&group);
        assert_eq!(ws.kind, "group");
        assert_eq!(ws.repos.len(), 1);
        assert_eq!(workspace_kind(&base.join("does-not-exist")), "folder");

        // ensure_sibling_worktree error paths: missing path, non-git dir,
        // existing non-worktree target, invalid git ref, and invalid base ref.
        assert!(ensure_sibling_worktree(&base.join("missing"), "wt", None, None).is_err());
        let plain = base.join("plain-dir");
        fs::create_dir_all(&plain).unwrap();
        assert!(ensure_sibling_worktree(&plain, "wt", None, None).is_err());

        let repo = base.join("err-repo");
        init_repo(&repo, "main");
        let wt_parent = base.join("err-repo-wt");
        fs::create_dir_all(wt_parent.join("occupied")).unwrap();
        assert!(ensure_sibling_worktree(&repo, "occupied", None, None)
            .unwrap_err()
            .contains("not a git worktree"));
        assert!(ensure_sibling_worktree(&repo, "wt2", Some("-badref"), None).is_err());
        assert!(
            ensure_sibling_worktree(&repo, "wt2", None, Some("nonexistent-base-ref"))
                .unwrap_err()
                .contains("git worktree add failed")
        );

        let _ = fs::remove_dir_all(&base);
    }
}
