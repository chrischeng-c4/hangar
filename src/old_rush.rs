//! The rush daemon of the old installation (docs/rename.md, 4.5). Rename 6
//! implements it.
use crate::rush_bridge::RushDirs;

/// What became of the old rush daemon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stopped {
    Stopped,
    /// No signal was sent, or it did not end. The reason.
    LeftRunning(String),
}

/// Stops the rush daemon of `dirs`. Until it is implemented it sends nothing.
pub fn stop_old_rush(_dirs: &RushDirs) -> Stopped {
    Stopped::LeftRunning("not implemented".into())
}
