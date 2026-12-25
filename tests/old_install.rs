//! The old installation is found, its tabs are matched and the processes of the
//! stop are listed (docs/rename.md, 4.2). Every test has its own folders,
//! sockets and process table: nothing of the Mac's installation is looked at.

#[path = "support/home.rs"]
mod home;

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use rusterm::daemon::DaemonStatus;
use rusterm::names;
use rusterm::old_install::*;
use rusterm::SessionId;
use serde_json::{json, Value};

const WAIT: Duration = Duration::from_millis(500);
const DAEMON_PID: u32 = 500;

fn own_uid() -> u32 {
    // SAFETY: `geteuid` has no preconditions.
    unsafe { libc::geteuid() }
}

/// A folder of one test. It is short, for the socket paths.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = PathBuf::from(format!("/tmp/oldi-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join("home")).unwrap();
        fs::create_dir_all(path.join("s")).unwrap();
        Self(path)
    }

    fn old(&self) -> Old {
        self.old_for(own_uid())
    }

    fn old_for(&self, uid: u32) -> Old {
        Old::new(
            &names::NEW,
            &names::OLD,
            false,
            &self.0.join("home"),
            &self.0.join("s"),
            uid,
        )
        .expect("the names differ")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write(path: &Path, bytes: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

/// A process table made by a test.
#[derive(Default)]
struct Table {
    processes: Vec<Process>,
    args: HashMap<u32, Vec<String>>,
    programs: HashMap<u32, PathBuf>,
    unreadable: bool,
    asked: Cell<usize>,
}

impl Table {
    /// A process of this user that leads its own group and session.
    fn add(&mut self, pid: u32, ppid: u32, args: &[&str]) -> &mut Process {
        self.args
            .insert(pid, args.iter().map(|a| (*a).to_owned()).collect());
        let program = args.first().copied().unwrap_or("x");
        self.programs.insert(pid, PathBuf::from(program));
        self.processes.push(Process {
            pid,
            ppid,
            pgid: pid,
            sid: pid,
            uid: own_uid(),
            foreground: 0,
            started_us: 1_000_000 + u64::from(pid),
            name: Path::new(program)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
        });
        self.processes.last_mut().unwrap()
    }

    fn of(&mut self, pid: u32) -> &mut Process {
        self.processes.iter_mut().find(|p| p.pid == pid).unwrap()
    }
}

impl Processes for Table {
    fn list(&self) -> Option<Vec<Process>> {
        self.asked.set(self.asked.get() + 1);
        (!self.unreadable).then(|| self.processes.clone())
    }
    fn args(&self, pid: u32) -> Option<Vec<String>> {
        self.args.get(&pid).cloned()
    }
    fn program(&self, pid: u32) -> Option<PathBuf> {
        self.programs.get(&pid).cloned()
    }
}

/// Answers each request with `reply`, or with nothing.
fn listen(socket: &Path, reply: Option<Value>) {
    let listener = UnixListener::bind(socket).unwrap();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            if let Some(reply) = &reply {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                let mut line = String::new();
                let _ = BufReader::new(&stream).read_line(&mut line);
                // Only a question for the status is answered.
                if line.contains(r#""op":"status""#) {
                    let _ = writeln!(stream, "{reply}");
                }
            }
            held.push(stream);
        }
    });
}

/// A session of a hangard 0.3.0: no `tab_id` and no `binding`.
fn session(id: u64, workspace: &str, folder: &str) -> Value {
    json!({
        "id": id, "workspace": workspace, "folder": folder, "branch": null,
        "fallback": null, "pid": 1000 + id, "exit": null, "status": null,
        "user_input_seq": 0
    })
}

/// The layout of one workspace: each slot is a folder and its session.
fn laid(name: &str, slots: &[(&str, Option<u64>)]) -> Value {
    let tabs: Vec<Value> = slots
        .iter()
        .map(|(folder, live)| json!({ "folder": folder, "live": live }))
        .collect();
    json!({ "name": name, "folder": null, "selected": 0, "tabs": tabs })
}

fn status_json(pid: u32, sessions: Vec<Value>, workspaces: Vec<Value>) -> Value {
    json!({
        "kind": "status", "protocol_version": 1, "daemon_pid": pid,
        "uptime_secs": 1, "sessions": sessions,
        "layout": { "selected": 0, "workspaces": workspaces }
    })
}

fn status(sessions: Vec<Value>, workspaces: Vec<Value>) -> DaemonStatus {
    serde_json::from_value(status_json(DAEMON_PID, sessions, workspaces)).unwrap()
}

/// A workspace of the file: each tab is its folder. Tab `n` of workspace `w`
/// gets the id `w-n` and the conversation `conv-w-n`.
fn saved_workspace(name: &str, folders: &[&str]) -> Value {
    let tabs: Vec<Value> = folders
        .iter()
        .enumerate()
        .map(|(n, folder)| {
            json!({
                "tab_id": format!("{name}-{n}"), "folder": folder,
                "claude_session_id": format!("conv-{name}-{n}")
            })
        })
        .collect();
    json!({ "name": name, "folder": null, "selected": 0, "tabs": tabs })
}

fn document(workspaces: Vec<Value>) -> Value {
    json!({ "version": 1, "selected": 0, "workspaces": workspaces })
}

fn tab(workspace: usize, tab: usize) -> TabRef {
    TabRef {
        desk: 0,
        workspace,
        tab,
    }
}

fn pairs(matching: &Matching) -> BTreeSet<(usize, usize, SessionId)> {
    matching
        .matched
        .iter()
        .map(|m| (m.tab.workspace, m.tab.tab, m.session))
        .collect()
}

/// Every tab of the file is matched or unmatched, once, and no session is used
/// twice or forgotten.
fn assert_nothing_lost(matching: &Matching, document: &Value, status: &DaemonStatus) {
    let mut tabs: Vec<TabRef> = matching.matched.iter().map(|m| m.tab).collect();
    tabs.extend(&matching.unmatched_tabs);
    tabs.sort();
    let desks =
        std::iter::once(document).chain(document["inactive"].as_array().into_iter().flatten());
    let mut all = Vec::new();
    for (desk, value) in desks.enumerate() {
        for (workspace, value) in value["workspaces"].as_array().unwrap().iter().enumerate() {
            for tab in 0..value["tabs"].as_array().unwrap().len() {
                all.push(TabRef {
                    desk,
                    workspace,
                    tab,
                });
            }
        }
    }
    assert_eq!(tabs, all, "each tab of the file once");
    let mut used: Vec<SessionId> = matching.matched.iter().map(|m| m.session).collect();
    used.extend(matching.new_tabs.iter().map(|a| a.session));
    used.sort_unstable();
    let count = used.len();
    used.dedup();
    assert_eq!(used.len(), count, "no session twice");
    for session in status.sessions.iter().filter(|s| s.exit.is_none()) {
        assert!(used.contains(&session.id), "session {} is lost", session.id);
    }
}

