//! The layout of the tabs, which `rustermd` keeps for the next window, and how
//! long a window that ends waits for it.

use std::cell::Cell;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::daemon::{DaemonLayout, DaemonRequest};
use crate::daemon_client::DaemonClient;
use crate::names::{CLI, DAEMON};
use crate::new_workspace::Newest;
use crate::window_transport::daemon_gone;

/// How long a window that ends waits for a late `rustermd`, in all.
pub(crate) const LAST_WORDS: Duration = Duration::from_secs(1);

/// When the waits of a window that ends are over. They share one end.
#[derive(Default)]
pub(crate) struct LastWords(Cell<Option<Instant>>);

impl LastWords {
    /// The window ends, and has all of the time from `now`. An end before this
    /// one was called off.
    pub(crate) fn begin(&self, now: Instant) {
        self.0.set(Some(now + LAST_WORDS));
    }

    /// The end of a wait that starts `now`.
    pub(crate) fn end(&self, now: Instant) -> Instant {
        self.0.get().unwrap_or(now + LAST_WORDS)
    }
}

/// The layout for the next window. One that `rustermd` has is not sent again.
pub(crate) struct Layouts {
    /// The one that was sent last, unless that failed.
    last: Arc<Mutex<Option<DaemonLayout>>>,
    worker: Newest<DaemonLayout>,
}

impl Layouts {
    /// `pid` is the `rustermd` that has the tabs of the window.
    pub(crate) fn new(client: Arc<DaemonClient>, pid: u32) -> Self {
        let last = Arc::<Mutex<Option<DaemonLayout>>>::default();
        let sent = Arc::clone(&last);
        let worker = Newest::new(move |layout: DaemonLayout| {
            let request = DaemonRequest::SaveLayout {
                layout: layout.clone(),
            };
            if let Err(error) = client.tell_only(pid, &request) {
                if !daemon_gone(&error) {
                    eprintln!("{CLI}: the state of the tabs is not in {DAEMON}: {error}");
                }
                lock(&sent).take_if(|last| *last == layout);
            }
        });
        Self { last, worker }
    }

    pub(crate) fn ask(&self, layout: DaemonLayout) {
        let mut last = lock(&self.last);
        if last.as_ref() != Some(&layout) {
            self.worker.ask(layout.clone());
            *last = Some(layout);
        }
    }

    /// Waits until the newest one is sent, but not after `end`.
    pub(crate) fn flush(&self, end: Instant) {
        self.worker.flush(end);
    }
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
#[path = "layouts_tests.rs"]
mod tests;
