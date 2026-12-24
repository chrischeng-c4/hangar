//! Finds the installation that the rename replaces (docs/rename.md, 4.2): its
//! workspaces file, its sockets, its processes and which session belongs to
//! which saved tab. It only reads: it never changes, creates or signals
//! anything, and it takes no lock in an old folder.
//!
//! The base folders, the process table and the user are given by the caller.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::mem::{size_of, size_of_val, zeroed};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::daemon::{DaemonResponse, DaemonStatus};
use crate::names::Names;
use crate::store::Saved;
use crate::{claude_session, peer, profiles, SessionId};

/// The longest status that is read.
const STATUS_LIMIT: u64 = 64 << 20;
/// A session file of Claude Code is well under this.
const SESSION_FILE_LIMIT: u64 = 1 << 20;
/// What the system gives as the foreground group of a lost terminal.
const NO_GROUP: u32 = 100_000;

/// Where the old installation of one channel keeps its things.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Old {
    /// The file name of its program: `hangar` or `hangar-preview`.
    pub program: String,
    /// Its `workspaces.json`.
    pub file: PathBuf,
    /// The name that the move gives the file, without a number.
    pub set_aside_name: String,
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
        if current == old {
            return None;
        }
        let program = if preview {
            format!("{}-preview", old.cli)
        } else {
            old.cli.to_owned()
        };
        let claude_folders = claude_folders(home, [old.cli, current.cli]);
        Some(Self {
            file: home
                .join("Library/Application Support")
                .join(&program)
                .join("workspaces.json"),
            set_aside_name: format!("workspaces.json.moved-to-{}", current.cli),
            daemon_socket: sockets.join(format!("{program}-pty-{uid}.sock")),
            control_socket: sockets.join(format!("{program}-ctl-{uid}.sock")),
            program,
            claude_folders,
            uid,
        })
    }
}

/// The configuration folders of Claude Code that tabs of the programs `clis`
/// can use: the default one and the folders of the profiles.
pub(crate) fn claude_folders(home: &Path, clis: [&str; 2]) -> Vec<PathBuf> {
    let mut folders = vec![home.join(".claude")];
    // Both channels keep their profiles in one folder.
    for cli in clis {
        let profiles = home.join(format!(".{cli}")).join("profiles");
        let mut found: Vec<PathBuf> = fs::read_dir(profiles)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path().join("claude"))
            .filter(|folder| folder.is_dir())
            .collect();
        found.sort();
        folders.extend(found);
    }
    folders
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
    /// When `pid` started, in microseconds since 1970. `None` when that is not
    /// known, also when no such process is there.
    fn start(&self, pid: u32) -> Option<u64> {
        let list = self.list()?;
        known_start(list.iter().find(|p| p.pid == pid)?)
    }
    /// Waits before a file is read again.
    fn pause(&self, time: Duration) {
        std::thread::sleep(time);
    }
}

/// The start of `process`, which the system does not say of one of another user.
fn known_start(process: &Process) -> Option<u64> {
    Some(process.started_us).filter(|&at| at > 0)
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
    /// The files that an earlier move set aside. When there is one, `file` was
    /// written after it, for example by a window of 0.6.2 that attached to the
    /// running tabs: it lacks pins and tab settings and is not the original.
    pub set_aside: Vec<PathBuf>,
    pub daemon: Daemon,
    pub control: Control,
    /// The processes of the old program. `None` when the table cannot be read.
    pub processes: Option<Vec<Running>>,
}

impl Found {
    /// Whether there is anything of an old installation.
    pub fn anything(&self) -> bool {
        self.file != OldFile::Missing
            || !self.set_aside.is_empty()
            || !matches!(self.daemon, Daemon::Absent | Daemon::Dead)
            || !matches!(self.control, Control::Absent | Control::Dead)
            || self.processes.as_ref().is_some_and(|all| !all.is_empty())
    }

    /// A window may be open: it must end first.
    pub fn window_may_run(&self) -> bool {
        self.control == Control::Listens
            || self.processes.as_ref().is_none_or(|all| {
                all.iter()
                    .any(|p| matches!(p.role, Role::Window | Role::Unknown))
            })
    }