// --- the names and the places -----------------------------------------------

#[test]
fn with_old_values_nothing_is_found() {
    let scratch = Scratch::new();
    for preview in [false, true] {
        assert_eq!(
            Old::new(
                &names::OLD,
                &names::OLD,
                preview,
                &scratch.0.join("home"),
                &scratch.0.join("s"),
                own_uid()
            ),
            None,
            "a build with the old names is not its own old installation"
        );
    }
}

#[test]
fn the_places_of_a_0_6_2_installation() {
    let home = Path::new("/h");
    let old = Old::new(&names::NEW, &names::OLD, false, home, Path::new("/t"), 501).unwrap();
    assert_eq!(old.program, "hangar");
    assert_eq!(
        old.file,
        home.join("Library/Application Support/hangar/workspaces.json")
    );
    assert_eq!(old.daemon_socket, Path::new("/t/hangar-pty-501.sock"));
    assert_eq!(old.control_socket, Path::new("/t/hangar-ctl-501.sock"));
    assert!(old.claude_folders.contains(&home.join(".claude")));

    let preview = Old::new(&names::NEW, &names::OLD, true, home, Path::new("/t"), 501).unwrap();
    assert_eq!(preview.program, "hangar-preview");
    assert_eq!(
        preview.file,
        home.join("Library/Application Support/hangar-preview/workspaces.json")
    );
    assert_eq!(
        preview.daemon_socket,
        Path::new("/t/hangar-preview-pty-501.sock")
    );
}

#[test]
fn the_folders_of_old_and_new_profiles_are_claude_folders() {
    let scratch = Scratch::new();
    let home = scratch.0.join("home");
    for folder in [".hangar/profiles/aa/claude", ".rusterm/profiles/bb/claude"] {
        fs::create_dir_all(home.join(folder)).unwrap();
    }
    let folders = scratch.old().claude_folders;
    assert!(folders.contains(&home.join(".hangar/profiles/aa/claude")));
    assert!(folders.contains(&home.join(".rusterm/profiles/bb/claude")));
}

// --- the file -----------------------------------------------------------------

fn file_of(bytes: Option<&[u8]>) -> OldFile {
    let scratch = Scratch::new();
    let old = scratch.old();
    if let Some(bytes) = bytes {
        write(&old.file, bytes);
    }
    let found = find(&old, &Table::default(), WAIT);
    if let Some(bytes) = bytes {
        assert_eq!(fs::read(&old.file).unwrap(), bytes, "it is not changed");
        let beside = fs::read_dir(old.file.parent().unwrap()).unwrap().count();
        assert_eq!(beside, 1, "nothing is made beside it");
    } else {
        assert!(!old.file.parent().unwrap().exists(), "no folder is made");
    }
    found.file
}

#[test]
fn a_file_of_version_1_and_2_is_read() {
    for version in [1, 2] {
        let mut document = document(vec![saved_workspace("home", &["/a"])]);
        document["version"] = json!(version);
        let bytes = document.to_string().into_bytes();
        let OldFile::Readable {
            version: read,
            bytes: kept,
            document: parsed,
        } = file_of(Some(&bytes))
        else {
            panic!("version {version} is readable");
        };
        assert_eq!((read, kept, parsed), (version, bytes, document));
    }
}

#[test]
fn a_damaged_missing_or_newer_file_is_said_and_left_alone() {
    assert_eq!(file_of(None), OldFile::Missing);
    assert_eq!(file_of(Some(b"{\"version\":1,")), OldFile::Damaged);
    assert_eq!(file_of(Some(b"{\"version\":2}")), OldFile::Damaged);
    assert_eq!(file_of(Some(b"{\"version\":9}")), OldFile::Newer(9));
}

#[test]
fn a_file_that_cannot_be_read_is_not_missing() {
    let scratch = Scratch::new();
    let old = scratch.old();
    fs::create_dir_all(&old.file).unwrap();
    let found = find(&old, &Table::default(), WAIT);
    assert!(matches!(found.file, OldFile::Unreadable(_)));
    assert!(found.anything());
}

#[test]
fn nothing_there_is_nothing_found() {
    let scratch = Scratch::new();
    let found = find(&scratch.old(), &Table::default(), WAIT);
    assert_eq!(found.file, OldFile::Missing);
    assert_eq!(found.daemon, Daemon::Absent);
    assert_eq!(found.control, Control::Absent);
    assert_eq!(found.processes, Some(Vec::new()));
    assert!(!found.anything() && !found.window_may_run() && !found.cannot_reach_daemon());
}

// --- the sockets --------------------------------------------------------------

#[test]
fn a_daemon_that_answers_gives_its_status_and_process() {
    let scratch = Scratch::new();
    let old = scratch.old();
    let me = std::process::id();
    listen(
        &old.daemon_socket,
        Some(status_json(
            me,
            vec![session(1, "home", "/a")],
            vec![laid("home", &[("/a", Some(1))])],
        )),
    );
    let found = find(&old, &Table::default(), Duration::from_secs(5));
    let Daemon::Answers { pid, status } = &found.daemon else {
        panic!("{:?}", found.daemon);
    };
    assert_eq!(*pid, me);
    assert_eq!(status.sessions.len(), 1);
    assert!(found.anything() && !found.cannot_reach_daemon());
}

#[test]
fn an_answer_is_kept_when_the_daemon_closes_at_once() {
    let scratch = Scratch::new();
    let old = scratch.old();
    let pid = std::process::id();
    // Longer than the buffers, so that the end is closed while it is read.
    let folder = format!("/{}", "x".repeat(1 << 20));
    let reply = status_json(pid, vec![session(1, "w", &folder)], vec![]);
    let listener = UnixListener::bind(&old.daemon_socket).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
            let mut line = String::new();
            let _ = BufReader::new(&stream).read_line(&mut line);
            let _ = writeln!(stream, "{reply}");
        }
    });
    for _ in 0..20 {
        let found = find(&old, &Table::default(), Duration::from_secs(10));
        assert!(
            matches!(found.daemon, Daemon::Answers { .. }),
            "{:?}",
            match found.daemon {
                Daemon::Silent(why) => why,
                _ => "other".to_owned(),
            }
        );
    }
}

