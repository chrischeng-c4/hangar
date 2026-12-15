//! Local Control Plane RPC server and client (`/tmp/hangar-ctl-<uid>.sock`).
//!
//! Exposes agent-agnostic tab inspection, messaging (`msg.send`, `msg.history`),
//! and event-driven state waiting (`tab.wait`) over a `0600` Unix domain socket.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Maximum number of records kept in the in-memory `msg.history` ring buffer.
pub const MAX_HISTORY: usize = 500;
/// Maximum number of queued `when_idle` messages per target tab.
pub const MAX_QUEUED_PER_TAB: usize = 32;
/// Default `msg.history` limit.
pub const DEFAULT_HISTORY_LIMIT: usize = 50;
/// Default `tab.wait` timeout in seconds.
pub const DEFAULT_WAIT_TIMEOUT_SEC: u64 = 300;
/// Default `tab.read` line count.
pub const DEFAULT_READ_LINES: usize = 200;

/// Default local-user Control Plane socket path (`/tmp/hangar-ctl-<uid>.sock`),
/// overridable via `HANGAR_SOCKET` for isolated tests.
pub fn default_socket_path() -> PathBuf {
    if let Ok(path) = std::env::var("HANGAR_SOCKET") {
        if !path.trim().is_empty() {
            return PathBuf::from(path);
        }
    }
    let uid = unsafe { libc::getuid() };
    PathBuf::from(format!("/tmp/hangar-ctl-{uid}.sock"))
}

/// Snapshot of one tab exposed over the Control Plane.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabInfo {
    pub session_id: u64,
    pub workspace: String,
    pub name: String,
    pub folder: String,
    pub branch: Option<String>,
    pub program: String,
    pub status: String,
    pub block_kind: Option<String>,
    pub task_summary: Option<String>,
    pub progress: Option<u8>,
    pub exit_code: Option<i32>,
    pub exit_signal: Option<i32>,
}

/// When a `msg.send` payload should be delivered to its target tab.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliverWhen {
    #[default]
    Immediate,
    WhenIdle,
}

/// Delivery lifecycle state for a recorded cross-session message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryState {
    Delivered,
    Queued,
    Failed,
}

/// One candidate tab returned inside an `ambiguous_target` error.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AmbiguousMatch {
    pub session_id: u64,
    pub workspace: String,
    pub name: String,
    pub folder: String,
}

/// Structured Control Plane error returned on the wire.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlError {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub matches: Vec<AmbiguousMatch>,
}

impl ControlError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            matches: Vec::new(),
        }
    }

    pub fn not_found(target: &str) -> Self {
        Self::new("not_found", format!("no tab matches target {target:?}"))
    }

    pub fn ambiguous(target: &str, tabs: &[TabInfo]) -> Self {
        let ids: Vec<String> = tabs.iter().map(|t| t.session_id.to_string()).collect();
        Self {
            code: "ambiguous_target".to_owned(),
            message: format!(
                "target {target:?} matches {} tabs (session_ids: {}); specify workspace:name or session_id",
                tabs.len(),
                ids.join(", ")
            ),
            matches: tabs
                .iter()
                .map(|t| AmbiguousMatch {
                    session_id: t.session_id,
                    workspace: t.workspace.clone(),
                    name: t.name.clone(),
                    folder: t.folder.clone(),
                })
                .collect(),
        }
    }

    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::new("invalid_params", message)
    }

    pub fn queue_full(session_id: u64) -> Self {
        Self::new(
            "queue_full",
            format!(
                "when_idle queue for session #{session_id} is full (limit {MAX_QUEUED_PER_TAB})"
            ),
        )
    }
}

impl std::fmt::Display for ControlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ControlError {}

/// One recorded cross-session message in `msg.history`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageRecord {
    pub id: u64,
    pub timestamp_ms: u64,
    pub from_session_id: Option<u64>,
    pub from_label: Option<String>,
    pub to_session_id: u64,
    pub to_workspace: String,
    pub to_name: String,
    pub message: String,
    pub deliver_when: DeliverWhen,
    pub delivery_state: DeliveryState,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub error: Option<String>,
}

/// Result of `msg.send` for one resolved recipient.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliveryReceipt {
    pub record_id: u64,
    pub to_session_id: u64,
    pub to_workspace: String,
    pub to_name: String,
    pub delivery_state: DeliveryState,
}

/// Result of `tab.wait`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitResult {
    pub timed_out: bool,
    pub tab: TabInfo,
}

