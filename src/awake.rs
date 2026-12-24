//! Tells macOS that the app is at work, so that a hidden window is not held
//! back. See `docs/app-nap.md`.

use std::rc::Rc;
use std::time::Duration;

use crate::control::ControlEnvelope;
use crate::sessions::Sessions;
use crate::{Rusterm, Shared as Ui};

/// How long the activity is kept after the last work.
pub const AFTER: Duration = Duration::from_secs(60);
/// How often to look whether `rustermd` is still there, while a program works.
pub(crate) const LOOK: Duration = Duration::from_secs(5);

/// What macOS is told. A test has a stand-in.
pub trait Activity: Send + 'static {
    /// May wait for macOS. Only the thread `awake` calls it.
    fn begin(&mut self);
    fn end(&mut self);
}

/// The activity of the real app.
#[derive(Default)]
pub struct MacOs;

impl MacOs {
    #[cfg(test)]
    pub(crate) fn is_held(&self) -> bool {
        false
    }
}

impl Activity for MacOs {
    fn begin(&mut self) {}
    fn end(&mut self) {}
}

pub(crate) fn options() -> u64 {
    0
}

/// The next window of this thread holds `activity` while there is work, and
/// for `after` longer. A window without one holds nothing.
pub fn hold_with(_activity: impl Activity, _after: Duration) {}

/// The activity of one window. It ends with it.
pub(crate) struct Awake;

/// A command in work. The activity is held until it is dropped.
#[derive(Debug)]
pub(crate) struct InWork;

#[derive(Clone)]
pub(crate) struct Commands;

impl Awake {
    /// What [`hold_with`] has left for this window.
    pub(crate) fn of_this_window() -> Self {
        Self
    }

    pub(crate) fn start(_activity: Box<dyn Activity>, _after: Duration, _look: Duration) -> Self {
        Self
    }

    pub(crate) fn commands(&self) -> Commands {
        Commands
    }

    /// Whether `rustermd` is gone, from now on.
    pub(crate) fn watch(&self, _gone: impl Fn() -> bool + Send + 'static) {}

    /// Whether a program works in any tab.
    pub(crate) fn programs(&self, _work: bool) {}

    /// Follows the tabs of the window.
    pub(crate) fn follow(self, _state: Ui, _sessions: &Rc<Sessions>) {}
}

impl Commands {
    pub(crate) fn begin(&self) -> InWork {
        InWork
    }

    /// Until the caller has its answer and nothing of the command is left.
    pub(crate) fn keep(&self, _envelope: &ControlEnvelope) {}
}

impl Rusterm {
    /// Whether a program in any tab of any profile says that it works.
    pub(crate) fn has_program_at_work(&self) -> bool {
        false
    }
}