#[test]
fn a_daemon_that_names_another_process_is_not_believed() {
    let scratch = Scratch::new();
    let old = scratch.old();
    listen(&old.daemon_socket, Some(status_json(1, vec![], vec![])));
    let found = find(&old, &Table::default(), Duration::from_secs(5));
    assert!(
        matches!(found.daemon, Daemon::Silent(_)),
        "{:?}",
        found.daemon
    );
}

#[test]
fn a_silent_socket_is_said_after_the_wait() {
    let scratch = Scratch::new();
    let old = scratch.old();
    listen(&old.daemon_socket, None);
    let start = std::time::Instant::now();
    let found = find(&old, &Table::default(), WAIT);
    assert!(
        matches!(found.daemon, Daemon::Silent(_)),
        "{:?}",
        found.daemon
    );
    assert!(start.elapsed() < Duration::from_secs(10));
    assert!(found.cannot_reach_daemon() && found.anything());
}

#[test]
fn a_socket_without_a_listener_is_dead() {
    let scratch = Scratch::new();
    let old = scratch.old();
    drop(UnixListener::bind(&old.daemon_socket).unwrap());
    drop(UnixListener::bind(&old.control_socket).unwrap());
    let found = find(&old, &Table::default(), WAIT);
    assert_eq!(found.daemon, Daemon::Dead);
    assert_eq!(found.control, Control::Dead);
    assert!(!found.cannot_reach_daemon() && !found.window_may_run());
    assert!(old.daemon_socket.exists(), "a dead socket is not removed");
}

#[test]
fn a_socket_of_another_user_is_not_used() {
    let scratch = Scratch::new();
    let old = scratch.old_for(own_uid() + 1);
    // The paths carry the other id, the files are of this user.
    listen(&old.daemon_socket, Some(status_json(1, vec![], vec![])));
    listen(&old.control_socket, None);
    let found = find(&old, &Table::default(), WAIT);
    assert!(
        matches!(found.daemon, Daemon::NotOurs(_)),
        "{:?}",
        found.daemon
    );
    assert!(matches!(found.control, Control::NotOurs(_)));
    assert!(found.anything());
}

#[test]
fn a_control_socket_that_listens_is_a_window() {
    let scratch = Scratch::new();
    let old = scratch.old();
    listen(&old.control_socket, None);
    let found = find(&old, &Table::default(), WAIT);
    assert_eq!(found.control, Control::Listens);
    assert!(found.window_may_run());
}

// --- the processes ------------------------------------------------------------

fn roles(table: &Table) -> Vec<(u32, Role)> {
    let scratch = Scratch::new();
    let found = find(&scratch.old(), table, WAIT);
    found
        .processes
        .unwrap()
        .into_iter()
        .map(|p| (p.pid, p.role))
        .collect()
}

#[test]
fn a_hangar_outside_an_app_counts_as_a_window() {
    let mut table = Table::default();
    table.add(10, 1, &["/src/hangar/target/release/hangar"]);
    table.add(
        11,
        1,
        &["/Users/x/Applications/Hangar.app/Contents/MacOS/hangar"],
    );
    assert_eq!(roles(&table), [(10, Role::Window), (11, Role::Window)]);
}

#[test]
fn the_first_argument_says_what_a_process_is() {
    let mut table = Table::default();
    table.add(10, 1, &["/x/hangar", "--restart", "123"]);
    table.add(11, 1, &["/x/hangar", "daemon", "serve", "--socket", "/s"]);
    table.add(12, 1, &["/x/hangar", "mcp"]);
    table.add(13, 1, &["/x/hangar", "tab", "list"]);
    table.add(14, 1, &["/x/hangar", "daemon", "status"]);
    table.add(15, 1, &["/x/hangar", "msg", "daemon", "serve"]);
    assert_eq!(
        roles(&table),
        [
            (10, Role::Window),
            (11, Role::Daemon),
            (12, Role::Command),
            (13, Role::Command),
            (14, Role::Command),
            (15, Role::Command),
        ]
    );
}

/// Up to 0.6.2 every argument that is not one of its commands opened a window.
#[test]
fn only_a_command_of_the_old_version_is_no_window() {
    let window: &[&[&str]] = &[
        &["--list"],
        &["--sample"],
        &["--smoke"],
        &["-psn_0_1"],
        &["-NSDocumentRevisionsDebugMode", "YES"],
        &["--restart"],
        &["restart"],
        &["serve"],
    ];
    let command: &[&[&str]] = &[
        &["mcp"],
        &["tab", "list"],
        &["ws", "list"],
        &["workspace", "list"],
        &["msg", "a"],
        &["config"],
        &["tty", "--", "true"],
        &["help"],
        &["--help"],
        &["-h"],
        &["version"],
        &["--version"],
        &["-V"],
        &["daemon", "status"],
        &["daemon", "stop"],
        &["daemon"],
    ];
    for (list, role) in [(window, Role::Window), (command, Role::Command)] {
        for args in list {
            let mut table = Table::default();
            let mut all = vec!["/x/hangar"];
            all.extend_from_slice(args);
            table.add(20, 1, &all);
            assert_eq!(roles(&table), [(20, role)], "{args:?}");
        }
    }
}

#[test]
fn hangar_mcp_is_no_window() {
    let scratch = Scratch::new();
    let mut table = Table::default();
    table.add(12, 1, &["/x/hangar", "mcp"]);
    let found = find(&scratch.old(), &table, WAIT);
    assert!(!found.window_may_run() && !found.cannot_reach_daemon());
}

#[test]
fn a_process_whose_arguments_cannot_be_read_counts_as_a_window() {
    let scratch = Scratch::new();
    let mut table = Table::default();
    table.add(10, 1, &["/x/hangar", "mcp"]);
    table.args.clear();
    let found = find(&scratch.old(), &table, WAIT);
    assert_eq!(found.processes.as_ref().unwrap()[0].role, Role::Unknown);
    assert!(found.window_may_run());
}

#[test]
fn only_the_old_program_of_this_user_and_channel_counts() {
    let mut table = Table::default();
    table.add(10, 1, &["/x/hangar-preview"]);
    table.add(11, 1, &["/x/rusterm"]);
    table.add(12, 1, &["/x/hangar-hive"]);
    table.add(13, 1, &["/x/hangar"]).uid = own_uid() + 1;
    // Its program file cannot be read, for example after the app was replaced:
    // the short name of the system counts then.
    table.add(14, 1, &["/x/hangar"]);
    table.programs.remove(&14);
    assert_eq!(roles(&table), [(14, Role::Window)]);
}