/// Backend bridge implemented by `hangard` (and mock backends in tests).
pub trait ControlBackend: Send + Sync {
    fn list_tabs(&self) -> Vec<TabInfo>;
    fn read_tab(&self, session_id: u64, max_lines: usize) -> Result<Vec<String>, ControlError>;
    fn send_tab(&self, session_id: u64, text: &str, submit: bool) -> Result<(), ControlError>;
}

/// Resolves a target selector (`<session_id>`, `<tab-name>`, `<workspace>:<tab-name>`,
/// or `"@all"`) against `tabs`.
pub fn resolve_targets(
    tabs: &[TabInfo],
    selector: &str,
    caller_workspace: Option<&str>,
    caller_session_id: Option<u64>,
    allow_broadcast: bool,
) -> Result<Vec<TabInfo>, ControlError> {
    let selector = selector.trim();
    if selector.is_empty() {
        return Err(ControlError::invalid_params("target selector is empty"));
    }

    if selector == "@all" {
        if !allow_broadcast {
            return Err(ControlError::invalid_params(
                "\"@all\" broadcast is only supported by msg.send",
            ));
        }
        let matches: Vec<TabInfo> = tabs
            .iter()
            .filter(|t| {
                caller_workspace.is_none_or(|ws| t.workspace == ws)
                    && caller_session_id != Some(t.session_id)
            })
            .cloned()
            .collect();
        if matches.is_empty() {
            return Err(ControlError::not_found(selector));
        }
        return Ok(matches);
    }

    if let Ok(id) = selector.parse::<u64>() {
        return tabs
            .iter()
            .find(|t| t.session_id == id)
            .cloned()
            .map(|t| vec![t])
            .ok_or_else(|| ControlError::not_found(selector));
    }

    let matches: Vec<TabInfo> = if let Some((ws, name)) = selector.split_once(':') {
        tabs.iter()
            .filter(|t| t.workspace == ws && t.name == name)
            .cloned()
            .collect()
    } else if let Some(ws) = caller_workspace {
        tabs.iter()
            .filter(|t| t.workspace == ws && t.name == selector)
            .cloned()
            .collect()
    } else {
        tabs.iter()
            .filter(|t| t.name == selector)
            .cloned()
            .collect()
    };

    match matches.len() {
        0 => Err(ControlError::not_found(selector)),
        1 => Ok(matches),
        _ => Err(ControlError::ambiguous(selector, &matches)),
    }
}