    /// A background program lives, or may live, and cannot be asked.
    pub fn cannot_reach_daemon(&self) -> bool {
        let answering = match &self.daemon {
            Daemon::Silent(_) => return true,
            Daemon::Answers { pid, .. } => Some(*pid),
            _ => None,
        };
        // One on another socket, or whose socket was deleted.
        self.processes
            .iter()
            .flatten()
            .any(|p| p.role == Role::Daemon && Some(p.pid) != answering)
    }
}

/// Looks for the old installation. A socket that does not answer within
/// `wait` is silent.
pub fn find(old: &Old, processes: &dyn Processes, wait: Duration) -> Found {
    Found {
        file: read_file(&old.file),
        set_aside: set_aside(old),
        daemon: ask_daemon(&old.daemon_socket, old.uid, wait),
        control: look_at_control(&old.control_socket, old.uid),
        processes: running(old, processes),
    }
}

/// Reads the file as the window would, and leaves a damaged one as it is.
fn read_file(file: &Path) -> OldFile {
    match fs::metadata(file) {
        Ok(found) if found.is_file() => {}
        Ok(_) => return OldFile::Unreadable("it is not a file".into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return OldFile::Missing,
        Err(error) => return OldFile::Unreadable(error.to_string()),
    }
    let bytes = match fs::read(file) {
        Ok(bytes) => bytes,
        Err(error) => return OldFile::Unreadable(error.to_string()),
    };
    let Ok(document) = serde_json::from_slice::<Value>(&bytes) else {
        return OldFile::Damaged;
    };
    match document["version"].as_u64().map(u32::try_from) {
        Some(Ok(version @ (1 | 2))) => {
            if serde_json::from_slice::<Saved>(&bytes).is_ok_and(|saved| saved.valid()) {
                OldFile::Readable {
                    version,
                    bytes,
                    document,
                }
            } else {
                OldFile::Damaged
            }
        }
        Some(Ok(version)) if version > 2 => OldFile::Newer(version),
        _ => OldFile::Damaged,
    }
}

/// The set-aside files beside the file, in the order of their numbers.
fn set_aside(old: &Old) -> Vec<PathBuf> {
    let Some(folder) = old.file.parent() else {
        return Vec::new();
    };
    let mut found: Vec<(u32, PathBuf)> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let rest = name.to_str()?.strip_prefix(&old.set_aside_name)?;
            let number = match rest.strip_prefix('.') {
                Some(number) => number.parse().ok()?,
                None if rest.is_empty() => 1,
                None => return None,
            };
            Some((number, entry.path()))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, path)| path).collect()
}

/// Why there is no connection to a socket.
enum NoSocket {
    Absent,
    NotOurs(String),
    Dead,
    Failed(String),
}

fn connect(socket: &Path, uid: u32) -> Result<UnixStream, NoSocket> {
    let why = |error: io::Error| match error.kind() {
        _ if peer::refused(&error) => NoSocket::NotOurs(error.to_string()),
        io::ErrorKind::NotFound => NoSocket::Absent,
        io::ErrorKind::ConnectionRefused => NoSocket::Dead,
        _ => NoSocket::Failed(error.to_string()),
    };
    peer::check_path(socket, uid).map_err(why)?;
    let stream = UnixStream::connect(socket).map_err(why)?;
    peer::check_peer(&stream, socket, uid).map_err(why)?;
    Ok(stream)
}

fn look_at_control(socket: &Path, uid: u32) -> Control {
    match connect(socket, uid) {
        Ok(_) => Control::Listens,
        Err(NoSocket::Absent) => Control::Absent,
        Err(NoSocket::NotOurs(why)) => Control::NotOurs(why),
        // Nothing is known to listen there; the processes say more.
        Err(NoSocket::Dead | NoSocket::Failed(_)) => Control::Dead,
    }
}