#[test]
fn a_window_without_a_control_socket_is_found() {
    let scratch = Scratch::new();
    let mut table = Table::default();
    table.add(10, 1, &["/x/hangar"]);
    let found = find(&scratch.old(), &table, WAIT);
    assert_eq!(found.control, Control::Absent);
    assert!(found.window_may_run() && found.anything());
}

#[test]
fn a_deleted_socket_with_a_living_hangard_cannot_be_reached() {
    let scratch = Scratch::new();
    let mut table = Table::default();
    table.add(11, 1, &["/x/hangar", "daemon", "serve"]);
    let found = find(&scratch.old(), &table, WAIT);
    assert_eq!(found.daemon, Daemon::Absent);
    assert!(found.cannot_reach_daemon(), "never: no tabs are running");
    assert!(found.anything() && !found.window_may_run());
}

#[test]
fn a_second_hangard_beside_the_one_that_answers_cannot_be_reached() {
    let scratch = Scratch::new();
    let old = scratch.old();
    let me = std::process::id();
    listen(&old.daemon_socket, Some(status_json(me, vec![], vec![])));
    let mut table = Table::default();
    table.add(me, 1, &["/x/hangar", "daemon", "serve"]);
    assert!(!find(&old, &table, Duration::from_secs(5)).cannot_reach_daemon());
    // Started with its own socket, which this build does not know.
    table.add(me + 1, 1, &["/x/hangar", "daemon", "serve"]);
    assert!(find(&old, &table, Duration::from_secs(5)).cannot_reach_daemon());
}

#[test]
fn an_unreadable_process_table_rules_out_nothing() {
    let scratch = Scratch::new();
    let table = Table {
        unreadable: true,
        ..Table::default()
    };
    let found = find(&scratch.old(), &table, WAIT);
    assert_eq!(found.processes, None);
    assert!(found.window_may_run());
}

// --- the matching -------------------------------------------------------------

#[test]
fn a_hangard_0_3_0_without_tab_ids_matches_by_place() {
    let file = document(vec![
        saved_workspace("home", &["/a", "/b", "/a"]),
        saved_workspace("atlas", &["/c"]),
    ]);
    let status = status(
        vec![
            session(1, "home", "/a"),
            session(2, "home", "/b"),
            session(3, "home", "/a"),
            session(4, "atlas", "/c"),
        ],
        vec![
            laid("home", &[("/a", Some(1)), ("/b", Some(2)), ("/a", Some(3))]),
            laid("atlas", &[("/c", Some(4))]),
        ],
    );
    let matching = match_tabs(&file, &status);
    assert_eq!(
        pairs(&matching),
        [(0, 0, 1), (0, 1, 2), (0, 2, 3), (1, 0, 4)].into()
    );
    assert!(matching.matched.iter().all(|m| m.by == By::Place));
    assert!(matching.unmatched_tabs.is_empty() && matching.new_tabs.is_empty());
}

#[test]
fn a_cd_in_a_shell_does_not_break_the_place() {
    // The layout has the folder that the window wrote; only the live shell is
    // somewhere else now.
    let file = document(vec![saved_workspace("home", &["/a", "/b"])]);
    let status = status(
        vec![session(1, "home", "/elsewhere"), session(2, "home", "/a")],
        vec![laid("home", &[("/a", Some(1)), ("/b", Some(2))])],
    );
    assert_eq!(
        pairs(&match_tabs(&file, &status)),
        [(0, 0, 1), (0, 1, 2)].into()
    );
}

#[test]
fn a_tab_id_wins_over_the_place() {
    let file = document(vec![saved_workspace("home", &["/a", "/a"])]);
    let mut first = session(1, "home", "/a");
    first["tab_id"] = json!("home-1");
    let mut second = session(2, "home", "/a");
    second["tab_id"] = json!("home-0");
    let status = status(
        vec![first, second],
        vec![laid("home", &[("/a", Some(1)), ("/a", Some(2))])],
    );
    let matching = match_tabs(&file, &status);
    assert_eq!(pairs(&matching), [(0, 1, 1), (0, 0, 2)].into());
    assert!(matching.matched.iter().all(|m| m.by == By::TabId));
}

#[test]
fn a_session_with_an_unknown_tab_id_does_not_take_another_tab_by_place() {
    let file = document(vec![saved_workspace("home", &["/a"])]);
    let mut new = session(1, "home", "/a");
    new["tab_id"] = json!("made-later");
    let status = status(vec![new], vec![laid("home", &[("/a", Some(1))])]);
    let matching = match_tabs(&file, &status);
    assert_eq!(matching.unmatched_tabs, [tab(0, 0)]);
    assert_eq!(matching.new_tabs.len(), 1);
}

#[test]
fn a_tab_id_that_two_tabs_have_matches_neither_by_id() {
    let mut file = document(vec![saved_workspace("home", &["/a", "/b"])]);
    file["workspaces"][0]["tabs"][1]["tab_id"] = json!("home-0");
    let mut one = session(1, "home", "/x");
    one["tab_id"] = json!("home-0");
    let status = status(vec![one], vec![]);
    let matching = match_tabs(&file, &status);
    assert!(matching.matched.is_empty());
    assert_nothing_lost(&matching, &file, &status);
}

#[test]
fn a_different_number_of_tabs_matches_only_single_folders() {
    // The example of 4.2: the counts are equal, one position is not.
    let file = document(vec![saved_workspace("home", &["/a", "/b", "/b", "/c"])]);
    let sessions: Vec<Value> = (1..=4).map(|n| session(n, "home", "/x")).collect();
    let status = status(
        sessions,
        vec![laid(
            "home",
            &[
                ("/a", Some(1)),
                ("/b", Some(2)),
                ("/c", Some(3)),
                ("/d", Some(4)),
            ],
        )],
    );
    let matching = match_tabs(&file, &status);
    assert_eq!(pairs(&matching), [(0, 0, 1), (0, 3, 3)].into());
    assert!(matching.matched.iter().all(|m| m.by == By::Folder));
    assert_eq!(matching.unmatched_tabs, [tab(0, 1), tab(0, 2)]);
    let added: Vec<SessionId> = matching.new_tabs.iter().map(|a| a.session).collect();
    assert_eq!(added, [2, 4]);
    assert_nothing_lost(&matching, &file, &status);
}

