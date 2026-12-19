//! Finds the Claude Code session of every daemon-backed tab, with one process
//! walk and one daemon query for all of them in each pass.
//!
//! A tab that `hangard` runs has no terminal of its own in the window, so the
//! window looks for the session from the shell's pid, on a background thread.
//! A pass only changes a tab's value when the walk says something new. A value
//! that cannot be read is kept, and so is every value while the daemon cannot
//! be asked: a stopped or lost daemon ends the shells, and that is not Claude
//! ending.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::claude_session::{self, ClaudeSessionInfo, Detection};
use crate::live::SessionId;
use crate::wake;

/// The interval of the passes: about one a second, at most. A burst of
/// wakes is one pass, and a wake that comes during the interval is served by
/// one more pass after it.
pub(crate) const SCAN_INTERVAL: Duration = Duration::from_secs(1);

/// The shell pid of each daemon session, or `None` when the daemon cannot be
/// asked. One call serves a whole pass.
pub(crate) type Shells = Arc<dyn Fn() -> Option<HashMap<SessionId, u32>> + Send + Sync>;
/// The process table: `(pid, ppid)` pairs.
pub(crate) type Table = Arc<dyn Fn() -> Vec<(u32, u32)> + Send + Sync>;
/// The value a tab shows: shared with its `Live`, which keeps it alive.
pub(crate) type Slot = Arc<Mutex<Option<ClaudeSessionInfo>>>;

struct Target {
    session: SessionId,
    slot: Slot,
    /// The session files of the tab's profile. `None` is the default folder.
    dir: Option<PathBuf>,
}

/// The tabs to look at, and the walk that serves them.
pub(crate) struct Scanner {
    targets: Mutex<Vec<Target>>,
    dir: Mutex<Option<PathBuf>>,
    shells: Shells,
    table: Table,
    walks: AtomicUsize,
    unreachable: AtomicBool,
}

impl Scanner {
    pub(crate) fn new(shells: Shells, table: Table) -> Self {
        Self {
            targets: Mutex::default(),
            dir: Mutex::new(claude_session::default_sessions_dir()),
            shells,
            table,
            walks: AtomicUsize::new(0),
            unreachable: AtomicBool::new(false),
        }
    }

    /// Reads the session files of this folder instead of the default one.
    #[cfg(test)]
    pub(crate) fn set_dir(&self, dir: PathBuf) {
        *self.dir.lock().unwrap_or_else(PoisonError::into_inner) = Some(dir);
    }

    /// Adds a tab of the default profile. The scanner forgets it once its slot
    /// has no other holder.
    #[cfg(test)]
    pub(crate) fn register(&self, session: SessionId, slot: Slot) {
        self.register_in(session, slot, None);
    }