fn ask_daemon(socket: &Path, uid: u32, wait: Duration) -> Daemon {
    let stream = match connect(socket, uid) {
        Ok(stream) => stream,
        Err(NoSocket::Absent) => return Daemon::Absent,
        Err(NoSocket::NotOurs(why)) => return Daemon::NotOurs(why),
        Err(NoSocket::Dead) => return Daemon::Dead,
        Err(NoSocket::Failed(why)) => return Daemon::Silent(why),
    };
    match status_of(&stream, wait) {
        Ok((pid, status)) if status.daemon_pid == pid => Daemon::Answers { pid, status },
        Ok((pid, status)) => Daemon::Silent(format!(
            "process {pid} says that it is process {}",
            status.daemon_pid
        )),
        Err(error) => Daemon::Silent(error.to_string()),
    }
}

/// The one request that is sent: `status` changes nothing.
fn status_of(stream: &UnixStream, wait: Duration) -> io::Result<(u32, DaemonStatus)> {
    let pid = peer_pid(stream)?;
    let deadline = Instant::now() + wait;
    stream.set_write_timeout(Some(wait))?;
    let mut to = stream;
    to.write_all(b"{\"op\":\"status\"}\n")?;
    let mut from = BufReader::new(stream).take(STATUS_LIMIT);
    let mut line = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        // EINVAL says that the other end is closed. What it sent is still
        // there, and a read returns at once.
        match stream.set_read_timeout(Some(left)) {
            Err(error) if error.kind() != io::ErrorKind::InvalidInput => return Err(error),
            _ => {}
        }
        let buffer = from.fill_buf()?;
        if buffer.is_empty() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let end = buffer.iter().position(|&b| b == b'\n');
        let taken = end.map_or(buffer.len(), |at| at + 1);
        line.extend_from_slice(&buffer[..taken]);
        from.consume(taken);
        if end.is_some() {
            break;
        }
    }
    match serde_json::from_slice(&line)? {
        DaemonResponse::Status(status) => Ok((pid, status)),
        _ => Err(io::Error::other("the answer is no status")),
    }
}

/// The process at the other end.
fn peer_pid(stream: &UnixStream) -> io::Result<u32> {
    let mut pid: libc::pid_t = 0;
    let mut size = size_of::<libc::pid_t>() as libc::socklen_t;
    // SAFETY: the descriptor is open, and `size` is the length of `pid`.
    let read = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&raw mut pid).cast(),
            &mut size,
        )
    };
    match u32::try_from(pid) {
        Ok(pid) if read == 0 && pid > 0 => Ok(pid),
        _ => Err(io::Error::last_os_error()),
    }
}

/// The processes of the old program that this user runs, in an app or anywhere
/// else.
fn running(old: &Old, processes: &dyn Processes) -> Option<Vec<Running>> {
    let mut found: Vec<Running> = processes
        .list()?
        .into_iter()
        .filter(|process| process.uid == old.uid)
        .filter(|process| match processes.program(process.pid) {
            Some(file) => file.file_name().is_some_and(|name| *name == *old.program),
            None => process.name == old.program,
        })
        .map(|process| Running {
            pid: process.pid,
            started_us: process.started_us,
            role: role(processes.args(process.pid).as_deref()),
        })
        .collect();
    found.sort_by_key(|p| p.pid);
    Some(found)
}

/// The commands of 0.6.2 and earlier. Those versions open a window for every
/// argument that is none of these.
const OLD_COMMANDS: &[&str] = &[
    "daemon",
    "help",
    "--help",
    "-h",
    "version",
    "--version",
    "-V",
    "tty",
    "mcp",
    "config",
    "msg",
    "ws",
    "workspace",
    "tab",
];

