//! What happens before something stops tabs (#125): the Claude sessions are
//! looked for again, what was found is put on the tabs, and the user decides
//! when a conversation could not be resumed. It also keeps one conversation in
//! one tab.

use std::rc::Rc;

use crate::claude_scan::ScanOutcome;
use crate::claude_session::ClaudeSessionInfo;
use crate::live::SessionId;
use crate::restart_claude::WouldEnd;
use crate::sessions::Sessions;
use crate::{Hangar, Shared};

/// How long a look for the Claude sessions may take.
pub(crate) const MAX_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// What the last look for Claude sessions said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Check {
    Checking,
    /// Nothing is in the way.
    Clean,
    /// These conversations could not be resumed.
    Missing(Vec<String>),
    /// It timed out or could not ask. That does not say it is safe.
    Failed,
}

/// What waits for the look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    /// ⌘Q "stop all and quit".
    Quit,
    /// "Stop all and update…" of the notice.
    Update { tabs: usize },
    /// A restart that ends some tabs.
    WouldEnd(WouldEnd),
}

/// The question on screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Ask {
    pub(crate) stop: Stop,
    pub(crate) check: Check,
    /// The answer that lets the stop go on: the one the user saw when they
    /// pressed. `None` while the user has not pressed.
    pub(crate) then: Option<Check>,
    /// The look that this question waits for.
    pub(crate) seq: u64,
}

impl Ask {
    pub(crate) fn new(stop: Stop) -> Self {
        Self {
            stop,
            check: Check::Clean,
            then: None,
            seq: 0,
        }
    }
}

/// What the window can tell of the Claude of one tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Seen {
    Unknown,
    Runs(Option<ClaudeSessionInfo>),
}

impl Hangar {
    /// Whether a tab other than the one of `owner` has the conversation `id`.
    pub(crate) fn holds_elsewhere(&self, _owner: SessionId, _id: &str) -> bool {
        false
    }

    /// The conversation `id` runs in the tab of `owner`: no other tab keeps it.
    pub(crate) fn claim_claude(
        &mut self,
        _owner: SessionId,
        _id: &str,
        _seen: &dyn Fn(SessionId) -> Seen,
    ) {
    }

    /// The names of the tabs whose conversation could not be resumed. `unsure`
    /// are the sessions of which the look could not say what runs in them.
    pub(crate) fn not_resumable(&self, _unsure: &[SessionId]) -> Vec<String> {
        Vec::new()
    }
}

/// The line that names the conversations, in Chinese.
pub(crate) fn missing_line_zh(_names: &[String]) -> Option<String> {
    None
}

/// ⌘Q "stop all and quit" was pressed.
pub(crate) fn open_quit(_state: Shared, _sessions: &Rc<Sessions>) {}

/// "Stop all and update…" of the notice was pressed.
pub(crate) fn ask_update(_state: Shared, _sessions: &Rc<Sessions>) {}

/// The stop button of the question was pressed.
pub(crate) fn confirm(_state: Shared, _sessions: &Rc<Sessions>) {}

/// The question was cancelled.
pub(crate) fn cancel(_state: Shared, _sessions: &Rc<Sessions>) {}

/// The look `seq` ended.
pub(crate) fn checked(_state: Shared, _sessions: &Rc<Sessions>, _seq: u64, _outcome: ScanOutcome) {}

#[cfg(test)]
#[path = "stop_check_tests.rs"]
mod tests;