/// Formats the explicit sender header prepended to `msg.send` payloads.
pub fn format_message_payload(
    from_label: Option<&str>,
    from_session_id: Option<u64>,
    message: &str,
) -> String {
    let label = from_label.map(str::trim).filter(|s| !s.is_empty());
    match (label, from_session_id) {
        (Some(label), Some(id)) => format!("[Message from {label} (#{id})] {message}"),
        (Some(label), None) => format!("[Message from {label}] {message}"),
        (None, Some(id)) => format!("[Message from #{id}] {message}"),
        (None, None) => format!("[Message] {message}"),
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn is_idle_for_delivery(status: &str) -> bool {
    matches!(status, "done" | "idle" | "waiting")
}

#[derive(Clone, Debug)]
struct QueuedMessage {
    record_id: u64,
    payload: String,
}

#[derive(Default)]
struct HubState {
    next_record_id: u64,
    history: VecDeque<MessageRecord>,
    queues: HashMap<u64, VecDeque<QueuedMessage>>,
    closed_tabs: HashMap<u64, u64>,
    epoch: u64,
}

impl HubState {
    fn push_record(&mut self, mut record: MessageRecord) -> u64 {
        self.next_record_id += 1;
        let id = self.next_record_id;
        record.id = id;
        if self.history.len() >= MAX_HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(record);
        id
    }

    fn update_record(&mut self, record_id: u64, state: DeliveryState, error: Option<String>) {
        if let Some(rec) = self.history.iter_mut().rev().find(|r| r.id == record_id) {
            rec.delivery_state = state;
            rec.error = error;
        }
    }
}

/// Stateful Control Plane coordinator owning `msg.history`, `when_idle` queues,
/// and `tab.wait` `Condvar` wakeups.
pub struct ControlHub {
    backend: Arc<dyn ControlBackend>,
    state: Mutex<HubState>,
    changed: Condvar,
}

impl ControlHub {
    pub fn new(backend: Arc<dyn ControlBackend>) -> Self {
        Self {
            backend,
            state: Mutex::new(HubState::default()),
            changed: Condvar::new(),
        }
    }

    /// Notifies the hub that `session_id` changed state (OSC 7501 or process exit).
    /// Wakes `tab.wait` waiters and flushes queued `when_idle` messages if ready.
    pub fn notify_tab_state_changed(&self, session_id: u64) {
        let ready_to_flush = self
            .backend
            .list_tabs()
            .into_iter()
            .find(|t| t.session_id == session_id)
            .is_some_and(|t| is_idle_for_delivery(&t.status));

        let to_deliver: Vec<QueuedMessage> = {
            let mut guard = self.state.lock().unwrap();
            guard.epoch = guard.epoch.wrapping_add(1);
            let drained = if ready_to_flush {
                guard
                    .queues
                    .remove(&session_id)
                    .map(|q| q.into_iter().collect())
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            self.changed.notify_all();
            drained
        };

        for item in to_deliver {
            match self.backend.send_tab(session_id, &item.payload, true) {
                Ok(()) => {
                    let mut guard = self.state.lock().unwrap();
                    guard.update_record(item.record_id, DeliveryState::Delivered, None);
                }
                Err(err) => {
                    let mut guard = self.state.lock().unwrap();
                    guard.update_record(
                        item.record_id,
                        DeliveryState::Failed,
                        Some(err.to_string()),
                    );
                }
            }
        }
    }

    /// Notifies the hub that `session_id` closed. Cancels queued `when_idle`
    /// messages (marking them `failed`) and wakes `tab.wait` waiters.
    pub fn notify_tab_closed(&self, session_id: u64) {
        let mut guard = self.state.lock().unwrap();
        guard.epoch = guard.epoch.wrapping_add(1);
        let ts = now_ms();
        guard.closed_tabs.insert(session_id, ts);
        if let Some(queue) = guard.queues.remove(&session_id) {
            for item in queue {
                guard.update_record(
                    item.record_id,
                    DeliveryState::Failed,
                    Some("target tab closed before becoming idle".to_owned()),
                );
            }
        }
        self.changed.notify_all();
    }

    pub fn list_tabs(&self) -> Vec<TabInfo> {
        self.backend.list_tabs()
    }

    pub fn tab_status(
        &self,
        target: &str,
        caller_workspace: Option<&str>,
    ) -> Result<TabInfo, ControlError> {
        let tabs = self.backend.list_tabs();
        let mut resolved = resolve_targets(&tabs, target, caller_workspace, None, false)?;
        Ok(resolved.remove(0))
    }

    pub fn tab_read(
        &self,
        target: &str,
        caller_workspace: Option<&str>,
        max_lines: usize,
    ) -> Result<(TabInfo, Vec<String>), ControlError> {
        let tab = self.tab_status(target, caller_workspace)?;
        let lines = self.backend.read_tab(tab.session_id, max_lines)?;
        Ok((tab, lines))
    }

    pub fn tab_send(
        &self,
        target: &str,
        caller_workspace: Option<&str>,
        text: &str,
        submit: bool,
    ) -> Result<TabInfo, ControlError> {
        let tab = self.tab_status(target, caller_workspace)?;
        self.backend.send_tab(tab.session_id, text, submit)?;
        Ok(tab)
    }

    pub fn msg_send(
        &self,
        to: &str,
        message: &str,
        from_session_id: Option<u64>,
        from_label: Option<&str>,
        caller_workspace: Option<&str>,
        deliver_when: DeliverWhen,
    ) -> Result<Vec<DeliveryReceipt>, ControlError> {
        let tabs = self.backend.list_tabs();
        let targets = resolve_targets(&tabs, to, caller_workspace, from_session_id, true)?;
        let payload = format_message_payload(from_label, from_session_id, message);
        let mut receipts = Vec::with_capacity(targets.len());

        for target in targets {
            let should_queue = deliver_when == DeliverWhen::WhenIdle && target.status == "running";
            if should_queue {
                let mut guard = self.state.lock().unwrap();
                let current_len = guard
                    .queues
                    .get(&target.session_id)
                    .map_or(0, VecDeque::len);
                if current_len >= MAX_QUEUED_PER_TAB {
                    return Err(ControlError::queue_full(target.session_id));
                }
                let record_id = guard.push_record(MessageRecord {
                    id: 0,
                    timestamp_ms: now_ms(),
                    from_session_id,
                    from_label: from_label.map(str::to_owned),
                    to_session_id: target.session_id,
                    to_workspace: target.workspace.clone(),
                    to_name: target.name.clone(),
                    message: message.to_owned(),
                    deliver_when,
                    delivery_state: DeliveryState::Queued,
                    error: None,
                });
                guard
                    .queues
                    .entry(target.session_id)
                    .or_default()
                    .push_back(QueuedMessage {
                        record_id,
                        payload: payload.clone(),
                    });
                receipts.push(DeliveryReceipt {
                    record_id,
                    to_session_id: target.session_id,
                    to_workspace: target.workspace,
                    to_name: target.name,
                    delivery_state: DeliveryState::Queued,
                });
            } else {
                let result = self.backend.send_tab(target.session_id, &payload, true);
                let (delivery_state, error) = match &result {
                    Ok(()) => (DeliveryState::Delivered, None),
                    Err(err) => (DeliveryState::Failed, Some(err.to_string())),
                };
                let record_id = {
                    let mut guard = self.state.lock().unwrap();
                    guard.push_record(MessageRecord {
                        id: 0,
                        timestamp_ms: now_ms(),
                        from_session_id,
                        from_label: from_label.map(str::to_owned),
                        to_session_id: target.session_id,
                        to_workspace: target.workspace.clone(),
                        to_name: target.name.clone(),
                        message: message.to_owned(),
                        deliver_when,
                        delivery_state,
                        error,
                    })
                };
                result?;
                receipts.push(DeliveryReceipt {
                    record_id,
                    to_session_id: target.session_id,
                    to_workspace: target.workspace,
                    to_name: target.name,
                    delivery_state,
                });
            }
        }
        Ok(receipts)
    }

    pub fn msg_history(
        &self,
        workspace: Option<&str>,
        session_id: Option<u64>,
        limit: usize,
    ) -> Vec<MessageRecord> {
        let guard = self.state.lock().unwrap();
        let filtered: Vec<MessageRecord> = guard
            .history
            .iter()
            .filter(|rec| {
                workspace.is_none_or(|ws| rec.to_workspace == ws)
                    && session_id
                        .is_none_or(|id| rec.to_session_id == id || rec.from_session_id == Some(id))
            })
            .cloned()
            .collect();
        let skip = filtered.len().saturating_sub(limit);
        filtered.into_iter().skip(skip).collect()
    }

    pub fn tab_wait(
        &self,
        target: &str,
        caller_workspace: Option<&str>,
        states: &[String],
        timeout: Duration,
    ) -> Result<WaitResult, ControlError> {
        let initial = self.tab_status(target, caller_workspace)?;
        let session_id = initial.session_id;
        let wanted: Vec<String> = if states.is_empty() {
            ["done", "waiting", "failed", "idle"]
                .into_iter()
                .map(str::to_owned)
                .collect()
        } else {
            states.iter().map(|s| s.trim().to_lowercase()).collect()
        };

        let deadline = Instant::now() + timeout;

        loop {
            let last_tab = if let Some(current) = self
                .backend
                .list_tabs()
                .into_iter()
                .find(|t| t.session_id == session_id)
            {
                if wanted.iter().any(|s| s == &current.status) {
                    return Ok(WaitResult {
                        timed_out: false,
                        tab: current,
                    });
                }
                current
            } else {
                return Err(ControlError::new(
                    "tab_closed",
                    format!("tab #{session_id} closed while waiting"),
                ));
            };

            let now = Instant::now();
            if now >= deadline {
                return Ok(WaitResult {
                    timed_out: true,
                    tab: last_tab,
                });
            }

            let guard = self.state.lock().unwrap();
            // Re-check before sleeping in case a transition occurred between
            // list_tabs() and acquiring the mutex.
            if let Some(current) = self
                .backend
                .list_tabs()
                .into_iter()
                .find(|t| t.session_id == session_id)
            {
                if wanted.iter().any(|s| s == &current.status) {
                    return Ok(WaitResult {
                        timed_out: false,
                        tab: current,
                    });
                }
            } else {
                return Err(ControlError::new(
                    "tab_closed",
                    format!("tab #{session_id} closed while waiting"),
                ));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            let _ = self.changed.wait_timeout(guard, remaining).unwrap();
        }
    }

    /// Dispatches one JSON-RPC request value and returns the wire response.
    pub fn handle_request(&self, req: &RpcRequest) -> RpcResponse {
        match self.dispatch(&req.method, &req.params) {
            Ok(result) => RpcResponse {
                id: req.id,
                ok: true,
                result: Some(result),
                error: None,
            },
            Err(error) => RpcResponse {
                id: req.id,
                ok: false,
                result: None,
                error: Some(error),
            },
        }
    }

    fn dispatch(&self, method: &str, params: &Value) -> Result<Value, ControlError> {
        match method {
            "tab.list" => Ok(json!({ "tabs": self.list_tabs() })),
            "tab.status" => {
                let target = req_str(params, "target")?;
                let ws = opt_str(params, "caller_workspace");
                let tab = self.tab_status(target, ws)?;
                Ok(json!({ "tab": tab }))
            }
            "tab.read" => {
                let target = req_str(params, "target")?;
                let ws = opt_str(params, "caller_workspace");
                let lines = params
                    .get("lines")
                    .and_then(Value::as_u64)
                    .map_or(DEFAULT_READ_LINES, |n| n as usize);
                let (tab, content) = self.tab_read(target, ws, lines)?;
                Ok(json!({ "tab": tab, "lines": content }))
            }
            "tab.send" => {
                let target = req_str(params, "target")?;
                let text = req_str(params, "text")?;
                let ws = opt_str(params, "caller_workspace");
                let submit = params
                    .get("submit")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let tab = self.tab_send(target, ws, text, submit)?;
                Ok(json!({ "tab": tab, "sent": true }))
            }
            "tab.wait" => {
                let target = req_str(params, "target")?;
                let ws = opt_str(params, "caller_workspace");
                let states: Vec<String> = params
                    .get("states")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                let timeout_sec = params
                    .get("timeout_sec")
                    .and_then(Value::as_u64)
                    .unwrap_or(DEFAULT_WAIT_TIMEOUT_SEC);
                let result =
                    self.tab_wait(target, ws, &states, Duration::from_secs(timeout_sec))?;
                serde_json::to_value(result)
                    .map_err(|e| ControlError::new("internal", e.to_string()))
            }
            "msg.send" => {
                let to = req_str(params, "to")?;
                let message = req_str(params, "message")?;
                let from_session_id = params.get("from_session_id").and_then(Value::as_u64);
                let from_label = opt_str(params, "from_label");
                let ws = opt_str(params, "caller_workspace");
                let deliver_when = match opt_str(params, "deliver_when") {
                    None | Some("immediate") => DeliverWhen::Immediate,
                    Some("when_idle") => DeliverWhen::WhenIdle,
                    Some(other) => {
                        return Err(ControlError::invalid_params(format!(
                            "unknown deliver_when {other:?}"
                        )));
                    }
                };
                let receipts =
                    self.msg_send(to, message, from_session_id, from_label, ws, deliver_when)?;
                Ok(json!({ "deliveries": receipts }))
            }
            "msg.history" => {
                let ws = opt_str(params, "workspace");
                let session_id = params.get("session_id").and_then(Value::as_u64);
                let limit = params
                    .get("limit")
                    .and_then(Value::as_u64)
                    .map_or(DEFAULT_HISTORY_LIMIT, |n| n as usize);
                let records = self.msg_history(ws, session_id, limit);
                Ok(json!({ "messages": records }))
            }
            other => Err(ControlError::new(
                "unknown_method",
                format!("unknown method {other:?}"),
            )),
        }
    }
}

fn req_str<'a>(params: &'a Value, key: &str) -> Result<&'a str, ControlError> {
    params
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| ControlError::invalid_params(format!("missing string field {key:?}")))
}

fn opt_str<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params.get(key).and_then(Value::as_str)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RpcRequest {
    pub id: u64,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RpcResponse {
    pub id: u64,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub error: Option<ControlError>,
}

/// Local Unix domain socket server serving a [`ControlHub`].
pub struct ControlServer {
    path: PathBuf,
    stop: Arc<AtomicBool>,
    accept_thread: Option<thread::JoinHandle<()>>,
}

impl ControlServer {
    /// Binds a `0600` Unix domain socket at `path` and spawns an accept loop.
    pub fn bind(path: impl Into<PathBuf>, hub: Arc<ControlHub>) -> std::io::Result<Self> {
        let path = path.into();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if path.exists() {
            let _ = std::fs::remove_file(&path);
        }
        let listener = UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;

        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let accept_thread = thread::Builder::new()
            .name("hangar-ctl-accept".to_owned())
            .spawn(move || {
                while !stop_flag.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let _ = stream.set_nonblocking(false);
                            let hub = Arc::clone(&hub);
                            let _ = thread::Builder::new()
                                .name("hangar-ctl-conn".to_owned())
                                .spawn(move || serve_connection(stream, hub));
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(10));
                        }
                        Err(_) => break,
                    }
                }
            })?;

        Ok(Self {
            path,
            stop,
            accept_thread: Some(accept_thread),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ControlServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

fn serve_connection(stream: UnixStream, hub: Arc<ControlHub>) {
    let Ok(writer_stream) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let mut writer = writer_stream;
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let response = match serde_json::from_str::<RpcRequest>(trimmed) {
                    Ok(req) => hub.handle_request(&req),
                    Err(err) => RpcResponse {
                        id: 0,
                        ok: false,
                        result: None,
                        error: Some(ControlError::new(
                            "parse_error",
                            format!("invalid JSON-RPC request: {err}"),
                        )),
                    },
                };
                if let Ok(encoded) = serde_json::to_string(&response) {
                    if writeln!(writer, "{encoded}").is_err() || writer.flush().is_err() {
                        break;
                    }
                }
            }
        }
    }
}