fn role(args: Option<&[String]>) -> Role {
    let Some([_, rest @ ..]) = args else {
        return Role::Unknown;
    };
    let word = |at: usize| rest.get(at).map(String::as_str);
    match (word(0), word(1)) {
        (Some("daemon"), Some("serve")) => Role::Daemon,
        (Some(first), _) if OLD_COMMANDS.contains(&first) => Role::Command,
        _ => Role::Window,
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

/// A workspace of the file.
struct SavedSpace<'a> {
    desk: usize,
    workspace: usize,
    profile: &'a str,
    name: &'a str,
    folders: Vec<Option<PathBuf>>,
    ids: Vec<Option<&'a str>>,
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn saved_spaces(document: &Value) -> Vec<SavedSpace<'_>> {
    let desks = std::iter::once(document).chain(list(&document["inactive"]));
    let mut spaces = Vec::new();
    for (desk, value) in desks.enumerate() {
        let profile = value["profile"]["id"].as_str().unwrap_or(profiles::DEFAULT);
        for (workspace, value) in list(&value["workspaces"]).iter().enumerate() {
            let tabs = list(&value["tabs"]);
            spaces.push(SavedSpace {
                desk,
                workspace,
                profile,
                name: value["name"].as_str().unwrap_or_default(),
                folders: tabs
                    .iter()
                    .map(|tab| saved_folder(&tab["folder"]))
                    .collect(),
                ids: tabs.iter().map(|tab| tab["tab_id"].as_str()).collect(),
            });
        }
    }
    spaces
}

/// A folder as the file writes it: its text, or its bytes.
fn saved_folder(value: &Value) -> Option<PathBuf> {
    if let Some(text) = value.as_str() {
        return Some(text.into());
    }
    let bytes: Vec<u8> = serde_json::from_value(value.get("bytes")?.clone()).ok()?;
    Some(std::ffi::OsString::from_vec(bytes).into())
}

/// The tabs and sessions that are matched so far.
struct Matcher<'a> {
    sessions: HashMap<SessionId, &'a crate::daemon::SessionInfo>,
    tabs: HashSet<TabRef>,
    used: HashSet<SessionId>,
    matched: Vec<Matched>,
}

impl Matcher<'_> {
    /// Takes the pair when both are free and their tab ids do not differ.
    fn take(&mut self, space: &SavedSpace<'_>, tab: usize, session: SessionId, by: By) {
        let Some(info) = self.sessions.get(&session) else {
            return;
        };
        let other_tab = info
            .tab_id
            .as_deref()
            .zip(space.ids[tab])
            .is_some_and(|(of_session, saved)| of_session != saved);
        let at = TabRef {
            desk: space.desk,
            workspace: space.workspace,
            tab,
        };
        if other_tab
            || info.binding.profile_id != space.profile
            || self.used.contains(&session)
            || !self.tabs.insert(at)
        {
            return;
        }
        self.used.insert(session);
        self.matched.push(Matched {
            tab: at,
            session,
            by,
        });
    }
}

/// The pairs of which each side has no other.
fn only_pairs(pairs: &[(usize, usize)]) -> impl Iterator<Item = (usize, usize)> + '_ {
    pairs.iter().copied().filter(|&(space, laid)| {
        pairs.iter().filter(|p| p.0 == space).count() == 1
            && pairs.iter().filter(|p| p.1 == laid).count() == 1
    })
}