    /// Adds a tab whose session files are in `dir`.
    pub(crate) fn register_in(&self, session: SessionId, slot: Slot, dir: Option<PathBuf>) {
        self.targets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Target { session, slot, dir });
    }

    /// One pass. Returns the tabs whose value changed.
    pub(crate) fn scan(&self) -> Vec<SessionId> {
        let tabs: Vec<(SessionId, Slot, Option<PathBuf>)> = {
            let mut targets = self.targets.lock().unwrap_or_else(PoisonError::into_inner);
            // Only the scanner holds the slot of a tab whose window view is gone.
            targets.retain(|t| Arc::strong_count(&t.slot) > 1);
            targets
                .iter()
                .map(|t| (t.session, Arc::clone(&t.slot), t.dir.clone()))
                .collect()
        };
        if tabs.is_empty() {
            return Vec::new();
        }
        // Asked first, also without files: a daemon that cannot be asked ends
        // its shells, and then nothing is known.
        let Some(shells) = (self.shells)() else {
            self.unreachable.store(true, Ordering::SeqCst);
            return Vec::new();
        };
        self.unreachable.store(false, Ordering::SeqCst);
        let default = self
            .dir
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let mut folders: BTreeMap<PathBuf, Vec<(SessionId, Slot)>> = BTreeMap::new();
        for (session, slot, dir) in tabs {
            if let Some(dir) = dir.or_else(|| default.clone()) {
                folders.entry(dir).or_default().push((session, slot));
            }
        }
        // One process table for the whole pass, read only if a folder needs it.
        let mut edges = None;
        let mut changed = Vec::new();
        for (dir, tabs) in folders {
            let pids: Vec<u32> = tabs
                .iter()
                .map(|(session, _)| shells.get(session).copied().unwrap_or(0))
                .collect();
            let (walks, table) = (&self.walks, &self.table);
            let found = claude_session::detect_trees_with(&pids, &dir, || {
                edges
                    .get_or_insert_with(|| {
                        walks.fetch_add(1, Ordering::SeqCst);
                        table()
                    })
                    .clone()
            });
            let Some(found) = found else {
                continue;
            };
            for ((session, slot), detection) in tabs.into_iter().zip(found) {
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
        }
        changed
    }

    /// Whether the last pass could not ask the daemon.
    pub(crate) fn unreachable(&self) -> bool {
        self.unreachable.load(Ordering::SeqCst)
    }

    /// Process walks made so far.
    #[cfg(test)]
    pub(crate) fn walks(&self) -> usize {
        self.walks.load(Ordering::SeqCst)
    }

    /// Tabs registered and not yet forgotten.
    #[cfg(test)]
    pub(crate) fn tab_count(&self) -> usize {
        self.targets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

/// A scanner with its timer. A pass runs at most once in each [`SCAN_INTERVAL`],
/// on the shared timer thread, and `on_change` is called for each tab that
/// changed.
pub(crate) struct ScanLoop {
    scanner: Arc<Scanner>,
    limiter: wake::Limiter,
}

impl ScanLoop {
    pub(crate) fn start(
        shells: Shells,
        on_change: impl Fn(SessionId) + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        let scanner = Arc::new(Scanner::new(
            shells,
            Arc::new(claude_session::list_pid_ppid),
        ));
        let pass = Arc::clone(&scanner);
        let limiter = wake::Limiter::new(SCAN_INTERVAL, move || {
            for session in pass.scan() {
                on_change(session);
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

    fn slot(value: Option<ClaudeSessionInfo>) -> Slot {
        Arc::new(Mutex::new(value))
    }

    fn value(slot: &Slot) -> Option<ClaudeSessionInfo> {
        slot.lock().unwrap().clone()
    }

    /// A daemon that answers with these shell pids.
    fn daemon(pids: &[(SessionId, u32)]) -> Shells {
        let pids: HashMap<SessionId, u32> = pids.iter().copied().collect();
        Arc::new(move || Some(pids.clone()))
    }

    /// A daemon that cannot be asked.
    fn lost_daemon() -> Shells {
        Arc::new(|| None)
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

    fn scanner_for(dir: &std::path::Path, shells: Shells) -> Scanner {
        let scanner = Scanner::new(shells, three_trees());
        scanner.set_dir(dir.to_path_buf());
        scanner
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
        let scanner = scanner_for(&dir, daemon(&[(1, 100), (2, 200), (3, 300)]));
        let (a, b, c) = (slot(None), slot(None), slot(None));
        scanner.register(1, Arc::clone(&a));
        scanner.register(2, Arc::clone(&b));
        scanner.register(3, Arc::clone(&c));

        assert_eq!(scanner.scan(), vec![1, 2]);
        assert_eq!(value(&a), Some(info("sess-a", Some("alpha"))));
        assert_eq!(value(&b), Some(info("sess-b", None)));
        assert_eq!(value(&c), None);
        assert_eq!(scanner.walks(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_pass_asks_the_daemon_once_for_every_tab() {
        let dir = scratch("one-query");
        fs::write(dir.join("101.json"), br#"{"sessionId":"sess-a"}"#).unwrap();
        let asked = Arc::new(AtomicUsize::new(0));
        let shells: Shells = {
            let asked = Arc::clone(&asked);
            let pids = daemon(&[(1, 100), (2, 200), (3, 300)]);
            Arc::new(move || {
                asked.fetch_add(1, Ordering::SeqCst);
                pids()
            })
        };
        let scanner = scanner_for(&dir, shells);
        // The window holds these slots, as it holds the tabs.
        let held: Vec<Slot> = (1..=3)
            .map(|id| {
                let s = slot(None);
                scanner.register(id, Arc::clone(&s));
                s
            })
            .collect();

        scanner.scan();
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        drop(held);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_pass_without_session_files_walks_nothing() {
        let dir = scratch("no-files");
        let scanner = scanner_for(&dir, daemon(&[(1, 100)]));
        let a = slot(None);
        scanner.register(1, Arc::clone(&a));

        assert!(scanner.scan().is_empty());
        assert_eq!(value(&a), None);
        assert_eq!(scanner.walks(), 0);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_detection_failure_keeps_the_known_id() {
        let dir = scratch("failure");
        fs::write(dir.join("101.json"), br#"{"sessionId":"sess-a"}"#).unwrap();
        let scanner = scanner_for(&dir, daemon(&[(1, 100)]));
        let a = slot(None);
        scanner.register(1, Arc::clone(&a));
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
        let scanner = scanner_for(&dir, daemon(&[(1, 100)]));
        let a = slot(None);
        scanner.register(1, Arc::clone(&a));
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
        let scanner = scanner_for(&dir, daemon(&[(1, 100)]));
        let a = slot(None);
        scanner.register(1, Arc::clone(&a));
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
    fn a_lost_daemon_changes_nothing_and_is_reported() {
        let dir = scratch("lost-daemon");
        fs::write(dir.join("101.json"), br#"{"sessionId":"sess-a"}"#).unwrap();
        let a = slot(None);
        let known = scanner_for(&dir, daemon(&[(1, 100)]));
        known.register(1, Arc::clone(&a));
        assert_eq!(known.scan(), vec![1]);
        assert!(!known.unreachable());

        // The daemon stops, and Claude's file goes with its shell.
        let lost = scanner_for(&dir, lost_daemon());
        lost.register(1, Arc::clone(&a));
        fs::remove_file(dir.join("101.json")).unwrap();
        assert!(lost.scan().is_empty());
        assert!(lost.unreachable());
        assert_eq!(value(&a), Some(info("sess-a", None)));
        assert_eq!(lost.walks(), 0);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_tab_whose_live_view_is_gone_is_forgotten() {
        let dir = scratch("forgotten");
        let scanner = scanner_for(&dir, daemon(&[(1, 100)]));
        // Only the scanner holds this slot, as after the window dropped the tab.
        scanner.register(1, slot(None));
        assert_eq!(scanner.tab_count(), 1);

        assert!(scanner.scan().is_empty());
        assert_eq!(scanner.tab_count(), 0);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_burst_of_requests_is_one_pass_and_a_later_change_is_caught() {
        // This process is the shell: the real process table has it as a root.
        let me = std::process::id();
        let dir = scratch("burst");
        let (tx, rx) = std::sync::mpsc::channel::<SessionId>();
        let lp = ScanLoop::start(daemon(&[(1, me)]), move |id| {
            let _ = tx.send(id);
        })
        .unwrap();
        let a = slot(None);
        lp.scanner().register(1, Arc::clone(&a));
        lp.scanner().set_dir(dir.clone());
        for _ in 0..5 {
            lp.request();
        }
        // The change comes after the requests, with no request of its own.
        fs::write(dir.join(format!("{me}.json")), br#"{"sessionId":"sess-a"}"#).unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(3)),
            Ok(1),
            "the trailing pass did not run"
        );
        assert_eq!(value(&a), Some(info("sess-a", None)));
        fs::remove_dir_all(&dir).unwrap();
    }
}
