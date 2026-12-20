//! Zero-subprocess detection of the Claude Code session running under a tab's
//! shell process tree.
//!
//! Claude Code records its active session metadata in
//! `$HOME/.claude/sessions/<pid>.json` as `{"sessionId": "<id>", ...}`. We walk
//! the macOS process tree rooted at the tab's shell PID via `libproc`
//! (`proc_listpids` + `proc_pidinfo(PROC_PIDTBSDINFO)`) and read any matching
//! `<pid>.json` without spawning subprocesses.
//!
//! Which conversation is the tab's was checked with Claude Code 2.1.353, on
//! fields that are not documented:
//! - `←` moves a conversation to a job of the background service. The file of
//!   the terminal gets `parkedJobId`, the job's file has that `jobId`, and new
//!   turns are written to the job's transcript. The field stays when the person
//!   returns to the terminal, which then shows the job. Which value it has
//!   after another session is opened from that view was not established.
//! - `claude attach`, and `claude --resume` of a running job, write no file.
//! - The service is one process for all jobs, under whichever tab started it.
//!   It and its jobs lead their own process groups, so closing a tab or
//!   stopping `hangard`, which signal groups of the terminal, leaves them.
//! - `claude -p` writes a file with an `entrypoint` of `sdk-cli`.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_int;
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::{Read, Seek, SeekFrom};
use std::mem::{size_of, zeroed};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::Value;

const MAX_SESSION_ID_LEN: usize = 128;
const PROC_ALL_PIDS: u32 = 1;

/// Active Claude Code session metadata parsed from `$HOME/.claude/sessions/<pid>.json`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ClaudeSessionInfo {
    pub id: String,
    pub name: Option<String>,
}

/// Validates that `id` is a safe Claude Code session identifier:
/// non-empty, at most 128 bytes, containing only ASCII alphanumeric characters,
/// `'-'`, or `'_'` (preventing any shell metacharacter injection when written
/// to a tab's PTY as `claude --resume <id>`).
pub fn is_valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_SESSION_ID_LEN
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[cfg(test)]
thread_local! {
    static TEST_SESSIONS_DIR: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

/// Test seam: replaces the default Claude sessions folder for this thread.
#[cfg(test)]
pub(crate) fn set_test_sessions_dir(dir: Option<PathBuf>) {
    TEST_SESSIONS_DIR.with(|d| *d.borrow_mut() = dir);
}

/// Default Claude Code sessions metadata directory (`$HOME/.claude/sessions`).
pub fn default_sessions_dir() -> Option<PathBuf> {
    #[cfg(test)]
    {
        if let Some(dir) = TEST_SESSIONS_DIR.with(|d| d.borrow().clone()) {
            return Some(dir);
        }
    }
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty())?;
    Some(PathBuf::from(home).join(".claude/sessions"))
}

/// Detects the active Claude Code session running in `shell_pid` or any of
/// its live descendant processes using the default `$HOME/.claude/sessions`
/// directory.
pub fn for_process_tree(shell_pid: u32) -> Option<ClaudeSessionInfo> {
    let sessions_dir = default_sessions_dir()?;
    for_process_tree_in(shell_pid, &sessions_dir)
}

/// Detects the active Claude Code session running in `shell_pid` or any of
/// its live descendant processes using `sessions_dir`. For a reader of the
/// transcript: where the conversation of the terminal cannot be told, it is
/// the one the terminal had before it was moved.
pub fn for_process_tree_in(shell_pid: u32, sessions_dir: &Path) -> Option<ClaudeSessionInfo> {
    if shell_pid == 0 {
        return None;
    }
    let session_pids = session_file_pids(sessions_dir);
    if session_pids.is_empty() {
        return None;
    }
    let tree = descendants_bfs(shell_pid, &list_pid_ppid());
    match detect(sessions_dir, &tree, &session_pids, &process_args) {
        Detection::Found(info) => Some(info),
        Detection::Unsure(before) => before,
        _ => None,
    }
}

/// What one process walk found under one shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Detection {
    /// The conversation that the terminal of the shell shows.
    Found(ClaudeSessionInfo),
    /// No Claude Code session runs under the shell.
    Gone,
    /// A session file of the shell's tree exists but cannot be read, so
    /// nothing is known: whatever was known before still holds.
    Unknown,
    /// Claude runs in the terminal, and its conversation is elsewhere and
    /// cannot be told. It has the one the terminal had before, if any.
    Unsure(Option<ClaudeSessionInfo>),
    /// Only programs run by another, such as `claude -p`: their ids. None of
    /// them is the conversation of the tab.
    Helpers(Vec<String>),
}

/// Detects the session under each shell in `shell_pids` with one process
/// walk: `table` lists the `(pid, ppid)` pairs and is called at most once.
/// Without any session file in `sessions_dir` no walk happens and every shell
/// is `Gone`. `None` when the table is empty, which means it was not read.
pub(crate) fn detect_trees_with(
    shell_pids: &[u32],
    sessions_dir: &Path,
    table: impl FnOnce() -> Vec<(u32, u32)>,
) -> Option<Vec<Detection>> {
    detect_trees_in(shell_pids, sessions_dir, table, process_args)
}

/// As [`detect_trees_with`], with the arguments of a process from `args`.
fn detect_trees_in(
    shell_pids: &[u32],
    sessions_dir: &Path,
    table: impl FnOnce() -> Vec<(u32, u32)>,
    args: impl Fn(u32) -> Vec<String>,
) -> Option<Vec<Detection>> {
    let session_pids = session_file_pids(sessions_dir);
    if session_pids.is_empty() {
        return Some(
            shell_pids
                .iter()
                .map(|&pid| {
                    if pid == 0 {
                        Detection::Unknown
                    } else {
                        Detection::Gone
                    }
                })
                .collect(),
        );
    }
    let edges = table();
    if edges.is_empty() {
        return None;
    }
    Some(
        shell_pids
            .iter()
            .map(|&shell| {
                if shell == 0 {
                    return Detection::Unknown;
                }
                let tree = descendants_bfs(shell, &edges);
                detect(sessions_dir, &tree, &session_pids, &args)
            })
            .collect(),
    )
}

