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

    /// A pass that the timer asks for, with no event behind it.
    #[cfg(test)]
    pub(crate) fn periodic(&self) -> Vec<SessionId> {
        Vec::new()
    }

    /// Whether nothing is known yet of the Claude of this tab.
    #[cfg(test)]
    pub(crate) fn unknown(&self, _session: SessionId) -> bool {
        false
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

/// Saves the Claude ids of these daemon sessions into the workspaces `file`.
#[cfg(test)]
fn save_ids(
    _status: &crate::daemon::DaemonStatus,
    _file: &std::path::Path,
    _default_dir: &std::path::Path,
    _table: Table,
) -> Result<Vec<String>, String> {
    Err("not there yet".into())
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

    /// As [`Self::start`], with its own time between the periodic passes.
    #[cfg(test)]
    fn start_every(
        _period: Duration,
        shells: Shells,
        on_change: impl Fn(SessionId) + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        Self::start(shells, on_change)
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

    #[test]
    fn a_session_file_that_no_output_follows_is_still_found() {
        // A tab that is not shown wakes the window once, and then no more.
        let me = std::process::id();
        let dir = scratch("periodic");
        let (tx, rx) = std::sync::mpsc::channel::<SessionId>();
        let lp = ScanLoop::start_every(Duration::from_millis(100), daemon(&[(1, me)]), move |id| {
            let _ = tx.send(id);
        })
        .unwrap();
        lp.scanner().set_dir(dir.clone());
        let a = slot(None);
        lp.scanner().register(1, Arc::clone(&a));
        // No request at all.
        fs::write(dir.join(format!("{me}.json")), br#"{"sessionId":"sess-a"}"#).unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(1));
        assert_eq!(value(&a), Some(info("sess-a", None)));
        // Nothing changes, so the window is not woken again.
        assert!(rx.recv_timeout(Duration::from_millis(500)).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_periodic_pass_walks_only_when_the_session_files_or_tabs_changed() {
        let dir = scratch("stable");
        fs::write(dir.join("101.json"), br#"{"sessionId":"sess-a"}"#).unwrap();
        let scanner = scanner_for(&dir, daemon(&[(1, 100), (2, 200)]));
        let a = slot(None);
        scanner.register(1, Arc::clone(&a));
        assert_eq!(scanner.periodic(), vec![1]);
        for _ in 0..5 {
            assert!(scanner.periodic().is_empty());
        }
        assert_eq!(scanner.walks(), 1, "stable tabs cost no walk");

        // `/clear` in the same Claude: the file has another id.
        fs::write(dir.join("101.json"), br#"{"sessionId":"sess-after-clear"}"#).unwrap();
        assert_eq!(scanner.periodic(), vec![1]);
        let b = slot(None);
        fs::write(dir.join("201.json"), br#"{"sessionId":"sess-b"}"#).unwrap();
        scanner.register(2, Arc::clone(&b));
        assert_eq!(scanner.periodic(), vec![2]);
        assert_eq!(scanner.walks(), 3);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_tab_is_unknown_until_a_pass_could_say_what_runs_in_it() {
        let dir = scratch("unknown");
        fs::write(dir.join("101.json"), b"{\"sessionId\":").unwrap();
        let scanner = scanner_for(&dir, daemon(&[(1, 100), (2, 200)]));
        let (a, b) = (slot(None), slot(None));
        scanner.register(1, Arc::clone(&a));
        scanner.register(2, Arc::clone(&b));
        assert!(scanner.unknown(1) && scanner.unknown(2));
        scanner.scan();
        assert!(scanner.unknown(1), "a half written file says nothing");
        assert!(!scanner.unknown(2));
        fs::write(dir.join("101.json"), br#"{"sessionId":"sess-a"}"#).unwrap();
        scanner.scan();
        assert!(!scanner.unknown(1));
        fs::remove_dir_all(&dir).unwrap();
    }

    mod save {
        use super::*;
        use crate::daemon::DaemonStatus;
        use serde_json::{json, Value};
        use std::path::Path;

        /// A session as protocol 1 reports it: no tab id and no binding.
        fn session(id: u64, pid: u32, folder: &str) -> Value {
            json!({ "id": id, "workspace": "home", "folder": folder, "branch": null,
                    "fallback": null, "pid": pid, "exit": null, "status": null,
                    "user_input_seq": 0 })
        }

        fn status(sessions: Vec<Value>, layout: Option<Value>) -> DaemonStatus {
            serde_json::from_value(json!({ "protocol_version": 1, "daemon_pid": 1,
                "uptime_secs": 1, "sessions": sessions, "layout": layout }))
            .unwrap()
        }

        fn layout(tabs: &[(&str, u64)]) -> Value {
            let tabs: Vec<_> = tabs
                .iter()
                .map(|(folder, live)| json!({ "folder": folder, "live": live }))
                .collect();
            json!({ "selected": 0, "workspaces": [
                { "name": "home", "folder": null, "selected": 0, "tabs": tabs }] })
        }

        fn write(dir: &Path, tabs: Value) -> std::path::PathBuf {
            let file = dir.join("workspaces.json");
            let saved = json!({ "version": 1, "selected": 0, "kept": { "as": "it was" },
                "workspaces": [{ "name": "home", "folder": null, "selected": 0, "tabs": tabs }] });
            fs::write(&file, saved.to_string()).unwrap();
            file
        }

        fn tabs(file: &Path) -> Value {
            let saved: Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
            assert_eq!(saved["kept"], json!({ "as": "it was" }));
            saved["workspaces"][0]["tabs"].clone()
        }

        fn claude(dir: &Path, pid: u32, id: &str) {
            fs::write(
                dir.join(format!("{pid}.json")),
                json!({ "sessionId": id }).to_string(),
            )
            .unwrap();
        }

        #[test]
        fn two_tabs_of_one_folder_get_their_own_ids_by_the_layout() {
            let dir = scratch("save-layout");
            claude(&dir, 101, "sess-a");
            claude(&dir, 201, "sess-b");
            let file = write(
                &dir,
                json!([{ "folder": "/p", "pinned": true },
                       { "folder": "/p", "claude_session_id": "sess-old" }]),
            );
            // The daemon lists them in the other order.
            let status = status(
                vec![session(2, 200, "/p"), session(1, 100, "/p")],
                Some(layout(&[("/p", 1), ("/p", 2)])),
            );
            assert_eq!(
                save_ids(&status, &file, &dir, three_trees()),
                Ok(Vec::new())
            );
            assert_eq!(
                tabs(&file),
                json!([{ "folder": "/p", "pinned": true, "claude_session_id": "sess-a" },
                       { "folder": "/p", "claude_session_id": "sess-b" }])
            );
            fs::remove_dir_all(&dir).unwrap();
        }

        #[test]
        fn a_tab_that_cannot_be_told_apart_is_reported_and_not_guessed() {
            let dir = scratch("save-guess");
            claude(&dir, 101, "sess-a");
            claude(&dir, 201, "sess-b");
            claude(&dir, 301, "sess-c");
            let before = json!([{ "folder": "/p" }, { "folder": "/p" }, { "folder": "/q" }]);
            let file = write(&dir, before);
            let status = status(
                vec![
                    session(1, 100, "/p"),
                    session(2, 200, "/p"),
                    session(3, 300, "/q"),
                ],
                None,
            );
            let missing = save_ids(&status, &file, &dir, three_trees()).unwrap();
            assert_eq!(missing, ["p", "p"]);
            // The only tab of its folder is certain.
            assert_eq!(
                tabs(&file),
                json!([{ "folder": "/p" }, { "folder": "/p" },
                       { "folder": "/q", "claude_session_id": "sess-c" }])
            );
            fs::remove_dir_all(&dir).unwrap();
        }

        #[test]
        fn what_cannot_be_read_keeps_the_saved_id_and_a_claude_without_one_is_named() {
            let dir = scratch("save-unreadable");
            fs::write(dir.join("101.json"), b"{").unwrap();
            fs::write(dir.join("201.json"), b"{").unwrap();
            let file = write(
                &dir,
                json!([{ "folder": "/p", "claude_session_id": "sess-kept" },
                       { "folder": "/q", "session_name": "fix it" },
                       { "folder": "/r", "claude_session_id": "sess-ended" }]),
            );
            let mut third = session(3, 300, "/r");
            third["status"] = Value::Null;
            let status = status(
                vec![session(1, 100, "/p"), session(2, 200, "/q"), third],
                None,
            );
            let missing = save_ids(&status, &file, &dir, three_trees()).unwrap();
            assert_eq!(missing, ["fix it"]);
            assert_eq!(tabs(&file)[0]["claude_session_id"], "sess-kept");
            // Only ids are added or changed; none is taken away.
            assert_eq!(tabs(&file)[2]["claude_session_id"], "sess-ended");
            fs::remove_dir_all(&dir).unwrap();
        }

        #[test]
        fn a_file_that_cannot_be_read_is_an_error_and_not_all_saved() {
            let dir = scratch("save-no-file");
            let status = status(vec![session(1, 100, "/p")], None);
            assert!(
                save_ids(&status, &dir.join("none.json"), &dir, three_trees())
                    .is_err_and(|why| why.contains("none.json"))
            );
            fs::remove_dir_all(&dir).unwrap();
        }
    }
}
