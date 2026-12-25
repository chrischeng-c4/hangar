//! Which tabs are quiet, and which of them are folded away (#279). The rules
//! are in docs/quiet-tabs.md.
//!
//! Nothing here asks `rustermd` or the disk: the rule reads what the window
//! knows of its tabs.

use std::cell::Cell;
use std::time::{SystemTime, UNIX_EPOCH};

use weave_desktop::{action, Action};
use weave_reactive::effect;

use crate::{step, Rusterm, Session, Shared, Status, Workspace};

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

/// What keeps the strip still, and what waits for it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Hold {
    /// The pointer is over the strip.
    pub(crate) pointer: bool,
    /// The user has changed the tab, and the quiet ones are to be folded.
    due: bool,
    /// The workspace of the last change, by the number of its key.
    workspace: Option<u64>,
    /// The tab to which the last step with an arrow key went.
    stepped_to: Option<String>,
}

/// Notes each change of the shown tab, whatever changed it, and lets a folded
/// tab out as soon as it works or needs the user and the strip may move.
pub(crate) fn watch((state, set_state): Shared) {
    effect(move || {
        if state.with(Rusterm::shows_another_tab) {
            set_state.update(|h| h.note_use(now()));
        } else if state.with(Rusterm::has_to_move) {
            set_state.update(|h| h.move_strip(now()));
        }
    });
}

/// Tells the window whether the pointer is over the strip.
pub(crate) fn hold((_, set_state): Shared, pointer: bool) -> Action {
    action(move || {
        set_state.update(|h| {
            h.strip_hold.pointer = pointer;
            h.strip_ctl.hold(pointer);
        });
    })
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

    /// This tab takes the place of `tab`, as the same one with its shell.
    pub(crate) fn keep_use_of(&mut self, tab: &Session) {
        self.last_used = tab.last_used;
        self.folded = tab.folded;
        self.new_result = tab.new_result;
    }

    pub(crate) fn needs_the_user(&self) -> bool {
        self.status.needs_attention() || self.has_failed_shell()
    }

    /// The strip shows it with a red icon, and `status` does not say so: its
    /// shell could not start, or ended with an error.
    fn has_failed_shell(&self) -> bool {
        let failed_start = self.start_failed && self.live.is_some();
        failed_start || self.exit.is_some_and(|exit| !exit.success())
    }

    /// The part of the rule that does not depend on the time.
    fn may_stay_folded(&self, shown: bool) -> bool {
        !shown
            && !self.pinned
            && self.tty_parent.is_none()
            && !self.has_failed_shell()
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
        let count = quiet.iter().filter(|quiet| **quiet).count();
        let enough = count >= FEWEST && !self.keep_quiet_tabs;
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

/// The strip: the tabs that are not folded.
impl Workspace {
    pub(crate) fn folded_count(&self) -> usize {
        self.sessions.iter().filter(|tab| tab.folded).count()
    }

    /// The tab of the strip after the shown one, or before it, around the ends.
    pub(crate) fn next_in_strip(&self, forward: bool) -> usize {
        let tabs = self.sessions.iter().enumerate();
        let strip: Vec<usize> = tabs
            .filter(|(index, tab)| !tab.folded || *index == self.selected)
            .map(|(index, _)| index)
            .collect();
        let here = strip.iter().position(|index| *index == self.selected);
        here.map_or(self.selected, |here| {
            strip[step(here, strip.len(), forward)]
        })
    }

    /// How far the tab at `index` moves to pass the next tab of the strip.
    /// `None` when there is no such tab in its part, pinned or not.
    pub(crate) fn move_in_strip(&self, index: usize, right: bool) -> Option<isize> {
        let pinned = self.sessions.get(index)?.pinned;
        let passes = |other: &usize| {
            let other = &self.sessions[*other];
            other.pinned == pinned && !other.folded
        };
        let target = if right {
            (index + 1..self.sessions.len()).find(passes)
        } else {
            (0..index).rev().find(passes)
        }?;
        Some(target as isize - index as isize)
    }

    /// The tab at `closed` was taken out. When it was the shown one, the next
    /// tab of the strip is shown, else the one before it, and a folded one
    /// only when no other is left.
    pub(crate) fn select_after_close(&mut self, closed: usize) {
        let count = self.sessions.len();
        if closed < self.selected {
            self.selected -= 1;
        } else if closed == self.selected {
            let in_strip = |index: &usize| !self.sessions[*index].folded;
            let next = (closed..count).find(in_strip);
            let next = next.or_else(|| (0..closed).rev().find(in_strip));
            self.selected = next.unwrap_or(closed);
        }
        self.selected = self.selected.min(count.saturating_sub(1));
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
    /// workspace are folded, or later when the strip has to stay as it is.
    ///
    /// A step through the strip folds nothing. Else the first one after a
    /// break would take away the tabs that the next steps go to.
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
                tab.new_result = false;
            }
        }
        let workspace = self.current().map(|workspace| workspace.key.number());
        let same = std::mem::replace(&mut self.strip_hold.workspace, workspace) == workspace;
        if workspace.is_none() {
            self.strip_is_gone();
        }
        let stepped_to = self.strip_hold.stepped_to.take();
        let step = same && stepped_to.is_some() && stepped_to == self.used_tab;
        let held = same && self.strip_is_held();
        self.strip_hold.due = held && !step;
        if let Some(workspace) = self.current_mut() {
            if !held && !step {
                workspace.fold_quiet(now);
            } else if let Some(tab) = workspace.sessions.get_mut(workspace.selected) {
                tab.folded = false;
            }
        }
    }

    /// The shown tab was reached by a step through the strip.
    pub(crate) fn note_step(&mut self) {
        self.strip_hold.stepped_to = self.shown_tab().map(str::to_owned);
    }

    /// Something else is shown instead of the strip, and nothing tells that
    /// the pointer has left it.
    pub(crate) fn strip_is_gone(&mut self) {
        self.strip_hold.pointer = false;
        self.strip_ctl.end_hold();
    }

    /// Whether a tab that was `before` and is `after` now has a result that the
    /// user has not seen.
    pub(crate) fn is_new_result(&self, tab_id: &str, before: Status, after: Status) -> bool {
        matches!(before, Status::Running | Status::Waiting)
            && after == Status::Done
            && self.used_tab.as_deref() != Some(tab_id)
    }

    /// The switch of the shown workspace: whether quiet tabs are folded.
    pub(crate) fn set_folding(&mut self, on: bool) {
        self.strip_hold.due = false;
        if let Some(workspace) = self.current_mut() {
            workspace.keep_quiet_tabs = !on;
            workspace.fold_quiet(now());
        }
    }

    pub(crate) fn pointer_on_strip(&self) -> bool {
        self.strip_hold.pointer
    }

    /// Nothing may move under the pointer, or under the menu of a tab.
    fn strip_is_held(&self) -> bool {
        self.strip_hold.pointer || self.tab_menu.is_some()
    }

    /// Whether the strip changes now, without a change of the shown tab.
    fn has_to_move(&self) -> bool {
        !self.strip_is_held()
            && (self.strip_hold.due || self.current().is_some_and(Workspace::has_to_unfold))
    }

    fn move_strip(&mut self, now: u64) {
        let due = std::mem::take(&mut self.strip_hold.due);
        // The shown tab is to stay in view when the others go.
        self.moves += u64::from(due);
        let Some(workspace) = self.current_mut() else {
            return;
        };
        if due {
            workspace.fold_quiet(now);
        } else {
            workspace.unfold();
        }
    }
}
