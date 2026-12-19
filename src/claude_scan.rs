//! Finds the Claude Code session of every daemon-backed tab, with one process
//! walk for all of them in each pass.
//!
//! A tab that `hangard` runs has no terminal of its own in the window, so the
//! window looks for the session from the shell's pid, on a background thread.
//! A pass only changes a tab's value when the walk says something new: a
//! value that cannot be read is kept.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use weave_desktop::Sender;

use crate::claude_session::{self, ClaudeSessionInfo, Detection};
use crate::live::SessionId;
use crate::{folder, wake};

/// The shell pid of a tab, when known.
pub(crate) type PidOf = Arc<dyn Fn() -> Option<u32> + Send + Sync>;
/// The process table: `(pid, ppid)` pairs.
pub(crate) type Table = Arc<dyn Fn() -> Vec<(u32, u32)> + Send + Sync>;
/// The value a tab shows: shared with its `Live`, which keeps it alive.
pub(crate) type Slot = Arc<Mutex<Option<ClaudeSessionInfo>>>;

struct Target {
    session: SessionId,
    pid: PidOf,
    slot: Slot,
}

/// The tabs to look at, and the walk that serves them.
pub(crate) struct Scanner {
    targets: Mutex<Vec<Target>>,
    dir: Mutex<Option<PathBuf>>,
    table: Table,
    walks: AtomicUsize,
}

impl Scanner {
    /// A scanner that reads the process table of this machine.
    pub(crate) fn new() -> Self {
        Self::with_table(Arc::new(crate::claude_session::list_pid_ppid))
    }

    pub(crate) fn with_table(table: Table) -> Self {
        Self {
            targets: Mutex::default(),
            dir: Mutex::new(None),
            table,
            walks: AtomicUsize::new(0),
        }
    }

    /// Reads the session files of this folder instead of `$HOME/.claude/sessions`.
    #[cfg(test)]
    pub(crate) fn set_dir(&self, dir: PathBuf) {
        *self.dir.lock().unwrap_or_else(|e| e.into_inner()) = Some(dir);
    }

    /// Adds a tab. The scanner forgets it once its slot has no other holder.
    pub(crate) fn register(&self, session: SessionId, pid: PidOf, slot: Slot) {
        self.targets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Target { session, pid, slot });
    }

    /// One pass. Returns the tabs whose value changed.
    pub(crate) fn scan(&self) -> Vec<SessionId> {
        let tabs: Vec<(SessionId, PidOf, Slot)> = {
            let mut targets = self.targets.lock().unwrap_or_else(PoisonError::into_inner);
            // Only the scanner holds the slot of a tab whose window view is gone.
            targets.retain(|t| Arc::strong_count(&t.slot) > 1);
            targets
                .iter()
                .map(|t| (t.session, Arc::clone(&t.pid), Arc::clone(&t.slot)))
                .collect()
        };
        if tabs.is_empty() {
            return Vec::new();
        }
        let Some(dir) = self.sessions_dir() else {
            return Vec::new();
        };
        // The pids may come from the daemon, so they are asked with no lock held.
        let pids: Vec<u32> = tabs.iter().map(|(_, pid, _)| pid().unwrap_or(0)).collect();
        let (walks, table) = (&self.walks, &self.table);
        let found = claude_session::detect_trees_with(&pids, &dir, || {
            walks.fetch_add(1, Ordering::SeqCst);
            table()
        });
        let Some(found) = found else {
            return Vec::new();
        };
        let mut changed = Vec::new();
        for ((session, _, slot), detection) in tabs.into_iter().zip(found) {
            let next = match detection {
                Detection::Found(info) => Some(info),
                Detection::Gone => None,
                // A file that cannot be read now may be read in the next pass.
                Detection::Unknown => continue,
            };
            let mut value = slot.lock().unwrap_or_else(PoisonError::into_inner);
            if *value != next {
                *value = next;
                changed.push(session);
            }
        }
        changed
    }

    fn sessions_dir(&self) -> Option<PathBuf> {
        self.dir
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .or_else(claude_session::default_sessions_dir)
    }

    /// Process walks made so far.
    #[cfg(test)]
    pub(crate) fn walks(&self) -> usize {
        self.walks.load(Ordering::SeqCst)
    }

    /// Tabs registered and not yet forgotten.
    #[cfg(test)]
    pub(crate) fn tab_count(&self) -> usize {
        self.targets.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
}

/// A scanner with its timer. A pass runs at most once in each folder interval,
/// on the shared timer thread, and tells the window about each tab that changed.
pub(crate) struct ScanLoop {
    scanner: Arc<Scanner>,
    limiter: wake::Limiter,
}

impl ScanLoop {
    pub(crate) fn start(woken: Sender<SessionId>) -> std::io::Result<Self> {
        let scanner = Arc::new(Scanner::new());
        let pass = Arc::clone(&scanner);
        let limiter = wake::Limiter::new(folder::INTERVAL, move || {
            for session in pass.scan() {
                let _ = woken.send(session);
            }
        })?;
        Ok(Self { scanner, limiter })
    }

    pub(crate) fn scanner(&self) -> &Arc<Scanner> {
        &self.scanner
    }

