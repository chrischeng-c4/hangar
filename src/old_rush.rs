//! The rush daemon of the old installation (docs/rename.md, 1.3 and 4.5):
//! stopping it, and giving its state to the new one.
//!
//! The order: [`stop_old_rush`], then [`start_importing`] with what it
//! returned, before anything else starts the new daemon. Which folder the old
//! daemon used can only be seen before it is stopped, so the stop says it.
//!
//! These functions wait for a daemon that answers late, in the worst case for
//! minutes. None of them may run on the thread that draws the window.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::mem::size_of;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::old_install::{
    background_job, claude_folders, is_service, MacProcesses, Process, Processes,
};
use crate::rush_bridge::RushDirs;
use crate::{names, peer};

/// How long an answer and the end of the daemon are waited for.
const WAITS: Waits = Waits {
    answer: Duration::from_secs(30),
    // It wants 10 s without work.
    idle: Duration::from_secs(15),
    end: Duration::from_secs(30),
};
/// The longest answer that is read.
const ANSWER_LIMIT: u64 = 16 << 20;
/// The first rush that knows `--import-state`.
const IMPORTS_SINCE: [u64; 3] = [0, 7, 1];
/// Counters that are this much newer than the state were written by a daemon
/// that keeps no state.
const LATER: Duration = Duration::from_secs(60);
/// The pause before a daemon that is not idle is asked again.
const ASK_AGAIN: Duration = Duration::from_millis(500);
/// How often a process that lives and cannot be read is tried.
const READS: u32 = 20;

/// What became of the old rush daemon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stopped {
    Stopped,
    /// No signal was sent, or it did not end. The reason.
    LeftRunning(String),
}

/// What the stop of the old daemons left behind.
pub struct OldRush {
    pub stopped: Stopped,
    source: Option<PathBuf>,
}

impl OldRush {
    /// The folder to import from. The caller saves it with `stopped` before
    /// anything else: once the daemon is gone, a second stop cannot see which
    /// folder it used.
    pub fn source(&self) -> Option<&Path> {
        self.source.as_deref()
    }

    /// What a stop returned, from the values that were saved.
    pub fn restore(stopped: Stopped, source: Option<PathBuf>) -> Self {
        Self { stopped, source }
    }
}

/// What the new daemon says that it did with the old state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Import {
    Ok,
    None,
    Locked,
    Invalid,
}

#[derive(Clone, Copy)]
struct Waits {
    answer: Duration,
    /// How long a daemon of protocol 2 is asked again while it is not idle
    /// enough to stop.
    idle: Duration,
    end: Duration,
}

/// The process table. A test changes what it says.
trait Table {
    fn list(&self) -> Option<Vec<Process>>;
    fn one(&self, pid: u32) -> Option<Process>;
    /// `None` when the read fails.
    fn launch(&self, pid: u32) -> Option<Launch>;
    /// Whether `process`, started with `args`, is a service of Claude Code or
    /// a background job (its session file is in one of `folders`).
    fn background(&self, process: &Process, args: &[String], folders: &[PathBuf]) -> bool {
        is_background(process, args, folders)
    }
}

/// An unreadable session file counts as a background job.
fn is_background(process: &Process, args: &[String], folders: &[PathBuf]) -> bool {
    is_service(args)
        || folders.iter().any(|folder| {
            let file = folder
                .join("sessions")
                .join(format!("{}.json", process.pid));
            background_job(&file, process.started_us) != Ok(false)
        })
}

/// What a process was started with, as far as it matters here.
struct Launch {
    args: Vec<OsString>,
    rush_dir: Environment,
}

#[derive(Debug, PartialEq, Eq)]
enum Environment {
    /// macOS does not show it.
    Hidden,
    /// The value of `RUSH_DAEMON_DIR`. Nothing else of it is kept: an
    /// environment can hold secrets.
    Shown(Option<OsString>),
}

struct Report {
    stopped: Stopped,
    /// Whether a daemon ran there.
    ran: bool,
    /// The processes whose environment macOS hides.
    hidden: usize,
}