/// One `<pid>.json`, as far as it matters here. The fields beside the id are
/// not documented: one that is missing or of another form counts as absent.
struct SessionFile {
    info: ClaudeSessionInfo,
    started_at: u64,
    /// A job of the background service, which belongs to no process tree.
    background: bool,
    /// Run by a program, such as `claude -p` or the SDK.
    headless: bool,
    job: Option<String>,
    /// The job that the conversation of this terminal was moved to.
    parked: Option<String>,
    /// A background process that waits for work and has no conversation.
    spare: bool,
}

/// `Err` is a file that is there and cannot be read now. `Ok(None)` is no file
/// that says anything, such as one left by an earlier process of this pid.
fn session_file(sessions_dir: &Path, pid: u32) -> Result<Option<SessionFile>, ()> {
    let path = sessions_dir.join(format!("{pid}.json"));
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    let json = serde_json::from_slice::<Value>(&bytes).map_err(drop)?;
    let text = |key: &str| {
        json.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let Some(id) = json
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|id| is_valid_session_id(id))
    else {
        return Err(());
    };
    let reused = text("procStart")
        .zip(process_start(pid))
        .is_some_and(|(written, real)| !same_start(written, real));
    if reused {
        return Ok(None);
    }
    Ok(Some(SessionFile {
        info: ClaudeSessionInfo {
            id: id.to_owned(),
            name: text("name").map(str::to_owned),
        },
        started_at: json.get("startedAt").and_then(Value::as_u64).unwrap_or(0),
        background: text("kind") == Some("bg"),
        headless: text("entrypoint").is_some_and(|e| e.starts_with("sdk")),
        job: text("jobId").map(str::to_owned),
        parked: text("parkedJobId").map(str::to_owned),
        spare: json
            .get("spare")
            .is_some_and(|v| !matches!(v, Value::Null | Value::Bool(false))),
    }))
}

/// What runs in the terminal whose processes are `tree`, shallowest first.
fn detect(
    sessions_dir: &Path,
    tree: &[u32],
    session_pids: &HashSet<u32>,
    args: &dyn Fn(u32) -> Vec<String>,
) -> Detection {
    let mut own: Option<((u64, usize), SessionFile)> = None;
    let mut helpers = Vec::new();
    let mut unreadable = false;
    for (idx, &pid) in tree.iter().enumerate() {
        if !session_pids.contains(&pid) {
            continue;
        }
        match session_file(sessions_dir, pid) {
            Err(()) => unreadable = true,
            Ok(None) => {}
            // A job runs under the background service, which hangs under
            // the tab that started it first: it is not of this tab for that.
            Ok(Some(file)) if file.background => {}
            Ok(Some(file)) if file.headless => helpers.push(file.info.id),
            Ok(Some(file)) => {
                let key = (file.started_at, idx);
                if own.as_ref().is_none_or(|(prev, _)| key > *prev) {
                    own = Some((key, file));
                }
            }
        }
    }
    if let Some((_, file)) = own {
        return match file.parked {
            None => Detection::Found(file.info),
            Some(job) => match find_job(sessions_dir, |f| f.job.as_deref() == Some(&job)) {
                Some(job) => Detection::Found(job),
                None => Detection::Unsure(Some(file.info)),
            },
        };
    }
    // A terminal attached to a job writes no file of its own.
    let attached = tree
        .iter()
        .filter(|pid| !session_pids.contains(pid))
        .find_map(|&pid| attached_to(&args(pid)));
    if let Some(target) = attached {
        let job = find_job(sessions_dir, |f| match &target {
            Target::Job(job) => f.job.as_ref() == Some(job),
            Target::Session(id) => &f.info.id == id,
        });
        return job.map_or(Detection::Unsure(None), Detection::Found);
    }
    if unreadable {
        Detection::Unknown
    } else if helpers.is_empty() {
        Detection::Gone
    } else {
        Detection::Helpers(helpers)
    }
}

/// The background job that `wanted` picks, if it has a conversation to resume.
fn find_job(
    sessions_dir: &Path,
    wanted: impl Fn(&SessionFile) -> bool,
) -> Option<ClaudeSessionInfo> {
    let projects = sessions_dir.parent()?.join("projects");
    session_file_pids(sessions_dir)
        .into_iter()
        .filter_map(|pid| session_file(sessions_dir, pid).ok().flatten())
        .filter(|f| f.background && !f.spare && wanted(f))
        .filter(|f| {
            let name = format!("{}.jsonl", f.info.id);
            fs::read_dir(&projects)
                .into_iter()
                .flatten()
                .flatten()
                .any(|project| project.path().join(&name).is_file())
        })
        .max_by_key(|f| f.started_at)
        .map(|f| f.info)
}

/// What a `claude` command was told to open.
enum Target {
    Job(String),
    Session(String),
}

fn attached_to(args: &[String]) -> Option<Target> {
    let (program, rest) = args.split_first()?;
    let claude = Path::new(program)
        .file_name()
        .is_some_and(|n| n == "claude")
        || program.contains("/claude/");
    match rest.first().map(String::as_str) {
        _ if !claude => None,
        // The service and its own children carry other commands' arguments.
        Some("daemon" | "bg-pty-host" | "bg-spare") => None,
        Some("attach") => rest.get(1).cloned().map(Target::Job),
        _ => rest.iter().enumerate().find_map(|(at, arg)| {
            match arg.strip_prefix("--resume=") {
                Some(id) => Some(id.to_owned()),
                None if arg == "--resume" || arg == "-r" => rest.get(at + 1).cloned(),
                None => None,
            }
            .map(Target::Session)
        }),
    }
}

