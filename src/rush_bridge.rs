//! Automatic `rush --daemon` supervision, multi-agent env/shim injection, and
//! `rpc.sock` telemetry/gate client matching Frozen Contract v1.

use std::ffi::{CString, OsStr, OsString};
use std::fs::{self, DirBuilder, File};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{symlink, DirBuilderExt, PermissionsExt};
use std::os::unix::io::{AsRawFd, FromRawFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::live::SessionId;
use crate::terminal::SpawnOptions;

#[path = "rush_supervisor.rs"]
mod supervisor;
const POLL_INTERVAL: Duration = Duration::from_millis(500);
const RPC_TIMEOUT: Duration = Duration::from_millis(500);
const SHIM_NAMES: [&str; 4] = ["rush-agent", "sh", "bash", "zsh"];

/// Full telemetry & concurrency gate snapshot returned by `rush --daemon`
/// on `rpc.sock` for `{"op":"status"}\n` (Frozen Contract v1).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TelemetrySnapshot {
    #[serde(default)]
    pub build: serde_json::Value,
    #[serde(default)]
    pub state_ok: bool,
    #[serde(default)]
    pub candidate: bool,
    #[serde(default)]
    pub sync_state: String,
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub daemon_pid: u32,
    #[serde(default)]
    pub uptime_secs: u64,
    #[serde(default)]
    pub total_calls: u64,
    #[serde(default)]
    pub rush_inproc_calls: u64,
    #[serde(default)]
    pub rush_daemon_calls: u64,
    #[serde(default)]
    pub rush_ext_calls: u64,
    #[serde(default)]
    pub fallback_zsh_calls: u64,
    #[serde(default)]
    pub fallback_bash_calls: u64,
    #[serde(default)]
    pub fallback_sh_calls: u64,
    #[serde(default)]
    pub blocked_calls: u64,
    #[serde(default)]
    pub m1_no_shell_pct: f64,
    #[serde(default)]
    pub m2_inproc_pct: f64,
    #[serde(default)]
    pub total_cpu_us: u64,
    #[serde(default)]
    pub total_wall_us: u64,
    #[serde(default)]
    pub estimated_saved_cpu_us: u64,
    #[serde(default)]
    pub gate_limit: usize,
    #[serde(default)]
    pub gate_active: usize,
    #[serde(default)]
    pub gate_queued: usize,
    #[serde(default)]
    pub total_gate_wait_us: u64,
    #[serde(default)]
    pub sessions: Vec<SessionTelemetry>,
    #[serde(default)]
    pub top_forms: Vec<FormTelemetry>,
    #[serde(default)]
    pub top_fallbacks: Vec<FallbackTelemetry>,
}

impl TelemetrySnapshot {
    /// Active command count for a given session ID string.
    pub fn active_cmds_for(&self, session_id: &str) -> usize {
        self.sessions
            .iter()
            .find(|s| s.id == session_id)
            .map_or(0, |s| s.active_cmds)
    }

