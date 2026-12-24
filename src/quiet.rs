//! Which tabs are quiet, and which of them are folded away (#279). The rules
//! are in docs/quiet-tabs.md.
//!
//! Nothing here asks `rustermd` or the disk: the rule reads what the window
//! knows of its tabs.

use std::cell::Cell;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{Rusterm, Session, Workspace};

/// A tab that the user has not used for this many seconds can be quiet.
pub(crate) const QUIET_AFTER: u64 = 30 * 60;
/// Fewer quiet tabs than this are not folded.
pub(crate) const FEWEST: usize = 5;

thread_local! {
    static CLOCK: Cell<Option<u64>> = const { Cell::new(None) };
}

/// For tests: what the time is, in the windows of this thread.
#[doc(hidden)]
pub fn set_now(seconds: Option<u64>) {
    CLOCK.with(|clock| clock.set(seconds));
}

/// Whole seconds since 1970.
pub(crate) fn now() -> u64 {
    CLOCK.with(Cell::get).unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs())
    })
}

impl Session {
    /// Whether nobody uses the tab: see "When a tab is quiet" in the design.
    /// `shown` is the tab that its workspace shows.
    pub(crate) fn is_quiet(&self, _shown: bool, _now: u64) -> bool {
        false
    }
}

impl Workspace {
    /// Folds the quiet tabs, when there are enough of them. Only for a moment
    /// at which the user has changed the tab or the workspace.
    pub(crate) fn fold_quiet(&mut self, _now: u64) {}

    /// Whether a folded tab has to come out.
    pub(crate) fn has_to_unfold(&self) -> bool {
        false
    }

    /// Lets the tabs out that work or need the user. It never folds one.
    pub(crate) fn unfold(&mut self) {}
}

impl Rusterm {
    /// Whether another tab is shown than [`Rusterm::note_use`] knows of.
    pub(crate) fn shows_another_tab(&self) -> bool {
        false
    }

    /// The user has changed the tab: the one that was shown and the one that
    /// is shown now were used at `now`.
    pub(crate) fn note_use(&mut self, _now: u64) {}
}