/// Which session of the old background program belongs to which saved tab, by
/// the rules of 4.2. In doubt there is no match.
pub fn match_tabs(document: &Value, status: &DaemonStatus) -> Matching {
    let spaces = saved_spaces(document);
    let mut matcher = Matcher {
        sessions: status.sessions.iter().map(|s| (s.id, s)).collect(),
        tabs: HashSet::new(),
        used: HashSet::new(),
        matched: Vec::new(),
    };

    // 1. By the tab id, where exactly one tab and one session have it.
    for space in &spaces {
        for (tab, id) in space.ids.iter().enumerate() {
            let Some(id) = *id else { continue };
            let saved = spaces
                .iter()
                .filter(|other| other.profile == space.profile)
                .flat_map(|other| &other.ids)
                .filter(|other| **other == Some(id))
                .count();
            let mut live = status.sessions.iter().filter(|s| {
                s.tab_id.as_deref() == Some(id) && s.binding.profile_id == space.profile
            });
            if let (1, Some(session), None) = (saved, live.next(), live.next()) {
                matcher.take(space, tab, session.id, By::TabId);
            }
        }
    }

    // A workspace of the layout can be one of the file when it has its name and
    // its sessions are of the same profile.
    let layout = status
        .layout
        .as_ref()
        .map_or(&[][..], |layout| &layout.workspaces);
    let mut named = Vec::new();
    for (s, space) in spaces.iter().enumerate() {
        for (l, laid) in layout.iter().enumerate() {
            let mut live = laid
                .tabs
                .iter()
                .filter_map(|slot| matcher.sessions.get(&slot.live?))
                .peekable();
            if laid.name == space.name
                && live.peek().is_some()
                && live.all(|info| info.binding.profile_id == space.profile)
            {
                named.push((s, l));
            }
        }
    }

    // 2. By place: the same number of tabs and the same folder at each.
    let same: Vec<(usize, usize)> = named
        .iter()
        .copied()
        .filter(|&(s, l)| {
            let folders = layout[l].tabs.iter().map(|slot| &slot.folder);
            folders.eq(spaces[s].folders.iter())
        })
        .collect();
    for (s, l) in only_pairs(&same) {
        for (tab, slot) in layout[l].tabs.iter().enumerate() {
            if let Some(session) = slot.live {
                matcher.take(&spaces[s], tab, session, By::Place);
            }
        }
    }

    // 3. By a folder that only one tab has on each side.
    let other: Vec<(usize, usize)> = named
        .into_iter()
        .filter(|&(s, l)| same.iter().all(|p| p.0 != s && p.1 != l))
        .collect();
    for (s, l) in only_pairs(&other) {
        let space = &spaces[s];
        for (tab, folder) in space.folders.iter().enumerate() {
            let saved = space.folders.iter().filter(|f| *f == folder).count();
            let mut slots = layout[l].tabs.iter().filter(|slot| slot.folder == *folder);
            if folder.is_none() || saved != 1 {
                continue;
            }
            if let (Some(slot), None) = (slots.next(), slots.next()) {
                if let Some(session) = slot.live {
                    matcher.take(space, tab, session, By::Folder);
                }
            }
        }
    }

    let mut unmatched_tabs = Vec::new();
    for space in &spaces {
        for tab in 0..space.ids.len() {
            let at = TabRef {
                desk: space.desk,
                workspace: space.workspace,
                tab,
            };
            if !matcher.tabs.contains(&at) {
                unmatched_tabs.push(at);
            }
        }
    }
    let mut new_tabs: Vec<Added> = status
        .sessions
        .iter()
        .filter(|s| s.exit.is_none() && !matcher.used.contains(&s.id))
        .map(|s| Added {
            session: s.id,
            profile: s.binding.profile_id.clone(),
            workspace: s.workspace.clone(),
            folder: s.folder.clone(),
        })
        .collect();
    new_tabs.sort_by_key(|added| added.session);
    matcher.matched.sort_by_key(|m| m.tab);
    Matching {
        matched: matcher.matched,
        unmatched_tabs,
        new_tabs,
    }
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
///
/// A tab program that has ended is not listed, and its terminal has no
/// foreground group any more.
pub fn stop_list(
    old: &Old,
    daemon_pid: u32,
    status: &DaemonStatus,
    processes: &dyn Processes,
) -> Result<StopList, String> {
    let all = processes
        .list()
        .filter(|all| !all.is_empty())
        .ok_or("cannot list the processes")?;
    let table: HashMap<u32, &Process> = all.iter().map(|p| (p.pid, p)).collect();
    let daemon = table
        .get(&daemon_pid)
        .filter(|daemon| daemon.uid == old.uid)
        .ok_or("the background program is not in the process table")?;
    let mut list = StopList::default();
    list.processes.push(Listed {
        pid: daemon.pid,
        uid: daemon.uid,
        started_us: daemon.started_us,
        kind: Kind::Daemon,
        session: None,
        wait_only: daemon.started_us == 0,
    });
    let looks = Looks {
        old,
        table: &table,
        processes,
        pauses_left: std::cell::Cell::new(PAUSES),
    };
    for info in status.sessions.iter().filter(|s| s.exit.is_none()) {
        // Only a child of the background program is a tab program: another one
        // got its id after it ended.
        let Some(tab) = info
            .pid
            .and_then(|pid| table.get(&pid))
            .filter(|tab| tab.ppid == daemon_pid)
        else {
            continue;
        };
        let mut members: Vec<&Process> = all
            .iter()
            .filter(|p| tab.foreground != 0 && p.pgid == tab.foreground && p.pid != tab.pid)
            .filter(|p| p.sid == tab.pid || p.sid == 0)
            .collect();
        members.sort_by_key(|p| p.pid);
        for process in std::iter::once(*tab).chain(members) {
            let kind = if process.pid == tab.pid {
                Kind::TabProgram
            } else {
                Kind::ForegroundJob
            };
            match looks.at(process, tab.pid) {
                Look::LeftOut(why) => list.excluded.push(Excluded {
                    pid: process.pid,
                    session: info.id,
                    why,
                }),
                look => list.processes.push(Listed {
                    pid: process.pid,
                    uid: process.uid,
                    started_us: process.started_us,
                    kind,
                    session: Some(info.id),
                    wait_only: matches!(look, Look::Unclear)
                        || process.uid != old.uid
                        || process.sid == 0
                        || process.started_us == 0,
                }),
            }
        }
    }
    Ok(list)
}

/// What one process of a tab is for the list.
enum Look {
    Stops,
    /// Something about it or its parents cannot be read.
    Unclear,
    LeftOut(Why),
}

struct Looks<'a> {
    old: &'a Old,
    table: &'a HashMap<u32, &'a Process>,
    processes: &'a dyn Processes,
    /// All files that cannot be read share these, so many of them hold nothing
    /// up for longer than one.
    pauses_left: std::cell::Cell<u32>,
}