#[test]
fn a_tab_more_and_a_tab_less() {
    for (saved, slots, expected, unmatched, added) in [
        // The file has a tab more.
        (
            vec!["/a", "/b", "/c"],
            vec![("/a", Some(1)), ("/c", Some(2))],
            vec![(0, 0, 1), (0, 2, 2)],
            1,
            0,
        ),
        // The layout has a tab more.
        (
            vec!["/a", "/c"],
            vec![("/a", Some(1)), ("/b", Some(2)), ("/c", Some(3))],
            vec![(0, 0, 1), (0, 1, 3)],
            0,
            1,
        ),
    ] {
        let file = document(vec![saved_workspace("home", &saved)]);
        let sessions = slots
            .iter()
            .filter_map(|(folder, live)| Some(session((*live)?, "home", folder)))
            .collect();
        let status = status(sessions, vec![laid("home", &slots)]);
        let matching = match_tabs(&file, &status);
        assert_eq!(pairs(&matching), expected.into_iter().collect());
        assert_eq!(matching.unmatched_tabs.len(), unmatched);
        assert_eq!(matching.new_tabs.len(), added);
        assert_nothing_lost(&matching, &file, &status);
    }
}

#[test]
fn two_tabs_in_one_folder_and_a_tab_less_are_not_guessed() {
    let file = document(vec![saved_workspace("home", &["/a", "/a", "/b"])]);
    let status = status(
        vec![session(1, "home", "/a"), session(2, "home", "/b")],
        vec![laid("home", &[("/a", Some(1)), ("/b", Some(2))])],
    );
    let matching = match_tabs(&file, &status);
    assert_eq!(pairs(&matching), [(0, 2, 2)].into());
    assert_nothing_lost(&matching, &file, &status);
}

#[test]
fn an_older_layout_with_two_tabs_in_one_folder_loses_no_tab_and_no_id() {
    // The two tabs were swapped in the file after the layout was sent. This
    // cannot be seen; every tab and every session is still there.
    let mut file = document(vec![saved_workspace("home", &["/a", "/a"])]);
    let tabs = file["workspaces"][0]["tabs"].as_array_mut().unwrap();
    tabs.swap(0, 1);
    let before = file.clone();
    let status = status(
        vec![session(1, "home", "/a"), session(2, "home", "/a")],
        vec![laid("home", &[("/a", Some(1)), ("/a", Some(2))])],
    );
    let matching = match_tabs(&file, &status);
    assert_nothing_lost(&matching, &file, &status);
    assert!(matching.new_tabs.is_empty());
    assert_eq!(file, before, "the ids of the file are not touched");
}

#[test]
fn the_workspace_name_of_a_session_is_no_match() {
    let file = document(vec![saved_workspace("home", &["/a"])]);
    // No layout: the name and the folder of the session would fit.
    let status = status(vec![session(1, "home", "/a")], vec![]);
    let matching = match_tabs(&file, &status);
    assert!(matching.matched.is_empty());
    assert_eq!(matching.unmatched_tabs, [tab(0, 0)]);
    assert_eq!(
        matching.new_tabs,
        [Added {
            session: 1,
            profile: "default".into(),
            workspace: "home".into(),
            folder: "/a".into(),
        }]
    );
}

#[test]
fn a_renamed_workspace_is_not_matched() {
    let file = document(vec![saved_workspace("new name", &["/a"])]);
    let status = status(
        vec![session(1, "home", "/a")],
        vec![laid("home", &[("/a", Some(1))])],
    );
    let matching = match_tabs(&file, &status);
    assert!(matching.matched.is_empty());
    assert_nothing_lost(&matching, &file, &status);
}

#[test]
fn two_workspaces_of_one_name_are_told_apart_by_their_tabs_or_not_matched() {
    let file = document(vec![
        saved_workspace("w", &["/a"]),
        saved_workspace("w", &["/b"]),
    ]);
    let sessions = || vec![session(1, "w", "/a"), session(2, "w", "/b")];
    let told = status(
        sessions(),
        vec![laid("w", &[("/b", Some(2))]), laid("w", &[("/a", Some(1))])],
    );
    assert_eq!(
        pairs(&match_tabs(&file, &told)),
        [(0, 0, 1), (1, 0, 2)].into()
    );

    let same = document(vec![
        saved_workspace("w", &["/a"]),
        saved_workspace("w", &["/a"]),
    ]);
    let untold = status(
        sessions(),
        vec![laid("w", &[("/a", Some(1))]), laid("w", &[("/a", Some(2))])],
    );
    let matching = match_tabs(&same, &untold);
    assert!(matching.matched.is_empty());
    assert_nothing_lost(&matching, &same, &untold);
}

#[test]
fn a_tab_of_one_profile_is_not_given_a_session_of_another() {
    let id = "f".repeat(32);
    let mut file = document(vec![saved_workspace("home", &["/a"])]);
    file["version"] = json!(2);
    file["inactive"] = json!([{
        "profile": { "id": id, "name": "Work" },
        "selected": 0,
        "workspaces": [saved_workspace("home", &["/a"])]
    }]);
    let mut work = session(2, "home", "/a");
    work["binding"] = json!({ "profile_id": id, "auth_source": "oauth" });
    let status = status(
        vec![session(1, "home", "/a"), work],
        vec![
            laid("home", &[("/a", Some(1))]),
            laid("home", &[("/a", Some(2))]),
        ],
    );
    let matching = match_tabs(&file, &status);
    let found: BTreeSet<(usize, SessionId)> = matching
        .matched
        .iter()
        .map(|m| (m.tab.desk, m.session))
        .collect();
    assert_eq!(found, [(0, 1), (1, 2)].into());
}

#[test]
fn an_ended_session_becomes_no_new_tab() {
    let file = document(vec![saved_workspace("home", &["/a"])]);
    let mut ended = session(2, "home", "/b");
    ended["exit"] = json!({ "Code": 0 });
    let status = status(
        vec![session(1, "home", "/a"), ended],
        vec![laid("home", &[("/a", Some(1))])],
    );
    let matching = match_tabs(&file, &status);
    assert!(matching.new_tabs.is_empty());
}

// --- the list of the stop -----------------------------------------------------

