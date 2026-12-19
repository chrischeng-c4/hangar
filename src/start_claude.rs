//! Start Claude and resume a recent session (#75): the name, the line that is
//! typed, and the recent sessions of a folder.

use std::path::Path;
use std::time::SystemTime;

/// The most bytes of a session name.
pub const NAME_LIMIT: usize = 128;

/// `name` without the characters that a name may not hold.
pub(crate) fn clean(_name: &str) -> String {
    String::new()
}

/// The line that starts Claude with `name`, or `None` when the name must not
/// be typed.
pub fn start_line(_name: &str) -> Option<String> {
    None
}

/// The line that resumes the session `id`.
pub(crate) fn resume_line(_id: &str) -> Option<String> {
    None
}

/// The proposed name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Proposal {
    pub name: String,
    /// What the rules gave before a number was added.
    pub base: String,
}

/// The name for a tab, first rule that applies. `others` are the session
/// names of the other open tabs of all workspaces.
pub(crate) fn propose(
    _former: Option<&str>,
    _worktree: Option<&str>,
    _workspace: &str,
    _folder: &str,
    _branch: Option<&str>,
    _others: &[&str],
) -> Proposal {
    Proposal {
        name: String::new(),
        base: String::new(),
    }
}

/// The name of the linked git worktree that `folder` is in.
pub(crate) fn worktree_name(_folder: &Path) -> Option<String> {
    None
}

/// A Claude Code session of a folder that can be resumed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Recent {
    pub id: String,
    pub title: String,
    pub modified: SystemTime,
}

/// The most sessions that are listed.
pub(crate) const RECENT_LIMIT: usize = 3;

/// The recent sessions of `cwd` under `projects` (`~/.claude/projects`),
/// newest first.
pub(crate) fn recent_sessions(_projects: &Path, _cwd: &Path) -> Vec<Recent> {
    Vec::new()
}