/// Client for talking to a [`ControlServer`] over its Unix domain socket.
#[derive(Clone, Debug)]
pub struct ControlClient {
    path: PathBuf,
    next_id: Arc<AtomicU64>,
}

impl ControlClient {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            next_id: Arc::new(AtomicU64::new(1)),
        }
    }

    pub fn from_env() -> Self {
        Self::new(default_socket_path())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn call(&self, method: &str, params: Value) -> Result<Value, ControlError> {
        let mut stream = UnixStream::connect(&self.path).map_err(|err| {
            ControlError::new(
                "connect_error",
                format!(
                    "failed to connect to Hangar control socket {}: {err}",
                    self.path.display()
                ),
            )
        })?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let req = RpcRequest {
            id,
            method: method.to_owned(),
            params,
        };
        let encoded = serde_json::to_string(&req)
            .map_err(|err| ControlError::new("encode_error", err.to_string()))?;
        writeln!(stream, "{encoded}")
            .and_then(|()| stream.flush())
            .map_err(|err| ControlError::new("io_error", err.to_string()))?;

        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader
            .read_line(&mut line)
            .map_err(|err| ControlError::new("io_error", err.to_string()))?;
        let resp: RpcResponse = serde_json::from_str(line.trim())
            .map_err(|err| ControlError::new("decode_error", err.to_string()))?;
        if resp.ok {
            Ok(resp.result.unwrap_or(Value::Null))
        } else {
            Err(resp
                .error
                .unwrap_or_else(|| ControlError::new("unknown_error", "request failed")))
        }
    }
}