/// The arguments of a live process, its program first. Empty when they cannot
/// be read.
fn process_args(pid: u32) -> Vec<String> {
    let Ok(pid) = c_int::try_from(pid) else {
        return Vec::new();
    };
    if pid <= 0 {
        return Vec::new();
    }
    let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut size = 0;
    // SAFETY: a null buffer asks for the size only.
    let sized = unsafe {
        libc::sysctl(
            name.as_mut_ptr(),
            3,
            std::ptr::null_mut(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if sized != 0 || size <= size_of::<c_int>() {
        return Vec::new();
    }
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
    if read != 0 || size <= size_of::<c_int>() {
        return Vec::new();
    }
    buffer.truncate(size);
    // The count of arguments, the path of the program, padding, the arguments.
    let (count, rest) = buffer.split_at(size_of::<c_int>());
    let count = c_int::from_ne_bytes(count.try_into().unwrap_or_default());
    let start = rest
        .iter()
        .position(|&b| b == 0)
        .and_then(|end| rest[end..].iter().position(|&b| b != 0).map(|at| end + at));
    let Some(start) = start else {
        return Vec::new();
    };
    rest[start..]
        .split(|&b| b == 0)
        .take(usize::try_from(count).unwrap_or(0))
        .map(|arg| String::from_utf8_lossy(arg).into_owned())
        .collect()
}

/// When this process started, in seconds since 1970.
fn process_start(pid: u32) -> Option<i64> {
    let pid = c_int::try_from(pid).ok()?;
    // SAFETY: an all-zero `proc_bsdinfo` is valid, and its size is passed.
    unsafe {
        let mut bsd: libc::proc_bsdinfo = zeroed();
        let size = size_of::<libc::proc_bsdinfo>() as c_int;
        let read = libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut bsd).cast(), size);
        (read == size).then_some(bsd.pbi_start_tvsec as i64)
    }
}

/// Whether `written`, in the form `Mon Jan  1 00:00:00 2001`, is `real`. It is
/// written in UTC; local time is accepted too. Another form says nothing.
fn same_start(written: &str, real: i64) -> bool {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let parts: Vec<&str> = written.split_whitespace().collect();
    let [_, month, day, time, year] = parts[..] else {
        return true;
    };
    let clock: Vec<c_int> = time.split(':').filter_map(|v| v.parse().ok()).collect();
    let (Some(month), Ok(day), Ok(year), [hour, minute, second]) = (
        MONTHS.iter().position(|m| *m == month),
        day.parse::<c_int>(),
        year.parse::<c_int>(),
        &clock[..],
    ) else {
        return true;
    };
    // SAFETY: an all-zero `tm` is valid; each call gets its own copy.
    let (utc, local) = unsafe {
        let mut tm: libc::tm = zeroed();
        tm.tm_year = year - 1900;
        tm.tm_mon = month as c_int;
        tm.tm_mday = day;
        tm.tm_hour = *hour;
        tm.tm_min = *minute;
        tm.tm_sec = *second;
        tm.tm_isdst = -1;
        let (mut a, mut b) = (tm, tm);
        (libc::timegm(&mut a), libc::mktime(&mut b))
    };
    [utc, local].iter().any(|&t| (t - real).abs() <= 1)
}

/// Reads `<sessions_dir>/<pid>.json` for each PID in `pids` (ordered shallowest
/// to deepest) and returns the conversation of that terminal: the one with the
/// highest `startedAt`, the deepest of equals, followed to the background job
/// that it was moved to. Jobs and headless runs are never it.
pub fn read_session_in(sessions_dir: &Path, pids: &[u32]) -> Option<ClaudeSessionInfo> {
    let files = session_file_pids(sessions_dir);
    match detect(sessions_dir, pids, &files, &|_| Vec::new()) {
        Detection::Found(info) => Some(info),
        _ => None,
    }
}

/// Lists numeric `<pid>.json` stems present in `sessions_dir`, avoiding full
/// OS process enumeration when no Claude sessions exist.
fn session_file_pids(sessions_dir: &Path) -> HashSet<u32> {
    let Ok(entries) = fs::read_dir(sessions_dir) else {
        return HashSet::new();
    };
    let mut out = HashSet::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(text) = name.to_str() else {
            continue;
        };
        let Some(stem) = text.strip_suffix(".json") else {
            continue;
        };
        if let Ok(pid) = stem.parse::<u32>() {
            if pid > 0 {
                out.insert(pid);
            }
        }
    }
    out
}

/// Walks `(pid, ppid)` edges breadth-first from `root_pid`, returning
/// `[root_pid, children..., grandchildren...]` without duplicates.
fn descendants_bfs(root_pid: u32, edges: &[(u32, u32)]) -> Vec<u32> {
    if root_pid == 0 {
        return Vec::new();
    }
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for &(pid, ppid) in edges {
        if pid > 0 && ppid > 0 && pid != ppid {
            children.entry(ppid).or_default().push(pid);
        }
    }
    for kids in children.values_mut() {
        kids.sort_unstable();
    }
    let mut order = Vec::new();
    let mut visited = HashSet::new();
    let mut queue = VecDeque::new();
    visited.insert(root_pid);
    queue.push_back(root_pid);
    while let Some(pid) = queue.pop_front() {
        order.push(pid);
        if let Some(kids) = children.get(&pid) {
            for &kid in kids {
                if visited.insert(kid) {
                    queue.push_back(kid);
                }
            }
        }
    }
    order
}

/// Enumerates `(pid, ppid)` for live processes on macOS via `libproc`.
pub(crate) fn list_pid_ppid() -> Vec<(u32, u32)> {
    // SAFETY: Standard macOS libproc `proc_listpids` + `proc_pidinfo` calls.
    unsafe {
        let bytes = libc::proc_listpids(PROC_ALL_PIDS, 0, std::ptr::null_mut(), 0);
        if bytes <= 0 {
            return Vec::new();
        }
        let capacity = (bytes as usize / size_of::<libc::pid_t>()) + 64;
        let mut pids = vec![0 as libc::pid_t; capacity];
        let written = libc::proc_listpids(
            PROC_ALL_PIDS,
            0,
            pids.as_mut_ptr().cast(),
            (pids.len() * size_of::<libc::pid_t>()) as c_int,
        );
        if written <= 0 {
            return Vec::new();
        }
        let count = written as usize / size_of::<libc::pid_t>();
        let mut out = Vec::with_capacity(count);
        for &pid in &pids[..count] {
            if pid <= 0 {
                continue;
            }
            let mut bsd: libc::proc_bsdinfo = zeroed();
            let bsd_sz = size_of::<libc::proc_bsdinfo>() as c_int;
            if libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                (&raw mut bsd).cast(),
                bsd_sz,
            ) == bsd_sz
            {
                out.push((pid as u32, bsd.pbi_ppid));
            }
        }
        out
    }
}