struct Mac;

impl Table for Mac {
    fn list(&self) -> Option<Vec<Process>> {
        MacProcesses.list()
    }

    fn one(&self, pid: u32) -> Option<Process> {
        MacProcesses.one(pid)
    }

    fn launch(&self, pid: u32) -> Option<Launch> {
        let mut name = [
            libc::CTL_KERN,
            libc::KERN_PROCARGS2,
            libc::c_int::try_from(pid).ok()?,
        ];
        // The size that the system names beforehand can be too small.
        let mut size = argument_space()?;
        let mut buffer = vec![0u8; size];
        // SAFETY: `size` is the length of `buffer`.
        let read = unsafe {
            libc::sysctl(
                name.as_mut_ptr(),
                3,
                buffer.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if read != 0 {
            return None;
        }
        buffer.truncate(size);
        parse_launch(&buffer)
    }
}

/// The longest that the arguments and the environment of a process can be.
fn argument_space() -> Option<usize> {
    let mut name = [libc::CTL_KERN, libc::KERN_ARGMAX];
    let mut space: libc::c_int = 0;
    let mut size = size_of::<libc::c_int>();
    // SAFETY: `size` is the length of `space`.
    let read = unsafe {
        libc::sysctl(
            name.as_mut_ptr(),
            2,
            (&raw mut space).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    usize::try_from(space).ok().filter(|_| read == 0)
}

/// Reads a process, also one that changes its program or ends just now: then
/// the read fails for a moment. `Err` when the process lives and cannot be
/// read.
fn read_launch(table: &dyn Table, pid: u32) -> Result<Option<Launch>, ()> {
    for _ in 0..READS {
        if let Some(launch) = table.launch(pid) {
            return Ok(Some(launch));
        }
        if table.one(pid).is_none() {
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(50));
    }
    Err(())
}

/// `KERN_PROCARGS2`: the number of arguments, the program, zero bytes, the
/// arguments and then the environment, each ended by a zero byte.
fn parse_launch(buffer: &[u8]) -> Option<Launch> {
    let (count, rest) = buffer.split_first_chunk::<{ size_of::<libc::c_int>() }>()?;
    let count = usize::try_from(libc::c_int::from_ne_bytes(*count)).ok()?;
    // The program ends with a zero byte, and more of them follow up to a
    // multiple of eight. The first argument may be empty, so they are counted.
    let program = rest.iter().position(|&b| b == 0)?;
    let rest = rest.get((program + 1).next_multiple_of(8)..)?;
    let mut words = rest.split(|&b| b == 0);
    let args: Vec<OsString> = words
        .by_ref()
        .take(count)
        .map(|word| OsString::from_vec(word.to_vec()))
        .collect();
    let mut shown = false;
    let mut rush_dir = None;
    for word in words.take_while(|word| !word.is_empty()) {
        shown = true;
        if let Some(value) = word.strip_prefix(b"RUSH_DAEMON_DIR=") {
            rush_dir = Some(OsString::from_vec(value.to_vec()));
        }
    }
    let rush_dir = if shown {
        Environment::Shown(rush_dir)
    } else {
        Environment::Hidden
    };
    Some(Launch { args, rush_dir })
}

/// Stops the rush daemons of the old installation of `channel`, the file name
/// of its program, with a request of their own or with `SIGTERM`, never with
/// `SIGKILL`. `tmp` is `/tmp`.
///
/// Call it only after all old tabs have ended: it does not check that. A
/// running tab would go on without its daemon.
///
/// It can wait for minutes. Never call it on the thread that draws the window.
pub fn stop_old_rush(home: &Path, tmp: &Path, channel: &str) -> OldRush {
    take_over(home, tmp, channel, &Mac, WAITS)
}

fn take_over(home: &Path, tmp: &Path, channel: &str, table: &dyn Table, waits: Waits) -> OldRush {
    let uid = peer::own_uid();
    let mut left = Vec::new();
    let mut folders = Vec::new();
    let claude = claude_folders(home, [names::OLD.cli, names::CLI]);
    for dirs in old_runtime_dirs(home, tmp, channel, uid) {
        let report = stop(&dirs, table, waits, Some(&claude));
        if report.hidden > 0 {
            eprintln!(
                "{}: old rush daemon: {}",
                names::CLI,
                hidden_note(report.hidden)
            );
        }
        let stayed = report.stopped != Stopped::Stopped;
        if let Stopped::LeftRunning(why) = report.stopped {
            // Each reason says where it comes from.
            left.push(format!("{}: {why}", dirs.daemon.display()));
        }
        folders.push((dirs.daemon, report.ran, stayed));
    }
    if !folders.iter().any(|(_, ran, _)| *ran) {
        eprintln!("{}: no old rush daemon ran", names::CLI);
    }
    OldRush {
        source: import_source(home, tmp, channel, uid, &folders),
        stopped: if left.is_empty() {
            Stopped::Stopped
        } else {
            Stopped::LeftRunning(left.join("; "))
        },
    }
}

fn hidden_note(hidden: usize) -> String {
    format!(
        "macOS hid the environment of {hidden} processes, so it is not known whether they use it"
    )
}

/// `claude`: where the session files of Claude Code are. `None` looks for no
/// background conversation.
fn stop(dirs: &RushDirs, table: &dyn Table, waits: Waits, claude: Option<&[PathBuf]>) -> Report {
    let mut hidden = 0;
    let (stopped, ran) = match try_stop(&dirs.daemon, table, waits, claude, &mut hidden) {
        Ok(ran) => (Stopped::Stopped, ran),
        Err(why) if hidden > 0 => (
            Stopped::LeftRunning(format!("{why}; {}", hidden_note(hidden))),
            true,
        ),
        Err(why) => (Stopped::LeftRunning(why), true),
    };
    Report {
        stopped,
        ran,
        hidden,
    }
}

/// `Ok(false)` when no daemon runs in `dir`.
fn try_stop(
    dir: &Path,
    table: &dyn Table,
    waits: Waits,
    claude: Option<&[PathBuf]>,
    hidden: &mut usize,
) -> Result<bool, String> {
    let deadline = Instant::now() + waits.answer;
    let Some((pid, status)) = ask(dir, &json!({"op": "status"}), deadline)? else {
        return Ok(false);
    };
    // Who it is. Nothing is asked of it or sent to it before this.
    if status["daemon_pid"].as_u64() != Some(pid.into()) {
        return Err(format!(
            "process {pid} listens, but says that it is another one"
        ));
    }
    let mut written = String::new();
    if let Ok(file) = open_file(&dir.join("daemon.pid")) {
        let _ = file.take(32).read_to_string(&mut written);
    }
    if written.trim().parse() != Ok(pid) {
        return Err(format!("daemon.pid does not name process {pid}"));
    }
    let uid = peer::own_uid();
    let daemon = table
        .one(pid)
        .filter(|daemon| daemon.uid == uid && daemon.started_us != 0)
        .ok_or_else(|| format!("process {pid} is not a process of this user"))?;
    if !idle(&status) {
        return Err("it runs commands".into());
    }
    let of_protocol_2 = status["build"]["protocol_version"] == 2;
    // A daemon of protocol 2 refuses new requests once it is prepared. One of
    // protocol 1 does not, and a request in its pool of threads is cut by the
    // signal and then sent again by the client.
    unused(dir, pid, table, claude.filter(|_| !of_protocol_2), hidden)?;
    let ended = end_daemon(dir, &daemon, of_protocol_2, table, waits);
    if ended.is_err() && of_protocol_2 {
        // A prepared daemon refuses all other requests for 10 s.
        cancel(dir, pid, waits);
    }
    ended.map(|()| true)
}

/// Ends the daemon that `try_stop` has identified.
fn end_daemon(
    dir: &Path,
    daemon: &Process,
    of_protocol_2: bool,
    table: &dyn Table,
    waits: Waits,
) -> Result<(), String> {
    let pid = daemon.pid;
    let mut asked = false;
    if of_protocol_2 {
        asked = ask_to_stop(dir, pid, waits);
        if !asked {
            // The wait was long enough for a new command to start.
            let deadline = Instant::now() + waits.answer;
            match ask(dir, &json!({"op": "status"}), deadline)? {
                None => return Ok(()),
                Some((from, now)) if from == pid && idle(&now) => {}
                Some(_) => return Err("it runs commands".into()),
            }
        }
    }
    let same = || {
        table
            .one(pid)
            .is_some_and(|now| now.uid == daemon.uid && now.started_us == daemon.started_us)
    };
    // SAFETY: the process that listened on the socket of this folder, read
    // again directly before the signal.
    if !asked && same() && unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) } != 0 {
        let error = io::Error::last_os_error();
        if same() {
            return Err(format!("cannot signal process {pid}: {error}"));
        }
    }
    let until = Instant::now() + waits.end;
    while same() || locked(dir) {
        if Instant::now() >= until {
            return Err(format!("process {pid} was told to stop and has not ended"));
        }
        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// Takes back a `prepare_upgrade`. A daemon that does not answer forgets it by
/// itself after 10 s.
fn cancel(dir: &Path, pid: u32, waits: Waits) {
    let deadline = Instant::now() + waits.answer;
    let _ = ask(dir, &json!({"op": "cancel_upgrade", "pid": pid}), deadline);
}

/// Asks a daemon of protocol 2 to stop by its own request. It refuses while it
/// was not idle for 10 s, so it is asked again for a limited time. `false` when
/// it does not take the request.
fn ask_to_stop(dir: &Path, pid: u32, waits: Waits) -> bool {
    let until = Instant::now() + waits.idle;
    loop {
        let deadline = Instant::now() + waits.answer;
        let reply = |op: &str| {
            ask(dir, &json!({"op": op, "pid": pid}), deadline)
                .ok()
                .flatten()
                .filter(|(from, _)| *from == pid)
                .map_or(Value::Null, |(_, reply)| reply)
        };
        let mut answer = reply("prepare_upgrade");
        if answer["ok"] == true {
            answer = reply("shutdown_for_upgrade");
            if answer["ok"] == true {
                return true;
            }
            // It stays prepared and would refuse the next request.
            reply("cancel_upgrade");
        }
        if answer["error"] != "busy" || Instant::now() >= until {
            return false;
        }
        thread::sleep(ASK_AGAIN);
    }
}

/// Whether `status` shows that no command and no request is on its way. What
/// it does not say counts as running. A daemon of protocol 1 has no
/// `active_commands` and no `http_pending`.
fn idle(status: &Value) -> bool {
    let none = |value: &Value| value.as_u64() == Some(0);
    let of_protocol_2 = status["build"]["protocol_version"] == 2;
    let quiet = |name: &str| status.get(name).map_or(!of_protocol_2, none);
    status["ok"] == true
        && none(&status["gate_active"])
        && none(&status["gate_queued"])
        && quiet("active_commands")
        && quiet("http_pending")
        && status["sessions"]
            .as_array()
            .is_some_and(|all| all.iter().all(|session| none(&session["active_cmds"])))
}

/// That no other program of this user uses the daemon folder `dir`.
///
/// macOS hides the environment of its own programs. Such a process counts in
/// `hidden`, and only its arguments can show that it uses the folder. One
/// that hangs below a program with the folder is covered by that program.
fn unused(
    dir: &Path,
    daemon: u32,
    table: &dyn Table,
    background: Option<&[PathBuf]>,
    hidden: &mut usize,
) -> Result<(), String> {
    let all = table
        .list()
        .filter(|all| !all.is_empty())
        .ok_or("cannot list the processes, so it may be in use")?;
    // The daemon and what it started.
    let mut own = HashSet::from([daemon]);
    loop {
        let more: Vec<u32> = all
            .iter()
            .filter(|p| own.contains(&p.ppid) && !own.contains(&p.pid))
            .map(|p| p.pid)
            .collect();
        if more.is_empty() {
            break;
        }
        own.extend(more);
    }
    let real = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let names = |word: &OsStr| names_folder(word, dir) || names_folder(word, &real);
    let uid = peer::own_uid();
    let mut user = None;
    for process in &all {
        let pid = process.pid;
        if process.uid != uid || pid == std::process::id() || own.contains(&pid) {
            continue;
        }
        let launch = match read_launch(table, pid) {
            Ok(Some(launch)) => launch,
            Ok(None) => continue,
            Err(()) => {
                user.get_or_insert(format!(
                    "process {pid} ({}) cannot be read, so it may use the folder",
                    process.name
                ));
                continue;
            }
        };
        // A conversation of Claude in the background can send a request at any
        // moment, and it may not carry the folder. A quiet moment proves
        // nothing: a request lives for milliseconds.
        let service = background.is_some_and(|folders| {
            let args: Vec<String> = launch
                .args
                .iter()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect();
            table.background(process, &args, folders)
        });
        if service {
            return Err(format!(
                "a background conversation of Claude may still use it: process {pid} ({})",
                process.name
            ));
        }
        let uses = match &launch.rush_dir {
            Environment::Shown(value) => value.as_ref().is_some_and(|value| {
                fs::canonicalize(value).unwrap_or_else(|_| value.into()) == real
            }),
            Environment::Hidden => {
                *hidden += 1;
                launch.args.iter().any(|arg| names(arg))
            }
        };
        if uses {
            user.get_or_insert(format!(
                "process {pid} ({}) still uses its folder",
                process.name
            ));
        }
    }
    user.map_or(Ok(()), Err)
}

/// Whether `word` holds the path `folder`, not only the start of another name.
fn names_folder(word: &OsStr, folder: &Path) -> bool {
    let (word, folder) = (word.as_bytes(), folder.as_os_str().as_bytes());
    if folder.is_empty() {
        return false;
    }
    word.windows(folder.len()).enumerate().any(|(at, part)| {
        part == folder
            && word
                .get(at + folder.len())
                .is_none_or(|next| b"/:;\"' ".contains(next))
    })
}

/// Opens a regular file to read it. A pipe or a link of this name is refused
/// and never waited for.
fn open_file(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)?;
    if file.metadata()?.is_file() {
        Ok(file)
    } else {
        Err(io::ErrorKind::InvalidInput.into())
    }
}

/// Whether a daemon holds the lock of `dir`. What cannot be tried counts as
/// held.
pub(crate) fn locked(dir: &Path) -> bool {
    let file = match open_file(&dir.join("daemon.lock")) {
        Ok(file) => file,
        Err(error) => return error.kind() != io::ErrorKind::NotFound,
    };
    // SAFETY: the descriptor is open. Closing it gives the lock back.
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) != 0 }
}

/// Sends one request to the daemon of `dir`. The answer comes with the process
/// at the other end. `Ok(None)` when there is no daemon: nobody listens and
/// nobody holds the lock. A late answer is waited for until `deadline`.
fn ask(dir: &Path, request: &Value, deadline: Instant) -> Result<Option<(u32, Value)>, String> {
    let socket = dir.join("rpc.sock");
    let stream = loop {
        match peer::connect(&socket) {
            Ok(stream) => break stream,
            Err(error) if peer::refused(&error) => return Err(error.to_string()),
            Err(_) if !locked(dir) => return Ok(None),
            // It starts, ends or is too busy to take one more.
            Err(error) if Instant::now() >= deadline => {
                return Err(format!("it holds its lock and cannot be reached: {error}"))
            }
            Err(_) => thread::sleep(Duration::from_millis(50)),
        }
    };
    exchange(&stream, request, deadline)
        .map(Some)
        .map_err(|error| format!("it did not answer: {error}"))
}

fn exchange(stream: &UnixStream, request: &Value, deadline: Instant) -> io::Result<(u32, Value)> {
    let left = || {
        Some(deadline.saturating_duration_since(Instant::now()))
            .filter(|left| !left.is_zero())
            .ok_or(io::Error::from(io::ErrorKind::TimedOut))
    };
    // While the connection is surely open: the daemon closes it after it has
    // answered.
    let pid = peer_pid(stream)?;
    stream.set_write_timeout(Some(left()?))?;
    let mut to = stream;
    to.write_all(format!("{request}\n").as_bytes())?;
    let mut from = BufReader::new(stream).take(ANSWER_LIMIT);
    let mut line = Vec::new();
    while !line.ends_with(b"\n") {
        // This fails when the daemon has already closed the connection. A read
        // does not block then.
        let _ = stream.set_read_timeout(Some(left()?));
        let buffer = from.fill_buf()?;
        if buffer.is_empty() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let taken = buffer
            .iter()
            .position(|&b| b == b'\n')
            .map_or(buffer.len(), |at| at + 1);
        line.extend_from_slice(&buffer[..taken]);
        from.consume(taken);
    }
    Ok((pid, serde_json::from_slice(&line)?))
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

/// The runtime folders in which a daemon of the old installation can run.
/// `channel` is the file name of its program, and `tmp` is `/tmp`.
pub fn old_runtime_dirs(home: &Path, tmp: &Path, channel: &str, uid: u32) -> Vec<RushDirs> {
    let mut dirs = vec![
        RushDirs::under(
            home.join("Library/Application Support")
                .join(channel)
                .join("rush"),
        ),
        RushDirs::under(home.join(format!(".{channel}/rush"))),
    ];
    // Versions before 0.6.0, which had no Preview channel.
    if channel == names::OLD.cli {
        dirs.push(RushDirs::under(tmp.join(format!("{channel}-rush-{uid}"))));
    }
    dirs
}

/// The folder to give to `--import-state`. `folders` says of each runtime
/// folder whether its daemon ran and whether it stayed. A daemon that ran and
/// is stopped wins, then one that stayed (the new one starts empty and says
/// `locked`), then the folder written last.
fn import_source(
    home: &Path,
    tmp: &Path,
    channel: &str,
    uid: u32,
    folders: &[(PathBuf, bool, bool)],
) -> Option<PathBuf> {
    // Only of regular files; nothing is opened.
    let written = |file: PathBuf| {
        fs::symlink_metadata(file)
            .ok()
            .filter(fs::Metadata::is_file)
            .and_then(|found| found.modified().ok())
    };
    let old_tmp = tmp.join(format!("{channel}-rush-{uid}"));
    folders
        .iter()
        .filter_map(|(runtime, ran, stayed)| {
            // rush kept the state of the folder in `/tmp` somewhere else.
            let state = if *runtime == old_tmp {
                home.join("Library/Application Support/Rush").join(channel)
            } else {
                runtime.join("state")
            };
            let of_state = written(state.join("state.json"))
                .or_else(|| written(state.join("state.previous.json")));
            let of_counters = written(runtime.join("stats.json"));
            let (at, folder) = match (of_state, of_counters) {
                (Some(at), Some(later)) if later > at + LATER => (Some(later), runtime.clone()),
                (Some(at), _) => (Some(at), state),
                (None, Some(at)) => (Some(at), runtime.clone()),
                // A daemon that ran and has written nothing.
                (None, None) if *ran => (None, runtime.clone()),
                (None, None) => return None,
            };
            Some(((*ran, !*stayed, at), folder))
        })
        .max_by_key(|(order, _)| *order)
        .map(|(_, folder)| folder)
}

/// Starts the new daemon in `dir` with the state that `old` names, before
/// anything else starts one there, and says what it did with it. A daemon that
/// already runs there is only asked. The old folder is not changed, except for
/// the lock file that the new daemon may make there.
///
/// `None` when nothing can be said: `rush` is older than 0.7.1, which ends at
/// the option, or it did not start or answer. The caller then starts the
/// daemon as always.
///
/// It can wait for minutes. Never call it on the thread that draws the window.
pub fn start_importing(dir: &Path, rush: &Path, old: &OldRush) -> Option<Import> {
    let source = old.source.as_deref();
    let deadline = Instant::now() + WAITS.answer;
    if let Some(status) = ask(dir, &json!({"op": "status"}), deadline).ok()? {
        return imported(&status.1);
    }
    let Some(source) = source else {
        return Some(Import::None);
    };
    if version(rush, deadline)? < IMPORTS_SINCE {
        return None;
    }
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .ok()?;
    let mut child = Command::new(rush)
        .arg("--daemon")
        .arg("--dir")
        .arg(dir)
        .arg("--import-state")
        .arg(source)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + WAITS.answer;
    let answer = loop {
        let ended = !matches!(child.try_wait(), Ok(None));
        match ask(dir, &json!({"op": "status"}), deadline) {
            Ok(Some((_, status))) => break imported(&status),
            _ if ended || Instant::now() >= deadline => break None,
            _ => thread::sleep(Duration::from_millis(50)),
        }
    };
    // It stays. Wait for it on a thread of its own, so that it leaves no
    // zombie.
    thread::spawn(move || {
        let _ = child.wait();
    });
    answer
}

/// What the daemon in `dir` says that it took over at its start.
pub fn import_result(dir: &Path) -> Option<Import> {
    let deadline = Instant::now() + WAITS.answer;
    let status = ask(dir, &json!({"op": "status"}), deadline).ok()??;
    imported(&status.1)
}

fn imported(status: &Value) -> Option<Import> {
    match status["import"].as_str()? {
        "ok" => Some(Import::Ok),
        "none" => Some(Import::None),
        "locked" => Some(Import::Locked),
        "invalid" => Some(Import::Invalid),
        _ => None,
    }
}

/// The version of `rush`, or `None` when it is not known. A busy Mac starts a
/// program late, so this waits longer than the version in the settings does,
/// but never longer than until `deadline`: a program that does not end is
/// killed and not waited for, and a child of it that holds the pipe does not
/// hold this.
fn version(rush: &Path, deadline: Instant) -> Option<[u64; 3]> {
    let mut child = Command::new(rush)
        .args(["--version", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let fd = out.as_raw_fd();
    // SAFETY: `fd` is the open pipe that `out` owns.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    // SAFETY: as above.
    let nonblocking =
        flags >= 0 && unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == 0;
    let mut bytes = Vec::new();
    let mut ended = false;
    let finished = nonblocking
        && loop {
            let mut chunk = [0u8; 512];
            match out.read(&mut chunk) {
                // The end of its output.
                Ok(0) => break true,
                Ok(n) => bytes.extend_from_slice(&chunk[..n]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    // The program has ended and what it wrote is read: a
                    // child of it may still hold the pipe.
                    if ended {
                        break true;
                    }
                    ended = !matches!(child.try_wait(), Ok(None));
                    if !ended {
                        if Instant::now() >= deadline {
                            break false;
                        }
                        thread::sleep(Duration::from_millis(10));
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break false,
            }
            if bytes.len() > 4096 {
                break false;
            }
        };
    // The program is reaped by a thread of its own: when the system holds it,
    // the wait never ends.
    let _ = child.kill();
    thread::spawn(move || {
        let _ = child.wait();
    });
    if !finished {
        return None;
    }
    let line = String::from_utf8(bytes).ok()?;
    let answer: Value = serde_json::from_str(&line).ok()?;
    let mut parts = answer["version"]
        .as_str()?
        .split(['-', '+'])
        .next()?
        .split('.')
        .map(str::parse);
    let version = [parts.next()?, parts.next()?, parts.next()?];
    match version {
        [Ok(major), Ok(minor), Ok(patch)] => Some([major, minor, patch]),
        _ => None,
    }
}

#[cfg(test)]
#[path = "old_rush_tests.rs"]
mod tests;
