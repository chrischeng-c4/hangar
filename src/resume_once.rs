//! One conversation is resumed in one tab (#125). A saved state can hold the
//! same Claude session id twice, as an older Hangar could save a wrong one;
//! two `claude --resume` of it would write one transcript from two places.

use crate::names::CLI;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::claude_session::{is_valid_session_id, ClaudeSessionInfo};
use crate::profiles::{Binding, DEFAULT};
use crate::resume_guard::{Answer, Free, Guard, Places, Why, WATCH};
use crate::resume_notice::State;
use crate::sessions::Sessions;
use crate::transport::SessionTransport;
use crate::{Program, Rusterm, Session, Status};

/// A tab whose conversation is asked about off the thread that draws.
pub(crate) struct Pending {
    pub tab_id: String,
    pub live: crate::live::SessionId,
    pub binding: Binding,
    pub places: Places,
    /// What the user had typed into the shell by then.
    pub input_seq: u64,
    pub transport: Arc<dyn SessionTransport>,
    /// When it was last asked whether that is still so, and the answer.
    pub untouched: Option<(Instant, bool)>,
    /// The saved id of the tab then. Another one later is another Claude.
    pub seen: Option<String>,
    pub look: Look,
}

/// How old the answer to [`untouched`] may be when the line is typed.
const FRESH: Duration = Duration::from_millis(250);

/// What is left to ask.
pub(crate) enum Look {
    /// It was free; it is watched and looked at again.
    Again { saved: String, free: Free },
    /// Nothing was asked yet: the tab, and the ids that other tabs hold.
    First {
        tab: Box<Session>,
        held: HashSet<String>,
    },
}

/// What was found for a [`Pending`].
pub(crate) enum Found {
    Free {
        saved: String,
        end: String,
        /// The waiting id that the tab has with it.
        waiting: Option<String>,
    },
    Kept(String, State),
    /// Another tab has it; the waiting id that stays.
    Left(Option<String>),
}

/// Asks the guards, and waits once when something was written lately.
pub(crate) fn look(pending: Vec<Pending>) -> Vec<(Pending, Found)> {
    let mut guards: HashMap<String, Guard> = HashMap::new();
    let mut ready: Vec<(Pending, Found)> = Vec::new();
    let mut again = Vec::new();
    for mut wait in pending {
        let found = match &mut wait.look {
            Look::Again { .. } => None,
            Look::First { tab, held } => {
                let profile = &wait.binding.profile_id;
                let guard = guards
                    .entry(profile.clone())
                    .or_insert_with(|| Guard::of(&wait.places, profile));
                match decide(tab, guard, |end| held.contains(end)) {
                    Ok((saved, free)) if !bring(guard, &wait.places, &wait.binding, &free) => {
                        Some(Found::Kept(saved, State::Unknown))
                    }
                    Ok((saved, free)) if free.written.is_none() => Some(Found::Free {
                        saved,
                        end: free.end,
                        waiting: tab.waiting_claude_session_id.clone(),
                    }),
                    Ok((saved, free)) => {
                        wait.look = Look::Again { saved, free };
                        None
                    }
                    Err(Some((saved, why))) => Some(Found::Kept(saved, guard.why(why))),
                    Err(None) => Some(Found::Left(tab.waiting_claude_session_id.clone())),
                }
            }
        };
        match found {
            Some(found) => ready.push((wait, found)),
            None => again.push(wait),
        }
    }
    if again.is_empty() {
        return ready;
    }
    std::thread::sleep(WATCH);
    #[cfg(test)]
    crate::resume_guard::test::WAITS.with(|waits| waits.set(waits.get() + 1));
    // All asked before any line is typed, so none is among the processes.
    let mut guards: HashMap<String, Guard> = HashMap::new();
    for wait in again {
        let Look::Again { saved, free } = &wait.look else {
            continue;
        };
        let profile = &wait.binding.profile_id;
        let guard = guards
            .entry(profile.clone())
            .or_insert_with(|| Guard::of(&wait.places, profile));
        let answer = guard.confirm(saved, free);
        let found = match answer {
            Answer::Free(_) => Found::Free {
                saved: saved.clone(),
                end: free.end.clone(),
                // As the tab has it when the line is typed.
                waiting: None,
            },
            _ => Found::Kept(saved.clone(), guard.state(&answer)),
        };
        ready.push((wait, found));
    }
    ready
}

/// Whether nobody has typed into the tab since `seq`. The holder of the
/// terminal is asked, and without its answer it is `false`. May wait.
pub(crate) fn untouched(transport: &dyn SessionTransport, seq: u64) -> bool {
    transport.sync_state().is_ok() && transport.user_input_seq() == seq
}

/// Asks for each tab, right before its line may be typed.
fn ask_untouched(found: &mut [(Pending, Found)]) {
    for (wait, found) in found {
        if matches!(found, Found::Free { .. }) {
            let same = untouched(wait.transport.as_ref(), wait.input_seq);
            wait.untouched = Some((Instant::now(), same));
        }
    }
}