/// A hangard with one tab: a shell, and `claude` with a helper in front.
fn one_tab() -> (Table, DaemonStatus) {
    let mut table = Table::default();
    table.add(DAEMON_PID, 1, &["/x/hangar", "daemon", "serve"]);
    table.add(1001, DAEMON_PID, &["/bin/zsh"]).foreground = 2000;
    for (pid, ppid, args) in [(2000, 1001, "claude"), (2001, 2000, "node")] {
        let process = table.add(pid, ppid, &[args]);
        (process.pgid, process.sid, process.foreground) = (2000, 1001, 2000);
    }
    let status = status(vec![session(1, "home", "/a")], vec![]);
    (table, status)
}

fn listed(list: &StopList) -> Vec<(u32, Kind, bool)> {
    let mut found: Vec<_> = list
        .processes
        .iter()
        .map(|p| (p.pid, p.kind, p.wait_only))
        .collect();
    found.sort_by_key(|p| p.0);
    found
}

fn list_of(table: &Table, status: &DaemonStatus) -> StopList {
    let scratch = Scratch::new();
    stop_list(&scratch.old(), DAEMON_PID, status, table).unwrap()
}

#[test]
fn the_list_has_the_daemon_each_tab_program_and_its_foreground_group() {
    let (mut table, status) = one_tab();
    // A job in the background of the shell, and a process without a terminal.
    let background = table.add(3000, 1001, &["sleep"]);
    background.sid = 1001;
    table.add(3001, 1, &["server"]);
    let list = list_of(&table, &status);
    assert_eq!(
        listed(&list),
        [
            (DAEMON_PID, Kind::Daemon, false),
            (1001, Kind::TabProgram, false),
            (2000, Kind::ForegroundJob, false),
            (2001, Kind::ForegroundJob, false),
        ]
    );
    assert!(list.excluded.is_empty());
    let claude = list.processes.iter().find(|p| p.pid == 2000).unwrap();
    assert_eq!(
        (claude.uid, claude.started_us, claude.session),
        (own_uid(), 1_002_000, Some(1))
    );
    assert_eq!(list.processes[0].session, None);
}

#[test]
fn a_tab_program_in_front_is_listed_once() {
    let (mut table, status) = one_tab();
    table.of(1001).foreground = 1001;
    table.processes.retain(|p| p.pid < 2000);
    assert_eq!(listed(&list_of(&table, &status)).len(), 2);
}

#[test]
fn the_service_and_background_jobs_of_claude_are_left_out() {
    for service in ["daemon", "bg-pty-host", "bg-spare"] {
        let (mut table, status) = one_tab();
        table
            .args
            .insert(2000, vec!["/x/claude".into(), service.into()]);
        let list = list_of(&table, &status);
        assert_eq!(
            listed(&list).len(),
            2,
            "{service}: it and its child are left out"
        );
        let excluded: BTreeSet<u32> = list.excluded.iter().map(|e| e.pid).collect();
        assert_eq!(excluded, [2000, 2001].into());
        assert!(list.excluded.iter().all(|e| e.why == Why::Service));
    }
}

#[test]
fn another_program_with_the_word_daemon_is_listed() {
    let (mut table, status) = one_tab();
    table
        .args
        .insert(2000, vec!["mytool".into(), "daemon".into()]);
    assert_eq!(listed(&list_of(&table, &status)).len(), 4);
}

