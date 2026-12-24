//! The closed tabs of a window that is gone. `rustermd` keeps the terminal of a
//! tab that was closed less than 60 s ago, and the next window must not take it
//! for a tab that no list has (#291, docs/restart-window.md).

use std::collections::BTreeSet;
use std::io;

use serde_json::Value;

use crate::daemon::{DaemonLayout, DaemonStatus};
use crate::live::SessionId;
use crate::store::Saved;
use crate::{restart_window, tab_id, Rusterm};

/// Where the snapshot names them. A `rustermd` that already runs keeps the
/// snapshot as it is, and would drop a field of the layout that is new to it.
const KEY: &str = "closed_tabs";

impl Rusterm {
    /// The state for the next window, with the ids of the closed tabs. Those
    /// whose terminal has ended are named too: the message that ends it can be
    /// lost.
    pub(crate) fn snapshot(&self) -> Option<Value> {
        let mut snapshot = serde_json::to_value(self.saved()).ok()?;
        let closed: Vec<&str> = self
            .profiles
            .iter()
            .flat_map(|profile| &profile.closed_tabs)
            .map(|closed| closed.session.tab_id.as_str())
            .collect();
        if !closed.is_empty() {
            snapshot.as_object_mut()?.insert(KEY.into(), closed.into());
        }
        Some(snapshot)
    }
}

/// The tabs that the layout names as closed and that no list has open.
fn known_closed(layout: &DaemonLayout, kept: Option<&Saved>) -> BTreeSet<String> {
    let named = layout
        .snapshot
        .as_ref()
        .and_then(|s| s.get(KEY)?.as_array());
    let mut closed: BTreeSet<String> = named
        .into_iter()
        .flatten()
        .filter_map(|id| tab_id::normalized(id.as_str()?))
        .collect();
    let open = layout.workspaces.iter().flat_map(|w| &w.tabs);
    for id in open.filter_map(|tab| tab.tab_id.as_ref()) {
        closed.remove(id);
    }
    for id in kept.map(restart_window::tab_ids).unwrap_or_default() {
        closed.remove(&id);
    }
    closed
}

/// Ends the terminals of the closed tabs and takes them out of `status`. One
/// that cannot be ended stays there, so that it does not run unseen.
pub(crate) fn end(
    status: &mut DaemonStatus,
    kept: Option<&Saved>,
    end: impl Fn(SessionId) -> io::Result<()>,
) {
    let Some(layout) = &status.layout else { return };
    let closed = known_closed(layout, kept);
    status.sessions.retain(|session| {
        let is_closed = session
            .tab_id
            .as_ref()
            .is_some_and(|id| closed.contains(id));
        !is_closed || end(session.id).is_err()
    });
}
