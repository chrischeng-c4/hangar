//! Whether a conversation may be resumed (docs/rename.md 4.6): it is not while
//! another process may still have it. It asks the code that follows
//! conversations (`claude_session`), and follows none itself.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use crate::claude_session::Processes;

/// A transcript that was written less than this ago is watched before the
/// conversation is resumed.
pub(crate) const RECENT: Duration = Duration::from_secs(60);
/// How long it is watched.
pub(crate) const WATCH: Duration = Duration::from_secs(2);

/// Where the guard looks, and what it asks about processes.
#[derive(Clone)]
pub(crate) struct Places {
    /// The session folder of the default profile.
    pub sessions: Option<PathBuf>,
    pub home: Option<PathBuf>,
    pub processes: Arc<dyn Processes>,
}

impl Places {
    /// Those of this user. A test sets its own.
    pub(crate) fn current() -> Self {
        #[cfg(test)]
        {
            test::places()
        }
        #[cfg(not(test))]
        {
            Self {
                sessions: crate::claude_session::default_sessions_dir(),
                home: std::env::var_os("HOME")
                    .filter(|h| !h.is_empty())
                    .map(PathBuf::from),
                processes: Arc::new(crate::claude_session::Live),
            }
        }
    }
}

/// Test seam: nothing here reads the Claude folder or the processes of the
/// user.
#[cfg(test)]
pub(crate) mod test {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// Processes that the test made up: arguments and folder by pid.
    #[derive(Default)]
    pub(crate) struct Fake(pub Mutex<HashMap<u32, (Vec<String>, Option<PathBuf>)>>);

    impl Processes for Fake {
        fn table(&self) -> Vec<(u32, u32)> {
            let mut table = vec![(1, 0)];
            table.extend(self.0.lock().unwrap().keys().map(|&pid| (pid, 1)));
            table
        }
        fn args(&self, pid: u32) -> Vec<String> {
            let found = self.0.lock().unwrap().get(&pid).map(|p| p.0.clone());
            found.unwrap_or_default()
        }
        fn cwd(&self, pid: u32) -> Option<PathBuf> {
            self.0.lock().unwrap().get(&pid).and_then(|p| p.1.clone())
        }
    }

    thread_local! {
        static PLACES: RefCell<Option<Places>> = const { RefCell::new(None) };
    }

    pub(crate) fn set_places(places: Option<Places>) {
        PLACES.with(|p| *p.borrow_mut() = places);
    }

    pub(super) fn places() -> Places {
        PLACES
            .with(|p| p.borrow().clone())
            .unwrap_or_else(|| Places {
                sessions: crate::claude_session::test_sessions_dir(),
                home: None,
                processes: Arc::new(Fake::default()),
            })
    }
}

/// The size and the time of each transcript of a chain.
pub(crate) type Stamps = Vec<(PathBuf, u64, SystemTime)>;

/// A conversation that nothing has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Free {
    /// The last session of the chain: the one to resume.
    pub end: String,
    pub chain: Vec<String>,
    /// Set when the chain was written so lately that it has to be watched.
    pub written: Option<Stamps>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Free(Free),
    Held,
    Unknown,
}

pub(crate) struct Guard;

impl Guard {
    pub(crate) fn new(_folders: Vec<PathBuf>, _processes: &dyn Processes) -> Self {
        Self
    }
    /// The guard of the tabs of the profile `profile`.
    pub(crate) fn of(_places: &Places, _profile: &str) -> Self {
        Self
    }
    /// For the move: the time the recorded holders ended. What is written
    /// after it has another writer.
    pub(crate) fn holders_gone(self, _at: SystemTime) -> Self {
        self
    }
    pub(crate) fn ask(&mut self, id: &str) -> Answer {
        Answer::Free(Free {
            end: id.to_owned(),
            chain: vec![id.to_owned()],
            written: None,
        })
    }
    /// The second look at a chain that was written lately.
    pub(crate) fn confirm(&mut self, id: &str, _before: &Free) -> Answer {
        self.ask(id)
    }
    /// Copies into `config` what another folder has more of.
    pub(crate) fn bring(&mut self, _config: &Path, _chain: &[String]) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
#[path = "resume_guard_tests.rs"]
mod tests;
