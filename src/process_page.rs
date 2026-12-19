//! The Processes page of the Inspector (`docs/inspector.md`, section 3.1.6):
//! the page row of an agent tab, the list, and when command text is asked for.

use std::rc::Rc;

use weave_reactive::ReadSignal;

use crate::processes::TabProcesses;
use crate::sessions::Sessions;
use crate::view::V;
use crate::{Hangar, Session, Shared, Ui};

/// The page of an agent tab. One choice for the window, never saved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum InspectorPage {
    #[default]
    Overview,
    Processes,
}

/// What one row says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RowView {
    pub pid: u32,
    pub command: String,
    pub tag: Option<String>,
    pub line: String,
}

/// What the page says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Model {
    pub summary: Option<String>,
    pub in_tab: Vec<RowView>,
    pub left: Vec<RowView>,
}

pub(crate) fn model(_tab: Option<&TabProcesses>, _now_us: u64) -> Model {
    Model::default()
}

/// The page itself: the summary, the two groups and the note.
pub(crate) fn list(_tab: Option<&TabProcesses>, _now_us: u64) -> V {
    crate::view::group("", surface::Style::column(), [])
}

/// The values that were asked of the sampler, for the tests of the wiring.
#[cfg(test)]
pub(crate) mod sent {
    use std::cell::RefCell;
    thread_local! {
        pub(crate) static SENT: RefCell<Vec<Option<String>>> = const { RefCell::new(Vec::new()) };
    }
}

impl Hangar {
    /// The tab whose command text and ports are wanted now.
    pub(crate) fn process_detail(&self) -> Option<String> {
        None
    }
}

/// Adds the page row below the status line, and shows the page that is open.
pub(crate) fn pages(
    _app: &Hangar,
    _session: &Session,
    _state: Shared,
    _ui: &Ui,
    _below_status: usize,
    _parts: &mut Vec<V>,
) {
}

/// Tells the sampler which tab is on the page, whenever that changes.
pub(crate) fn watch(_state: ReadSignal<Hangar>, _sessions: Rc<Sessions>) {}