/// Runs [`look`] off this thread, and hands what it found on.
pub(crate) fn watch(
    pending: Vec<Pending>,
    done: impl FnOnce(Vec<(Pending, Found)>) + Send + 'static,
) {
    std::thread::spawn(move || {
        let mut found = look(pending);
        ask_untouched(&mut found);
        done(found);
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
/// keeps the id, and the reason is returned. `taken` says that another tab gets
/// the end.
pub(crate) fn decide(
    tab: &mut Session,
    guard: &mut Guard,
    taken: impl FnOnce(&str) -> bool,
) -> Result<(String, Free), Option<(String, Why)>> {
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
        (claude, waiting) => (claude.or(waiting).ok_or(None)?, None),
    };
    let why = match guard.ask(&first) {
        Answer::Free(free) => {
            if taken(&free.end) {
                leave_the_conversation(tab);
                tab.waiting_claude_session_id = other;
                return Err(None);
            }
            tab.claude_session_id = Some(free.end.clone());
            tab.waiting_claude_session_id = other.or_else(|| had_waiting.then(|| free.end.clone()));
            tab.program = Program::Claude;
            return Ok((first, free));
        }
        Answer::Held => Why::Held,
        Answer::Unknown => Why::Unknown,
    };
    keep(tab, &first);
    Err(Some((first, why)))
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

/// A tab: profile, workspace and tab.
pub(crate) type Place = (usize, usize, usize);

/// Whether the Claude in the tab has this conversation, by its saved id or by
/// the end of its chain.
fn took_up(info: &ClaudeSessionInfo, saved: &str, end: &str) -> bool {
    let from = info.resumed.as_deref();
    [saved, end]
        .iter()
        .any(|id| info.id == *id || from.is_some_and(|from| crate::claude_session::names(from, id)))
}

impl Rusterm {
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

    /// Asks off this thread, and types after.
    pub(crate) fn watch_for_writers(&mut self, pending: Vec<Pending>) {
        if pending.is_empty() {
            return;
        }
        match self.resume_tx.clone() {
            Some(tx) => watch(pending, move |found| {
                tx.send(found);
            }),
            None => self.pending_resume.extend(pending),
        }
    }

    /// Types what was found free, into a tab that the user has not used since.
    /// The others keep their id.
    pub(crate) fn resume_confirmed(&mut self, found: Vec<(Pending, Found)>, sessions: &Sessions) {
        // The window was busy meanwhile: what was asked is too old to type on.
        let (old, found): (Vec<_>, Vec<_>) = found.into_iter().partition(|(wait, _)| {
            wait.untouched
                .is_some_and(|(asked, same)| same && asked.elapsed() > FRESH)
        });
        if let Some(tx) = self.resume_tx.clone().filter(|_| !old.is_empty()) {
            std::thread::spawn(move || {
                let mut old = old;
                ask_untouched(&mut old);
                tx.send(old);
            });
        }
        for (wait, found) in found {
            let elsewhere = |end: &str| {
                self.profiles.iter().flat_map(|p| &p.workspaces).any(|w| {
                    w.sessions.iter().any(|tab| {
                        tab.tab_id != wait.tab_id && tab.claude_session_id.as_deref() == Some(end)
                    })
                })
            };
            let taken = matches!(&found, Found::Free { end, .. } if elsewhere(end));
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
            let again = match &wait.look {
                Look::Again { saved, .. } => Some(saved),
                Look::First { .. } => None,
            };
            if tab.claude_session_id != wait.seen {
                if let Some(saved) = again {
                    tab.waiting_claude_session_id = Some(saved.clone());
                }
                continue;
            }
            let used = wait.untouched.is_some_and(|(_, same)| !same)
                || live.transport().user_input_seq() != wait.input_seq
                || live.exit().is_some()
                || live.claude_session().is_some();
            match found {
                Found::Free {
                    saved,
                    end,
                    waiting,
                } => {
                    // Or another tab has just typed it.
                    let reserved = if taken {
                        None
                    } else {
                        self.typed.reserve(&end, &wait.tab_id)
                    };
                    let taken = reserved.is_none();
                    let typed = !used && !taken && {
                        if let Look::First { .. } = wait.look {
                            tab.waiting_claude_session_id = waiting;
                        }
                        let line = Self::resume_command(&wait.binding, &end);
                        live.write_bytes(line.as_bytes()).is_ok()
                    };
                    if typed {
                        tab.claude_session_id = Some(end);
                        tab.program = Program::Claude;
                        tab.resume_pending = true;
                        self.notices.remove(&wait.tab_id);
                    } else {
                        if reserved == Some(true) {
                            self.typed.release(&end);
                        }
                        if again.is_some() {
                            tab.claude_session_id = Some(saved.clone());
                        }
                        keep(tab, &saved);
                        // The user has just resumed it here by hand.
                        let running = live.claude_session();
                        if running.is_some_and(|info| took_up(&info, &saved, &end)) {
                            continue;
                        }
                        // The user was in the tab first, or another tab was.
                        let state = if taken { State::Elsewhere } else { State::Free };
                        self.note(&wait.tab_id, &saved, state, &wait.binding);
                    }
                }
                Found::Kept(saved, state) => {
                    if again.is_some() {
                        tab.claude_session_id = Some(saved.clone());
                    }
                    keep(tab, &saved);
                    self.note(&wait.tab_id, &saved, state, &wait.binding);
                }
                Found::Left(waiting) => {
                    leave_the_conversation(tab);
                    tab.waiting_claude_session_id = waiting;
                }
            }
        }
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