/// [`ControlBackend`] implementation backed by `hangard`'s shared [`crate::daemon::DaemonState`].
pub struct DaemonControlBackend {
    state: Arc<crate::daemon::DaemonState>,
}

impl DaemonControlBackend {
    pub fn new(state: Arc<crate::daemon::DaemonState>) -> Self {
        Self { state }
    }
}

fn status_wire_name(status: crate::Status) -> &'static str {
    match status {
        crate::Status::Running => "running",
        crate::Status::Waiting => "waiting",
        crate::Status::Failed => "failed",
        crate::Status::Done => "done",
        crate::Status::Idle => "idle",
    }
}

fn block_kind_wire_name(kind: crate::terminal::BlockKind) -> &'static str {
    match kind {
        crate::terminal::BlockKind::Permission => "permission",
        crate::terminal::BlockKind::Question => "question",
        crate::terminal::BlockKind::Auth => "auth",
    }
}

fn session_info_to_tab(info: crate::daemon::SessionInfo) -> TabInfo {
    let (program, status) = crate::shown_state(info.exit, info.status.as_ref());
    let (task_summary, progress) = crate::shown_summary(info.status.as_ref());
    let block_kind = info
        .status
        .as_ref()
        .and_then(|s| s.kind)
        .map(|k| block_kind_wire_name(k).to_owned());
    let folder = info.folder.display().to_string();
    let trimmed = folder.trim_end_matches('/');
    let name = match trimmed.rsplit('/').next() {
        Some(last) if !last.is_empty() => last.to_owned(),
        _ => folder.clone(),
    };
    let (exit_code, exit_signal) = match info.exit {
        Some(crate::terminal::ExitStatus::Code(c)) => (Some(c), None),
        Some(crate::terminal::ExitStatus::Signal(s)) => (None, Some(s)),
        None => (None, None),
    };
    TabInfo {
        session_id: info.id,
        workspace: info.workspace,
        name,
        folder,
        branch: info.branch,
        program: program.label().to_owned(),
        status: status_wire_name(status).to_owned(),
        block_kind,
        task_summary,
        progress,
        exit_code,
        exit_signal,
    }
}