/// About a second for all files together.
const PAUSES: u32 = 10;
const PAUSE: Duration = Duration::from_millis(100);

impl Looks<'_> {
    /// Looks at `process` and at its parents below the tab program.
    fn at(&self, process: &Process, tab: u32) -> Look {
        let mut next = process;
        let mut seen = HashSet::new();
        let mut unclear = false;
        loop {
            match self.one(next) {
                Look::LeftOut(why) => return Look::LeftOut(why),
                Look::Unclear => unclear = true,
                Look::Stops => {}
            }
            // The first process, and then each parent up to the tab program.
            if next.pid == tab || next.ppid == tab || next.ppid <= 1 || !seen.insert(next.pid) {
                break;
            }
            match self.table.get(&next.ppid) {
                Some(parent) => next = parent,
                None => {
                    unclear = true;
                    break;
                }
            }
        }
        if unclear {
            Look::Unclear
        } else {
            Look::Stops
        }
    }

    /// A file that cannot be read is read again a few times, but for all files
    /// together no longer than about a second: Claude Code may be writing it
    /// at this moment.
    fn job_again(&self, file: &Path, started_us: u64) -> Result<bool, ()> {
        loop {
            let seen = background_job(file, started_us);
            if seen.is_ok() {
                return seen;
            }
            let Some(left) = self.pauses_left.get().checked_sub(1) else {
                return seen;
            };
            self.pauses_left.set(left);
            self.processes.pause(PAUSE);
        }
    }

    fn one(&self, process: &Process) -> Look {
        let mut unclear = false;
        for folder in &self.old.claude_folders {
            let file = folder
                .join("sessions")
                .join(format!("{}.json", process.pid));
            match self.job_again(&file, process.started_us) {
                Ok(true) => return Look::LeftOut(Why::BackgroundJob),
                Ok(false) => {}
                Err(()) => unclear = true,
            }
        }
        match self.processes.args(process.pid) {
            Some(args) if is_service(&args) => Look::LeftOut(Why::Service),
            Some(_) if !unclear => Look::Stops,
            _ => Look::Unclear,
        }
    }
}

