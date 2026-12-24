//! Which conversation a tab has, when that depends on the transcripts (#298).
//! A thread reads them, and the window decides when they are read. The rules
//! are in docs/window-and-rustermd.md, "The conversation of a tab".

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::live::SessionId;
use crate::resume_guard::{Guard, Places};
use crate::sessions::Sessions;
use crate::{Rusterm, Shared};

/// How many changes of a tab wait for the disk.
pub(crate) const MOST: usize = 32;
/// How long one of them waits.
pub(crate) const LONGEST: Duration = Duration::from_secs(60);

/// The sessions in which each conversation went on, itself first.
pub(crate) type Chains = HashMap<String, Vec<String>>;

/// The conversations that a tab holds when it shows another one.
pub(crate) struct Question {
    pub number: u64,
    pub places: Places,
    pub profile: String,
    pub ids: Vec<String>,
}

impl Question {
    /// Reads the transcripts, which can take long.
    pub(crate) fn read(&self) -> Chains {
        let mut guard = Guard::transcripts_of(&self.places, &self.profile);
        let ids = self.ids.iter();
        ids.map(|id| (id.clone(), guard.went_on(id))).collect()
    }
}

pub(crate) struct Answer {
    pub number: u64,
    pub chains: Chains,
}

/// The answers that the window has not taken yet.
#[derive(Default)]
pub(crate) struct Mailbox {
    answers: Mutex<Vec<Answer>>,
    came: Condvar,
}

impl Mailbox {
    pub(crate) fn put(&self, answer: Answer) {
        let mut answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
        answers.push(answer);
        self.came.notify_all();
    }
}

/// Where the window asks, and where the answers come.
pub(crate) struct Desk {
    pub ask: Box<dyn Fn(Question)>,
    /// The question with this number needs no answer any more.
    pub forget: Box<dyn Fn(u64)>,
    pub answers: Arc<Mailbox>,
}

impl Desk {
    /// Reads on a thread of its own, one question after the other. `woken`
    /// is called there after each answer.
    pub(crate) fn reading(
        _read: impl Fn(&Question) -> Chains + Send + 'static,
        _woken: impl Fn() + Send + 'static,
    ) -> Self {
        Self {
            ask: Box::new(|_| {}),
            forget: Box::new(|_| {}),
            answers: Arc::default(),
        }
    }
}

/// What the window knows of the looks.
#[derive(Default)]
pub(crate) struct Looks {
    /// Only a window has one. Without it the transcripts are read at once.
    pub desk: Option<Desk>,
}

impl Rusterm {
    /// Takes the answers that came, and returns the shells of the tabs in
    /// which something was decided.
    pub(crate) fn take_answers(&mut self) -> Vec<SessionId> {
        Vec::new()
    }

    /// Goes on with what waited until the ids of its tab were decided.
    pub(crate) fn go_on_after_looks(&mut self, _sessions: &Sessions) {}

    /// Whether a tab that is saved waits for the disk.
    pub(crate) fn has_open_looks(&self) -> bool {
        false
    }

    /// How many changes of the tab wait for the disk.
    #[cfg(test)]
    pub(crate) fn waiting_changes(&self, _tab_id: &str) -> usize {
        0
    }

    /// Decides without the disk what has waited for [`LONGEST`] at `now`.
    pub(crate) fn give_up_late_looks(&mut self, _now: Instant) -> Vec<SessionId> {
        Vec::new()
    }

    /// Says whether the shells of the tabs end now, and with them the last
    /// chance to see again what is in them.
    pub(crate) fn tabs_end(&mut self, _end: bool) {}
}

/// Takes the answers that came, and goes on with what waited for them.
pub(crate) fn looked(_shared: Shared, _sessions: &Rc<Sessions>) {}

#[cfg(test)]
#[path = "resume_look_tests.rs"]
mod tests;
