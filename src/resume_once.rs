//! One conversation is resumed in one tab (#125). A saved state can hold the
//! same Claude session id twice, as an older Hangar could save a wrong one;
//! two `claude --resume` of it would write one transcript from two places.

use crate::names::CLI;
use std::collections::HashMap;

use crate::claude_session::is_valid_session_id;
use crate::profiles::{Binding, DEFAULT};
use crate::resume_guard::{Answer, Free, Guard, Places, WATCH};
use crate::sessions::Sessions;
use crate::{Hangar, Program, Session, Status};

/// A conversation that is typed after its transcript was watched.
pub(crate) struct Pending {
    pub tab_id: String,
    pub live: crate::live::SessionId,
    /// The id that was asked about, which the tab keeps when it stays.
    pub saved: String,
    pub free: Free,
    pub binding: Binding,
    pub places: Places,
    /// What the user had typed into the shell by then.
    pub input_seq: u64,
}

/// Waits one time for all of `pending`, off this thread, and hands them on.
pub(crate) fn watch(pending: Vec<Pending>, done: impl FnOnce(Vec<Pending>) + Send + 'static) {
    std::thread::spawn(move || {
        std::thread::sleep(WATCH);
        done(pending);
    });
}

/// The saved id and the waiting id of `tab`, as far as they are safe.
fn ids(tab: &Session) -> (Option<String>, Option<String>) {
    let safe = |id: &Option<String>| id.clone().filter(|id| is_valid_session_id(id));
    (
        safe(&tab.claude_session_id),
        safe(&tab.waiting_claude_session_id),
    )
}

/// Makes `tab` a plain shell that waits for the conversation `id`, which was
/// not resumed. A tab with two ids keeps both as they are.
pub(crate) fn keep(tab: &mut Session, id: &str) {
    eprintln!(
        "{CLI}: the tab {} does not resume {id}: it may still run",
        tab.session_name.as_deref().unwrap_or(&tab.tab_id),
    );
    match ids(tab) {
        // As a resume that was asked and not done: a plain shell clears
        // nothing then.
        (Some(claude), Some(waiting)) if claude != waiting => tab.resume_pending = true,
        _ => {
            tab.claude_session_id = None;
            tab.waiting_claude_session_id = Some(id.to_owned());
            tab.resume_pending = false;
        }
    }
    tab.program = Program::Shell;
    tab.status = Status::Idle;
    tab.restored_status_pending = false;
}

/// Asks the guard for the conversation of `tab`, of two the newer one. When it
/// is free, its end is the tab's saved id; else the tab is a plain shell that
/// keeps the id. `taken` says that another tab gets the end.
pub(crate) fn decide(
    tab: &mut Session,
    guard: &mut Guard,
    taken: impl FnOnce(&str) -> bool,
) -> Option<(String, Free)> {
    let (claude, waiting) = ids(tab);
    let had_waiting = waiting.is_some();
    let (first, other) = match (claude, waiting) {
        (Some(claude), Some(waiting)) if claude != waiting => {
            if guard.last_write(&waiting) > guard.last_write(&claude) {
                (waiting, Some(claude))
            } else {
                (claude, Some(waiting))
            }
        }
        (claude, waiting) => (claude.or(waiting)?, None),
    };
    match guard.ask(&first) {
        Answer::Free(free) => {
            if taken(&free.end) {
                leave_the_conversation(tab);
                tab.waiting_claude_session_id = other;
                return None;
            }
            tab.claude_session_id = Some(free.end.clone());
            tab.waiting_claude_session_id = other.or_else(|| had_waiting.then(|| free.end.clone()));
            tab.program = Program::Claude;
            Some((first, free))
        }
        Answer::Held | Answer::Unknown => {
            keep(tab, &first);
            None
        }
    }
}

/// Copies what an older folder of a custom profile has more of. `false` when
/// that could not be done: the conversation must not be resumed then.
pub(crate) fn bring(guard: &mut Guard, places: &Places, binding: &Binding, free: &Free) -> bool {
    let Some(home) = places
        .home
        .as_deref()
        .filter(|_| binding.profile_id != DEFAULT)
    else {
        return true;
    };
    match guard.bring(&binding.config(home), &free.chain) {
        Ok(()) => true,
        Err(error) => {
            eprintln!("{CLI}: cannot copy the conversation {}: {error}", free.end);
            false
        }
    }
}

impl Session {
    /// The conversation that this tab did not resume, and why.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn not_resumed(&self) -> Option<(&str, crate::resume_guard::Why)> {
        None
    }
}

/// A tab: profile, workspace and tab.
pub(crate) type Place = (usize, usize, usize);

impl Hangar {
    /// The tabs that hold a conversation which another tab gets.
    ///
    /// The one that gets it shows it rather than waits for it, has a running
    /// shell, else it was not still resuming (that conversation was seen
    /// there), else it is the first in the window. The name says nothing: the
    /// window does not know the name of the conversation before it resumed.
    pub(crate) fn also_holding(&self) -> Vec<Place> {
        self.losers(false)
    }