/// Maximum tail window read on the first pass when reverse-scanning a Claude
/// Code `.jsonl` transcript (avoids loading multi-megabyte transcripts into
/// memory on every `Working -> Done` transition).
const JSONL_TAIL_WINDOW_BYTES: u64 = 256 * 1024;

/// Extracted latest assistant turn for a Claude Code session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssistantTurn {
    /// Stable identifier for anti-loop deduplication (JSONL `uuid` / `message.id`
    /// or content hash for fallback snapshots).
    pub turn_key: String,
    /// Plain assistant text concatenated across text content blocks.
    pub text: String,
    /// True when the assistant turn already invoked `AskUserQuestion`.
    pub used_ask_user_question: bool,
}

/// Encodes a working directory path to Claude Code's project directory name
/// under `~/.claude/projects/` (non-alphanumeric characters map to `-`).
pub fn encode_project_dir(cwd: &Path) -> String {
    cwd.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// Default Claude projects root (`$HOME/.claude/projects`).
pub fn default_projects_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".claude").join("projects"))
}

/// Resolves the latest assistant turn for `cwd` under `$HOME/.claude/projects`.
pub fn find_latest_assistant_turn(cwd: &Path) -> Option<AssistantTurn> {
    let base = default_projects_dir()?;
    find_latest_assistant_turn_for_session(&base, cwd, None)
}

/// Resolves the latest assistant turn for `cwd` under an explicit `projects_dir`.
pub fn find_latest_assistant_turn_in(projects_dir: &Path, cwd: &Path) -> Option<AssistantTurn> {
    find_latest_assistant_turn_for_session(projects_dir, cwd, None)
}

/// Resolves the latest assistant turn for `cwd`, preferring the exact
/// `<session_id>.jsonl` transcript when `session_id` is known (preventing
/// cross-tab misreads when multiple Claude Code tabs share the same folder),
/// and falling back to the newest `.jsonl` file in the project directory.
pub fn find_latest_assistant_turn_for_session(
    projects_dir: &Path,
    cwd: &Path,
    session_id: Option<&str>,
) -> Option<AssistantTurn> {
    let dir = projects_dir.join(encode_project_dir(cwd));
    if let Some(id) = session_id.filter(|id| is_valid_session_id(id)) {
        let exact = dir.join(format!("{id}.jsonl"));
        if exact.is_file() {
            if let Some(turn) = extract_latest_assistant_turn_from_file(&exact) {
                return Some(turn);
            }
        }
    }
    let mut best: Option<(SystemTime, PathBuf)> = None;
    for entry in fs::read_dir(&dir).ok()?.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        if best.as_ref().is_none_or(|(t, _)| modified >= *t) {
            best = Some((modified, path));
        }
    }
    let (_, path) = best?;
    extract_latest_assistant_turn_from_file(&path)
}

/// Reverse-scans a Claude Code `.jsonl` transcript file and extracts the latest
/// `type == "assistant"` record, starting with a 256 KiB tail seek so large
/// transcripts are not loaded completely into memory.
pub fn extract_latest_assistant_turn_from_file(path: &Path) -> Option<AssistantTurn> {
    let mut file = File::open(path).ok()?;
    let file_len = file.metadata().ok()?.len();
    if file_len == 0 {
        return None;
    }

    let mut window = JSONL_TAIL_WINDOW_BYTES.min(file_len);
    loop {
        let start = file_len.saturating_sub(window);
        file.seek(SeekFrom::Start(start)).ok()?;
        let mut buf = Vec::with_capacity((file_len - start) as usize);
        file.read_to_end(&mut buf).ok()?;
        let text = String::from_utf8_lossy(&buf);
        let slice = if start > 0 {
            match text.find('\n') {
                Some(idx) => &text[idx + 1..],
                None => "",
            }
        } else {
            &text
        };
        if let Some(turn) = scan_jsonl_tail(slice) {
            return Some(turn);
        }
        if start == 0 {
            return None;
        }
        window = window.saturating_mul(4).min(file_len);
    }
}

fn scan_jsonl_tail(text: &str) -> Option<AssistantTurn> {
    for line in text.lines().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if val.get("type").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        if let Some(turn) = parse_assistant_record(&val) {
            return Some(turn);
        }
    }
    None
}

