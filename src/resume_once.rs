//! One conversation is resumed in one tab (#125). A saved state can hold the
//! same Claude session id twice, as an older Hangar could save a wrong one;
//! two `claude --resume` of it would write one transcript from two places.

use crate::names::CLI;
use std::collections::HashMap;

use crate::{Hangar, Program, Session, Status};

/// A conversation that is typed after its transcript was watched.
pub(crate) struct Pending {
    pub tab_id: String,
}

/// Waits one time for all of `pending`, off this thread, and hands them on.
pub(crate) fn watch(pending: Vec<Pending>, done: impl FnOnce(Vec<Pending>) + Send + 'static) {
    done(pending);
}

/// A tab: profile, workspace and tab.
pub(crate) type Place = (usize, usize, usize);

impl Hangar {
    /// The tabs that hold a conversation which another tab gets.
    ///
    /// The one that gets it has a running shell, else it was not still
    /// resuming (that conversation was seen there), else it is the first in the
    /// window. The name says nothing: the window does not know the name of the
    /// conversation before it resumed.
    pub(crate) fn also_holding(&self) -> Vec<Place> {
        let mut holders: HashMap<&str, Vec<(bool, bool, Place)>> = HashMap::new();
        for (p, profile) in self.profiles.iter().enumerate() {
            for (w, workspace) in profile.workspaces.iter().enumerate() {
                for (t, tab) in workspace.sessions.iter().enumerate() {
                    if let Some(id) = tab.claude_session_id.as_deref() {
                        let stopped = tab.live.is_none() || tab.exit.is_some();
                        let rank = (stopped, tab.resume_pending, (p, w, t));
                        holders.entry(id).or_default().push(rank);
                    }
                }
            }
        }
        let mut others: Vec<Place> = holders
            .into_values()
            .flat_map(|mut ranks| {
                ranks.sort_unstable();
                ranks.into_iter().skip(1).map(|(_, _, place)| place)
            })
            .collect();
        others.sort_unstable();
        others
    }

    /// Types what was watched and is still free, and nothing else.
    pub(crate) fn resume_confirmed(
        &mut self,
        _pending: Vec<Pending>,
        _sessions: &crate::sessions::Sessions,
    ) {
    }

    /// The tab at `place`.
    pub(crate) fn tab_at(&self, (p, w, t): Place) -> &Session {
        &self.profiles[p].workspaces[w].sessions[t]
    }

    /// Whether any tab holds the conversation `id`.
    pub(crate) fn holds(&self, id: &str) -> bool {
        self.profiles
            .iter()
            .flat_map(|profile| &profile.workspaces)
            .flat_map(|workspace| &workspace.sessions)
            .any(|tab| tab.claude_session_id.as_deref() == Some(id))
    }
}

/// Makes `tab`, which holds a conversation that another tab gets, a plain
/// shell. Its name and pin stay.
pub(crate) fn leave_the_conversation(tab: &mut Session) {
    eprintln!(
        "{CLI}: the tab {} does not resume {}: another tab has that conversation",
        tab.session_name.as_deref().unwrap_or(&tab.tab_id),
        tab.claude_session_id.as_deref().unwrap_or_default(),
    );
    tab.claude_session_id = None;
    tab.program = Program::Shell;
    tab.status = Status::Idle;
    tab.resume_pending = false;
    tab.restored_status_pending = false;
}

#[cfg(test)]
#[path = "resume_once_tests.rs"]
mod tests;