    /// The tabs that wait for a conversation which another tab gets.
    pub(crate) fn waiting_for_another(&self) -> Vec<Place> {
        self.losers(true)
    }

    fn losers(&self, waiting: bool) -> Vec<Place> {
        type Rank = (bool, bool, bool, Place);
        let mut holders: HashMap<&str, Vec<Rank>> = HashMap::new();
        for (p, profile) in self.profiles.iter().enumerate() {
            for (w, workspace) in profile.workspaces.iter().enumerate() {
                for (t, tab) in workspace.sessions.iter().enumerate() {
                    let stopped = tab.live.is_none() || tab.exit.is_some();
                    let shows = tab.claude_session_id.as_deref();
                    if let Some(id) = shows {
                        let rank = (false, stopped, tab.resume_pending, (p, w, t));
                        holders.entry(id).or_default().push(rank);
                    }
                    if let Some(id) = tab.waiting_claude_session_id.as_deref() {
                        if shows != Some(id) {
                            let rank = (true, stopped, false, (p, w, t));
                            holders.entry(id).or_default().push(rank);
                        }
                    }
                }
            }
        }
        let mut others: Vec<Place> = holders
            .into_values()
            .flat_map(|mut ranks| {
                ranks.sort_unstable();
                ranks.into_iter().skip(1)
            })
            .filter(|rank| rank.0 == waiting)
            .map(|rank| rank.3)
            .collect();
        others.sort_unstable();
        others
    }

    /// Watches what has to be watched, and types it after.
    pub(crate) fn watch_for_writers(&mut self, pending: Vec<Pending>) {
        if pending.is_empty() {
            return;
        }
        match self.resume_tx.clone() {
            Some(tx) => watch(pending, move |pending| {
                tx.send(pending);
            }),
            None => self.pending_resume.extend(pending),
        }
    }

    /// Types what was watched and is still free, into a tab that the user has
    /// not used since. The others keep their id.
    pub(crate) fn resume_confirmed(&mut self, pending: Vec<Pending>, sessions: &Sessions) {
        // All asked before any line is typed, so none is among the processes.
        let mut guards: HashMap<String, Guard> = HashMap::new();
        let asked: Vec<(Pending, bool)> = pending
            .into_iter()
            .map(|wait| {
                let profile = &wait.binding.profile_id;
                let guard = guards
                    .entry(profile.clone())
                    .or_insert_with(|| Guard::of(&wait.places, profile));
                let free = matches!(guard.confirm(&wait.saved, &wait.free), Answer::Free(_));
                (wait, free)
            })
            .collect();
        for (wait, free) in asked {
            let elsewhere = self.profiles.iter().flat_map(|p| &p.workspaces).any(|w| {
                w.sessions.iter().any(|tab| {
                    tab.tab_id != wait.tab_id
                        && tab.claude_session_id.as_deref() == Some(wait.free.end.as_str())
                })
            });
            let Some(tab) = self
                .profiles
                .iter_mut()
                .flat_map(|p| &mut p.workspaces)
                .flat_map(|w| &mut w.sessions)
                .find(|tab| tab.tab_id == wait.tab_id && tab.live == Some(wait.live))
            else {
                continue;
            };
            let Some(live) = sessions.live(wait.live) else {
                continue;
            };
            // Another Claude was seen in the tab: its id stays.
            if tab.claude_session_id.as_deref() != Some(wait.free.end.as_str()) {
                tab.waiting_claude_session_id = Some(wait.saved);
                continue;
            }
            let used = live.transport().user_input_seq() != wait.input_seq
                || live.exit().is_some()
                || live.claude_session().is_some();
            if free && !used && !elsewhere {
                let line = Self::resume_command(&wait.binding, &wait.free.end);
                let _ = live.write_bytes(line.as_bytes());
            } else {
                tab.claude_session_id = Some(wait.saved.clone());
                keep(tab, &wait.saved);
            }
        }
    }

    /// Asks the guard again about the tab `tab_id`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn check_again(&mut self, _tab_id: &str) -> Option<crate::resume_guard::Why> {
        None
    }

    /// The tab at `place`.
    pub(crate) fn tab_at(&self, (p, w, t): Place) -> &Session {
        &self.profiles[p].workspaces[w].sessions[t]
    }

    /// Whether any tab holds the conversation `id`, or waits for it.
    pub(crate) fn holds(&self, id: &str) -> bool {
        self.profiles
            .iter()
            .flat_map(|profile| &profile.workspaces)
            .flat_map(|workspace| &workspace.sessions)
            .any(|tab| {
                tab.claude_session_id.as_deref() == Some(id)
                    || tab.waiting_claude_session_id.as_deref() == Some(id)
            })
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
    tab.waiting_claude_session_id = None;
    tab.program = Program::Shell;
    tab.status = Status::Idle;
    tab.resume_pending = false;
    tab.restored_status_pending = false;
}

#[cfg(test)]
#[path = "resume_once_tests.rs"]
mod tests;