impl ControlBackend for DaemonControlBackend {
    fn list_tabs(&self) -> Vec<TabInfo> {
        self.state
            .list_sessions()
            .into_iter()
            .map(session_info_to_tab)
            .collect()
    }

    fn read_tab(&self, session_id: u64, max_lines: usize) -> Result<Vec<String>, ControlError> {
        let transport = self
            .state
            .get_transport(session_id)
            .ok_or_else(|| ControlError::not_found(&session_id.to_string()))?;
        Ok(transport.tail_lines(max_lines))
    }

    fn send_tab(&self, session_id: u64, text: &str, submit: bool) -> Result<(), ControlError> {
        let transport = self
            .state
            .get_transport(session_id)
            .ok_or_else(|| ControlError::not_found(&session_id.to_string()))?;
        transport
            .send_control_input(text, submit)
            .map_err(|err| ControlError::new("send_error", err.to_string()))
    }
}

/// Attaches a [`ControlServer`] to a running `hangard` [`crate::daemon::DaemonState`],
/// subscribing to status transitions and tab closures for `tab.wait` and `when_idle`.
pub fn attach_control_plane(
    state: Arc<crate::daemon::DaemonState>,
    socket_path: impl Into<PathBuf>,
) -> std::io::Result<ControlServer> {
    let backend = Arc::new(DaemonControlBackend::new(Arc::clone(&state)));
    let hub = Arc::new(ControlHub::new(backend));
    let listener_hub = Arc::clone(&hub);
    state.add_event_listener(Arc::new(move |event| match event {
        crate::daemon::DaemonEvent::StatusChanged { id, .. } => {
            listener_hub.notify_tab_state_changed(id);
        }
        crate::daemon::DaemonEvent::SessionClosed { id } => {
            listener_hub.notify_tab_closed(id);
        }
        _ => {}
    }));
    ControlServer::bind(socket_path, hub)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_tabs() -> Vec<TabInfo> {
        vec![
            TabInfo {
                session_id: 1,
                workspace: "devops".into(),
                name: "console".into(),
                folder: "~/devops/console".into(),
                branch: Some("main".into()),
                program: "claude".into(),
                status: "idle".into(),
                block_kind: None,
                task_summary: None,
                progress: None,
                exit_code: None,
                exit_signal: None,
            },
            TabInfo {
                session_id: 2,
                workspace: "devops".into(),
                name: "terraform".into(),
                folder: "~/devops/terraform".into(),
                branch: Some("main".into()),
                program: "codex".into(),
                status: "running".into(),
                block_kind: None,
                task_summary: None,
                progress: None,
                exit_code: None,
                exit_signal: None,
            },
            TabInfo {
                session_id: 3,
                workspace: "test-platform".into(),
                name: "qa-34".into(),
                folder: "~/tech/qa-34".into(),
                branch: Some("feat/34".into()),
                program: "agy".into(),
                status: "done".into(),
                block_kind: None,
                task_summary: None,
                progress: None,
                exit_code: None,
                exit_signal: None,
            },
            TabInfo {
                session_id: 4,
                workspace: "test-platform".into(),
                name: "qa-34".into(),
                folder: "~/tech/qa-34-copy".into(),
                branch: None,
                program: "shell".into(),
                status: "idle".into(),
                block_kind: None,
                task_summary: None,
                progress: None,
                exit_code: None,
                exit_signal: None,
            },
        ]
    }

    #[test]
    fn resolves_id_local_name_cross_workspace_broadcast_and_ambiguity() {
        let tabs = sample_tabs();
        // Numeric session_id.
        let r = resolve_targets(&tabs, "3", Some("devops"), Some(1), false).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].session_id, 3);

        // Same-workspace name.
        let r = resolve_targets(&tabs, "terraform", Some("devops"), Some(1), false).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].session_id, 2);

        // Broadcast "@all" excludes sender.
        let r = resolve_targets(&tabs, "@all", Some("devops"), Some(1), true).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].session_id, 2);

        // Ambiguous target lists matching session_ids.
        let err = resolve_targets(&tabs, "test-platform:qa-34", Some("devops"), Some(1), false)
            .unwrap_err();
        assert_eq!(err.code, "ambiguous_target");
        assert_eq!(err.matches.len(), 2);
        assert_eq!(err.matches[0].session_id, 3);
        assert_eq!(err.matches[1].session_id, 4);
    }

    #[test]
    fn formats_sender_header_variants() {
        assert_eq!(
            format_message_payload(Some("devops:console"), Some(19), "hi"),
            "[Message from devops:console (#19)] hi"
        );
        assert_eq!(
            format_message_payload(Some("devops:console"), None, "hi"),
            "[Message from devops:console] hi"
        );
        assert_eq!(
            format_message_payload(None, Some(19), "hi"),
            "[Message from #19] hi"
        );
        assert_eq!(format_message_payload(None, None, "hi"), "[Message] hi");
    }

    struct MockBackend {
        tabs: Mutex<Vec<TabInfo>>,
        sent: Mutex<Vec<(u64, String, bool)>>,
    }

    impl ControlBackend for MockBackend {
        fn list_tabs(&self) -> Vec<TabInfo> {
            self.tabs.lock().unwrap().clone()
        }

        fn read_tab(&self, session_id: u64, max_lines: usize) -> Result<Vec<String>, ControlError> {
            let lines = vec![format!("line from #{session_id}")];
            Ok(lines.into_iter().take(max_lines).collect())
        }

        fn send_tab(&self, session_id: u64, text: &str, submit: bool) -> Result<(), ControlError> {
            self.sent
                .lock()
                .unwrap()
                .push((session_id, text.to_owned(), submit));
            Ok(())
        }
    }

    #[test]
    fn when_idle_queues_while_running_flushes_on_done_and_fails_on_close() {
        let backend = Arc::new(MockBackend {
            tabs: Mutex::new(sample_tabs()),
            sent: Mutex::new(Vec::new()),
        });
        let hub = Arc::new(ControlHub::new(backend.clone()));

        // Session #2 is running -> queued.
        let receipts = hub
            .msg_send(
                "terraform",
                "run plan",
                Some(1),
                Some("devops:console"),
                Some("devops"),
                DeliverWhen::WhenIdle,
            )
            .unwrap();
        assert_eq!(receipts[0].delivery_state, DeliveryState::Queued);
        assert!(backend.sent.lock().unwrap().is_empty());

        // Transition #2 to done -> flushes immediately.
        backend.tabs.lock().unwrap()[1].status = "done".into();
        hub.notify_tab_state_changed(2);
        let sent = backend.sent.lock().unwrap().clone();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, 2);
        assert_eq!(sent[0].1, "[Message from devops:console (#1)] run plan");
        assert!(sent[0].2);

        let hist = hub.msg_history(Some("devops"), Some(2), 10);
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0].delivery_state, DeliveryState::Delivered);

        // Set #2 running again, queue another, then close #2 -> marked Failed.
        backend.tabs.lock().unwrap()[1].status = "running".into();
        let r2 = hub
            .msg_send(
                "2",
                "too late",
                Some(1),
                Some("devops:console"),
                Some("devops"),
                DeliverWhen::WhenIdle,
            )
            .unwrap();
        assert_eq!(r2[0].delivery_state, DeliveryState::Queued);
        hub.notify_tab_closed(2);
        let hist = hub.msg_history(None, Some(2), 10);
        assert_eq!(hist.last().unwrap().delivery_state, DeliveryState::Failed);
    }

    #[test]
    fn history_ring_buffer_and_queue_depth_are_bounded() {
        let backend = Arc::new(MockBackend {
            tabs: Mutex::new(sample_tabs()),
            sent: Mutex::new(Vec::new()),
        });
        let hub = Arc::new(ControlHub::new(backend));
        // Queue depth cap on running tab #2.
        for i in 0..MAX_QUEUED_PER_TAB {
            hub.msg_send(
                "2",
                &format!("q{i}"),
                Some(1),
                None,
                None,
                DeliverWhen::WhenIdle,
            )
            .unwrap();
        }
        let err = hub
            .msg_send("2", "overflow", Some(1), None, None, DeliverWhen::WhenIdle)
            .unwrap_err();
        assert_eq!(err.code, "queue_full");

        // History cap on immediate tab #3.
        for i in 0..(MAX_HISTORY + 25) {
            hub.msg_send(
                "3",
                &format!("m{i}"),
                Some(1),
                None,
                None,
                DeliverWhen::Immediate,
            )
            .unwrap();
        }
        let all = hub.msg_history(None, None, MAX_HISTORY + 100);
        assert_eq!(all.len(), MAX_HISTORY);
    }

    #[test]
    fn tab_wait_wakes_immediately_on_condvar_and_respects_timeout() {
        let backend = Arc::new(MockBackend {
            tabs: Mutex::new(sample_tabs()),
            sent: Mutex::new(Vec::new()),
        });
        let hub = Arc::new(ControlHub::new(backend.clone()));

        // Timeout when tab stays running.
        let t0 = Instant::now();
        let res = hub
            .tab_wait("2", None, &["done".into()], Duration::from_millis(60))
            .unwrap();
        assert!(res.timed_out);
        assert!(t0.elapsed() >= Duration::from_millis(50));

        // Immediate wakeup on transition from another thread.
        let hub_bg = Arc::clone(&hub);
        let backend_bg = Arc::clone(&backend);
        let t1 = Instant::now();
        let handle = thread::spawn(move || {
            thread::sleep(Duration::from_millis(30));
            backend_bg.tabs.lock().unwrap()[1].status = "done".into();
            hub_bg.notify_tab_state_changed(2);
        });
        let res = hub
            .tab_wait("2", None, &["done".into()], Duration::from_secs(5))
            .unwrap();
        handle.join().unwrap();
        assert!(!res.timed_out);
        assert_eq!(res.tab.status, "done");
        assert!(t1.elapsed() < Duration::from_secs(2));
    }
}