/// The service of Claude Code and its own children, as `claude_session` knows
/// them.
pub(crate) fn is_service(args: &[String]) -> bool {
    let [program, first, ..] = args else {
        return false;
    };
    let claude = Path::new(program)
        .file_name()
        .is_some_and(|name| name == "claude")
        || program.contains("/claude/");
    claude && matches!(first.as_str(), "daemon" | "bg-pty-host" | "bg-spare")
}

/// Whether the session file says that the process is a background job. A file
/// of an earlier process with this id says nothing. `Err` is a file that is
/// there and cannot be understood.
pub(crate) fn background_job(file: &Path, started_us: u64) -> Result<bool, ()> {
    match fs::metadata(file) {
        Ok(found) if found.is_file() && found.len() <= SESSION_FILE_LIMIT => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        _ => return Err(()),
    }
    let bytes = fs::read(file).map_err(drop)?;
    let session: Value = serde_json::from_slice(&bytes).map_err(drop)?;
    let written = session["procStart"].as_str();
    Ok(session["kind"] == "bg" && written.is_none_or(|w| same_start(w, started_us)))
}

/// Whether `written` can be the start time of the process. Claude Code writes
/// it in UTC; local time is accepted too. Another form says nothing.
pub(crate) fn same_start(written: &str, started_us: u64) -> bool {
    let words = |text: &str| {
        text.split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let written = words(written);
    if written.len() != 5 || started_us == 0 {
        return true;
    }
    let second = started_us / 1_000_000;
    (second.saturating_sub(1)..=second + 1).any(|second| {
        [false, true]
            .iter()
            .any(|&local| words(&time_text(second, local)) == written)
    })
}

fn time_text(second: u64, local: bool) -> String {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let time = libc::time_t::try_from(second).unwrap_or_default();
    // SAFETY: an all-zero `tm` is valid, and both pointers are to locals.
    let tm = unsafe {
        let mut tm: libc::tm = zeroed();
        if local {
            libc::localtime_r(&time, &mut tm);
        } else {
            libc::gmtime_r(&time, &mut tm);
        }
        tm
    };
    let name = |names: &[&'static str], at: i32| {
        usize::try_from(at)
            .ok()
            .and_then(|at| names.get(at).copied())
            .unwrap_or("?")
    };
    format!(
        "{} {} {:>2} {:02}:{:02}:{:02} {}",
        name(&DAYS, tm.tm_wday),
        name(&MONTHS, tm.tm_mon),
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec,
        tm.tm_year + 1900
    )
}

/// A start time in the form of `LC_ALL=C ps -o lstart`, in local time.
pub fn ps_time(started_us: u64) -> String {
    time_text(started_us / 1_000_000, true)
}

/// The process table of this Mac.
#[derive(Clone, Copy, Debug, Default)]
pub struct MacProcesses;

/// Fills a structure of `proc_pidinfo`. `None` when the system does not.
///
/// # Safety
///
/// All zeros must be a value of `T`, and `T` the structure of `flavor`.
unsafe fn pid_info<T>(pid: libc::c_int, flavor: libc::c_int) -> Option<T> {
    // SAFETY: the caller's promise, and the size passed is that of the buffer.
    unsafe {
        let mut info: T = zeroed();
        let size = size_of::<T>() as libc::c_int;
        let read = libc::proc_pidinfo(pid, flavor, 0, (&raw mut info).cast(), size);
        (read == size).then_some(info)
    }
}

/// The text of a name that the system ends with a zero byte.
fn short_name(chars: &[libc::c_char]) -> String {
    let bytes: Vec<u8> = chars
        .iter()
        .map(|&c| c as u8)
        .take_while(|&c| c != 0)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

impl MacProcesses {
    /// What the system says about one process. `None` when it has ended. Of a
    /// process of another user it says no start time and no foreground group.
    pub fn one(&self, pid: u32) -> Option<Process> {
        let id = libc::pid_t::try_from(pid).ok().filter(|&id| id > 0)?;
        // SAFETY: `getsid` has no preconditions.
        let sid = u32::try_from(unsafe { libc::getsid(id) }).unwrap_or(0);
        // SAFETY: plain C structures that match their flavors.
        unsafe {
            if let Some(info) = pid_info::<libc::proc_bsdinfo>(id, libc::PROC_PIDTBSDINFO) {
                if info.pbi_status == libc::SZOMB {
                    return None;
                }
                let name = short_name(&info.pbi_name);
                return Some(Process {
                    pid,
                    ppid: info.pbi_ppid,
                    pgid: info.pbi_pgid,
                    sid,
                    uid: info.pbi_uid,
                    foreground: if info.e_tpgid < NO_GROUP {
                        info.e_tpgid
                    } else {
                        0
                    },
                    started_us: info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec,
                    name: if name.is_empty() {
                        short_name(&info.pbi_comm)
                    } else {
                        name
                    },
                });
            }
            let info = pid_info::<libc::proc_bsdshortinfo>(id, libc::PROC_PIDT_SHORTBSDINFO)?;
            (info.pbsi_status != libc::SZOMB).then(|| Process {
                pid,
                ppid: info.pbsi_ppid,
                pgid: info.pbsi_pgid,
                sid,
                uid: info.pbsi_uid,
                foreground: 0,
                started_us: 0,
                name: short_name(&info.pbsi_comm),
            })
        }
    }
}

impl Processes for MacProcesses {
    fn list(&self) -> Option<Vec<Process>> {
        #[cfg(test)]
        claude_session::counted::add(&claude_session::counted::TABLES);
        // All ids, also those of other users, for which `list_pid_ppid` of
        // `claude_session` has nothing.
        // SAFETY: a null buffer asks for the count only.
        let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        let mut pids = vec![0 as libc::pid_t; usize::try_from(count).ok()? + 64];
        let size = libc::c_int::try_from(size_of_val(pids.as_slice())).ok()?;
        // SAFETY: the size passed is that of the buffer.
        let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), size) };
        pids.truncate(usize::try_from(count).ok()?);
        let all: Vec<Process> = pids
            .into_iter()
            .filter_map(|pid| self.one(u32::try_from(pid).ok()?))
            .collect();
        (!all.is_empty()).then_some(all)
    }

    fn args(&self, pid: u32) -> Option<Vec<String>> {
        Some(claude_session::process_args(pid)).filter(|args| !args.is_empty())
    }

    /// Without the list of all processes.
    fn start(&self, pid: u32) -> Option<u64> {
        known_start(&self.one(pid)?)
    }

    fn program(&self, pid: u32) -> Option<PathBuf> {
        let pid = libc::c_int::try_from(pid).ok()?;
        let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        // SAFETY: the length passed is that of the buffer.
        let read =
            unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
        buffer.truncate(usize::try_from(read).ok().filter(|&read| read > 0)?);
        Some(std::ffi::OsString::from_vec(buffer).into())
    }
}

/// The variables of a tab of the old app. A start from such a tab with `open`
/// inherits them, and they would name the old socket.
#[must_use]
pub fn inherited(
    names: impl IntoIterator<Item = std::ffi::OsString>,
    current: &Names,
    old: &Names,
) -> Vec<std::ffi::OsString> {
    if current == old {
        return Vec::new();
    }
    names
        .into_iter()
        .filter(|name| name.to_string_lossy().starts_with(old.var_prefix))
        .collect()
}

/// Whether the background program of the old app is a parent of `pid`: it was
/// started in an old tab, and would end with it.
#[must_use]
pub fn runs_in_old_tab(old: &Old, processes: &dyn Processes, pid: u32) -> bool {
    let table = processes.list().unwrap_or_default();
    let parent = |pid| table.iter().find(|p| p.pid == pid).map(|p| p.ppid);
    // The table was read once, so a circle in it would never end.
    std::iter::successors(parent(pid), |pid| parent(*pid))
        .take(table.len())
        .any(|pid| {
            processes
                .program(pid)
                .is_some_and(|file| file.file_name() == Some(old.program.as_ref()))
                && role(processes.args(pid).as_deref()) == Role::Daemon
        })
}