    /// Whether debug tracing is enabled for a given session ID string.
    pub fn debug_trace_for(&self, session_id: &str) -> bool {
        self.sessions
            .iter()
            .find(|s| s.id == session_id)
            .is_some_and(|s| s.debug_trace)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTelemetry {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub active_cmds: usize,
    #[serde(default)]
    pub total_calls: u64,
    #[serde(default)]
    pub debug_trace: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormTelemetry {
    #[serde(default)]
    pub form: String,
    #[serde(default)]
    pub count: u64,
    #[serde(default)]
    pub route: String,
    #[serde(default)]
    pub total_cpu_us: u64,
    #[serde(default)]
    pub total_wall_us: u64,
    #[serde(default)]
    pub max_wall_us: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FallbackTelemetry {
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub count: u64,
}

/// Summary fields visible when the Telemetry Panel is closed. Used to avoid
/// waking Weave on background stat changes that affect nothing on screen.
#[derive(Clone, Debug, PartialEq, Eq)]
struct VisibleSummary {
    sync_state: String,
    daemon_pid: u32,
    m1_rounded: i64,
    gate_active: usize,
    gate_limit: usize,
    gate_queued: usize,
    active_by_session: Vec<(String, usize)>,
}

impl VisibleSummary {
    fn of(snap: &TelemetrySnapshot) -> Self {
        let mut active_by_session: Vec<(String, usize)> = snap
            .sessions
            .iter()
            .filter(|s| s.active_cmds > 0)
            .map(|s| (s.id.clone(), s.active_cmds))
            .collect();
        active_by_session.sort();
        Self {
            sync_state: snap.sync_state.clone(),
            daemon_pid: snap.daemon_pid,
            m1_rounded: snap.m1_no_shell_pct.round() as i64,
            gate_active: snap.gate_active,
            gate_limit: snap.gate_limit,
            gate_queued: snap.gate_queued,
            active_by_session,
        }
    }
}

/// Returns true when `program` looks like a `rush` binary (not `/bin/sh`, etc.).
pub(crate) fn is_rush_program(program: &Path) -> bool {
    program
        .file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| name == "rush" || name.starts_with("rush-"))
}

/// Default runtime directory for `rush --daemon`: `/tmp/hangar-rush-<uid>`
/// (short path to stay well under macOS's 104-byte `sun_path` socket limit).
pub(crate) fn default_runtime_dir() -> PathBuf {
    // SAFETY: geteuid has no preconditions and never fails.
    let uid = unsafe { libc::geteuid() };
    PathBuf::from(format!("/tmp/{}-rush-{uid}", crate::instance_name()))
}

fn ensure_private_dir(path: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

/// Creates `<runtime_dir>` (`0700`) and `<runtime_dir>/shims` (`0700`) with
/// symlinks `rush-agent`, `sh`, `bash`, `zsh` -> `rush_program`.
pub(crate) fn setup_shims(runtime_dir: &Path, rush_program: &Path) -> io::Result<PathBuf> {
    ensure_private_dir(runtime_dir)?;
    let shims_dir = runtime_dir.join("shims");
    ensure_private_dir(&shims_dir)?;
    for name in SHIM_NAMES {
        let link = shims_dir.join(name);
        if let Ok(target) = fs::read_link(&link) {
            if target == rush_program {
                continue;
            }
            let _ = fs::remove_file(&link);
        } else if link.exists() {
            let _ = fs::remove_file(&link);
        }
        symlink(rush_program, &link)?;
    }
    Ok(shims_dir)
}

/// Injects Frozen Contract v1 multi-agent environment variables into `options`.
pub(crate) fn inject_env(
    options: &mut SpawnOptions,
    session_id: SessionId,
    runtime_dir: &Path,
    shims_dir: &Path,
    rush_program: &Path,
    inherited_path: Option<&OsStr>,
    login_shell: Option<&OsStr>,
) {
    let login = login_shell
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| OsStr::new("/bin/zsh"));
    let mut new_path = OsString::from(shims_dir);
    if let Some(rest) = inherited_path.filter(|v| !v.is_empty()) {
        // Avoid duplicating `shims_dir` if already prefixed.
        let already_first = std::env::split_paths(rest)
            .next()
            .is_some_and(|first| first == shims_dir);
        if already_first {
            new_path = rest.to_os_string();
        } else {
            new_path.push(":");
            new_path.push(rest);
        }
    }
    options.env.push((
        OsString::from("HANGAR_SESSION_ID"),
        OsString::from(session_id.to_string()),
    ));
    // The interactive shell consumes this before reading startup files. Never
    // interpolate workspace names, repository data or PTY output into it.
    options.env.push((
        OsString::from("HANGAR_AGENT_BRIEF"),
        OsString::from(crate::cli::AGENT_BRIEF),
    ));
    options.env.push((
        OsString::from("RUSH_DAEMON_DIR"),
        runtime_dir.as_os_str().to_os_string(),
    ));
    options.env.push((
        OsString::from("CLAUDE_CODE_SHELL_PREFIX"),
        shims_dir.join("rush-agent").into_os_string(),
    ));
    options
        .env
        .push((OsString::from("RUSH_LOGIN_SHELL"), login.to_os_string()));
    options.env.push((
        OsString::from("SHELL"),
        rush_program.as_os_str().to_os_string(),
    ));
    options.env.push((
        OsString::from("RUSH_SHIM_DIR"),
        shims_dir.as_os_str().to_os_string(),
    ));
    options.env.push((OsString::from("PATH"), new_path));
}

struct UnlinkGuard(PathBuf);

impl Drop for UnlinkGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn path_cstring(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL"))
}

fn mkfifo_0600(path: &Path) -> io::Result<()> {
    let cpath = path_cstring(path)?;
    // SAFETY: `cpath` is a valid NUL-terminated path string.
    let rc = unsafe { libc::mkfifo(cpath.as_ptr(), 0o600) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn open_fifo(path: &Path, flags: libc::c_int) -> io::Result<File> {
    let cpath = path_cstring(path)?;
    // SAFETY: `cpath` is a valid NUL-terminated path string.
    let fd = unsafe { libc::open(cpath.as_ptr(), flags | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fd` is a newly opened owned file descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn open_fifo_wronly_nonblock(path: &Path) -> io::Result<File> {
    open_fifo(path, libc::O_WRONLY | libc::O_NONBLOCK)
}

#[cfg(test)]
fn open_fifo_rdwr(path: &Path) -> io::Result<File> {
    open_fifo(path, libc::O_RDWR)
}

fn rpc_roundtrip(runtime_dir: &Path, request: &serde_json::Value) -> io::Result<String> {
    let sock = runtime_dir.join("rpc.sock");
    let line = request.to_string();
    match rpc_roundtrip_uds(&sock, &line) {
        Ok(resp) => Ok(resp),
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::PermissionDenied
                    | io::ErrorKind::NotFound
                    | io::ErrorKind::ConnectionRefused
            ) && runtime_dir.join("rpc.fifo").exists() =>
        {
            rpc_roundtrip_fifo(runtime_dir, request)
        }
        Err(err) => Err(err),
    }
}

fn rpc_roundtrip_uds(sock: &Path, request_line: &str) -> io::Result<String> {
    let stream = UnixStream::connect(sock)?;
    let _ = stream.set_read_timeout(Some(RPC_TIMEOUT));
    let _ = stream.set_write_timeout(Some(RPC_TIMEOUT));
    rpc_on_stream(stream, request_line)
}

fn rpc_roundtrip_fifo(runtime_dir: &Path, request: &serde_json::Value) -> io::Result<String> {
    static FIFO_SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = FIFO_SEQ.fetch_add(1, Ordering::Relaxed);
    let reply_name = format!("reply-{}-{seq}.fifo", std::process::id());
    let reply_path = runtime_dir.join(&reply_name);
    let _ = fs::remove_file(&reply_path);
    mkfifo_0600(&reply_path)?;
    let _guard = UnlinkGuard(reply_path.clone());

    // Open reply FIFO read-only non-blocking BEFORE sending request so the
    // daemon's O_WRONLY | O_NONBLOCK open succeeds immediately.
    let reply_file = open_fifo(&reply_path, libc::O_RDONLY | libc::O_NONBLOCK)?;

    let mut payload = request.clone();
    if let Some(obj) = payload.as_object_mut() {
        obj.insert(
            "reply".to_owned(),
            serde_json::Value::String(reply_name.clone()),
        );
    }
    let mut line = payload.to_string();
    line.push('\n');

    {
        let mut req_file = open_fifo_wronly_nonblock(&runtime_dir.join("rpc.fifo"))?;
        req_file.write_all(line.as_bytes())?;
    }

    let deadline = Instant::now() + RPC_TIMEOUT;
    let mut buf = Vec::with_capacity(512);
    let mut chunk = [0u8; 4096];
    let fd = reply_file.as_raw_fd();
    loop {
        if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            buf.truncate(pos + 1);
            break;
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "timed out waiting for rpc.fifo reply",
            ));
        }
        let remain_ms = deadline
            .saturating_duration_since(now)
            .as_millis()
            .min(i32::MAX as u128) as libc::c_int;
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: `pfd` is a valid single-element pollfd struct.
        let ready = unsafe { libc::poll(&mut pfd, 1, remain_ms.max(1)) };
        if ready < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        if ready == 0 {
            continue;
        }
        // SAFETY: `chunk` is a valid writable buffer of `chunk.len()` bytes.
        let n = unsafe { libc::read(fd, chunk.as_mut_ptr().cast(), chunk.len()) };
        if n > 0 {
            buf.extend_from_slice(&chunk[..n as usize]);
        } else if n == 0 {
            if !buf.is_empty() {
                break;
            }
            thread::sleep(Duration::from_millis(2));
        } else {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::WouldBlock || err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
    }
    let response =
        String::from_utf8(buf).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    if response.trim().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "empty rpc.fifo response",
        ));
    }
    Ok(response)
}

fn rpc_on_stream(mut stream: UnixStream, request_line: &str) -> io::Result<String> {
    stream.write_all(request_line.as_bytes())?;
    if !request_line.ends_with('\n') {
        stream.write_all(b"\n")?;
    }
    stream.flush()?;
    let mut reader = BufReader::new(stream);
    let mut response = String::new();
    reader.read_line(&mut response)?;
    if response.trim().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "empty rpc response",
        ));
    }
    Ok(response)
}

pub(crate) fn parse_status_line(line: &str) -> io::Result<TelemetrySnapshot> {
    serde_json::from_str::<TelemetrySnapshot>(line)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

#[cfg(test)]
pub(crate) fn status_request() -> &'static str {
    "{\"op\":\"status\"}\n"
}

#[cfg(test)]
pub(crate) fn set_gate_request(limit: usize) -> String {
    serde_json::json!({ "op": "set_gate", "limit": limit }).to_string()
}

#[cfg(test)]
pub(crate) fn set_debug_request(session_id: &str, enabled: bool) -> String {
    serde_json::json!({
        "op": "set_debug",
        "session_id": session_id,
        "enabled": enabled,
    })
    .to_string()
}

#[cfg(test)]
pub(crate) fn reset_stats_request() -> &'static str {
    "{\"op\":\"reset_stats\"}\n"
}

pub(crate) fn fetch_status(runtime_dir: &Path) -> io::Result<TelemetrySnapshot> {
    let line = rpc_roundtrip(runtime_dir, &serde_json::json!({ "op": "status" }))?;
    parse_status_line(&line)
}

pub(crate) fn set_gate(runtime_dir: &Path, limit: usize) -> io::Result<()> {
    let _ = rpc_roundtrip(
        runtime_dir,
        &serde_json::json!({ "op": "set_gate", "limit": limit }),
    )?;
    Ok(())
}

pub(crate) fn set_debug(runtime_dir: &Path, session_id: &str, enabled: bool) -> io::Result<()> {
    let _ = rpc_roundtrip(
        runtime_dir,
        &serde_json::json!({
            "op": "set_debug",
            "session_id": session_id,
            "enabled": enabled,
        }),
    )?;
    Ok(())
}

pub(crate) fn reset_stats(runtime_dir: &Path) -> io::Result<()> {
    let _ = rpc_roundtrip(runtime_dir, &serde_json::json!({ "op": "reset_stats" }))?;
    Ok(())
}

/// Ensures `rush --daemon --dir <runtime_dir>` is running. Non-fatal if the
/// installed `rush` binary does not yet support `--daemon` or fails to spawn.
pub(crate) fn ensure_daemon(runtime_dir: &Path, rush_program: &Path) {
    let sock = runtime_dir.join("rpc.sock");
    let fifo = runtime_dir.join("rpc.fifo");
    if UnixStream::connect(&sock).is_ok() || open_fifo_wronly_nonblock(&fifo).is_ok() {
        return;
    }
    let _ = Command::new(rush_program)
        .arg("--daemon")
        .arg("--dir")
        .arg(runtime_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

struct PollSignal {
    stop: bool,
    poke: u64,
}

/// Live bridge between `hangar` and `rush --daemon`.
pub(crate) struct RushBridge {
    runtime_dir: PathBuf,
    shims_dir: PathBuf,
    rush_program: PathBuf,
    panel_open: Arc<AtomicBool>,
    signal: Arc<(Mutex<PollSignal>, Condvar)>,
    poller: Option<JoinHandle<()>>,
}

impl RushBridge {
    pub(crate) fn start(
        rush_program: PathBuf,
        runtime_dir: PathBuf,
        on_update: impl Fn(TelemetrySnapshot) + Send + 'static,
    ) -> io::Result<Self> {
        // Fail before a test can replace live shims or send RPCs to the user's daemon.
        #[cfg(test)]
        assert_ne!(
            runtime_dir,
            default_runtime_dir(),
            "use a private Rush runtime in tests"
        );
        let shims_dir = setup_shims(&runtime_dir, &rush_program)?;
        ensure_daemon(&runtime_dir, &rush_program);
        let poll_dir = runtime_dir.clone();
        let program = rush_program.clone();
        let panel_open = Arc::new(AtomicBool::new(false));
        let signal = Arc::new((
            Mutex::new(PollSignal {
                stop: false,
                poke: 0,
            }),
            Condvar::new(),
        ));
        let poll_panel = Arc::clone(&panel_open);
        let poll_signal = Arc::clone(&signal);
        let poller = thread::Builder::new()
            .name("hangar-rush-telemetry".to_owned())
            .spawn(move || {
                poll_loop(&program, &poll_dir, &poll_panel, &poll_signal, on_update);
            })?;
        Ok(Self {
            runtime_dir,
            shims_dir,
            rush_program,
            panel_open,
            signal,
            poller: Some(poller),
        })
    }

    pub(crate) fn inject_session_env(&self, session_id: SessionId, options: &mut SpawnOptions) {
        let inherited_path = std::env::var_os("PATH");
        let login_shell = std::env::var_os("SHELL");
        inject_env(
            options,
            session_id,
            &self.runtime_dir,
            &self.shims_dir,
            &self.rush_program,
            inherited_path.as_deref(),
            login_shell.as_deref(),
        );
    }

    pub(crate) fn set_panel_open(&self, open: bool) {
        let prev = self.panel_open.swap(open, Ordering::SeqCst);
        if open && !prev {
            self.poke();
        }
    }

    pub(crate) fn set_gate(&self, limit: usize) {
        if set_gate(&self.runtime_dir, limit).is_ok() {
            self.poke();
        }
    }

    pub(crate) fn set_debug(&self, session_id: &str, enabled: bool) {
        if set_debug(&self.runtime_dir, session_id, enabled).is_ok() {
            self.poke();
        }
    }

    pub(crate) fn reset_stats(&self) {
        if reset_stats(&self.runtime_dir).is_ok() {
            self.poke();
        }
    }

    fn poke(&self) {
        let (lock, cv) = &*self.signal;
        let mut guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        guard.poke = guard.poke.wrapping_add(1);
        cv.notify_all();
    }
}

impl Drop for RushBridge {
    fn drop(&mut self) {
        {
            let (lock, cv) = &*self.signal;
            let mut guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
            guard.stop = true;
            cv.notify_all();
        }
        if let Some(handle) = self.poller.take() {
            let _ = handle.join();
        }
    }
}

fn poll_loop(
    program: &Path,
    runtime_dir: &Path,
    panel_open: &AtomicBool,
    signal: &(Mutex<PollSignal>, Condvar),
    on_update: impl Fn(TelemetrySnapshot),
) {
    let mut supervisor = supervisor::Supervisor::default();
    let mut last_full: Option<TelemetrySnapshot> = None;
    let mut last_summary: Option<VisibleSummary> = None;
    let mut last_poke = 0u64;
    loop {
        {
            let mut snap = fetch_status(runtime_dir).unwrap_or_default();
            snap.sync_state = supervisor.tick(runtime_dir, program, &snap);
            if snap.sync_state == "Synced"
                && snap.build["build_id"] != supervisor.active_id.as_str()
            {
                if let Ok(fresh) = fetch_status(runtime_dir) {
                    snap = fresh;
                    snap.sync_state = supervisor.tick(runtime_dir, program, &snap);
                }
            }
            let open = panel_open.load(Ordering::SeqCst);
            let summary = VisibleSummary::of(&snap);
            let changed = if open {
                last_full.as_ref() != Some(&snap)
            } else {
                last_summary.as_ref() != Some(&summary)
            };
            if changed {
                last_full = Some(snap.clone());
                last_summary = Some(summary);
                on_update(snap);
            }
        }
        let (lock, cv) = signal;
        let mut guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.stop {
            return;
        }
        if guard.poke != last_poke {
            last_poke = guard.poke;
            continue;
        }
        let (next, _) = cv
            .wait_timeout(guard, POLL_INTERVAL)
            .unwrap_or_else(PoisonError::into_inner);
        guard = next;
        if guard.stop {
            return;
        }
        last_poke = guard.poke;
    }
}

#[cfg(test)]
pub(crate) fn assert_test_shims(runtime: &Path, program: &Path) {
    for name in SHIM_NAMES {
        let link = runtime.join("shims").join(name);
        assert_eq!(fs::read_link(&link).unwrap(), program, "{name}");
    }
}

/// Each open panel owns its selected time range. No history RPCs while closed.
pub(crate) fn history_worker(
    runtime_dir: &Path,
    input: std::sync::mpsc::Receiver<Option<u64>>,
    output: impl Fn((u64, serde_json::Value)),
) {
    use std::sync::mpsc::RecvTimeoutError;
    let mut selection = None;
    loop {
        selection = match selection {
            None => match input.recv() {
                Ok(v) => v,
                Err(_) => return,
            },
            Some(n) => match input.recv_timeout(Duration::from_secs(10)) {
                Ok(v) => v,
                Err(RecvTimeoutError::Timeout) => Some(n),
                Err(_) => return,
            },
        };
        if let Some(n) = selection {
            let result = rpc_roundtrip(
                runtime_dir,
                &serde_json::json!({"op":"history","minutes":n}),
            )
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
            output((n, result));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::fs::PermissionsExt;

    fn scratch(name: &str) -> PathBuf {
        let dir = PathBuf::from(format!("/tmp/hangar-rb-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn history_uses_session_runtime() {
        use std::os::unix::net::UnixListener;
        let runtime = scratch("history");
        let server = UnixListener::bind(runtime.join("rpc.sock")).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let (send, results) = std::sync::mpsc::channel();
        let dir = runtime.clone();
        let worker = thread::spawn(move || history_worker(&dir, rx, |v| send.send(v).unwrap()));
        tx.send(Some(30)).unwrap();
        server.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut socket = loop {
            if let Ok((s, _)) = server.accept() {
                break s;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        };
        let mut request = String::new();
        BufReader::new(&socket).read_line(&mut request).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&request).unwrap(),
            serde_json::json!({"op":"history","minutes":30})
        );
        writeln!(socket, "{}", serde_json::json!({"fixture":true})).unwrap();
        assert_eq!(
            results.recv_timeout(Duration::from_secs(2)).unwrap(),
            (30, serde_json::json!({"fixture":true}))
        );
        drop(tx);
        worker.join().unwrap();
        fs::remove_dir_all(runtime).unwrap();
    }
    #[test]
    fn setup_shims_creates_0700_dirs_and_all_four_symlinks() {
        let dir = scratch("shims");
        let runtime = dir.join("runtime");
        let rush = dir.join("rush");
        std::fs::write(&rush, "#!/bin/sh\n").unwrap();

        let shims = setup_shims(&runtime, &rush).unwrap();
        assert_eq!(shims, runtime.join("shims"));
        assert_eq!(
            std::fs::metadata(&runtime).unwrap().permissions().mode() & 0o777,
            0o700
        );
        for name in ["rush-agent", "sh", "bash", "zsh"] {
            let link = shims.join(name);
            assert_eq!(std::fs::read_link(&link).unwrap(), rush, "{name}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn inject_env_sets_all_frozen_contract_v1_variables() {
        let mut opts = SpawnOptions::new("/usr/local/bin/rush", "/tmp");
        inject_env(
            &mut opts,
            42,
            Path::new("/tmp/hangar-rush-501"),
            Path::new("/tmp/hangar-rush-501/shims"),
            Path::new("/usr/local/bin/rush"),
            Some(OsStr::new("/usr/bin:/bin")),
            Some(OsStr::new("/bin/zsh")),
        );
        let get = |k: &str| {
            opts.env
                .iter()
                .rev()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v.to_string_lossy().into_owned())
        };
        assert_eq!(get("HANGAR_SESSION_ID").as_deref(), Some("42"));
        let brief = get("HANGAR_AGENT_BRIEF").expect("Hangar provides the startup prompt");
        assert_eq!(brief, include_str!("../docs/agent-context.md"));
        assert!(!brief.contains("--when-idle"));
        assert!(!brief.contains("tab wait"));
        assert!(!brief.contains("/tmp/hangar-rush-501"));
        assert_eq!(
            get("RUSH_DAEMON_DIR").as_deref(),
            Some("/tmp/hangar-rush-501")
        );
        assert_eq!(
            get("CLAUDE_CODE_SHELL_PREFIX").as_deref(),
            Some("/tmp/hangar-rush-501/shims/rush-agent")
        );
        assert_eq!(get("RUSH_LOGIN_SHELL").as_deref(), Some("/bin/zsh"));
        assert_eq!(get("SHELL").as_deref(), Some("/usr/local/bin/rush"));
        assert_eq!(
            get("RUSH_SHIM_DIR").as_deref(),
            Some("/tmp/hangar-rush-501/shims")
        );
        assert_eq!(
            get("PATH").as_deref(),
            Some("/tmp/hangar-rush-501/shims:/usr/bin:/bin")
        );
    }

    #[test]
    fn rpc_client_parses_status_and_sends_control_ops() {
        let roundtrip = |req: &str, resp: &str| -> (String, String) {
            let (client, server) = UnixStream::pair().unwrap();
            let resp = resp.to_owned();
            let handle = std::thread::spawn(move || {
                let mut reader = BufReader::new(server.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let mut writer = server;
                writeln!(writer, "{resp}").unwrap();
                line.trim().to_owned()
            });
            let got = rpc_on_stream(client, req).unwrap();
            let sent = handle.join().unwrap();
            (sent, got)
        };

        let status_json = r#"{"ok":true,"daemon_pid":1234,"uptime_secs":99,"total_calls":100,"rush_inproc_calls":80,"rush_daemon_calls":10,"rush_ext_calls":7,"fallback_zsh_calls":2,"fallback_bash_calls":1,"fallback_sh_calls":0,"blocked_calls":0,"m1_no_shell_pct":97.0,"m2_inproc_pct":90.0,"total_cpu_us":50000,"total_wall_us":90000,"estimated_saved_cpu_us":4500000,"gate_limit":6,"gate_active":2,"gate_queued":1,"total_gate_wait_us":12000,"sessions":[{"id":"0","active_cmds":3,"total_calls":50,"debug_trace":true}],"top_forms":[{"form":"grep -rn | head -n","count":40,"route":"rush_inproc","total_cpu_us":1200,"total_wall_us":2000,"max_wall_us":150}],"top_fallbacks":[{"reason":"zsh glob qualifier","count":2}]}"#;
        let (sent, got) = roundtrip(status_request(), status_json);
        assert_eq!(sent, "{\"op\":\"status\"}");
        let snap = parse_status_line(&got).unwrap();
        assert!(snap.ok);
        assert_eq!(snap.daemon_pid, 1234);
        assert_eq!(snap.total_calls, 100);
        assert_eq!(snap.gate_limit, 6);
        assert_eq!(snap.gate_active, 2);
        assert_eq!(snap.gate_queued, 1);
        assert_eq!(snap.sessions.len(), 1);
        assert_eq!(snap.sessions[0].active_cmds, 3);
        assert!(snap.sessions[0].debug_trace);
        assert_eq!(snap.top_forms[0].form, "grep -rn | head -n");
        assert_eq!(snap.top_fallbacks[0].reason, "zsh glob qualifier");

        let (sent_gate, _) = roundtrip(&set_gate_request(8), "{\"ok\":true}");
        assert!(sent_gate.contains("\"set_gate\"") && sent_gate.contains("8"));
        let (sent_dbg, _) = roundtrip(&set_debug_request("0", false), "{\"ok\":true}");
        assert!(sent_dbg.contains("\"set_debug\"") && sent_dbg.contains("\"0\""));
        let (sent_rst, _) = roundtrip(reset_stats_request(), "{\"ok\":true}");
        assert_eq!(sent_rst, "{\"op\":\"reset_stats\"}");
    }

    #[test]
    fn is_rush_program_distinguishes_rush_from_system_shells() {
        assert!(is_rush_program(Path::new("/Users/me/.local/bin/rush")));
        assert!(is_rush_program(Path::new("/tmp/target/release/rush")));
        assert!(is_rush_program(Path::new("/tmp/rush-dev")));
        assert!(!is_rush_program(Path::new("/bin/sh")));
        assert!(!is_rush_program(Path::new("/bin/zsh")));
    }

    #[test]
    fn fifo_fallback_roundtrip_handles_status_and_control_ops_live() {
        let dir = scratch("fifo-rpc");
        let rpc_fifo = dir.join("rpc.fifo");
        mkfifo_0600(&rpc_fifo).unwrap();
        // Open the server end before spawning so the FIFO reader is live
        // before the client opens `rpc.fifo` with `O_WRONLY | O_NONBLOCK`.
        let file = open_fifo_rdwr(&rpc_fifo).unwrap();

        let dir_srv = dir.clone();
        let server = std::thread::spawn(move || {
            let mut reader = BufReader::new(file.try_clone().unwrap());
            let mut seen = Vec::new();
            for _ in 0..4 {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let req: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
                let reply_name = req["reply"].as_str().unwrap().to_owned();
                assert!(!reply_name.contains('/') && !reply_name.contains(".."));
                let op = req["op"].as_str().unwrap().to_owned();
                seen.push(op.clone());
                let resp = if op == "status" {
                    r#"{"ok":true,"daemon_pid":777,"uptime_secs":12,"total_calls":50,"rush_inproc_calls":45,"rush_daemon_calls":3,"rush_ext_calls":2,"fallback_zsh_calls":0,"fallback_bash_calls":0,"fallback_sh_calls":0,"blocked_calls":0,"m1_no_shell_pct":100.0,"m2_inproc_pct":96.0,"total_cpu_us":1000,"total_wall_us":2000,"estimated_saved_cpu_us":50000,"gate_limit":4,"gate_active":1,"gate_queued":0,"total_gate_wait_us":0,"sessions":[{"id":"0","active_cmds":1,"total_calls":50,"debug_trace":true}],"top_forms":[],"top_fallbacks":[]}"#
                } else {
                    r#"{"ok":true}"#
                };
                let mut reply_file = open_fifo_wronly_nonblock(&dir_srv.join(&reply_name)).unwrap();
                writeln!(reply_file, "{resp}").unwrap();
            }
            drop(file);
            seen
        });

        // No rpc.sock exists, so rpc calls must automatically fall back to rpc.fifo.
        let snap = fetch_status(&dir).unwrap();
        assert!(snap.ok);
        assert_eq!(snap.daemon_pid, 777);
        assert_eq!(snap.gate_limit, 4);
        assert_eq!(snap.sessions[0].active_cmds, 1);

        set_gate(&dir, 8).unwrap();
        set_debug(&dir, "0", false).unwrap();
        reset_stats(&dir).unwrap();

        let ops = server.join().unwrap();
        assert_eq!(ops, ["status", "set_gate", "set_debug", "reset_stats"]);
        // Verify all temporary reply-*.fifo files were cleaned up.
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("reply-"))
            .collect();
        assert!(leftovers.is_empty(), "leftover reply fifos: {leftovers:?}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn uds_rpc_server_and_rush_bridge_lifecycle_and_helpers() {
        use std::os::unix::net::UnixListener;

        let dir = PathBuf::from(format!("/tmp/hg-rush-cov-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // 1. TelemetrySnapshot helper methods + default_runtime_dir + parse_status_line error.
        let mut snap = TelemetrySnapshot::default();
        snap.sessions.push(SessionTelemetry {
            id: "7".into(),
            active_cmds: 3,
            total_calls: 10,
            debug_trace: true,
        });
        assert_eq!(snap.active_cmds_for("7"), 3);
        assert_eq!(snap.active_cmds_for("999"), 0);
        assert!(snap.debug_trace_for("7"));
        assert!(!snap.debug_trace_for("999"));
        assert!(default_runtime_dir()
            .to_string_lossy()
            .contains("/tmp/hangar-rush-"));
        assert!(parse_status_line("not-json").is_err());
        assert!(path_cstring(Path::new("/tmp/a\0b")).is_err());

        // 2. setup_shims replaces stale symlink & regular file; inject_env avoids duplicate PATH.
        let shims = dir.join("shims");
        fs::create_dir_all(&shims).unwrap();
        symlink(Path::new("/old/rush"), shims.join("sh")).unwrap();
        fs::write(shims.join("bash"), "regular").unwrap();
        let shims_dir = setup_shims(&dir, Path::new("/bin/sh")).unwrap();
        assert_eq!(
            fs::read_link(shims_dir.join("sh")).unwrap(),
            Path::new("/bin/sh")
        );
        assert_eq!(
            fs::read_link(shims_dir.join("bash")).unwrap(),
            Path::new("/bin/sh")
        );
        // Second call hits the already-matching symlink fast path.
        setup_shims(&dir, Path::new("/bin/sh")).unwrap();

        let mut opts = SpawnOptions::new("/bin/sh", "/");
        let prefixed = OsString::from(format!("{}:/usr/bin", shims_dir.display()));
        inject_env(
            &mut opts,
            2,
            &dir,
            &shims_dir,
            Path::new("/bin/sh"),
            Some(&prefixed),
            None,
        );
        let path_val = opts
            .env
            .iter()
            .find(|(k, _)| k == "PATH")
            .unwrap()
            .1
            .to_string_lossy()
            .into_owned();
        assert_eq!(path_val, prefixed.to_string_lossy());
        let login_val = opts
            .env
            .iter()
            .find(|(k, _)| k == "RUSH_LOGIN_SHELL")
            .unwrap()
            .1
            .to_string_lossy()
            .into_owned();
        assert_eq!(login_val, "/bin/zsh");

        // 3. rpc_on_stream empty EOF error.
        let (c_eof, s_eof) = UnixStream::pair().unwrap();
        let _ = s_eof.shutdown(std::net::Shutdown::Both);
        drop(s_eof);
        assert!(rpc_on_stream(c_eof, "{\"op\":\"status\"}").is_err());

        // 4. Live mock UDS `rpc.sock` server driving `RushBridge::start`, `poll_loop`,
        //    `set_panel_open`, `set_gate`, `set_debug`, `reset_stats`, `inject_session_env`,
        //    and clean `Drop`.
        let sock_path = dir.join("rpc.sock");
        let listener = UnixListener::bind(&sock_path).unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop_srv = Arc::new(AtomicBool::new(false));
        let stop_srv_bg = Arc::clone(&stop_srv);
        let seen_ops: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_ops_bg = Arc::clone(&seen_ops);
        let gate_val = Arc::new(AtomicU64::new(4));
        let gate_val_bg = Arc::clone(&gate_val);

        let srv = thread::spawn(move || {
            while !stop_srv_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let mut line = String::new();
                        let mut reader = BufReader::new(stream.try_clone().unwrap());
                        if reader.read_line(&mut line).unwrap_or(0) > 0 {
                            if let Ok(v) = serde_json::from_str::<serde_json::Value>(line.trim()) {
                                let op = v["op"].as_str().unwrap_or("").to_owned();
                                seen_ops_bg.lock().unwrap().push(op.clone());
                                if op == "set_gate" {
                                    if let Some(lim) = v["limit"].as_u64() {
                                        gate_val_bg.store(lim, Ordering::Relaxed);
                                    }
                                }
                                let g = gate_val_bg.load(Ordering::Relaxed);
                                let resp = if op == "status" {
                                    format!(
                                        r#"{{"ok":true,"daemon_pid":55,"uptime_secs":3,"total_calls":10,"m1_no_shell_pct":95.0,"gate_limit":{g},"gate_active":1,"gate_queued":0,"sessions":[{{"id":"0","active_cmds":1,"total_calls":10,"debug_trace":false}}]}}"#
                                    )
                                } else {
                                    r#"{"ok":true}"#.to_owned()
                                };
                                let _ = writeln!(stream, "{resp}");
                            }
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        let updates: Arc<Mutex<Vec<TelemetrySnapshot>>> = Arc::new(Mutex::new(Vec::new()));
        let updates_bg = Arc::clone(&updates);
        let bridge = RushBridge::start(PathBuf::from("/bin/sh"), dir.clone(), move |snap| {
            updates_bg.lock().unwrap().push(snap);
        })
        .unwrap();

        let mut env_opts = SpawnOptions::new("/bin/sh", "/");
        bridge.inject_session_env(0, &mut env_opts);
        assert!(env_opts.env.iter().any(|(k, _)| k == "RUSH_DAEMON_DIR"));

        let deadline = Instant::now() + Duration::from_secs(5);
        while updates.lock().unwrap().is_empty() {
            assert!(
                Instant::now() < deadline,
                "initial telemetry update never arrived"
            );
            thread::sleep(Duration::from_millis(15));
        }

        bridge.set_panel_open(true);
        bridge.set_gate(8);
        bridge.set_debug("0", true);
        bridge.reset_stats();

        let deadline = Instant::now() + Duration::from_secs(5);
        while !updates.lock().unwrap().iter().any(|u| u.gate_limit == 8) {
            assert!(
                Instant::now() < deadline,
                "updated gate_limit=8 never arrived"
            );
            thread::sleep(Duration::from_millis(15));
        }

        drop(bridge);
        stop_srv.store(true, Ordering::Relaxed);
        let _ = srv.join();
        let ops = seen_ops.lock().unwrap().clone();
        assert!(ops.contains(&"status".to_owned()));
        assert!(ops.contains(&"set_gate".to_owned()));
        assert!(ops.contains(&"set_debug".to_owned()));
        assert!(ops.contains(&"reset_stats".to_owned()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rpc_stream_and_fifo_edge_cases_and_ensure_daemon_spawn() {
        // `rpc_on_stream` returns UnexpectedEof when peer reads the request then closes cleanly.
        let (srv, cli) = UnixStream::pair().unwrap();
        let peer = thread::spawn(move || {
            let mut r = BufReader::new(srv);
            let mut line = String::new();
            let _ = r.read_line(&mut line);
            let _ = r.get_ref().shutdown(std::net::Shutdown::Write);
        });
        let err = rpc_on_stream(cli, "{\"op\":\"status\"}").unwrap_err();
        peer.join().unwrap();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);

        // `inject_env` with already-prefixed shims_dir does not duplicate it,
        // and `None` inherited PATH uses shims_dir directly.
        let shims = PathBuf::from("/tmp/fake-shims");
        let mut opts1 = SpawnOptions::new("/bin/sh", "/");
        inject_env(
            &mut opts1,
            1,
            Path::new("/tmp/fake-rt"),
            &shims,
            Path::new("/usr/bin/rush"),
            Some(OsStr::new("/tmp/fake-shims:/usr/bin")),
            None,
        );
        let p1 = opts1
            .env
            .iter()
            .find(|(k, _)| k == "PATH")
            .unwrap()
            .1
            .to_string_lossy()
            .into_owned();
        assert_eq!(p1, "/tmp/fake-shims:/usr/bin");

        let mut opts2 = SpawnOptions::new("/bin/sh", "/");
        inject_env(
            &mut opts2,
            2,
            Path::new("/tmp/fake-rt"),
            &shims,
            Path::new("/usr/bin/rush"),
            None,
            Some(OsStr::new("/bin/sh")),
        );
        let p2 = opts2
            .env
            .iter()
            .find(|(k, _)| k == "PATH")
            .unwrap()
            .1
            .to_string_lossy()
            .into_owned();
        assert_eq!(p2, "/tmp/fake-shims");

        // `ensure_daemon` spawns the configured binary when neither rpc.sock nor rpc.fifo exists.
        let dir = PathBuf::from(format!("/tmp/hg-rush-ed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        ensure_daemon(&dir, Path::new("/usr/bin/true"));

        // Mock UDS server covers `set_gate` and `set_debug` directly.
        let sock = dir.join("rpc.sock");
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let mock = thread::spawn(move || {
            for _ in 0..2 {
                let (mut s, _) = listener.accept().unwrap();
                let mut line = String::new();
                let mut r = BufReader::new(s.try_clone().unwrap());
                let _ = r.read_line(&mut line);
                let _ = s.write_all(b"{\"ok\":true}\n");
            }
        });
        set_gate(&dir, 4).unwrap();
        set_debug(&dir, "7", true).unwrap();
        mock.join().unwrap();
        let _ = fs::remove_file(&sock);

        // FIFO reply edge cases: blank newline -> UnexpectedEof, no reply -> TimedOut.
        let fifo_path = dir.join("rpc.fifo");
        mkfifo_0600(&fifo_path).unwrap();
        let req_f = open_fifo_rdwr(&fifo_path).unwrap();
        let dir_bg = dir.clone();
        let reader_thread = thread::spawn(move || {
            let mut r = BufReader::new(req_f.try_clone().unwrap());
            // 1. Reply with whitespace-only line -> `UnexpectedEof`.
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            let val: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
            let reply_name = val["reply"].as_str().unwrap();
            let mut wf = open_fifo_wronly_nonblock(&dir_bg.join(reply_name)).unwrap();
            wf.write_all(b"   \n").unwrap();
            drop(wf);

            // 2. Consume second request without replying -> `TimedOut`.
            line.clear();
            r.read_line(&mut line).unwrap();
            drop(req_f);
        });
        let empty_err = rpc_roundtrip(&dir, &serde_json::json!({ "op": "status" })).unwrap_err();
        assert_eq!(empty_err.kind(), io::ErrorKind::UnexpectedEof);
        let timeout_err = rpc_roundtrip(&dir, &serde_json::json!({ "op": "status" })).unwrap_err();
        assert_eq!(timeout_err.kind(), io::ErrorKind::TimedOut);
        reader_thread.join().unwrap();

        let _ = fs::remove_dir_all(&dir);
    }
}