#[test]
fn a_session_file_of_a_background_job_leaves_it_out() {
    let (mut table, status) = one_tab();
    let scratch = Scratch::new();
    let now = 1_800_000_000_000_000;
    table.of(2000).started_us = now;
    let file = scratch.0.join("home/.claude/sessions/2000.json");
    let list = |content: &str| {
        write(&file, content);
        stop_list(&scratch.old(), DAEMON_PID, &status, &table).unwrap()
    };
    let job = list(r#"{"sessionId":"s","kind":"bg"}"#);
    assert_eq!(listed(&job).len(), 2);
    assert!(job.excluded.iter().all(|e| e.why == Why::BackgroundJob));
    let written = ps_time(now);
    let same = list(&format!(r#"{{"kind":"bg","procStart":"{written}"}}"#));
    assert_eq!(listed(&same).len(), 2);
    // Left by an earlier process with this id: it says nothing about this one.
    let stale = list(r#"{"kind":"bg","procStart":"Mon Jan  1 00:00:00 2001"}"#);
    assert_eq!(listed(&stale).len(), 4);
    assert_eq!(
        listed(&list(r#"{"sessionId":"s","kind":"interactive"}"#)).len(),
        4
    );
    // A file that cannot be understood: it is waited for and not signalled.
    let broken = list("{");
    assert!(listed(&broken).contains(&(2000, Kind::ForegroundJob, true)));
}

#[test]
fn what_cannot_be_read_and_another_user_are_only_waited_for() {
    let (mut table, status) = one_tab();
    table.args.remove(&2000);
    let list = list_of(&table, &status);
    // Its child has a parent that cannot be read.
    assert_eq!(
        listed(&list)[2..],
        [
            (2000, Kind::ForegroundJob, true),
            (2001, Kind::ForegroundJob, true)
        ]
    );

    let (mut table, status) = one_tab();
    table.of(2001).uid = 0;
    table.of(2001).started_us = 0;
    let list = list_of(&table, &status);
    assert_eq!(listed(&list)[3], (2001, Kind::ForegroundJob, true));
}

#[test]
fn a_parent_between_the_job_and_the_tab_program_counts() {
    // A shell in a shell: the service started the inner one, which has its own
    // group, and the helper is in front.
    let (mut table, status) = one_tab();
    let helper = table.add(2002, 2500, &["helper"]);
    (helper.pgid, helper.sid) = (2000, 1001);
    table.add(2500, 1001, &["/x/claude", "daemon", "run"]).sid = 1001;
    let list = list_of(&table, &status);
    assert_eq!(
        list.excluded.iter().map(|e| e.pid).collect::<Vec<_>>(),
        [2002]
    );
    // A parent that is gone from the table: what it was cannot be told.
    table.processes.retain(|p| p.pid != 2500);
    assert!(listed(&list_of(&table, &status)).contains(&(2002, Kind::ForegroundJob, true)));
}

#[test]
fn a_program_that_is_not_a_child_of_hangard_is_not_a_tab() {
    // Its id was used again after the tab program ended.
    let (mut table, status) = one_tab();
    table.of(1001).ppid = 1;
    assert_eq!(
        listed(&list_of(&table, &status)),
        [(DAEMON_PID, Kind::Daemon, false)]
    );
}

#[test]
fn an_ended_tab_program_is_not_listed() {
    let (mut table, _) = one_tab();
    let mut ended = session(1, "home", "/a");
    ended["exit"] = json!({ "Code": 0 });
    let over = status(vec![ended], vec![]);
    assert_eq!(list_of(&table, &over).processes.len(), 1);
    table.processes.retain(|p| p.pid != 1001);
    let (_, running) = one_tab();
    assert_eq!(list_of(&table, &running).processes.len(), 1);
}

#[test]
fn without_a_table_or_a_hangard_there_is_no_list() {
    let (mut table, status) = one_tab();
    let scratch = Scratch::new();
    let old = scratch.old();
    table.of(DAEMON_PID).uid = own_uid() + 1;
    assert!(stop_list(&old, DAEMON_PID, &status, &table).is_err());
    table.processes.retain(|p| p.pid != DAEMON_PID);
    assert!(stop_list(&old, DAEMON_PID, &status, &table).is_err());
    table.unreadable = true;
    assert!(stop_list(&old, DAEMON_PID, &status, &table).is_err());
}

// --- this Mac's reader, on processes of the test alone --------------------------

#[test]
fn the_reader_of_this_mac_describes_a_child_of_the_test() {
    use std::os::unix::process::CommandExt;
    let mut child = std::process::Command::new("/bin/sleep")
        .arg("30")
        .process_group(0)
        .spawn()
        .unwrap();
    let reader = MacProcesses;
    let found = reader.one(child.id());
    let args = reader.args(child.id());
    let program = reader.program(child.id());
    let ps = std::process::Command::new("/bin/ps")
        .args(["-o", "lstart=", "-p", &child.id().to_string()])
        .env("LC_ALL", "C")
        .output()
        .unwrap();
    child.kill().unwrap();
    child.wait().unwrap();

    let found = found.expect("the child runs");
    // SAFETY: `getsid` of this process has no preconditions.
    let session = unsafe { libc::getsid(0) } as u32;
    assert_eq!(
        (found.pid, found.ppid, found.pgid, found.sid, found.uid),
        (
            child.id(),
            std::process::id(),
            child.id(),
            session,
            own_uid()
        )
    );
    assert!(found.started_us > 1_600_000_000_000_000);
    assert_eq!(found.name, "sleep");
    assert_eq!(args.unwrap(), ["/bin/sleep", "30"]);
    assert_eq!(program.unwrap(), Path::new("/bin/sleep"));
    assert_eq!(
        ps_time(found.started_us),
        String::from_utf8(ps.stdout).unwrap().trim()
    );
    assert_eq!(reader.one(child.id()), None, "it ended");
    assert_eq!(reader.args(child.id()), None);
}

// --- the recordings of the old versions (tests/fixtures/rename) ----------------

const RECORDED: [&str; 2] = ["0.3.0", "0.6.2"];

/// A recording, with both placeholders of its folders set to one.
fn fixture(path: &str) -> Vec<u8> {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/rename")
        .join(path);
    let text = fs::read_to_string(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
    text.replace("@CASE@", "/t")
        .replace("@ROOT@", "/t")
        .into_bytes()
}

fn recorded(version: &str, name: &str) -> Value {
    serde_json::from_slice(&fixture(&format!("recorded/{version}/{name}.json"))).unwrap()
}

/// Each tab of a file, with its workspace and place.
fn tabs_of(document: &Value) -> Vec<(usize, usize, Value)> {
    let mut all = Vec::new();
    let workspaces = document["workspaces"].as_array().unwrap();
    for (w, workspace) in workspaces.iter().enumerate() {
        for (t, tab) in workspace["tabs"].as_array().unwrap().iter().enumerate() {
            all.push((w, t, tab.clone()));
        }
    }
    all
}

fn ids_of(document: &Value) -> Vec<String> {
    tabs_of(document)
        .iter()
        .filter_map(|(.., tab)| tab["claude_session_id"].as_str().map(str::to_owned))
        .collect()
}

fn pins_of(document: &Value) -> usize {
    tabs_of(document)
        .iter()
        .filter(|(.., tab)| tab["pinned"] == true)
        .count()
}

/// Every session of the layout is matched to the tab at its place.
fn assert_matched_in_place(document: &Value, status: &DaemonStatus, version: &str) {
    let matching = match_tabs(document, status);
    let mut laid = BTreeSet::new();
    let layout = status.layout.as_ref().unwrap();
    for (w, workspace) in layout.workspaces.iter().enumerate() {
        for (t, slot) in workspace.tabs.iter().enumerate() {
            if let Some(session) = slot.live {
                laid.insert((w, t, session));
            }
        }
    }
    assert!(
        laid.len() >= 30,
        "{version}: the recording has its sessions"
    );
    assert_eq!(pairs(&matching), laid, "{version}");
    assert_nothing_lost(&matching, document, status);
}

#[test]
fn the_recorded_file_and_status_of_each_version_match_without_loss() {
    for version in RECORDED {
        let scratch = Scratch::new();
        let old = scratch.old();
        write(&old.file, fixture("workspaces-v1.json"));
        let me = std::process::id();
        let mut reply = recorded(version, "status-with-tabs");
        reply["daemon_pid"] = json!(me);
        listen(&old.daemon_socket, Some(reply));
        let found = find(&old, &Table::default(), Duration::from_secs(5));
        let OldFile::Readable { document, .. } = &found.file else {
            panic!("{version}: {:?}", found.file);
        };
        let Daemon::Answers { status, .. } = &found.daemon else {
            panic!("{version}: {:?}", found.daemon);
        };
        assert_eq!(tabs_of(document).len(), 40);
        assert_eq!(ids_of(document).len(), 30);
        assert!(found.set_aside.is_empty());
        assert_matched_in_place(document, status, version);
    }
}

#[test]
fn a_file_written_after_the_original_was_set_aside_is_not_taken_for_it() {
    let original: Value = serde_json::from_slice(&fixture("workspaces-v1.json")).unwrap();
    for version in RECORDED {
        for case in ["missing", "set-aside"] {
            let later = fixture(&format!(
                "recorded/{version}/{version}-daemon-runs-file-{case}-file-after.json"
            ));
            let document: Value = serde_json::from_slice(&later).unwrap();
            // What the window of 0.6.2 wrote has every tab and id, and no pin.
            assert_eq!(tabs_of(&document).len(), 40);
            assert_eq!(ids_of(&document), ids_of(&original));
            assert_eq!((pins_of(&original), pins_of(&document)), (8, 0));

            let scratch = Scratch::new();
            let old = scratch.old();
            write(&old.file, later);
            let aside = old.file.with_file_name("workspaces.json.moved-to-rusterm");
            let second = old
                .file
                .with_file_name("workspaces.json.moved-to-rusterm.2");
            write(&second, fixture("workspaces-v1.json"));
            write(&aside, fixture("workspaces-v1.json"));
            let found = find(&old, &Table::default(), WAIT);
            assert_eq!(found.set_aside, [aside, second], "{version} {case}");
        }
    }
}

#[test]
fn a_set_aside_file_alone_is_an_old_installation() {
    let scratch = Scratch::new();
    let old = scratch.old();
    let aside = old.file.with_file_name("workspaces.json.moved-to-rusterm");
    write(&aside, "{}");
    write(
        &old.file
            .with_file_name("workspaces.json.moved-to-rusterm.bak"),
        "{}",
    );
    let found = find(&old, &Table::default(), WAIT);
    assert_eq!(found.set_aside, [aside]);
    assert!(found.anything());
}

#[test]
fn the_recorded_foreground_groups_are_listed() {
    for version in RECORDED {
        let groups = recorded(version, &format!("{version}-groups"));
        let mut cases = 0;
        for (name, case) in groups.as_object().unwrap() {
            if !case["tab_program"].is_object() {
                continue;
            }
            cases += 1;
            let number = |value: &Value| u32::try_from(value.as_u64().unwrap()).unwrap();
            let tab = &case["tab_program"];
            let (daemon, shell) = (number(&tab["ppid"]), number(&tab["pid"]));
            let mut table = Table::default();
            table.add(daemon, 1, &["/x/hangar", "daemon", "serve"]);
            table.add(shell, daemon, &["sh"]).foreground = number(&tab["tpgid"]);
            table.of(shell).pgid = number(&tab["pgid"]);
            let mut expected = BTreeSet::from([daemon, shell]);
            for member in case["foreground_group"].as_array().unwrap() {
                let pid = number(&member["pid"]);
                expected.insert(pid);
                if pid != shell {
                    let process = table.add(pid, number(&member["ppid"]), &["job"]);
                    process.pgid = number(&member["pgid"]);
                    process.sid = number(&member["sid"]);
                }
            }
            let mut tab_session = session(1, "home", "/a");
            tab_session["pid"] = json!(shell);
            let status = status_of_daemon(daemon, tab_session);
            let scratch = Scratch::new();
            let list = stop_list(&scratch.old(), daemon, &status, &table).unwrap();
            let found: BTreeSet<u32> = list.processes.iter().map(|p| p.pid).collect();
            assert_eq!(found, expected, "{version} {name}");
            assert!(
                list.processes.iter().all(|p| !p.wait_only),
                "{version} {name}"
            );
        }
        assert_eq!(cases, 6, "{version}: the six cases of the recording");
    }
}

/// The status of a background program with one session.
fn status_of_daemon(pid: u32, session: Value) -> DaemonStatus {
    serde_json::from_value(status_json(pid, vec![session], vec![])).unwrap()
}

#[test]
fn the_start_time_that_claude_writes_in_utc_is_the_same_start() {
    let (mut table, status) = one_tab();
    let scratch = Scratch::new();
    table.of(2000).started_us = 1_800_000_000_000_000;
    write(
        &scratch.0.join("home/.claude/sessions/2000.json"),
        r#"{"kind":"bg","procStart":"Fri Jan 15 08:00:00 2027"}"#,
    );
    let list = stop_list(&scratch.old(), DAEMON_PID, &status, &table).unwrap();
    assert!(list.excluded.iter().any(|e| e.pid == 2000));
}

#[test]
fn a_folder_that_is_not_utf_8_is_matched_by_its_bytes() {
    use std::os::unix::ffi::OsStringExt;
    let folder = PathBuf::from(std::ffi::OsString::from_vec(b"/a\xff".to_vec()));
    let mut file = document(vec![saved_workspace("home", &["/a"])]);
    file["workspaces"][0]["tabs"][0]["folder"] = json!({ "bytes": b"/a\xff".to_vec() });
    let mut status = status(
        vec![session(1, "home", "/x")],
        vec![laid("home", &[("/a", Some(1))])],
    );
    status.layout.as_mut().unwrap().workspaces[0].tabs[0].folder = Some(folder);
    assert_eq!(pairs(&match_tabs(&file, &status)), [(0, 0, 1)].into());
}

#[test]
fn a_session_file_that_is_written_while_it_is_read_is_read_again() {
    let scratch = Scratch::new();
    let file = scratch.0.join("home/.claude/sessions/2000.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "{").unwrap();
    let writer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        std::fs::write(file, "{}").unwrap();
    });
    let mut table = Table::default();
    table.add(1000, 1, &["/x/hangar", "daemon", "serve"]);
    table.add(2000, 1000, &["/usr/local/bin/claude"]);
    let status = status_json(1000, vec![session(1000, "w", "/f")], vec![]);
    let mut status: DaemonStatus = serde_json::from_value(status).unwrap();
    status.sessions[0].pid = Some(2000);
    let list = stop_list(&scratch.old(), 1000, &status, &table).unwrap();
    writer.join().unwrap();
    assert!(
        list.processes.iter().all(|p| !p.wait_only),
        "{:?}",
        list.processes
    );
}

/// A tab that was opened with `open` hands its variables on.
#[test]
fn the_variables_of_the_old_app_are_forgotten() {
    use rusterm::names::{NEW, OLD};
    let all = [
        "HANGAR_SOCKET",
        "HANGAR_SESSION_ID",
        "PATH",
        "RUSTERM_SOCKET",
    ];
    let given = || all.iter().map(std::ffi::OsString::from);
    assert_eq!(
        rusterm::old_install::inherited(given(), &NEW, &OLD),
        ["HANGAR_SOCKET", "HANGAR_SESSION_ID"]
    );
    assert!(rusterm::old_install::inherited(given(), &OLD, &OLD).is_empty());
}

#[test]
fn the_start_of_a_process_is_known_only_when_the_table_says_it() {
    let mut table = Table::default();
    table.add(2000, 1, &["/bin/zsh"]);
    table.add(2001, 1, &["/usr/bin/sudo"]).started_us = 0;
    assert_eq!(table.start(2000), Some(1_002_000));
    // One of another user, and one that is not there.
    assert_eq!(table.start(2001), None);
    assert_eq!(table.start(2002), None);
    table.unreadable = true;
    assert_eq!(table.start(2000), None);
}
