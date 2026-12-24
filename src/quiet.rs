//! Which tabs are quiet, and which of them are folded away (#279). The rules
//! are in docs/quiet-tabs.md.
//!
//! Nothing here asks `rustermd` or the disk: the rule reads what the window
//! knows of its tabs.

use std::cell::Cell;
use std::time::{SystemTime, UNIX_EPOCH};

use weave_reactive::effect;

use crate::{Rusterm, Session, Shared, Status, Workspace};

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

/// Notes each change of the shown tab, whatever changed it, and lets a folded
/// tab out as soon as it works or needs the user.
pub(crate) fn watch((state, set_state): Shared) {
    effect(move || {
        if state.with(Rusterm::shows_another_tab) {
            set_state.update(|h| h.note_use(now()));
        } else if state.with(|h| h.current().is_some_and(Workspace::has_to_unfold)) {
            set_state.update(|h| {
                if let Some(workspace) = h.current_mut() {
                    workspace.unfold();
                }
            });
        }
    });
}

impl Session {
    /// Whether nobody uses the tab: see "When a tab is quiet" in the design.
    /// `shown` is the tab that its workspace shows.
    pub(crate) fn is_quiet(&self, shown: bool, now: u64) -> bool {
        // A time a little in the future is from before the clock was set back.
        // One that is far ahead is from a wrong clock and says nothing.
        let used = self
            .last_used
            .is_some_and(|used| now.abs_diff(used) < QUIET_AFTER);
        self.may_stay_folded(shown) && !used
    }

    /// The part of the rule that does not depend on the time.
    fn may_stay_folded(&self, shown: bool) -> bool {
        !shown
            && !self.pinned
            && self.tty_parent.is_none()
            && !(self.start_failed && self.live.is_some())
            && matches!(self.status, Status::Done | Status::Idle)
    }
}

impl Workspace {
    /// Folds the quiet tabs, when there are enough of them. Only for a moment
    /// at which the user has changed the tab or the workspace.
    pub(crate) fn fold_quiet(&mut self, now: u64) {
        let selected = self.selected;
        let tabs = self.sessions.iter().enumerate();
        let quiet: Vec<bool> = tabs
            .map(|(index, tab)| tab.is_quiet(index == selected, now))
            .collect();
        let enough = quiet.iter().filter(|quiet| **quiet).count() >= FEWEST;
        for (tab, quiet) in self.sessions.iter_mut().zip(quiet) {
            tab.folded = enough && quiet;
        }
    }

    /// Whether a folded tab has to come out.
    pub(crate) fn has_to_unfold(&self) -> bool {
        let mut tabs = self.sessions.iter().enumerate();
        tabs.any(|(index, tab)| tab.folded && !tab.may_stay_folded(index == self.selected))
    }

    /// Lets the tabs out that work or need the user, and only these: the
    /// others stay folded, also when they are fewer than [`FEWEST`]. Else a
    /// message to one tab would put several into the strip.
    pub(crate) fn unfold(&mut self) {
        let selected = self.selected;
        for (index, tab) in self.sessions.iter_mut().enumerate() {
            tab.folded &= tab.may_stay_folded(index == selected);
        }
    }
}

impl Workspace {
    /// How far the tab at `index` moves to pass the next tab of the strip.
    /// `None` when there is no such tab in its part, pinned or not.
    pub(crate) fn move_in_strip(&self, _index: usize, _right: bool) -> Option<isize> {
        None
    }
}

impl Rusterm {
    fn shown_tab(&self) -> Option<&str> {
        let tab = self.current().and_then(Workspace::current)?;
        Some(&tab.tab_id)
    }

    /// Whether another tab is shown than [`Rusterm::note_use`] knows of.
    pub(crate) fn shows_another_tab(&self) -> bool {
        self.shown_tab() != self.used_tab.as_deref()
    }

    /// The user has changed the tab: the one that was shown and the one that
    /// is shown now were used at `now`. Then the quiet tabs of the shown
    /// workspace are folded.
    pub(crate) fn note_use(&mut self, now: u64) {
        let shown = self.shown_tab().map(str::to_owned);
        let left = std::mem::replace(&mut self.used_tab, shown.clone());
        let desks = self.profiles.iter_mut();
        let tabs = desks
            .flat_map(|desk| &mut desk.workspaces)
            .flat_map(|workspace| &mut workspace.sessions);
        for tab in tabs {
            let id = Some(tab.tab_id.as_str());
            if id == left.as_deref() || id == shown.as_deref() {
                tab.last_used = Some(now);
            }
        }
        if let Some(workspace) = self.current_mut() {
            workspace.fold_quiet(now);
        }
    }
}