    /// Asks for a pass. Requests that come close together share one pass.
    pub(crate) fn request(&self) {
        self.limiter.request();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch(label: &str) -> PathBuf {
        let dir = PathBuf::from(format!(
            "/tmp/hg-claude-scan-{}-{label}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn info(id: &str, name: Option<&str>) -> ClaudeSessionInfo {
        ClaudeSessionInfo {
            id: id.to_owned(),
            name: name.map(str::to_owned),
        }
    }

    fn pid_of(pid: u32) -> PidOf {
        Arc::new(move || Some(pid))
    }

    fn slot(value: Option<ClaudeSessionInfo>) -> Slot {
        Arc::new(Mutex::new(value))
    }

    fn value(slot: &Slot) -> Option<ClaudeSessionInfo> {
        slot.lock().unwrap().clone()
    }

    /// Three shells, each the root of a tree with one child: 100 and its child
    /// 101, 200 and its child 201, 300 and its child 301.
    fn three_trees() -> Table {
        Arc::new(|| {
            vec![
                (100, 1),
                (101, 100),
                (200, 1),
                (201, 200),
                (300, 1),
                (301, 300),
            ]
        })
    }

    #[test]
    fn one_walk_serves_every_tab() {
        let dir = scratch("one-walk");
        fs::write(
            dir.join("101.json"),
            br#"{"sessionId":"sess-a","name":"alpha"}"#,
        )
        .unwrap();
        fs::write(dir.join("201.json"), br#"{"sessionId":"sess-b"}"#).unwrap();
        let scanner = Scanner::with_table(three_trees());
        scanner.set_dir(dir.clone());
        let (a, b, c) = (slot(None), slot(None), slot(None));
        scanner.register(1, pid_of(100), Arc::clone(&a));
        scanner.register(2, pid_of(200), Arc::clone(&b));
        scanner.register(3, pid_of(300), Arc::clone(&c));

        assert_eq!(scanner.scan(), vec![1, 2]);
        assert_eq!(value(&a), Some(info("sess-a", Some("alpha"))));
        assert_eq!(value(&b), Some(info("sess-b", None)));
        assert_eq!(value(&c), None);
        assert_eq!(scanner.walks(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_pass_without_session_files_walks_nothing() {
        let dir = scratch("no-files");
        let scanner = Scanner::with_table(three_trees());
        scanner.set_dir(dir.clone());
        let a = slot(None);
        scanner.register(1, pid_of(100), Arc::clone(&a));

        assert!(scanner.scan().is_empty());
        assert_eq!(value(&a), None);
        assert_eq!(scanner.walks(), 0);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_detection_failure_keeps_the_known_id() {
        let dir = scratch("failure");
        fs::write(dir.join("101.json"), br#"{"sessionId":"sess-a"}"#).unwrap();
        let scanner = Scanner::with_table(three_trees());
        scanner.set_dir(dir.clone());
        let a = slot(None);
        scanner.register(1, pid_of(100), Arc::clone(&a));
        assert_eq!(scanner.scan(), vec![1]);

        // Claude is still running, but its file is half written for a moment.
        fs::write(dir.join("101.json"), b"{\"sessionId\":").unwrap();
        assert!(scanner.scan().is_empty());
        assert_eq!(value(&a), Some(info("sess-a", None)));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn ending_claude_clears_the_id() {
        let dir = scratch("ended");
        fs::write(dir.join("101.json"), br#"{"sessionId":"sess-a"}"#).unwrap();
        let scanner = Scanner::with_table(three_trees());
        scanner.set_dir(dir.clone());
        let a = slot(None);
        scanner.register(1, pid_of(100), Arc::clone(&a));
        assert_eq!(scanner.scan(), vec![1]);

        fs::remove_file(dir.join("101.json")).unwrap();
        assert_eq!(scanner.scan(), vec![1]);
        assert_eq!(value(&a), None);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_rename_is_seen() {
        let dir = scratch("rename");
        fs::write(
            dir.join("101.json"),
            br#"{"sessionId":"sess-a","name":"old"}"#,
        )
        .unwrap();
        let scanner = Scanner::with_table(three_trees());
        scanner.set_dir(dir.clone());
        let a = slot(None);
        scanner.register(1, pid_of(100), Arc::clone(&a));
        assert_eq!(scanner.scan(), vec![1]);

        fs::write(
            dir.join("101.json"),
            br#"{"sessionId":"sess-a","name":"new"}"#,
        )
        .unwrap();
        assert_eq!(scanner.scan(), vec![1]);
        assert_eq!(value(&a), Some(info("sess-a", Some("new"))));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_tab_whose_live_view_is_gone_is_forgotten() {
        let dir = scratch("forgotten");
        let scanner = Scanner::with_table(three_trees());
        scanner.set_dir(dir.clone());
        // Only the scanner holds this slot, as after the window dropped the tab.
        scanner.register(1, pid_of(100), slot(None));
        assert_eq!(scanner.tab_count(), 1);

        assert!(scanner.scan().is_empty());
        assert_eq!(scanner.tab_count(), 0);
        fs::remove_dir_all(&dir).unwrap();
    }
}
