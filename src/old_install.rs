//! Finds the installation that the rename replaces (docs/rename.md, 4.2): its
//! workspaces file, its sockets, its processes and which session belongs to
//! which saved tab. It only reads: it never changes, creates or signals
//! anything, and it takes no lock in an old folder.
//!
//! The base folders, the process table and the user are given by the caller.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::daemon::DaemonStatus;
use crate::names::Names;
use crate::SessionId;

/// Where the old installation of one channel keeps its things.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Old {
    /// The file name of its program: `hangar` or `hangar-preview`.
    pub program: String,
    /// Its `workspaces.json`.
    pub file: PathBuf,
    pub daemon_socket: PathBuf,
    pub control_socket: PathBuf,
    /// The configuration folders of Claude Code that old tabs can use.
    pub claude_folders: Vec<PathBuf>,
    /// The user that Rusterm runs as.
    pub uid: u32,
}

impl Old {
    /// `None` when `current` has the old names: there is no old installation,
    /// and nothing is looked at.
    pub fn new(
        current: &Names,
        old: &Names,
        preview: bool,
        home: &Path,
        sockets: &Path,
        uid: u32,
    ) -> Option<Self> {
        let _ = (current, old, preview, home, sockets, uid);
        None
    }
}

/// What the old workspaces file is.
#[derive(Clone, Debug, PartialEq)]
pub enum OldFile {
    Missing,
    Readable {
        version: u32,
        bytes: Vec<u8>,
        document: Value,
    },
    Damaged,
    /// Of a version that this build does not know.
    Newer(u32),
    Unreadable(String),
}

/// What the socket of the old background program says.
#[derive(Clone, Debug, PartialEq)]
pub enum Daemon {
    Absent,
    /// It belongs to another user, or it is no socket: nothing may be done.
    NotOurs(String),
    /// Nobody listens.
    Dead,
    /// Something listens and does not answer as it should.
    Silent(String),
    Answers {
        /// The process at the other end of the socket.
        pid: u32,
        status: DaemonStatus,
    },
}

/// What the control socket of the old window says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Control {
    Absent,
    NotOurs(String),
    Dead,
    Listens,
}

/// One process, as the system describes it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    pub ppid: u32,
    pub pgid: u32,
    /// Its session. 0 when it cannot be read.
    pub sid: u32,
    pub uid: u32,
    /// The foreground group of its terminal. 0 when there is none or it is not
    /// known.
    pub foreground: u32,
    /// The start time in microseconds since 1970. 0 when it is not known.
    pub started_us: u64,
    /// The short name that the system keeps.
    pub name: String,
}

/// The process table. A test gives its own.
pub trait Processes {
    /// `None` when it cannot be read.
    fn list(&self) -> Option<Vec<Process>>;
    /// The arguments of `pid`, its program first. `None` when they cannot be
    /// read.
    fn args(&self, pid: u32) -> Option<Vec<String>>;
    /// The program file of `pid`.
    fn program(&self, pid: u32) -> Option<PathBuf>;
}

/// What a process of the old program does, by its first argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Window,
    /// `daemon serve`.
    Daemon,
    /// A command in a tab. It ends with its tab.
    Command,
    /// Its arguments cannot be read. It counts as a window.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Running {
    pub pid: u32,
    pub started_us: u64,
    pub role: Role,
}

/// All that is found.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub file: OldFile,
    pub daemon: Daemon,
    pub control: Control,
    /// The processes of the old program. `None` when the table cannot be read.
    pub processes: Option<Vec<Running>>,
}

impl Found {
    /// Whether there is anything of an old installation.
    pub fn anything(&self) -> bool {
        false
    }

    /// A window may be open: it must end first.
    pub fn window_may_run(&self) -> bool {
        false
    }

    /// A background program lives, or may live, and cannot be asked.
    pub fn cannot_reach_daemon(&self) -> bool {
        false
    }
}

/// Looks for the old installation. A socket that does not answer within
/// `wait` is silent.
pub fn find(old: &Old, processes: &dyn Processes, wait: Duration) -> Found {
    let _ = (old, processes, wait);
    Found {
        file: OldFile::Missing,
        daemon: Daemon::Absent,
        control: Control::Absent,
        processes: None,
    }
}

/// A tab of the file. `desk` 0 is the one at the top of the document, then
/// those of `inactive` in their order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TabRef {
    pub desk: usize,
    pub workspace: usize,
    pub tab: usize,
}

/// The rule of 4.2 that matched a tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    TabId,
    Place,
    Folder,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Matched {
    pub tab: TabRef,
    pub session: SessionId,
    pub by: By,
}

/// A live session without a saved tab: it becomes a new tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Added {
    pub session: SessionId,
    pub profile: String,
    /// Where it is added. It is never a reason for a match.
    pub workspace: String,
    pub folder: PathBuf,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Matching {
    pub matched: Vec<Matched>,
    /// Tabs of the file without a session. They stay as they are.
    pub unmatched_tabs: Vec<TabRef>,
    pub new_tabs: Vec<Added>,
}

/// Which session of the old background program belongs to which saved tab.
pub fn match_tabs(document: &Value, status: &DaemonStatus) -> Matching {
    let _ = (document, status);
    Matching::default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Daemon,
    TabProgram,
    ForegroundJob,
}

/// A process that the stop must end.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listed {
    pub pid: u32,
    pub uid: u32,
    pub started_us: u64,
    pub kind: Kind,
    /// The session of its tab. `None` for the background program.
    pub session: Option<SessionId>,
    /// It is waited for and never signalled.
    pub wait_only: bool,
}

/// Why a process of a tab is left alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// Its session file says that it is a background job.
    BackgroundJob,
    /// Its arguments say that it is the service of Claude Code.
    Service,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Excluded {
    pub pid: u32,
    pub session: SessionId,
    pub why: Why,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StopList {
    pub processes: Vec<Listed>,
    pub excluded: Vec<Excluded>,
}

/// The list of step 9b: the background program, the program of each tab and
/// the foreground group of its terminal. An error means that no list can be
/// made, so no stop may be sent.
pub fn stop_list(
    old: &Old,
    daemon_pid: u32,
    status: &DaemonStatus,
    processes: &dyn Processes,
) -> Result<StopList, String> {
    let _ = (old, daemon_pid, status, processes);
    Err("not implemented".into())
}

/// A start time in the form of `LC_ALL=C ps -o lstart`, in local time.
pub fn ps_time(started_us: u64) -> String {
    let _ = started_us;
    String::new()
}

/// The process table of this Mac.
#[derive(Clone, Copy, Debug, Default)]
pub struct MacProcesses;

impl MacProcesses {
    /// What the system says about one process. `None` when it has ended.
    pub fn one(&self, pid: u32) -> Option<Process> {
        let _ = pid;
        None
    }
}

impl Processes for MacProcesses {
    fn list(&self) -> Option<Vec<Process>> {
        None
    }

    fn args(&self, pid: u32) -> Option<Vec<String>> {
        let _ = pid;
        None
    }

    fn program(&self, pid: u32) -> Option<PathBuf> {
        let _ = pid;
        None
    }
}
