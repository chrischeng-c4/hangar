//! Writes a line when the window, a key or a picture was late. What is in the
//! file and how it is measured: `docs/slow-record.md`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What takes longer than this is late.
pub(crate) const LIMIT: Duration = Duration::from_millis(100);
/// The largest size of the file. There is one older file beside it.
pub(crate) const MOST_BYTES: u64 = 256 * 1024;

/// The way to the file, for all threads.
#[derive(Clone)]
pub(crate) struct Record;

impl Record {
    pub(crate) fn start(file: PathBuf) -> Option<Self> {
        Self::with(file, || false, || false)
    }

    /// `hidden` says whether the window cannot be seen now, and `locked`, which
    /// may take its time, the same of the whole screen.
    pub(crate) fn with(
        _file: PathBuf,
        _hidden: fn() -> bool,
        _locked: fn() -> bool,
    ) -> Option<Self> {
        Some(Self)
    }

    /// A line as each other one, without waiting until something is late.
    #[cfg(test)]
    pub(crate) fn line_for_test(&self) {}

    /// Whether the writer has nothing left to do.
    #[cfg(test)]
    pub(crate) fn is_written_for_test(&self) -> bool {
        true
    }
}

/// Measures the turns of this thread from now on.
pub(crate) fn watch(_record: &Record) {}

/// One turn of this thread, for a test without a run loop.
#[doc(hidden)]
pub fn turn<T>(act: impl FnOnce() -> T) -> T {
    act()
}

/// Names what the thread does until this is dropped.
#[must_use]
pub(crate) struct Part;

pub(crate) fn part(_name: &'static str) -> Part {
    Part
}

/// The name of the part for a control command.
pub(crate) fn control_part(_method: &str) -> &'static str {
    "control"
}

/// When the key and the change of tab that are open in one tab came how far.
pub(crate) struct Times;

impl Times {
    pub(crate) fn new(_tab: u64, _record: Option<Record>) -> Arc<Self> {
        Arc::new(Self)
    }

    /// The terminal got a key that was pressed at `pressed`.
    pub(crate) fn key(&self, _pressed: Instant) {}
}