fn parse_assistant_record(val: &Value) -> Option<AssistantTurn> {
    let message = val.get("message")?;
    let content = message.get("content")?;

    let mut used_ask_user_question = false;
    let mut text_parts: Vec<String> = Vec::new();

    match content {
        Value::String(s) => {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                text_parts.push(trimmed.to_owned());
            }
        }
        Value::Array(blocks) => {
            for block in blocks {
                match block.get("type").and_then(Value::as_str) {
                    Some("tool_use") => {
                        if block.get("name").and_then(Value::as_str) == Some("AskUserQuestion") {
                            used_ask_user_question = true;
                        }
                    }
                    Some("text") => {
                        if let Some(t) = block.get("text").and_then(Value::as_str) {
                            let trimmed = t.trim();
                            if !trimmed.is_empty() {
                                text_parts.push(trimmed.to_owned());
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => return None,
    }

    let text = text_parts.join("\n");
    if text.is_empty() && !used_ask_user_question {
        return None;
    }

    let turn_key = val
        .get("uuid")
        .and_then(Value::as_str)
        .or_else(|| message.get("id").and_then(Value::as_str))
        .map(str::to_owned)
        .unwrap_or_else(|| hash_text(&text));

    Some(AssistantTurn {
        turn_key,
        text,
        used_ask_user_question,
    })
}

/// Fallback extractor when no Claude Code JSONL transcript is available: builds
/// an [`AssistantTurn`] from trailing terminal snapshot lines.
pub fn from_tail_lines(lines: &[String]) -> Option<AssistantTurn> {
    let cleaned: Vec<String> = lines
        .iter()
        .map(|l| l.trim_end().to_owned())
        .filter(|l| !l.trim().is_empty())
        .collect();
    if cleaned.is_empty() {
        return None;
    }
    let tail_start = cleaned.len().saturating_sub(24);
    let text = cleaned[tail_start..].join("\n");
    Some(AssistantTurn {
        turn_key: format!("tail:{}", hash_text(&text)),
        text,
        used_ask_user_question: false,
    })
}

fn hash_text(text: &str) -> String {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "hangar-claude-session-{label}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn validates_session_ids_and_rejects_shell_injection() {
        assert!(is_valid_session_id("550e8400-e29b-41d4-a716-446655440000"));
        assert!(is_valid_session_id("sess_ABC123-xyz"));
        assert!(is_valid_session_id(&"a".repeat(128)));

        assert!(!is_valid_session_id(""));
        assert!(!is_valid_session_id(&"a".repeat(129)));
        assert!(!is_valid_session_id("abc; rm -rf /"));
        assert!(!is_valid_session_id("abc && touch /tmp/x"));
        assert!(!is_valid_session_id("abc$(id)"));
        assert!(!is_valid_session_id("abc`id`"));
        assert!(!is_valid_session_id("abc def"));
        assert!(!is_valid_session_id("abc\ndef"));
        assert!(!is_valid_session_id("abc\"def"));
        assert!(!is_valid_session_id("abc'def"));
        assert!(!is_valid_session_id("../etc/passwd"));
        assert!(!is_valid_session_id("中文"));
    }

    fn info(id: &str, name: Option<&str>) -> ClaudeSessionInfo {
        ClaudeSessionInfo {
            id: id.to_owned(),
            name: name.map(str::to_owned),
        }
    }

    #[test]
    fn read_session_in_parses_valid_and_ignores_missing_or_bad_files() {
        let dir = scratch("basic");
        assert_eq!(read_session_in(&dir, &[101, 202]), None);

        fs::write(dir.join("101.json"), b"not json").unwrap();
        fs::write(dir.join("102.json"), br#"{"pid":102}"#).unwrap();
        fs::write(dir.join("103.json"), br#"{"sessionId": 12345}"#).unwrap();
        assert_eq!(read_session_in(&dir, &[101, 102, 103]), None);

        fs::write(
            dir.join("202.json"),
            br#"{"pid":202,"sessionId":"550e8400-e29b-41d4-a716-446655440000","cwd":"/tmp"}"#,
        )
        .unwrap();
        assert_eq!(
            read_session_in(&dir, &[101, 102, 103, 202]),
            Some(info("550e8400-e29b-41d4-a716-446655440000", None))
        );

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn read_session_in_parses_name_trims_whitespace_and_ignores_empty() {
        let dir = scratch("name");
        fs::write(
            dir.join("101.json"),
            br#"{"pid":101,"sessionId":"sess-named","name":"  qa:console  "}"#,
        )
        .unwrap();
        assert_eq!(
            read_session_in(&dir, &[101]),
            Some(info("sess-named", Some("qa:console")))
        );

        fs::write(
            dir.join("102.json"),
            br#"{"pid":102,"sessionId":"sess-empty-name","name":"   "}"#,
        )
        .unwrap();
        assert_eq!(
            read_session_in(&dir, &[102]),
            Some(info("sess-empty-name", None))
        );

        fs::write(
            dir.join("103.json"),
            br#"{"pid":103,"sessionId":"sess-non-string-name","name":42}"#,
        )
        .unwrap();
        assert_eq!(
            read_session_in(&dir, &[103]),
            Some(info("sess-non-string-name", None))
        );

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn read_session_in_rejects_unsafe_ids_and_keeps_valid_fallback() {
        let dir = scratch("unsafe");
        fs::write(
            dir.join("100.json"),
            br#"{"sessionId":"safe-id_01","startedAt":1000}"#,
        )
        .unwrap();
        fs::write(
            dir.join("200.json"),
            br#"{"sessionId":"bad;touch /tmp/pwn","startedAt":9999}"#,
        )
        .unwrap();

        assert_eq!(
            read_session_in(&dir, &[100, 200]),
            Some(info("safe-id_01", None))
        );
        assert_eq!(read_session_in(&dir, &[200]), None);

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn read_session_in_prefers_most_recent_started_at_then_deepest_pid() {
        let dir = scratch("multi");
        // Without startedAt: later (deeper) PID wins.
        fs::write(dir.join("10.json"), br#"{"sessionId":"outer-sess"}"#).unwrap();
        fs::write(dir.join("20.json"), br#"{"sessionId":"inner-sess"}"#).unwrap();
        assert_eq!(
            read_session_in(&dir, &[10, 20]),
            Some(info("inner-sess", None))
        );

        // With startedAt: newer startedAt wins even if earlier in pids slice.
        fs::write(
            dir.join("10.json"),
            br#"{"sessionId":"newer-sess","name":"qa:api","startedAt":2000}"#,
        )
        .unwrap();
        fs::write(
            dir.join("20.json"),
            br#"{"sessionId":"older-sess","name":"qa:old","startedAt":1000}"#,
        )
        .unwrap();
        assert_eq!(
            read_session_in(&dir, &[10, 20]),
            Some(info("newer-sess", Some("qa:api")))
        );

        // Tie on startedAt: deeper PID wins.
        fs::write(
            dir.join("20.json"),
            br#"{"sessionId":"same-time-deeper","startedAt":2000}"#,
        )
        .unwrap();
        assert_eq!(
            read_session_in(&dir, &[10, 20]),
            Some(info("same-time-deeper", None))
        );

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_headless_session_never_wins_over_the_session_of_the_tab() {
        let dir = scratch("helpers");
        fs::write(
            dir.join("10.json"),
            br#"{"sessionId":"parent","kind":"interactive","entrypoint":"cli","startedAt":1000}"#,
        )
        .unwrap();
        // `claude -p` run by a tool, and a program on the SDK.
        fs::write(
            dir.join("20.json"),
            br#"{"sessionId":"child-sdk","kind":"interactive","entrypoint":"sdk-ts","startedAt":2000}"#,
        )
        .unwrap();
        fs::write(
            dir.join("30.json"),
            br#"{"sessionId":"child-p","kind":"interactive","entrypoint":"sdk-cli","startedAt":3000}"#,
        )
        .unwrap();
        assert_eq!(
            read_session_in(&dir, &[10, 20, 30]),
            Some(info("parent", None))
        );
        // Without the parent, no helper is the session of the tab.
        assert_eq!(read_session_in(&dir, &[20, 30]), None);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// What `ps` says of the start of this process, in the form of `procStart`.
    fn started(utc: bool) -> String {
        let mut ps = std::process::Command::new("/bin/ps");
        ps.args(["-o", "lstart=", "-p", &std::process::id().to_string()])
            .env("LC_ALL", "C");
        if utc {
            ps.env("TZ", "UTC");
        } else {
            ps.env_remove("TZ");
        }
        String::from_utf8(ps.output().unwrap().stdout)
            .unwrap()
            .trim()
            .to_owned()
    }

    #[test]
    fn a_session_file_of_an_earlier_process_with_the_same_pid_is_ignored() {
        let dir = scratch("reused-pid");
        let pid = std::process::id();
        let write = |start: &str| {
            fs::write(
                dir.join(format!("{pid}.json")),
                format!(r#"{{"sessionId":"sess-p","procStart":"{start}"}}"#),
            )
            .unwrap();
        };
        write("Mon Jan  1 00:00:00 2001");
        assert_eq!(for_process_tree_in(pid, &dir), None);
        assert_eq!(
            detect_trees_with(&[pid], &dir, || vec![(pid, 1)]),
            Some(vec![Detection::Gone])
        );
        // Its own start, as Claude writes it, and in local time.
        for start in [started(true), started(false)] {
            write(&start);
            assert_eq!(for_process_tree_in(pid, &dir), Some(info("sess-p", None)));
        }
        // A form that is not understood says nothing against the file.
        write("yesterday");
        assert_eq!(for_process_tree_in(pid, &dir), Some(info("sess-p", None)));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A Claude folder: session files by pid, and transcripts by session id.
    fn claude_folder(label: &str, files: &[(u32, &str)], transcripts: &[&str]) -> PathBuf {
        let root = scratch(label);
        let dir = root.join("sessions");
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(root.join("projects/-p")).unwrap();
        for (pid, body) in files {
            fs::write(dir.join(format!("{pid}.json")), body).unwrap();
        }
        for id in transcripts {
            fs::write(root.join(format!("projects/-p/{id}.jsonl")), "{}").unwrap();
        }
        dir
    }

    fn found(id: &str) -> Option<Vec<Detection>> {
        Some(vec![Detection::Found(info(id, None))])
    }

    /// Shell 100 runs Claude 101, which started the background service 110; its
    /// jobs are 111 and 112. Shell 200 runs Claude 201.
    fn daemon_under_the_first_tab() -> Vec<(u32, u32)> {
        vec![
            (100, 1),
            (101, 100),
            (110, 101),
            (111, 110),
            (112, 110),
            (200, 1),
            (201, 200),
        ]
    }

    const JOB_A: &str = r#"{"sessionId":"bg-a","kind":"bg","jobId":"aaaa","startedAt":9}"#;
    const JOB_B: &str = r#"{"sessionId":"bg-b","kind":"bg","jobId":"bbbb","startedAt":8}"#;

    #[test]
    fn a_parked_conversation_is_the_job_it_went_to_whatever_tree_that_is_in() {
        let dir = claude_folder(
            "parked",
            &[
                (101, r#"{"sessionId":"fg-a","parkedJobId":"aaaa"}"#),
                (201, r#"{"sessionId":"fg-b","parkedJobId":"bbbb"}"#),
                (111, JOB_A),
                (112, JOB_B),
            ],
            &["bg-a", "bg-b"],
        );
        transcript(&dir, "fg-a", &[said("user"), moved("fg-a", "bg-a")]);
        transcript(&dir, "fg-b", &[said("user"), moved("fg-b", "bg-b")]);
        assert_eq!(
            detect_trees_with(&[100, 200], &dir, daemon_under_the_first_tab),
            Some(vec![
                Detection::Found(info("bg-a", None)),
                Detection::Found(info("bg-b", None)),
            ])
        );
        fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_background_job_is_no_tabs_just_because_it_runs_under_it() {
        let dir = claude_folder(
            "not-mine",
            &[(101, r#"{"sessionId":"fg-a","startedAt":1}"#), (111, JOB_A)],
            &["bg-a"],
        );
        assert_eq!(
            detect_trees_with(&[100], &dir, daemon_under_the_first_tab),
            found("fg-a")
        );
        fs::remove_file(dir.join("101.json")).unwrap();
        assert_eq!(
            detect_trees_with(&[100], &dir, daemon_under_the_first_tab),
            Some(vec![Detection::Gone])
        );
        fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    fn said(who: &str) -> String {
        format!(r#"{{"type":"{who}","message":{{"content":"hi"}}}}"#)
    }

    fn moved(from: &str, to: &str) -> String {
        format!(r#"{{"type":"continued-in","sessionId":"{from}","continuedInSessionId":"{to}"}}"#)
    }

    fn transcript(dir: &Path, id: &str, lines: &[String]) {
        let file = dir
            .parent()
            .unwrap()
            .join(format!("projects/-p/{id}.jsonl"));
        fs::write(file, format!("{}\n", lines.join("\n"))).unwrap();
    }

    /// Shell 100 runs Claude 101, whose file is `fg`.
    fn terminal(dir: &Path) -> Detection {
        detect_trees_with(&[100], dir, daemon_under_the_first_tab)
            .and_then(|mut found| found.pop())
            .unwrap()
    }

    const PARKED: &str = r#"{"sessionId":"fg","parkedJobId":"aaaa"}"#;
    const PLAIN: &str = r#"{"sessionId":"fg"}"#;

    fn is(found: Detection, id: &str) -> bool {
        matches!(found, Detection::Found(info) if info.id == id)
    }

    fn unsure(found: Detection) -> bool {
        matches!(found, Detection::Unsure(_))
    }

    #[test]
    fn the_transcript_says_whether_the_conversation_went_to_a_job() {
        let dir = claude_folder("continued", &[(101, PLAIN), (111, JOB_A)], &["bg-a"]);
        // Moved, also without `parkedJobId`.
        transcript(&dir, "fg", &[said("user"), moved("fg", "bg-a")]);
        assert!(is(terminal(&dir), "bg-a"));
        // The person came back and went on here.
        for who in ["user", "assistant"] {
            transcript(&dir, "fg", &[moved("fg", "bg-a"), said(who)]);
            assert!(is(terminal(&dir), "fg"), "{who}");
        }
        // `/clear` or `/resume` after it: the field stays and is old.
        fs::write(dir.join("101.json"), PARKED).unwrap();
        transcript(&dir, "fg", &[said("user"), said("assistant")]);
        assert!(is(terminal(&dir), "fg"));
        fs::remove_file(dir.parent().unwrap().join("projects/-p/fg.jsonl")).unwrap();
        assert!(is(terminal(&dir), "fg"), "nothing was said here yet");
        fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_move_that_cannot_be_followed_is_not_guessed() {
        let dir = claude_folder("no-job", &[(101, PARKED), (111, JOB_A)], &["bg-a", "bg-b"]);
        // The field and the transcript name other sessions.
        transcript(&dir, "fg", &[moved("fg", "bg-b")]);
        assert!(unsure(terminal(&dir)), "disagreement");
        // The target has no transcript.
        transcript(&dir, "fg", &[moved("fg", "bg-gone")]);
        fs::remove_file(dir.join("111.json")).unwrap();
        assert!(unsure(terminal(&dir)), "nothing to resume");
        // A job that was stopped has no file, but its conversation is there.
        transcript(&dir, "fg", &[moved("fg", "bg-b")]);
        assert!(is(terminal(&dir), "bg-b"));
        // Fields of another form.
        for line in [
            r#"{"type":"continued-in"}"#,
            r#"{"type":"continued-in","continuedInSessionId":7}"#,
            r#"{"type":"continued-in","continuedInSessionId":"../x"}"#,
        ] {
            transcript(&dir, "fg", &[line.to_owned()]);
            assert!(unsure(terminal(&dir)), "{line}");
        }
        fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_job_that_moved_on_is_followed_but_not_without_end() {
        let dir = claude_folder("chain", &[(101, PARKED), (111, JOB_A)], &[]);
        transcript(&dir, "fg", &[moved("fg", "bg-a")]);
        for hop in 0..8 {
            let from = if hop == 0 {
                "bg-a".to_owned()
            } else {
                format!("s{hop}")
            };
            transcript(&dir, &from, &[moved(&from, &format!("s{}", hop + 1))]);
        }
        transcript(&dir, "s7", &[said("assistant")]);
        assert!(is(terminal(&dir), "s7"));
        transcript(&dir, "s7", &[moved("s7", "s8")]);
        transcript(&dir, "s8", &[said("assistant")]);
        assert!(unsure(terminal(&dir)), "too long");
        transcript(&dir, "s1", &[moved("s1", "bg-a")]);
        assert!(unsure(terminal(&dir)), "a circle");
        fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn only_the_end_of_a_transcript_is_read_and_a_half_line_is_ignored() {
        let dir = claude_folder("tail", &[(101, PARKED), (111, JOB_A)], &["bg-a"]);
        let file = dir.parent().unwrap().join("projects/-p/fg.jsonl");
        let half = format!("{}\n{{\"type\":\"us", moved("fg", "bg-a"));
        fs::write(&file, half).unwrap();
        assert!(is(terminal(&dir), "bg-a"));
        let other = format!(
            "{{\"type\":\"progress\",\"data\":\"{}\"}}",
            "x".repeat(1024)
        );
        let mut lines = vec![moved("fg", "bg-a")];
        lines.extend(vec![other; 5 * 1024]);
        transcript(&dir, "fg", &lines);
        assert!(unsure(terminal(&dir)), "beyond what is read");
        fs::write(dir.join("101.json"), PLAIN).unwrap();
        assert!(is(terminal(&dir), "fg"));
        fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_session_folder_that_cannot_be_read_says_nothing() {
        let dir = scratch("folder");
        let not_a_folder = dir.join("sessions");
        fs::write(&not_a_folder, "").unwrap();
        assert_eq!(
            detect_trees_with(&[100], &not_a_folder, || vec![(100, 1)]),
            Some(vec![Detection::Unknown])
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_session_file_that_is_no_small_regular_file_is_not_read() {
        let dir = scratch("odd-files");
        let pipe = std::ffi::CString::new(dir.join("101.json").to_str().unwrap()).unwrap();
        // SAFETY: a path that ends in a zero byte.
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
        fs::write(
            dir.join("201.json"),
            format!(r#"{{"sessionId":"big","pad":"{}"}}"#, "x".repeat(2 << 20)),
        )
        .unwrap();
        let (tell, told) = std::sync::mpsc::channel();
        let folder = dir.clone();
        std::thread::spawn(move || {
            let table = || vec![(101, 1), (201, 1)];
            tell.send(detect_trees_with(&[101, 201], &folder, table))
        });
        assert_eq!(
            told.recv_timeout(std::time::Duration::from_secs(5)),
            Ok(Some(vec![Detection::Unknown, Detection::Unknown]))
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_terminal_attached_to_a_job_is_that_job() {
        // `claude attach` and `claude --resume` of a running job write no file.
        let dir = claude_folder("attach", &[(111, JOB_A), (112, JOB_B)], &["bg-a", "bg-b"]);
        let table = || vec![(300, 1), (301, 300), (111, 1), (112, 1)];
        let run = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
            detect_trees_in(&[300], &dir, table, |pid| {
                if pid == 301 {
                    args.clone()
                } else {
                    Vec::new()
                }
            })
        };
        assert_eq!(run(&["/x/bin/claude", "attach", "aaaa"]), found("bg-a"));
        assert_eq!(run(&["claude", "--resume", "bg-b"]), found("bg-b"));
        assert_eq!(run(&["claude", "--resume=bg-b"]), found("bg-b"));
        for unsure in [
            &["claude", "attach", "a name"][..],
            &["claude", "--resume", "not-running"],
        ] {
            assert!(matches!(
                run(unsure).as_deref(),
                Some([Detection::Unsure(_)])
            ));
        }
        for other in [
            &["vim", "attach", "aaaa"][..],
            &["claude", "bg-pty-host", "--", "claude", "--resume", "bg-a"],
        ] {
            assert_eq!(run(other), Some(vec![Detection::Gone]));
        }
        fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn the_arguments_of_a_running_process_are_read() {
        let args = process_args(std::process::id());
        assert_eq!(args, std::env::args().collect::<Vec<_>>());
        assert!(process_args(0).is_empty());
    }

    #[test]
    fn descendants_bfs_orders_shallow_to_deep_and_handles_cycles() {
        let edges = vec![
            (10, 1),
            (20, 10),
            (21, 10),
            (30, 20),
            (40, 999), // unrelated
            (10, 30),  // synthetic cycle
        ];
        assert_eq!(descendants_bfs(10, &edges), vec![10, 20, 21, 30]);
        assert!(descendants_bfs(0, &edges).is_empty());
    }

    #[test]
    fn for_process_tree_in_finds_current_process_session() {
        let dir = scratch("self-pid");
        let pid = std::process::id();
        fs::write(
            dir.join(format!("{pid}.json")),
            br#"{"sessionId":"self-session-uuid-1234","name":"qa:console"}"#,
        )
        .unwrap();

        assert_eq!(
            for_process_tree_in(pid, &dir),
            Some(info("self-session-uuid-1234", Some("qa:console")))
        );
        assert_eq!(for_process_tree_in(0, &dir), None);

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn detect_trees_one_walk_gives_each_shell_its_own_session() {
        let dir = scratch("trees-own");
        fs::write(
            dir.join("101.json"),
            br#"{"sessionId":"sess-a","name":"alpha"}"#,
        )
        .unwrap();
        fs::write(dir.join("201.json"), br#"{"sessionId":"sess-b"}"#).unwrap();
        let walks = std::cell::Cell::new(0);
        let table = || {
            walks.set(walks.get() + 1);
            vec![(100, 1), (101, 100), (200, 1), (201, 200)]
        };
        assert_eq!(
            detect_trees_with(&[100, 200], &dir, table),
            Some(vec![
                Detection::Found(info("sess-a", Some("alpha"))),
                Detection::Found(info("sess-b", None)),
            ])
        );
        assert_eq!(walks.get(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn detect_trees_without_session_files_walks_nothing() {
        let dir = scratch("trees-none");
        let walks = std::cell::Cell::new(0);
        let table = || {
            walks.set(walks.get() + 1);
            vec![(100, 1)]
        };
        assert_eq!(
            detect_trees_with(&[100], &dir, table),
            Some(vec![Detection::Gone])
        );
        assert_eq!(walks.get(), 0);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn detect_trees_reports_gone_for_a_bare_shell_and_unknown_for_an_unreadable_file() {
        let dir = scratch("trees-states");
        fs::write(dir.join("301.json"), b"{not json").unwrap();
        let table = || vec![(250, 1), (301, 250), (260, 1)];
        assert_eq!(
            detect_trees_with(&[250, 260], &dir, table),
            Some(vec![Detection::Unknown, Detection::Gone])
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn detect_trees_treats_an_unknown_shell_pid_as_unknown() {
        let dir = scratch("trees-zero");
        fs::write(dir.join("100.json"), br#"{"sessionId":"sess-z"}"#).unwrap();
        let table = || vec![(100, 1)];
        assert_eq!(
            detect_trees_with(&[0], &dir, table),
            Some(vec![Detection::Unknown])
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn detect_trees_with_an_empty_process_table_knows_nothing() {
        let dir = scratch("trees-empty-table");
        fs::write(dir.join("100.json"), br#"{"sessionId":"sess-e"}"#).unwrap();
        let table = Vec::new;
        assert_eq!(detect_trees_with(&[100], &dir, table), None);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn transcript_extraction_handles_exact_id_large_tail_ask_user_and_edge_cases() {
        let dir = scratch("transcript-cov");
        let cwd = Path::new("/tmp/hangar-proj-cov");
        let proj_dir = dir.join(encode_project_dir(cwd));
        fs::create_dir_all(&proj_dir).unwrap();

        // Empty file returns None.
        let empty = proj_dir.join("empty.jsonl");
        fs::write(&empty, b"").unwrap();
        assert!(extract_latest_assistant_turn_from_file(&empty).is_none());

        // Exact `<session_id>.jsonl` with AskUserQuestion tool_use block, blank lines, and bad JSON.
        let exact = proj_dir.join("sess-exact-123.jsonl");
        fs::write(
            &exact,
            concat!(
                "\nnot-json\n",
                r#"{"type":"user","message":{"content":"hi"}}"#,
                "\n",
                r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"AskUserQuestion"},{"type":"text","text":"Which one?"}]}}"#,
                "\n"
            ),
        )
        .unwrap();
        let turn = find_latest_assistant_turn_for_session(&dir, cwd, Some("sess-exact-123"))
            .expect("exact transcript turn");
        assert!(turn.used_ask_user_question);
        assert_eq!(turn.text, "Which one?");

        // Large file (> 256 KiB) where assistant record is near the front so tail seek expands window.
        let big = proj_dir.join("sess-big-456.jsonl");
        let mut content = String::new();
        content.push_str(r#"{"type":"assistant","message":{"content":"early string content"}}"#);
        content.push('\n');
        let filler = format!("{}\n", r#"{"type":"progress","data":"xxxxxxxxxx"}"#);
        while content.len() < 300_000 {
            content.push_str(&filler);
        }
        fs::write(&big, &content).unwrap();
        let big_turn = find_latest_assistant_turn_for_session(&dir, cwd, Some("sess-big-456"))
            .expect("expanded window turn");
        assert_eq!(big_turn.text, "early string content");
        assert!(!big_turn.used_ask_user_question);

        // `find_latest_assistant_turn` with non-existent cwd returns None cleanly.
        assert!(find_latest_assistant_turn(Path::new("/nonexistent-hangar-dir-xyz")).is_none());

        fs::remove_dir_all(&dir).unwrap();
    }
}
