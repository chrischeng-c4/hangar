//! hangar: a terminal for running many AI coding agents side by side.
//!
//! The model has two levels. A workspace is a group of sessions that the
//! user names; hangar does not assume it is a project or a repository. A
//! session is one working folder and the program that runs in it.
//!
//! Weave is the framework and Surface is the component library. [`Hangar`] is
//! plain data with no signals; [`app`] puts it in one Weave signal, and the
//! view reads that signal.

use crate::strip::StripController;
pub mod auto_nudge;
mod cells;
pub mod claude_session;
pub mod cli;
pub mod control;
pub mod daemon;
pub mod daemon_client;
mod dialog;
mod folder;
mod git_head;
mod input;
mod live;
mod look;
pub mod mcp;
mod new_workspace;
pub mod notify;
mod picker;
pub mod review;
pub mod rush_bridge;
mod sample;
mod sessions;
mod store;
mod strip;
pub mod sys_metrics;
mod telemetry_view;
pub mod terminal;
pub mod transport;
mod view;
mod wake;
pub mod worktree_diff;

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use surface_app::{CloseDecision, Key, Modifiers, Shortcut};
use surface_platform::Clipboard;
use weave_desktop::{action, Action, Setup, WeaveApp};
use weave_reactive::{effect, signal, ReadSignal, WriteSignal};

use daemon::{DaemonLayout, DaemonStatus, DaemonTabLayout, DaemonWorkspaceLayout};
use daemon_client::DaemonClient;
use live::SessionId;
pub use look::{fonts, FONT_FAMILY};
use new_workspace::{Answer, Form};
use rush_bridge::TelemetrySnapshot;
use sessions::{Sessions, Tab};
use store::{Loaded, Saved, SavedTab, SavedWorkspace, Saver};
use sys_metrics::SystemMetrics;
use terminal::{default_shell, BlockKind, ExitStatus, ProgramStatus, SpawnOptions, State};

/// What a session is doing now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// The agent is working.
    Running,
    /// The agent waits for an answer from the user.
    Waiting,
    /// The agent reported an error via OSC 7501.
    Failed,
    /// The agent finished its task.
    Done,
    /// No agent state, for example a shell at its prompt.
    Idle,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Running => "Running",
            Status::Waiting => "Waiting for reply",
            Status::Failed => "Failed",
            Status::Done => "Done",
            Status::Idle => "Idle",
        }
    }

    /// Whether `⌘J` visits a session in this state.
    pub fn needs_attention(self) -> bool {
        matches!(self, Status::Waiting | Status::Failed)
    }
}

/// The program that runs in a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Program {
    Claude,
    Codex,
    Agy,
    Shell,
}

impl Program {
    pub fn label(self) -> &'static str {
        match self {
            Program::Claude => "claude",
            Program::Codex => "codex",
            Program::Agy => "agy",
            Program::Shell => "shell",
        }
    }
}

/// What a tab with a shell shows: what its program reports, and without a
/// report what is known of the shell.
pub(crate) fn shown_state(
    exit: Option<ExitStatus>,
    report: Option<&ProgramStatus>,
) -> (Program, Status) {
    let Some(report) = report else {
        let ended_well = exit.is_some_and(ExitStatus::success);
        let status = if ended_well {
            Status::Done
        } else {
            Status::Idle
        };
        return (Program::Shell, status);
    };
    let program = match report.app.as_deref() {
        Some("claude-code") => Program::Claude,
        Some("codex" | "codex-cli" | "openai-codex") => Program::Codex,
        Some("agy" | "agy-cli" | "antigravity" | "antigravity-cli") => Program::Agy,
        _ => Program::Shell,
    };
    let status = match report.state {
        State::Blocked => Status::Waiting,
        State::Error => Status::Failed,
        State::Done => Status::Done,
        State::Working => Status::Running,
        State::Idle => Status::Idle,
    };
    (program, status)
}

pub(crate) fn shown_summary(report: Option<&ProgramStatus>) -> (Option<String>, Option<u8>) {
    let Some(report) = report else {
        return (None, None);
    };
    let title = report
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let msg = report
        .message
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let summary = match (title, msg) {
        (Some(t), Some(m)) if t != m => Some(format!("{t} — {m}")),
        (Some(t), _) => Some(t.to_owned()),
        (None, Some(m)) => Some(m.to_owned()),
        (None, None) => None,
    };
    (summary, report.progress)
}

/// Active sub-view inside a git-backed session tab.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionView {
    #[default]
    Chat,
    Diff,
    Review,
}

/// One tab: a working folder and the program that runs in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    /// The working folder, as shown to the user.
    pub folder: String,
    /// The git branch of the folder. `None` when it is not a git checkout.
    pub branch: Option<String>,
    pub program: Program,
    pub status: Status,
    /// Active view mode (`Chat`, `Diff`, or `Review`) for git-backed tabs.
    pub view: SessionView,
    /// Base ref for lock-free diff inspection (`HEAD` or `main` merge-base).
    pub diff_base: worktree_diff::DiffBase,
    /// Latest lock-free diff snapshot for this session's worktree.
    pub diff: Option<worktree_diff::WorktreeDiff>,
    /// Agent-agnostic code review findings and runner selection.
    pub review: review::ReviewState,
    /// Current OSC 7501 block kind (`permission`, `question`, `auth`), when reported.
    pub block_kind: Option<BlockKind>,
    /// Current OSC 7501 task title, when reported.
    pub task_title: Option<String>,
    /// Current OSC 7501 detail message, when reported.
    pub task_message: Option<String>,
    /// Current OSC 7501 task summary (`title` / `msg`), when reported.
    pub task_summary: Option<String>,
    /// Current OSC 7501 progress percentage (`0..=100`), when reported.
    pub progress: Option<u8>,
    /// Number of active OSC 7501 sub-task records.
    pub subtasks: usize,
    /// Inline notice shown when Hangar auto-nudged this Claude Code tab (#36).
    pub auto_nudge_notice: Option<auto_nudge::AutoNudgeNotice>,
    /// How the program of the session ended.
    pub exit: Option<ExitStatus>,
    /// The user closed the notice about the fallback shell.
    fallback_dismissed: bool,
    /// The user closed the notice about the exit.
    exit_dismissed: bool,
    /// Names the running program behind the tab. `None` for sample data, and
    /// for a tab that was not shown since the start: it has no shell yet.
    live: Option<SessionId>,
    /// `folder` as the system names it, which is what is kept. `None` for
    /// sample data and for the folder of the launch.
    path: Option<PathBuf>,
}

impl Session {
    pub fn new(folder: &str, branch: Option<&str>, program: Program, status: Status) -> Self {
        Self {
            folder: folder.to_owned(),
            branch: branch.map(str::to_owned),
            program,
            status,
            view: SessionView::Chat,
            diff_base: worktree_diff::DiffBase::Head,
            diff: None,
            review: review::ReviewState::default(),
            block_kind: None,
            task_title: None,
            task_message: None,
            task_summary: None,
            progress: None,
            subtasks: 0,
            auto_nudge_notice: None,
            exit: None,
            fallback_dismissed: false,
            exit_dismissed: false,
            live: None,
            path: None,
        }
    }

    /// The tab title: the last part of the folder path.
    pub fn name(&self) -> &str {
        let trimmed = self.folder.trim_end_matches('/');
        match trimmed.rsplit('/').next() {
            Some(last) if !last.is_empty() => last,
            _ => &self.folder,
        }
    }
}

/// A group of sessions with a name the user chose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workspace {
    pub name: String,
    pub sessions: Vec<Session>,
    /// The tab shown when this workspace is selected.
    pub selected: usize,
    /// Where new tabs start. `None` is the folder of the launch.
    pub folder: Option<PathBuf>,
}

impl Workspace {
    pub fn new(name: &str, sessions: Vec<Session>) -> Self {
        Self {
            name: name.to_owned(),
            sessions,
            selected: 0,
            folder: None,
        }
    }

    pub fn count(&self, status: Status) -> usize {
        self.sessions.iter().filter(|s| s.status == status).count()
    }

    pub fn current(&self) -> Option<&Session> {
        self.sessions.get(self.selected)
    }

    pub fn current_mut(&mut self) -> Option<&mut Session> {
        self.sessions.get_mut(self.selected)
    }
}

/// State of the Material 3 Quit Choice Dialog (`⌘Q` / window close).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct QuitDialog {
    pub live_sessions: usize,
    pub daemon_connected: bool,
    pub daemon_pid: Option<u32>,
}

pub struct Hangar {
    pub workspaces: Vec<Workspace>,
    pub selected: usize,
    /// Text of the sidebar filter. It hides rows; it does not change `selected`.
    pub filter: String,
    /// The "New workspace" dialog, while it is open.
    form: Option<Form>,
    /// The Material 3 Quit Choice Dialog, while it is open.
    pub(crate) quit_dialog: Option<QuitDialog>,
    /// True once the user confirmed quitting via the Quit Choice Dialog.
    quit_confirmed: bool,
    /// Whether this window is connected to a live `hangard` background daemon.
    pub daemon_connected: bool,
    /// PID of the connected `hangard` daemon, if any.
    pub daemon_pid: Option<u32>,
    /// The size of the window.
    window: (f32, f32),
    /// Counts what the user did to show a tab.
    moves: u64,
    /// Active `(left, right)` edge fades on `#tabs`, derived from Surface geometry.
    strip_fade: (bool, bool),
    /// Controller connecting `#tabs` scroll requests and Surface geometry reports.
    strip_ctl: StripController,
    /// The list of all tabs is open.
    tab_list: bool,
    /// The "Go to tab" (`⌘P`) modal, while it is open.
    picker: Option<picker::Picker>,
    /// Latest snapshot from `rush --daemon` (or sample data in `--sample`).
    pub telemetry: Option<TelemetrySnapshot>,
    /// Latest native macOS host + per-session resource snapshot.
    pub sys_metrics: Option<SystemMetrics>,
    /// Whether the Telemetry & Gate Control panel is open.
    pub telemetry_open: bool,
    /// Whether `workspace-filter` currently holds keyboard focus (set on filter
    /// press/input, cleared on tab/workspace/terminal focus so Esc/Cancel restores it).
    filter_focused: Cell<bool>,
    /// Row scroll offset into `telemetry.top_forms` for fixed-slot virtualization.
    pub telemetry_scroll: usize,
    /// Global toggle for Claude Code Auto-Ask (`AskUserQuestion`) auto-nudge (#36).
    pub auto_nudge_enabled: bool,
}

/// The size of the window until the host says another.
const WINDOW: (f32, f32) = (1000., 640.);

impl Default for Hangar {
    /// Sample data, for [`app`]. [`live_app`] does not use it.
    fn default() -> Self {
        let mut hangar = Self::new(sample::workspaces());
        hangar.telemetry = Some(sample::telemetry());
        hangar.sys_metrics = Some(sample::sys_metrics());
        hangar
    }
}

impl Hangar {
    pub fn new(workspaces: Vec<Workspace>) -> Self {
        Self {
            workspaces,
            selected: 0,
            filter: String::new(),
            form: None,
            quit_dialog: None,
            quit_confirmed: false,
            daemon_connected: false,
            daemon_pid: None,
            window: WINDOW,
            moves: 0,
            strip_fade: (false, false),
            strip_ctl: StripController::default(),
            tab_list: false,
            picker: None,
            telemetry: None,
            sys_metrics: None,
            telemetry_open: false,
            filter_focused: Cell::new(false),
            telemetry_scroll: 0,
            auto_nudge_enabled: true,
        }
    }

    pub fn current(&self) -> Option<&Workspace> {
        self.workspaces.get(self.selected)
    }

    pub fn current_mut(&mut self) -> Option<&mut Workspace> {
        self.workspaces.get_mut(self.selected)
    }

    /// Where new tabs of the current workspace start.
    fn folder(&self) -> Option<PathBuf> {
        self.current()?.folder.clone()
    }

    /// The same for the workspace with the session `id`.
    fn folder_of(&self, id: SessionId) -> Option<PathBuf> {
        let has = |w: &&Workspace| w.sessions.iter().any(|s| s.live == Some(id));
        self.workspaces.iter().find(has)?.folder.clone()
    }

    /// The folder of the tab with the session `id`.
    fn path_of(&self, id: SessionId) -> Option<PathBuf> {
        let mut all = self.workspaces.iter().flat_map(|w| &w.sessions);
        all.find(|s| s.live == Some(id))?.path.clone()
    }

    /// Adds a workspace at the end and selects it.
    fn add_workspace(&mut self, workspace: Workspace) {
        self.workspaces.push(workspace);
        self.selected = self.workspaces.len() - 1;
    }

    /// Sessions with this status, in all workspaces.
    pub fn count(&self, status: Status) -> usize {
        self.workspaces.iter().map(|w| w.count(status)).sum()
    }

    /// Indexes of the workspaces the sidebar shows, in order.
    pub fn visible(&self) -> Vec<usize> {
        let needle = self.filter.trim().to_lowercase();
        self.workspaces
            .iter()
            .enumerate()
            .filter(|(_, w)| needle.is_empty() || w.name.to_lowercase().contains(&needle))
            .map(|(index, _)| index)
            .collect()
    }

    /// Selects a workspace. An index out of range does nothing.
    pub fn select_workspace(&mut self, index: usize) {
        if index < self.workspaces.len() {
            self.selected = index;
        }
    }

    /// Selects a tab of the current workspace. An index out of range does
    /// nothing.
    pub fn select_session(&mut self, index: usize) {
        if let Some(workspace) = self.workspaces.get_mut(self.selected) {
            if index < workspace.sessions.len() {
                workspace.selected = index;
            }
        }
    }

    /// Adds a tab to the current workspace and selects it.
    pub fn open_session(&mut self, session: Session) {
        if let Some(workspace) = self.workspaces.get_mut(self.selected) {
            workspace.sessions.push(session);
            workspace.selected = workspace.sessions.len() - 1;
        }
    }

    /// Removes a tab of the current workspace. The selected tab stays
    /// selected; when it is the removed one, the tab that takes its place is.
    pub fn close_session(&mut self, index: usize) -> Option<Session> {
        let workspace = self.workspaces.get_mut(self.selected)?;
        if index >= workspace.sessions.len() {
            return None;
        }
        let session = workspace.sessions.remove(index);
        if index < workspace.selected {
            workspace.selected -= 1;
        }
        workspace.selected = workspace
            .selected
            .min(workspace.sessions.len().saturating_sub(1));
        Some(session)
    }

    /// Workspace & tab layout synced to `hangard` so a future GUI re-attach
    /// restores exact workspace ordering, selection, and live session IDs.
    fn daemon_layout(&self) -> DaemonLayout {
        DaemonLayout {
            selected: self.selected,
            workspaces: self
                .workspaces
                .iter()
                .map(|w| DaemonWorkspaceLayout {
                    name: w.name.clone(),
                    folder: w.folder.clone(),
                    selected: w.selected,
                    tabs: w
                        .sessions
                        .iter()
                        .map(|s| DaemonTabLayout {
                            folder: s.path.clone(),
                            live: s.live,
                        })
                        .collect(),
                })
                .collect(),
        }
    }

    /// Reconstructs workspaces and seamlessly re-attaches all live sessions
    /// currently owned by `hangard`.
    fn reattach_from_daemon(status: &DaemonStatus, sessions: &Sessions) -> Self {
        let mut by_id: std::collections::BTreeMap<SessionId, &daemon::SessionInfo> =
            status.sessions.iter().map(|s| (s.id, s)).collect();
        let mut workspaces: Vec<Workspace> = Vec::new();
        let mut selected = 0usize;

        if let Some(layout) = &status.layout {
            for ws_layout in &layout.workspaces {
                let mut ws_sessions = Vec::new();
                for tab in &ws_layout.tabs {
                    if let Some(id) = tab.live {
                        if let Some(info) = by_id.remove(&id) {
                            ws_sessions.push(sessions.attach_existing(info));
                            continue;
                        }
                    }
                    let shown = tab
                        .folder
                        .as_deref()
                        .map_or_else(|| "~".to_owned(), |p| sessions.shown_folder(p));
                    let mut placeholder = Session::new(&shown, None, Program::Shell, Status::Idle);
                    placeholder.path.clone_from(&tab.folder);
                    ws_sessions.push(placeholder);
                }
                if !ws_sessions.is_empty() {
                    let mut ws = Workspace::new(&ws_layout.name, ws_sessions);
                    ws.folder.clone_from(&ws_layout.folder);
                    ws.selected = ws_layout.selected.min(ws.sessions.len().saturating_sub(1));
                    workspaces.push(ws);
                }
            }
            selected = layout.selected;
        }

        // Attach any live sessions not present in the saved layout (e.g. spawned via CLI).
        for info in by_id.into_values() {
            let attached = sessions.attach_existing(info);
            if let Some(ws) = workspaces.iter_mut().find(|w| w.name == info.workspace) {
                ws.sessions.push(attached);
            } else {
                let name = if info.workspace.is_empty() {
                    "home".to_owned()
                } else {
                    info.workspace.clone()
                };
                let mut ws = Workspace::new(&name, vec![attached]);
                ws.folder = Some(info.folder.clone());
                workspaces.push(ws);
            }
        }

        let mut hangar = Self::new(workspaces);
        hangar.selected = selected.min(hangar.workspaces.len().saturating_sub(1));
        hangar.daemon_connected = true;
        hangar.daemon_pid = Some(status.daemon_pid);
        hangar
    }

    /// What of this is there again after a restart.
    fn saved(&self) -> Saved {
        let tab = |session: &Session| SavedTab {
            folder: session.path.clone(),
        };
        let workspace = |workspace: &Workspace| SavedWorkspace {
            name: workspace.name.clone(),
            folder: workspace.folder.clone(),
            selected: workspace.selected,
            tabs: workspace.sessions.iter().map(tab).collect(),
        };
        Saved {
            selected: self.selected,
            workspaces: self.workspaces.iter().map(workspace).collect(),
        }
    }

    /// The window as `saved` has it, with no shell yet. A place beyond the
    /// end is the last one, and every workspace has a tab.
    fn restored(saved: &Saved, shown: impl Fn(&Path) -> String) -> Self {
        let tab = |path: &Option<PathBuf>| {
            let folder = path.as_deref().map_or_else(|| "~".to_owned(), &shown);
            let mut session = Session::new(&folder, None, Program::Shell, Status::Idle);
            session.path.clone_from(path);
            session
        };
        let workspace = |saved: &SavedWorkspace| {
            let mut sessions: Vec<Session> =
                saved.tabs.iter().map(|saved| tab(&saved.folder)).collect();
            if sessions.is_empty() {
                sessions.push(tab(&saved.folder));
            }
            let mut workspace = Workspace::new(&saved.name, sessions);
            workspace.folder.clone_from(&saved.folder);
            workspace.selected = saved.selected.min(workspace.sessions.len() - 1);
            workspace
        };
        let mut hangar = Self::new(saved.workspaces.iter().map(workspace).collect());
        hangar.selected = saved
            .selected
            .min(hangar.workspaces.len().saturating_sub(1));
        hangar
    }

    /// Starts the shell of the shown tab, if it has none. Every way to show a
    /// tab comes through here.
    fn start_shown(&mut self, sessions: &Sessions) {
        let Some(workspace) = self.workspaces.get_mut(self.selected) else {
            return;
        };
        let workspace_name = workspace.name.clone();
        if let Some(session) = workspace.sessions.get_mut(workspace.selected) {
            if session.live.is_none() {
                *session = sessions.open(session.path.as_deref(), &workspace_name);
            }
        }
    }

    fn shown_live(&self) -> Option<SessionId> {
        self.current()
            .and_then(Workspace::current)
            .and_then(|session| session.live)
    }

    fn live_session(&mut self, id: SessionId) -> Option<&mut Session> {
        self.workspaces
            .iter_mut()
            .flat_map(|workspace| &mut workspace.sessions)
            .find(|session| session.live == Some(id))
    }

    /// Whether the tab of the session `id` shows another folder or branch than this.
    fn is_elsewhere(&self, id: SessionId, path: &Path, branch: Option<&str>) -> bool {
        self.workspaces
            .iter()
            .flat_map(|workspace| &workspace.sessions)
            .any(|session| {
                session.live == Some(id)
                    && (session.path.as_deref() != Some(path)
                        || session.branch.as_deref() != branch)
            })
    }

    /// The shell of a session is in another folder or branch.
    fn session_moved(
        &mut self,
        id: SessionId,
        path: PathBuf,
        folder: String,
        branch: Option<String>,
    ) {
        if let Some(session) = self.live_session(id) {
            session.path = Some(path);
            session.folder = folder;
            session.branch = branch;
        }
    }

    /// Whether the tab of the session `id` shows something else than this
    /// end of its shell and this report of its program.
    fn is_outdated(
        &self,
        id: SessionId,
        exit: Option<ExitStatus>,
        report: Option<&ProgramStatus>,
    ) -> bool {
        let now = shown_state(exit, report);
        let (summary, progress) = shown_summary(report);
        let kind = report.and_then(|r| r.kind);
        let title = report
            .and_then(|r| r.title.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let message = report
            .and_then(|r| r.message.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let subtasks = report.map_or(0, |r| r.subtasks);
        self.workspaces
            .iter()
            .flat_map(|workspace| &workspace.sessions)
            .any(|session| {
                session.live == Some(id)
                    && (
                        session.exit,
                        (session.program, session.status),
                        session.block_kind,
                        session.task_title.as_deref(),
                        session.task_message.as_deref(),
                        session.task_summary.as_deref(),
                        session.progress,
                        session.subtasks,
                    ) != (
                        exit,
                        now,
                        kind,
                        title,
                        message,
                        summary.as_deref(),
                        progress,
                        subtasks,
                    )
            })
    }

    /// The shell of a session ended, or its program reported something.
    fn session_changed(
        &mut self,
        id: SessionId,
        exit: Option<ExitStatus>,
        report: Option<&ProgramStatus>,
    ) {
        if let Some(session) = self.live_session(id) {
            session.exit = exit;
            (session.program, session.status) = shown_state(exit, report);
            session.block_kind = report.and_then(|r| r.kind);
            session.task_title = report
                .and_then(|r| r.title.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            session.task_message = report
                .and_then(|r| r.message.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            (session.task_summary, session.progress) = shown_summary(report);
            session.subtasks = report.map_or(0, |r| r.subtasks);
        }
    }

    /// Jumps to the next waiting session, in any workspace.
    pub fn select_next_waiting(&mut self) {
        if let Some((workspace, session)) = self.next_waiting() {
            self.selected = workspace;
            self.workspaces[workspace].selected = session;
        }
    }

    pub fn previous_tab(&mut self) {
        self.step_tab(false);
    }

    pub fn next_tab(&mut self) {
        self.step_tab(true);
    }

    pub fn previous_workspace(&mut self) {
        self.step_workspace(false);
    }

    pub fn next_workspace(&mut self) {
        self.step_workspace(true);
    }

    /// The next waiting session after the current tab. The search wraps
    /// around and ends on the current tab itself.
    fn next_waiting(&self) -> Option<(usize, usize)> {
        let all: Vec<(usize, usize)> = self
            .workspaces
            .iter()
            .enumerate()
            .flat_map(|(w, workspace)| (0..workspace.sessions.len()).map(move |s| (w, s)))
            .collect();
        let here = (self.selected, self.current().map_or(0, |w| w.selected));
        let start = all.iter().position(|&at| at == here).map_or(0, |i| i + 1);
        (0..all.len())
            .map(|step| all[(start + step) % all.len()])
            .find(|&(w, s)| self.workspaces[w].sessions[s].status.needs_attention())
    }

    fn step_tab(&mut self, forward: bool) {
        if let Some(workspace) = self.workspaces.get_mut(self.selected) {
            workspace.selected = step(workspace.selected, workspace.sessions.len(), forward);
        }
    }

    fn step_workspace(&mut self, forward: bool) {
        self.selected = step(self.selected, self.workspaces.len(), forward);
    }
}

/// The index one before or after `index` of `count`, around the ends.
fn step(index: usize, count: usize, forward: bool) -> usize {
    if count == 0 {
        return index;
    }
    let by = if forward { 1 } else { count - 1 };
    (index + by) % count
}

/// The state of the window, as the actions read and change it.
type Shared = (ReadSignal<Hangar>, WriteSignal<Hangar>);

/// The running sessions. `None` when the window shows sample data.
type Ui = Option<Rc<Sessions>>;

/// The application with sample data: no tab runs a program. `wake` must ask
/// the event loop of the window host to call `Application::wake`.
pub fn app(wake: impl Fn() + Send + Sync + 'static, hangar: Hangar) -> WeaveApp {
    WeaveApp::new(wake, |cx| view_of(cx, signal(hangar), None, None))
}

/// The shell to start in a new tab.
pub struct Launch {
    pub options: SpawnOptions,
    /// rush was not found, and this is the user's `$SHELL`.
    pub fallback: bool,
}

/// The shell of a new tab: see [`terminal::default_shell`], in the home
/// folder.
pub fn shell_launch() -> Result<Launch, String> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or("HOME is not set, so there is no home folder")?;
    let shell = default_shell().map_err(|error| error.to_string())?;
    Ok(Launch {
        options: SpawnOptions::new(shell.program, home),
        fallback: shell.fallback,
    })
}

/// What the "New workspace" dialog is about to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reading {
    /// The folders that match what is typed.
    List,
    /// The folder that Create asks for.
    Create,
}

/// The application with one workspace and one shell tab. `launch` is asked
/// for each new tab; its error is shown in that tab.
pub fn live_app(
    wake: impl Fn() + Send + Sync + 'static,
    launch: impl Fn() -> Result<Launch, String> + 'static,
    clipboard: Clipboard,
) -> WeaveApp {
    live_app_reading(wake, launch, clipboard, |_, _| {})
}

/// [`live_app`] that keeps its workspaces and tabs in `file`.
pub fn live_app_at(
    wake: impl Fn() + Send + Sync + 'static,
    launch: impl Fn() -> Result<Launch, String> + 'static,
    clipboard: Clipboard,
    file: PathBuf,
) -> WeaveApp {
    window(
        wake,
        launch,
        clipboard,
        |_, _| {},
        Some(file),
        Arc::new(notify::NoopNotifier),
        None,
    )
}

/// [`live_app`] with an explicit background notification sink and optional
/// workspace persistence file.
pub fn live_app_with_notifier(
    wake: impl Fn() + Send + Sync + 'static,
    launch: impl Fn() -> Result<Launch, String> + 'static,
    clipboard: Clipboard,
    file: Option<PathBuf>,
    notifier: Arc<dyn notify::Notifier>,
) -> WeaveApp {
    window(wake, launch, clipboard, |_, _| {}, file, notifier, None)
}

/// [`live_app`] connected to an existing `hangard` daemon at `socket_path`
/// (re-attaching live sessions on startup and detaching cleanly on exit).
pub fn live_app_with_daemon(
    wake: impl Fn() + Send + Sync + 'static,
    launch: impl Fn() -> Result<Launch, String> + 'static,
    clipboard: Clipboard,
    file: Option<PathBuf>,
    notifier: Arc<dyn notify::Notifier>,
    socket_path: PathBuf,
) -> WeaveApp {
    let client = DaemonClient::connect(&socket_path).ok().map(Arc::new);
    window(wake, launch, clipboard, |_, _| {}, file, notifier, client)
}

/// [`live_app`] that connects to or auto-spawns `hangard` at `socket_path`,
/// falling back to in-process sessions if the daemon cannot be started.
pub fn live_app_auto_daemon(
    wake: impl Fn() + Send + Sync + 'static,
    launch: impl Fn() -> Result<Launch, String> + 'static,
    clipboard: Clipboard,
    file: Option<PathBuf>,
    notifier: Arc<dyn notify::Notifier>,
    socket_path: PathBuf,
) -> WeaveApp {
    let client = match DaemonClient::connect_or_spawn(&socket_path) {
        Ok(client) => Some(Arc::new(client)),
        Err(err) => {
            eprintln!(
                "hangar: cannot connect or spawn hangard at {}: {err}; using in-process sessions",
                socket_path.display()
            );
            None
        }
    };
    window(wake, launch, clipboard, |_, _| {}, file, notifier, client)
}

/// [`live_app`] that calls `before_read` with the typed text, on the thread
/// that reads, before the dialog reads a folder. A test holds a read back
/// there, as a disk that does not answer would.
pub fn live_app_reading(
    wake: impl Fn() + Send + Sync + 'static,
    launch: impl Fn() -> Result<Launch, String> + 'static,
    clipboard: Clipboard,
    before_read: impl Fn(Reading, &str) + Send + Sync + 'static,
) -> WeaveApp {
    window(
        wake,
        launch,
        clipboard,
        before_read,
        None,
        Arc::new(notify::NoopNotifier),
        None,
    )
}

/// The window with running shells. It keeps its workspaces in `file`, if one
/// is given.
fn window(
    wake: impl Fn() + Send + Sync + 'static,
    launch: impl Fn() -> Result<Launch, String> + 'static,
    clipboard: Clipboard,
    before_read: impl Fn(Reading, &str) + Send + Sync + 'static,
    file: Option<PathBuf>,
    notifier: Arc<dyn notify::Notifier>,
    daemon_client: Option<Arc<DaemonClient>>,
) -> WeaveApp {
    WeaveApp::new(wake, |cx| {
        // A terminal calls this from its I/O thread. It only queues the ID of
        // the session and wakes the host.
        let (woken, inbox) = cx.channel::<SessionId>();
        let (answered, answers) = cx.channel::<Answer>();
        let (telemetry_tx, telemetry_rx) = cx.channel::<TelemetrySnapshot>();
        let (sys_tx, sys_rx) = cx.channel::<SystemMetrics>();
        let sessions = Rc::new(Sessions::new_with_daemon(
            launch,
            clipboard,
            woken,
            answered,
            telemetry_tx,
            sys_tx,
            Arc::new(before_read),
            daemon_client,
        ));
        // Read before the window is there, so it holds up no use of it.
        let (kept, saver) = match file {
            Some(file) => keeper(file),
            None => (None, None),
        };
        let kept_for_dedupe = kept.clone();
        let daemon_status = sessions.daemon_status();
        let mut hangar = if let Some(status) = daemon_status.filter(|s| !s.sessions.is_empty()) {
            Hangar::reattach_from_daemon(&status, &sessions)
        } else {
            let mut h = match kept {
                Some(saved) => Hangar::restored(&saved, |path| sessions.shown_folder(path)),
                None => {
                    let home = Session::new("~", None, Program::Shell, Status::Idle);
                    Hangar::new(vec![Workspace::new("home", vec![home])])
                }
            };
            h.daemon_connected = sessions.is_daemon_connected();
            h.daemon_pid = sessions.daemon_pid();
            h
        };
        hangar.start_shown(&sessions);
        let first = hangar.shown_live();
        if sessions.is_daemon_connected() {
            sessions.save_daemon_layout(hangar.daemon_layout());
        }
        let (state, set_state) = signal(hangar);
        if sessions.is_daemon_connected() {
            let layout_sessions = Rc::clone(&sessions);
            let last_layout = std::cell::RefCell::new(None::<DaemonLayout>);
            effect(move || {
                let next = state.with(Hangar::daemon_layout);
                let mut last = last_layout.borrow_mut();
                if last.as_ref() != Some(&next) {
                    *last = Some(next.clone());
                    layout_sessions.save_daemon_layout(next);
                }
            });
        }
        if let Some(saver) = saver {
            // Runs after every change, but only forwards to the background
            // Saver when the persisted workspace/tab state actually changed.
            let last = std::cell::RefCell::new(kept_for_dedupe);
            effect(move || {
                let next = state.with(|hangar| next_if_changed(&mut last.borrow_mut(), hangar));
                if let Some(next) = next {
                    saver.save(next);
                }
            });
        }
        // Output can arrive far more often than the window draws.
        cx.wake_on_redraw();

        let woken_sessions = Rc::clone(&sessions);
        let notify_tracker = Rc::new(std::cell::RefCell::new(
            notify::NotificationTracker::default(),
        ));
        let notify_sink = Arc::clone(&notifier);
        cx.receive(inbox, move |id| {
            // A closed session may still have a wake on the way.
            let Some(live) = woken_sessions.live(id) else {
                notify_tracker.borrow_mut().forget(id);
                return;
            };
            // Only rebuild `CellGrid` for the currently displayed tab. Hidden
            // tabs refresh on demand when switched back into view.
            if state.with(|hangar| hangar.shown_live() == Some(id)) {
                live.refresh();
            }
            woken_sessions.sync_remote_location(id);
            let path = live.folder();
            let branch = live.branch();
            // Most wakes are for output, and change nothing of the window.
            if state.with(|hangar| hangar.is_elsewhere(id, &path, branch.as_deref())) {
                let folder = woken_sessions.shown_folder(&path);
                set_state.update(|hangar| hangar.session_moved(id, path, folder, branch));
            }
            let (exit, report) = live.program_status();
            if state.with(|hangar| hangar.is_outdated(id, exit, report.as_ref())) {
                let mut pending = None;
                set_state.update(|hangar| {
                    hangar.session_changed(id, exit, report.as_ref());
                    let is_active = hangar.shown_live() == Some(id);
                    if let Some(session) = hangar.live_session(id) {
                        pending = notify_tracker.borrow_mut().check(
                            id,
                            is_active,
                            session,
                            std::time::Instant::now(),
                        );
                    }
                });
                if let Some(notification) = pending {
                    notify_sink.send(&notification);
                }
            }
        });
        let asked = Rc::clone(&sessions);
        cx.receive(answers, move |answer| {
            take_answer((state, set_state), &asked, answer)
        });
        cx.receive(telemetry_rx, move |snapshot| {
            set_state.update(|hangar| {
                hangar.telemetry = Some(snapshot);
            });
        });
        cx.receive(sys_rx, move |snapshot| {
            set_state.update(|hangar| {
                hangar.sys_metrics = Some(snapshot);
            });
        });
        let fitted = Rc::clone(&sessions);
        cx.cell_grid_fit_changed(move |node, fit| fitted.fit(node, fit));
        view_of(cx, (state, set_state), Some(sessions), first)
    })
}

/// Returns the new [`Saved`] snapshot only when it differs from `last`,
/// avoiding redundant background `Saver` traffic on transient UI/status updates.
fn next_if_changed(last: &mut Option<Saved>, hangar: &Hangar) -> Option<Saved> {
    let next = hangar.saved();
    if last.as_ref() == Some(&next) {
        return None;
    }
    *last = Some(next.clone());
    Some(next)
}

#[cfg(test)]
fn apply_wake_for_test(hangar: &mut Hangar, id: SessionId, live: &live::Live) {
    if hangar.shown_live() == Some(id) {
        live.refresh();
    }
    let path = live.folder();
    let branch = live.branch();
    if hangar.is_elsewhere(id, &path, branch.as_deref()) {
        let folder = path.display().to_string();
        hangar.session_moved(id, path, folder, branch);
    }
    let (exit, report) = (live.exit(), live.status());
    if hangar.is_outdated(id, exit, report.as_ref()) {
        hangar.session_changed(id, exit, report.as_ref());
    }
}

/// What `file` holds, and what writes it from now on. A file that must stay
/// as it is gets no writer.
fn keeper(file: PathBuf) -> (Option<Saved>, Option<Saver>) {
    let kept = match store::load(&file) {
        Loaded::Nothing => None,
        Loaded::Saved(saved) => Some(saved),
        Loaded::LeaveAlone(reason) => {
            eprintln!("hangar: {} {reason}; changes are not saved", file.display());
            return (None, None);
        }
    };
    let saver = Saver::new(file, kept.clone())
        .map_err(|error| eprintln!("hangar: changes are not saved: {error}"))
        .ok();
    (kept, saver)
}

fn view_of(
    cx: &mut Setup,
    (state, set_state): (ReadSignal<Hangar>, WriteSignal<Hangar>),
    ui: Ui,
    first: Option<SessionId>,
) -> impl Fn() -> view::V {
    cx.title("hangar");
    let strip = state.with(|hangar| hangar.strip_ctl.clone());
    let attach_strip = strip.clone();
    let attach_ui = ui.clone();
    cx.attach_queue(move |queue| {
        attach_strip.attach(queue.clone());
        if let Some(sessions) = &attach_ui {
            sessions.attach(queue);
            sessions.focus(first);
        }
    });
    let geo_strip = strip.clone();
    cx.node_geometry_changed(["tabs", "selected-tab-bounds"], move |id, geo| {
        let (workspace, moves, current_fade) =
            state.with(|hangar| (hangar.selected, hangar.moves, hangar.strip_fade));
        let Some(fade) = geo_strip.geometry_changed(id, geo, workspace, moves) else {
            return false;
        };
        if fade != current_fade {
            set_state.update(|hangar| hangar.strip_fade = fade);
            return true;
        }
        false
    });
    let sized = ui.clone();
    cx.viewport_changed(move |width, height| {
        if let Some(sessions) = &sized {
            sessions.set_viewport(width, height);
        }
        let changed = state.with(|hangar| hangar.window != (width, height));
        if changed {
            set_state.update(|hangar| hangar.window = (width, height));
        }
        changed
    });
    let close_ui = ui.clone();
    cx.close_requested(move || {
        if state.with(|hangar| hangar.quit_confirmed) {
            return CloseDecision::Allow;
        }
        let Some(sessions) = &close_ui else {
            return CloseDecision::Allow;
        };
        let live_sessions = sessions.live_session_count();
        if live_sessions == 0 {
            return CloseDecision::Allow;
        }
        let daemon_connected = sessions.is_daemon_connected();
        let daemon_pid = sessions.daemon_pid();
        set_state.update(|hangar| {
            hangar.tab_list = false;
            hangar.picker = None;
            hangar.form = None;
            hangar.quit_dialog = Some(QuitDialog {
                live_sessions,
                daemon_connected,
                daemon_pid,
            });
        });
        CloseDecision::Cancel
    });
    let shortcut_ui = ui.clone();
    cx.shortcuts(move || shortcuts(state, set_state, &shortcut_ui));
    move || state.with(|hangar| view::window(hangar, (state, set_state), &ui))
}

pub(crate) fn close_quit_dialog((_, set_state): Shared, sessions: &Rc<Sessions>) {
    let mut shown = None;
    set_state.update(|hangar| {
        hangar.quit_dialog = None;
        shown = hangar.shown_live();
    });
    sessions.focus(shown);
}

pub(crate) fn quit_detach((_, set_state): Shared, sessions: &Rc<Sessions>) {
    set_state.update(|hangar| {
        hangar.quit_dialog = None;
        hangar.quit_confirmed = true;
    });
    sessions.close_window();
}

pub(crate) fn quit_stop_all((_, set_state): Shared, sessions: &Rc<Sessions>) {
    set_state.update(|hangar| {
        hangar.quit_dialog = None;
        hangar.quit_confirmed = true;
    });
    sessions.shutdown_all();
    sessions.close_window();
}

/// An action that applies one change to the state.
fn change(state: WriteSignal<Hangar>, apply: impl Fn(&mut Hangar) + 'static) -> Action {
    action(move || state.update(|hangar| apply(hangar)))
}

/// Applies `apply`, and then gives the keyboard to the terminal that is shown.
fn show(state: WriteSignal<Hangar>, ui: &Ui, apply: impl FnOnce(&mut Hangar)) {
    let mut shown = None;
    state.update(|hangar| {
        let before = (
            hangar.selected,
            hangar.current().map(|w| (w.selected, w.sessions.len())),
        );
        apply(hangar);
        if let Some(sessions) = ui {
            hangar.start_shown(sessions);
        }
        hangar.moves += 1;
        hangar.filter_focused.set(false);
        let after = (
            hangar.selected,
            hangar.current().map(|w| (w.selected, w.sessions.len())),
        );
        if before == after {
            hangar.strip_ctl.reveal_now(hangar.selected, hangar.moves);
        }
        shown = hangar.shown_live();
    });
    if let Some(sessions) = ui {
        sessions.focus(shown);
    }
}

/// An action that changes which session is shown.
fn select(state: WriteSignal<Hangar>, ui: &Ui, apply: impl Fn(&mut Hangar) + 'static) -> Action {
    let ui = ui.clone();
    action(move || show(state, &ui, &apply))
}

/// An action that shows the workspace at `index`, counted over all of them
/// whatever the filter hides. It does nothing, and leaves the keyboard where
/// it is, when there is none.
fn select_workspace_at(
    state: ReadSignal<Hangar>,
    set_state: WriteSignal<Hangar>,
    ui: &Ui,
    index: usize,
) -> Action {
    let ui = ui.clone();
    action(move || {
        if state.with(|hangar| index < hangar.workspaces.len()) {
            show(set_state, &ui, |hangar| hangar.select_workspace(index));
        }
    })
}

/// Takes the text of the Folder field, and asks which folders match it.
fn type_folder((_, set_state): Shared, sessions: &Sessions, text: String) {
    if !text.is_empty() {
        sessions.list(text.clone());
    }
    set_state.update(|hangar| {
        if let Some(form) = &mut hangar.form {
            form.type_folder(text);
        }
    });
}

/// Takes a folder of the list. Typing goes on at its end.
fn take_folder((state, set_state): Shared, sessions: &Sessions, path: String) {
    sessions.list(path.clone());
    set_state.update(|hangar| {
        if let Some(form) = &mut hangar.form {
            form.take_folder(path);
        }
    });
    if let Some(field) = state.with(|hangar| hangar.form.as_ref().map(Form::folder_field)) {
        sessions.focus_node(field);
    }
}

/// Closes the dialog and gives the keyboard to the terminal that is shown.
pub(crate) fn open_workspace_dialog((_, set_state): Shared) -> Action {
    action(move || {
        set_state.update(|hangar| {
            let return_focus_to = hangar
                .filter_focused
                .get()
                .then(|| "workspace-filter".to_owned());
            hangar
                .form
                .get_or_insert_with(|| Form::with_return_focus(return_focus_to));
        });
    })
}

pub(crate) fn choose_folder((_, set_state): Shared, sessions: &Rc<Sessions>, forward: bool) {
    let mut target = None;
    set_state.update(|hangar| {
        if let Some(form) = &mut hangar.form {
            form.choose(forward);
            target = form.chosen();
        }
    });
    if let Some(index) = target {
        sessions.scroll_to_child_top("folder-list", &format!("folder-row-{index}"));
    }
}

pub(crate) fn complete_folder(state: Shared, sessions: &Rc<Sessions>) {
    let path = state
        .0
        .with(|hangar| hangar.form.as_ref().and_then(Form::completion));
    if let Some(path) = path {
        take_folder(state, sessions, path);
    }
}

fn close_workspace_dialog((_, set_state): Shared, sessions: &Rc<Sessions>) {
    // Not a move of the user: a strip that was scrolled stays.
    let mut shown = None;
    let mut restore = None;
    set_state.update(|hangar| {
        restore = hangar.form.take().and_then(|form| form.return_focus_to);
        shown = hangar.shown_live();
    });
    if let Some(id) = restore {
        sessions.focus_node(&id);
    } else {
        sessions.focus(shown);
    }
}

/// Create, or Enter: the folder is looked at first.
fn submit_workspace((_, set_state): Shared, sessions: &Sessions) {
    set_state.update(|hangar| {
        // One look at a time: a second Create while it goes on adds nothing.
        if let Some(form) = hangar.form.as_mut().filter(|form| !form.checking) {
            form.error = None;
            form.checking = true;
            sessions.check(form.folder.clone());
        }
    });
}

/// Takes an answer about the folder. One about a text that is no longer
/// there is dropped.
fn take_answer((state, set_state): Shared, sessions: &Rc<Sessions>, answer: Answer) {
    let fits = |text: &str| {
        state.with(|hangar| hangar.form.as_ref().is_some_and(|form| form.folder == text))
    };
    match answer {
        Answer::Listed { text, rows } => {
            if fits(&text) {
                set_state.update(|hangar| {
                    if let Some(form) = &mut hangar.form {
                        form.list_arrived(rows);
                    }
                });
            }
        }
        Answer::Checked { text, folder } => {
            let asked = fits(&text)
                && state.with(|hangar| hangar.form.as_ref().is_some_and(|form| form.checking));
            if !asked {
                return;
            }
            match folder {
                Ok(folder) => create_workspace((state, set_state), sessions, &folder),
                Err(reason) => set_state.update(|hangar| {
                    if let Some(form) = &mut hangar.form {
                        form.error = Some(reason);
                        form.checking = false;
                    }
                }),
            }
        }
    }
}

/// Closes the dialog and shows a new workspace with one shell in `folder`.
fn create_workspace((state, set_state): Shared, sessions: &Rc<Sessions>, folder: &Path) {
    let workspace_name = state.with(|hangar| {
        hangar
            .form
            .as_ref()
            .map(|form| form.name_for(folder))
            .unwrap_or_default()
    });
    let session = sessions.open(Some(folder), &workspace_name);
    let ui = Some(Rc::clone(sessions));
    show(set_state, &ui, |hangar| {
        let Some(form) = hangar.form.take() else {
            return;
        };
        let mut workspace = Workspace::new(&form.name_for(folder), vec![session]);
        workspace.folder = Some(folder.to_path_buf());
        hangar.add_workspace(workspace);
        // So that the side bar shows it.
        hangar.filter.clear();
    });
}

/// A new tab: a shell in `folder`, or a sample one when nothing runs.
fn new_session(ui: &Ui, folder: Option<PathBuf>, workspace: &str) -> Session {
    match ui {
        Some(sessions) => sessions.open(folder.as_deref(), workspace),
        None => Session::new("~", None, Program::Shell, Status::Idle),
    }
}

fn open_tab((state, set_state): Shared, ui: &Ui) -> Action {
    let ui = ui.clone();
    action(move || {
        let (folder, workspace) = state.with(|hangar| {
            (
                hangar.folder(),
                hangar.current().map(|w| w.name.clone()).unwrap_or_default(),
            )
        });
        let session = new_session(&ui, folder, &workspace);
        show(set_state, &ui, |hangar| hangar.open_session(session));
    })
}

/// Closes the tab at `index`, or the selected one. A workspace that runs
/// shells does not stay without one.
fn close_tab((state, set_state): Shared, ui: &Ui, index: Option<usize>) -> Action {
    let ui = ui.clone();
    action(move || {
        let mut closed = None;
        let mut empty = false;
        set_state.update(|hangar| {
            let Some(workspace) = hangar.current() else {
                return;
            };
            let index = index.unwrap_or(workspace.selected);
            closed = hangar.close_session(index);
            empty = hangar.current().is_some_and(|w| w.sessions.is_empty());
        });
        if let Some(sessions) = &ui {
            if let Some(id) = closed.and_then(|session| session.live) {
                sessions.close(id);
            }
        }
        let next = (empty && ui.is_some()).then(|| {
            let (folder, workspace) = state.with(|hangar| {
                (
                    hangar.folder(),
                    hangar.current().map(|w| w.name.clone()).unwrap_or_default(),
                )
            });
            new_session(&ui, folder, &workspace)
        });
        show(set_state, &ui, |hangar| {
            if let Some(session) = next {
                hangar.open_session(session);
            }
        });
    })
}

/// Toggles Claude Code Auto-Ask auto-nudge globally in the UI (#36).
pub(crate) fn toggle_auto_nudge((_, set_state): Shared) -> Action {
    action(move || {
        set_state.update(|hangar| {
            hangar.auto_nudge_enabled = !hangar.auto_nudge_enabled;
        });
    })
}

/// Dismisses the active tab's inline auto-nudge notice strip (#36).
pub(crate) fn dismiss_auto_nudge_notice((_, set_state): Shared) -> Action {
    action(move || {
        set_state.update(|hangar| {
            if let Some(session) = hangar.current_mut().and_then(Workspace::current_mut) {
                session.auto_nudge_notice = None;
            }
        });
    })
}

/// Closes the list of all tabs without a choice: the strip stays where it is,
/// and the keyboard goes back to the terminal.
fn close_tab_list((state, set_state): Shared, ui: &Ui) -> Action {
    let ui = ui.clone();
    action(move || {
        set_state.update(|hangar| hangar.tab_list = false);
        if let Some(sessions) = &ui {
            sessions.focus(state.with(Hangar::shown_live));
        }
    })
}

/// Toggles the "Go to tab" (`⌘P`) modal.
fn toggle_picker((state, set_state): Shared, ui: &Ui) -> Action {
    let ui = ui.clone();
    action(move || {
        let is_open = state.with(|hangar| hangar.picker.is_some());
        if is_open {
            close_picker((state, set_state), &ui);
        } else {
            set_state.update(|hangar| {
                hangar.tab_list = false;
                hangar.picker = Some(picker::Picker::default());
            });
        }
    })
}

/// Closes the "Go to tab" modal and returns keyboard focus to the terminal.
pub(crate) fn close_picker((_, set_state): Shared, ui: &Ui) {
    let mut shown = None;
    set_state.update(|hangar| {
        hangar.picker = None;
        shown = hangar.shown_live();
    });
    if let Some(sessions) = ui {
        sessions.focus(shown);
    }
}

/// Moves the chosen row in the "Go to tab" modal and scrolls it into view.
pub(crate) fn step_picker((_, set_state): Shared, ui: &Ui, forward: bool) {
    let mut target = None;
    set_state.update(|hangar| {
        let count = hangar
            .picker
            .as_ref()
            .map_or(0, |p| p.matches(&hangar.workspaces).len());
        if let Some(picker) = &mut hangar.picker {
            picker.step(count, forward);
            target = picker.selected_index(count);
        }
    });
    if let (Some(sessions), Some(index)) = (ui, target) {
        sessions.scroll_to_child_top("go-to-tab-list", &format!("go-to-tab-row-{index}"));
    }
}

/// Confirms the chosen row in the "Go to tab" modal.
pub(crate) fn confirm_picker((state, set_state): Shared, ui: &Ui) {
    let selected = state.with(|hangar| {
        let picker = hangar.picker.as_ref()?;
        let matches = picker.matches(&hangar.workspaces);
        let index = picker.selected_index(matches.len())?;
        let m = &matches[index];
        Some((m.workspace_index, m.session_index))
    });
    if let Some((workspace_index, session_index)) = selected {
        select_picker_match((state, set_state), ui, workspace_index, session_index);
    }
}

/// Closes the "Go to tab" modal and switches to the chosen workspace and tab.
pub(crate) fn select_picker_match(
    (_, set_state): Shared,
    ui: &Ui,
    workspace_index: usize,
    session_index: usize,
) {
    show(set_state, ui, |hangar| {
        hangar.picker = None;
        hangar.select_workspace(workspace_index);
        hangar.select_session(session_index);
    });
}

/// Replaces the program of the session `id` with a new shell, in its tab.
fn start_again((state, set_state): Shared, ui: &Ui, id: SessionId) -> Action {
    let ui = ui.clone();
    action(move || {
        let Some(sessions) = &ui else {
            return;
        };
        // A shell that did not start is tried again where it was to start.
        let (folder, workspace) = state.with(|hangar| {
            let folder = match sessions.tab(id) {
                Some(Tab::Failed(_)) => hangar.path_of(id),
                _ => hangar.folder_of(id),
            };
            let workspace = hangar
                .workspaces
                .iter()
                .find(|w| w.sessions.iter().any(|s| s.live == Some(id)))
                .map(|w| w.name.clone())
                .unwrap_or_default();
            (folder, workspace)
        });
        sessions.close(id);
        let next = sessions.open(folder.as_deref(), &workspace);
        show(set_state, &ui, |hangar| {
            if let Some(session) = hangar.live_session(id) {
                *session = next;
            }
        });
    })
}

/// Toggles the Telemetry & Concurrency Gate Control panel.
fn toggle_telemetry((state, set_state): Shared, ui: &Ui) -> Action {
    let ui = ui.clone();
    action(move || {
        let mut open = false;
        let mut shown = None;
        set_state.update(|hangar| {
            hangar.telemetry_open = !hangar.telemetry_open;
            hangar.telemetry_scroll = 0;
            open = hangar.telemetry_open;
            shown = hangar.shown_live();
        });
        if let Some(sessions) = &ui {
            sessions.set_telemetry_open(open);
            if !open {
                sessions.focus(shown);
            }
        }
        let _ = state;
    })
}

/// Closes the Telemetry panel and returns keyboard focus to the terminal.
fn close_telemetry((_, set_state): Shared, ui: &Ui) -> Action {
    let ui = ui.clone();
    action(move || {
        let mut shown = None;
        set_state.update(|hangar| {
            hangar.telemetry_open = false;
            shown = hangar.shown_live();
        });
        if let Some(sessions) = &ui {
            sessions.set_telemetry_open(false);
            sessions.focus(shown);
        }
    })
}

fn active_folder(hangar: &Hangar, ui: &Ui) -> Option<PathBuf> {
    let session = hangar.current()?.current()?;
    if let (Some(sessions), Some(id)) = (ui, session.live) {
        if let Some(live) = sessions.live(id) {
            return Some(live.folder());
        }
    }
    session.path.clone()
}

pub(crate) fn set_session_view((state, set_state): Shared, ui: &Ui, view: SessionView) -> Action {
    let ui = ui.clone();
    action(move || {
        let refresh = if view == SessionView::Diff {
            state.with(|hangar| {
                let folder = active_folder(hangar, &ui)?;
                let session = hangar.current()?.current()?;
                let selected = session.diff.as_ref().and_then(|d| d.selected_file.clone());
                Some((folder, session.diff_base, selected))
            })
        } else {
            None
        };
        let next_diff = refresh.and_then(|(folder, base, selected)| {
            worktree_diff::inspect(&folder, base, selected.as_deref()).ok()
        });
        set_state.update(|hangar| {
            if let Some(session) = hangar.current_mut().and_then(Workspace::current_mut) {
                session.view = view;
                if let Some(diff) = next_diff {
                    session.diff = Some(diff);
                }
            }
        });
        if view == SessionView::Chat {
            if let Some(sessions) = &ui {
                sessions.focus(state.with(Hangar::shown_live));
            }
        }
    })
}

pub(crate) fn set_diff_base(
    (state, set_state): Shared,
    ui: &Ui,
    base: worktree_diff::DiffBase,
) -> Action {
    let ui = ui.clone();
    action(move || {
        let folder = state.with(|hangar| active_folder(hangar, &ui));
        let next_diff = folder.and_then(|dir| worktree_diff::inspect(&dir, base, None).ok());
        set_state.update(|hangar| {
            if let Some(session) = hangar.current_mut().and_then(Workspace::current_mut) {
                session.diff_base = base;
                session.diff = next_diff;
            }
        });
    })
}

pub(crate) fn select_diff_file((state, set_state): Shared, ui: &Ui, path: String) -> Action {
    let ui = ui.clone();
    action(move || {
        let info = state.with(|hangar| {
            let folder = active_folder(hangar, &ui)?;
            let base = hangar.current()?.current()?.diff_base;
            Some((folder, base))
        });
        let next_diff =
            info.and_then(|(folder, base)| worktree_diff::inspect(&folder, base, Some(&path)).ok());
        set_state.update(|hangar| {
            if let Some(session) = hangar.current_mut().and_then(Workspace::current_mut) {
                if let Some(diff) = next_diff {
                    session.diff = Some(diff);
                }
            }
        });
    })
}

pub(crate) fn set_review_agent((_, set_state): Shared, agent: review::ReviewAgent) -> Action {
    action(move || {
        set_state.update(|hangar| {
            if let Some(session) = hangar.current_mut().and_then(Workspace::current_mut) {
                session.review.agent = agent;
            }
        });
    })
}

pub(crate) fn run_session_review((state, set_state): Shared, ui: &Ui) -> Action {
    let ui = ui.clone();
    action(move || {
        let info = state.with(|hangar| {
            let folder = active_folder(hangar, &ui)?;
            let session = hangar.current()?.current()?;
            Some((folder, session.review.agent, session.diff_base))
        });
        let Some((folder, agent, base)) = info else {
            return;
        };
        let summary = worktree_diff::inspect(&folder, base, None)
            .map(|d| {
                d.diff_lines
                    .iter()
                    .map(|l| l.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        let outcome = review::run_review(agent, &folder, &summary);
        set_state.update(|hangar| {
            if let Some(session) = hangar.current_mut().and_then(Workspace::current_mut) {
                match outcome {
                    Ok(raw) => {
                        let mut next_id = session.review.next_id.max(1);
                        let findings = review::parse_findings(&raw, &mut next_id);
                        session.review.next_id = next_id;
                        session.review.replace_round(findings);
                        session.review.error = None;
                    }
                    Err(err) => {
                        session.review.error = Some(err);
                    }
                }
            }
        });
    })
}

pub(crate) fn archive_finding((_, set_state): Shared, id: u64) -> Action {
    action(move || {
        set_state.update(|hangar| {
            if let Some(session) = hangar.current_mut().and_then(Workspace::current_mut) {
                session.review.archive(id);
            }
        });
    })
}

pub(crate) fn paste_finding(
    (state, set_state): Shared,
    ui: &Ui,
    finding: review::Finding,
) -> Action {
    let ui = ui.clone();
    action(move || {
        let prompt = review::format_paste_prompt(&finding);
        if let Some(sessions) = &ui {
            if let Some(id) = state.with(Hangar::shown_live) {
                if let Some(live) = sessions.live(id) {
                    live.paste_text(&prompt);
                }
            }
        }
        set_state.update(|hangar| {
            if let Some(session) = hangar.current_mut().and_then(Workspace::current_mut) {
                session.view = SessionView::Chat;
            }
        });
        if let Some(sessions) = &ui {
            sessions.focus(state.with(Hangar::shown_live));
        }
    })
}

/// Adjusts the Heavy Build Gate concurrency limit by `delta` (`-1` or `+1`).
fn adjust_gate((_, set_state): Shared, ui: &Ui, delta: i32) -> Action {
    let ui = ui.clone();
    action(move || {
        let mut next_limit = None;
        set_state.update(|hangar| {
            let snap = hangar.telemetry.get_or_insert_with(Default::default);
            let current = snap.gate_limit.max(1) as i32;
            let updated = (current + delta).clamp(1, 64) as usize;
            snap.gate_limit = updated;
            next_limit = Some(updated);
        });
        if let (Some(sessions), Some(limit)) = (&ui, next_limit) {
            sessions.set_gate(limit);
        }
    })
}

/// Toggles per-session debug trace in `rush --daemon` (or sample state).
fn toggle_debug_trace((_, set_state): Shared, ui: &Ui, session_id: String) -> Action {
    let ui = ui.clone();
    action(move || {
        let mut next_enabled = false;
        set_state.update(|hangar| {
            let snap = hangar.telemetry.get_or_insert_with(Default::default);
            if let Some(entry) = snap.sessions.iter_mut().find(|s| s.id == session_id) {
                entry.debug_trace = !entry.debug_trace;
                next_enabled = entry.debug_trace;
            } else {
                next_enabled = true;
                snap.sessions.push(rush_bridge::SessionTelemetry {
                    id: session_id.clone(),
                    active_cmds: 0,
                    total_calls: 0,
                    debug_trace: true,
                });
            }
        });
        if let Some(sessions) = &ui {
            sessions.set_debug(&session_id, next_enabled);
        }
    })
}

/// Resets aggregated telemetry counters in `rush --daemon` (or sample state).
fn reset_telemetry((_, set_state): Shared, ui: &Ui) -> Action {
    let ui = ui.clone();
    action(move || {
        set_state.update(|hangar| {
            if let Some(snap) = &mut hangar.telemetry {
                snap.total_calls = 0;
                snap.rush_inproc_calls = 0;
                snap.rush_daemon_calls = 0;
                snap.rush_ext_calls = 0;
                snap.fallback_zsh_calls = 0;
                snap.fallback_bash_calls = 0;
                snap.fallback_sh_calls = 0;
                snap.blocked_calls = 0;
                snap.m1_no_shell_pct = 0.0;
                snap.m2_inproc_pct = 0.0;
                snap.total_cpu_us = 0;
                snap.total_wall_us = 0;
                snap.estimated_saved_cpu_us = 0;
                snap.total_gate_wait_us = 0;
                snap.top_forms.clear();
                snap.top_fallbacks.clear();
            }
            hangar.telemetry_scroll = 0;
        });
        if let Some(sessions) = &ui {
            sessions.reset_stats();
        }
    })
}

/// The keys of the window. Command and a digit selects a workspace; Command
/// and an arrow, or Command, Shift and a bracket, moves between tabs.
fn shortcuts(
    state: ReadSignal<Hangar>,
    set_state: WriteSignal<Hangar>,
    ui: &Ui,
) -> Vec<Shortcut<Action>> {
    let command = Modifiers {
        meta: true,
        ..Modifiers::default()
    };
    let command_shift = Modifiers {
        shift: true,
        ..command
    };
    let key = |text: &str| Key::Character(text.to_owned());
    let to = |apply: fn(&mut Hangar)| select(set_state, ui, apply);
    let mut shortcuts = vec![
        Shortcut::new(key("j"), command, to(Hangar::select_next_waiting)),
        Shortcut::new(key("p"), command, toggle_picker((state, set_state), ui)),
        Shortcut::new(key("t"), command, open_tab((state, set_state), ui)),
        Shortcut::new(key("w"), command, close_tab((state, set_state), ui, None)),
        Shortcut::new(
            key("m"),
            command_shift,
            toggle_telemetry((state, set_state), ui),
        ),
        Shortcut::new(Key::Escape, Modifiers::default(), {
            let ui = ui.clone();
            action(move || {
                let should_close = state.with(|hangar| {
                    hangar.telemetry_open
                        && hangar.form.is_none()
                        && !hangar.tab_list
                        && hangar.picker.is_none()
                        && hangar.quit_dialog.is_none()
                });
                if should_close {
                    let mut shown = None;
                    set_state.update(|hangar| {
                        hangar.telemetry_open = false;
                        shown = hangar.shown_live();
                    });
                    if let Some(sessions) = &ui {
                        sessions.set_telemetry_open(false);
                        sessions.focus(shown);
                    }
                }
            })
        }),
        Shortcut::new(Key::ArrowLeft, command, to(Hangar::previous_tab)),
        Shortcut::new(Key::ArrowRight, command, to(Hangar::next_tab)),
        Shortcut::new(Key::ArrowUp, command, to(Hangar::previous_workspace)),
        Shortcut::new(Key::ArrowDown, command, to(Hangar::next_workspace)),
    ];
    for digit in 1..=9 {
        shortcuts.push(Shortcut::new(
            key(&digit.to_string()),
            command,
            select_workspace_at(state, set_state, ui, digit - 1),
        ));
    }
    // Shift changes the character the layout reports, so both forms are listed.
    for (previous, next) in [("[", "]"), ("{", "}")] {
        shortcuts.push(Shortcut::new(
            key(previous),
            command_shift,
            to(Hangar::previous_tab),
        ));
        shortcuts.push(Shortcut::new(
            key(next),
            command_shift,
            to(Hangar::next_tab),
        ));
    }
    shortcuts
}

#[cfg(test)]
mod tests {
    use super::*;
    use surface_app::{Application, Event};
    use surface_app::{KeyPress, Runtime};

    fn session(status: Status) -> Session {
        Session::new("~/dev/repo", Some("main"), Program::Claude, status)
    }

    fn hangar() -> Hangar {
        Hangar::new(vec![
            Workspace::new(
                "alpha",
                vec![session(Status::Running), session(Status::Waiting)],
            ),
            Workspace::new("beta", vec![session(Status::Done)]),
            Workspace::new(
                "Gamma",
                vec![session(Status::Idle), session(Status::Waiting)],
            ),
        ])
    }

    #[test]
    fn session_name_is_the_last_folder_part() {
        let at = |folder: &str| Session::new(folder, None, Program::Shell, Status::Idle);
        assert_eq!(at("~/dev/checkout/api-gateway").name(), "api-gateway");
        assert_eq!(at("~/notes/").name(), "notes");
        assert_eq!(at("/").name(), "/");
    }

    #[test]
    fn closing_a_tab_keeps_the_selected_one_selected() {
        let names = |app: &Hangar| {
            let workspace = &app.workspaces[0];
            (workspace.sessions.len(), workspace.selected)
        };
        let mut app = hangar();
        app.open_session(session(Status::Done));
        assert_eq!(names(&app), (3, 2));
        assert!(app.close_session(9).is_none());
        app.close_session(0);
        assert_eq!(names(&app), (2, 1));
        assert_eq!(app.workspaces[0].sessions[1].status, Status::Done);
        app.close_session(1);
        assert_eq!(names(&app), (1, 0));
        app.close_session(0);
        assert_eq!(names(&app), (0, 0));
    }

    #[test]
    fn a_restored_tab_has_its_folder_name_and_no_shell() {
        let saved = Saved {
            selected: 0,
            workspaces: vec![SavedWorkspace {
                name: "a".to_owned(),
                folder: None,
                selected: 0,
                tabs: vec![
                    SavedTab {
                        folder: Some("/x/api".into()),
                    },
                    SavedTab { folder: None },
                ],
            }],
        };
        let app = Hangar::restored(&saved, |path| path.display().to_string());
        let tabs = &app.workspaces[0].sessions;
        let shown: Vec<_> = tabs.iter().map(|s| (s.name(), s.status, s.live)).collect();
        assert_eq!(
            shown,
            [("api", Status::Idle, None), ("~", Status::Idle, None)]
        );
        assert_eq!(app.saved(), saved);
    }

    #[test]
    fn selection_ignores_indexes_out_of_range() {
        let mut app = hangar();
        app.select_workspace(9);
        app.select_session(9);
        assert_eq!((app.selected, app.workspaces[0].selected), (0, 0));
    }

    #[test]
    fn each_workspace_remembers_its_tab() {
        let mut app = hangar();
        app.select_session(1);
        app.select_workspace(2);
        app.select_workspace(0);
        assert_eq!(app.workspaces[0].selected, 1);
    }

    #[test]
    fn next_waiting_crosses_workspaces_and_wraps() {
        let mut app = hangar();
        let at = |app: &Hangar| (app.selected, app.workspaces[app.selected].selected);
        app.select_next_waiting();
        assert_eq!(at(&app), (0, 1));
        app.select_next_waiting();
        assert_eq!(at(&app), (2, 1));
        app.select_next_waiting();
        assert_eq!(at(&app), (0, 1));
    }

    #[test]
    fn next_waiting_does_nothing_when_no_session_waits() {
        let mut app = Hangar::new(vec![Workspace::new("only", vec![session(Status::Done)])]);
        app.select_next_waiting();
        assert_eq!(app.selected, 0);
        Hangar::new(Vec::new()).select_next_waiting();
    }

    #[test]
    fn workspace_steps_wrap_in_both_directions() {
        let mut app = hangar();
        app.previous_workspace();
        assert_eq!(app.selected, 2);
        app.next_workspace();
        assert_eq!(app.selected, 0);
    }

    #[test]
    fn filter_hides_rows_without_changing_indexes() {
        let mut app = hangar();
        app.filter = " GAM ".into();
        assert_eq!(app.visible(), vec![2]);
        app.filter = String::new();
        assert_eq!(app.visible(), vec![0, 1, 2]);
    }

    #[test]
    fn counts_add_up_across_workspaces() {
        let app = hangar();
        assert_eq!(app.count(Status::Waiting), 2);
        assert_eq!(app.count(Status::Running), 1);
        assert_eq!(app.count(Status::Done), 1);
    }

    fn runtime(hangar: Hangar) -> Runtime<WeaveApp> {
        Runtime::new(app(|| {}, hangar)).expect("the view is valid")
    }

    /// Three workspaces in which every session has its own folder, so the
    /// view tells which one is shown.
    fn shown_hangar() -> Hangar {
        let at = |folder: &str, status| Session::new(folder, None, Program::Shell, status);
        Hangar::new(vec![
            Workspace::new(
                "alpha",
                vec![at("~/a1", Status::Running), at("~/a2", Status::Waiting)],
            ),
            Workspace::new("beta", vec![at("~/b1", Status::Done)]),
            Workspace::new(
                "Gamma",
                vec![at("~/g1", Status::Idle), at("~/g2", Status::Waiting)],
            ),
        ])
    }

    /// The command line of the session the terminal area shows.
    fn shown(runtime: &Runtime<WeaveApp>) -> String {
        let dom = runtime.dom();
        let terminal = dom.by_id("terminal").expect("a session is shown");
        let command = dom.children(terminal).next().expect("the command line");
        dom.get(command).unwrap().name().to_owned()
    }

    /// The names of the workspaces the sidebar shows.
    fn rows(runtime: &Runtime<WeaveApp>) -> Vec<String> {
        let dom = runtime.dom();
        (0..9)
            .filter_map(|index| dom.by_id(&format!("workspace-{index}")))
            .map(|id| dom.get(id).unwrap().name().to_owned())
            .collect()
    }

    /// Sends a Command chord and returns whether a shortcut took it.
    fn chord(runtime: &mut Runtime<WeaveApp>, text: &str, shift: bool) -> bool {
        let modifiers = Modifiers {
            meta: true,
            shift,
            ..Modifiers::default()
        };
        let press = KeyPress::new(Key::Character(text.to_owned()), modifiers);
        runtime.shortcut(&press).unwrap()
    }

    #[test]
    fn sample_data_has_no_workspace_to_make() {
        let mut ui = runtime(shown_hangar());
        ui.activate("new-workspace").ok();
        assert!(ui.dom().by_id("new-workspace-dialog").is_none());
    }

    /// The window with a shell that does not start and with `form` open.
    fn with_dialog(form: Form) -> Runtime<WeaveApp> {
        let app = WeaveApp::new(
            || {},
            |cx| {
                let (woken, _) = cx.channel();
                let (answered, _) = cx.channel();
                let (telemetry_tx, _) = cx.channel();
                let (sys_tx, _) = cx.channel();
                let sessions = Sessions::new(
                    || Err("no shell".to_owned()),
                    Clipboard::memory(),
                    woken,
                    answered,
                    telemetry_tx,
                    sys_tx,
                    Arc::new(|_, _| {}),
                );
                let mut hangar = shown_hangar();
                hangar.form = Some(form);
                view_of(cx, signal(hangar), Some(Rc::new(sessions)), None)
            },
        );
        Runtime::new(app).expect("the view is valid")
    }

    #[test]
    fn only_the_chosen_row_of_the_list_is_filled() {
        let mut form = Form::default();
        form.type_folder("/a".to_owned());
        form.list_arrived(
            ["/ab", "/ac"]
                .map(|path| new_workspace::Row {
                    path: path.to_owned(),
                    git: false,
                })
                .into(),
        );
        form.choose(false);
        let ui = with_dialog(form);
        let fill = |row: &str| {
            let dom = ui.dom();
            dom.get(dom.by_id(row).expect("a row"))
                .unwrap()
                .style()
                .background
        };
        assert_eq!(fill("folder-row-1"), look::SECONDARY_CONTAINER);
        assert_ne!(fill("folder-row-0"), look::SECONDARY_CONTAINER);
    }

    #[test]
    fn view_builds_a_runtime() {
        assert_eq!(runtime(Hangar::default()).app().title(), "hangar");
        runtime(Hangar::new(Vec::new()));
    }

    #[test]
    fn presses_select_workspaces_and_tabs() {
        let mut ui = runtime(shown_hangar());
        assert_eq!(shown(&ui), "shell in ~/a1");
        ui.activate("session-1").unwrap();
        assert_eq!(shown(&ui), "shell in ~/a2");
        ui.activate("workspace-2").unwrap();
        assert_eq!(shown(&ui), "shell in ~/g1");
        ui.activate("workspace-0").unwrap();
        assert_eq!(shown(&ui), "shell in ~/a2", "the tab is remembered");
    }

    #[test]
    fn command_j_shows_the_next_waiting_session() {
        let mut ui = runtime(shown_hangar());
        for expected in ["~/a2", "~/g2", "~/a2"] {
            assert!(chord(&mut ui, "j", false));
            assert_eq!(shown(&ui), format!("shell in {expected}"));
        }
    }

    /// Sends Command with a named key as the host does: the handler of the
    /// focused node first, then the shortcuts.
    fn command_key(runtime: &mut Runtime<WeaveApp>, key: Key) -> bool {
        let modifiers = Modifiers {
            meta: true,
            ..Modifiers::default()
        };
        let press = KeyPress::new(key, modifiers);
        assert!(!runtime.key(&press).unwrap(), "a handler took it");
        runtime.shortcut(&press).unwrap()
    }

    #[test]
    fn command_digits_select_workspaces() {
        let mut ui = runtime(shown_hangar());
        assert!(chord(&mut ui, "3", false));
        assert_eq!(shown(&ui), "shell in ~/g1");
        assert!(chord(&mut ui, "2", false));
        assert_eq!(shown(&ui), "shell in ~/b1");
        chord(&mut ui, "4", false);
        chord(&mut ui, "9", false);
        assert_eq!(shown(&ui), "shell in ~/b1", "there is no such workspace");
        assert!(chord(&mut ui, "1", false));
        assert_eq!(shown(&ui), "shell in ~/a1");
    }

    #[test]
    fn command_arrows_step_tabs_and_workspaces() {
        let mut ui = runtime(shown_hangar());
        for (key, expected) in [
            (Key::ArrowRight, "~/a2"),
            (Key::ArrowRight, "~/a1"),
            (Key::ArrowLeft, "~/a2"),
            // The other workspaces, each with the tab it had.
            (Key::ArrowDown, "~/b1"),
            (Key::ArrowRight, "~/b1"),
            (Key::ArrowDown, "~/g1"),
            (Key::ArrowDown, "~/a2"),
            (Key::ArrowUp, "~/g1"),
        ] {
            assert!(command_key(&mut ui, key.clone()), "{key:?}");
            assert_eq!(shown(&ui), format!("shell in {expected}"), "{key:?}");
        }
    }

    #[test]
    fn command_shift_brackets_step_tabs() {
        let mut ui = runtime(shown_hangar());
        for (previous, next) in [("[", "]"), ("{", "}")] {
            assert!(chord(&mut ui, previous, true));
            assert_eq!(shown(&ui), "shell in ~/a2");
            assert!(chord(&mut ui, next, true));
            assert_eq!(shown(&ui), "shell in ~/a1");
        }
        assert!(!chord(&mut ui, "]", false), "Shift is part of the chord");
    }

    #[test]
    fn tab_steps_go_around_more_than_nine_tabs() {
        let tabs = (0..12).map(|_| session(Status::Idle)).collect();
        let mut app = Hangar::new(vec![Workspace::new("many", tabs)]);
        app.previous_tab();
        assert_eq!(app.workspaces[0].selected, 11);
        app.next_tab();
        assert_eq!(app.workspaces[0].selected, 0);
        let mut none = Hangar::new(Vec::new());
        none.next_tab();
        none.previous_tab();
    }

    #[test]
    fn a_digit_counts_the_workspaces_the_filter_hides() {
        let mut ui = runtime(shown_hangar());
        ui.activate("workspace-filter").unwrap();
        ui.dispatch(Event::Text("gam".into())).unwrap();
        assert!(chord(&mut ui, "2", false));
        assert_eq!(shown(&ui), "shell in ~/b1", "beta is still the second");
        // The field does not keep Command and an arrow for its text.
        assert!(command_key(&mut ui, Key::ArrowDown));
        assert!(command_key(&mut ui, Key::ArrowLeft));
        assert_eq!(shown(&ui), "shell in ~/g2");
        assert_eq!(rows(&ui), ["Gamma"], "the filter stays");
    }

    #[test]
    fn the_bar_shows_the_keys_in_order() {
        let ui = runtime(shown_hangar());
        let dom = ui.dom();
        let mut left = vec![dom.by_id("status-bar").expect("the bar")];
        let mut texts = Vec::new();
        while let Some(node) = left.pop() {
            let name = dom.get(node).unwrap().name();
            if !name.is_empty() && name != "Shortcuts" {
                texts.push(name.to_owned());
            }
            let children: Vec<_> = dom.children(node).collect();
            left.extend(children.into_iter().rev());
        }
        assert_eq!(
            texts,
            [
                "⌘T",
                "New tab",
                "⌘← →",
                "Switch tab",
                "⌘P",
                "Go to tab",
                "⌘1-9",
                "Workspace",
                "⌘J",
                "Next waiting"
            ]
        );
    }

    #[test]
    fn typing_in_the_filter_hides_rows_and_keeps_the_shortcuts() {
        let mut ui = runtime(shown_hangar());
        assert_eq!(rows(&ui), ["alpha", "beta", "Gamma"]);
        ui.activate("workspace-filter").unwrap();
        ui.dispatch(Event::Text("gam".into())).unwrap();
        assert_eq!(rows(&ui), ["Gamma"]);
        assert_eq!(shown(&ui), "shell in ~/a1", "the selection stays");
        assert!(chord(&mut ui, "j", false));
        assert_eq!(shown(&ui), "shell in ~/a2");
        ui.dispatch(Event::Text("x".into())).unwrap();
        assert!(rows(&ui).is_empty());
    }

    #[test]
    fn hidden_tab_wake_updates_metadata_without_rebuilding_cell_grid() {
        let mut options = SpawnOptions::new("/bin/sh", "/")
            .args([
                "-c",
                "echo initial; printf '\\033]7501;state=working:app=claude-code\\033\\\\'; echo more; read x",
            ])
            .env("PATH", "/usr/bin:/bin");
        options.inherit_env = false;
        let live = live::Live::start(0, options, Clipboard::memory(), |_| {}).unwrap();
        // Wait until status is reported.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while live.status().is_none() {
            assert!(std::time::Instant::now() < deadline, "status never arrived");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        live.set_visible(false);
        let before = live.redraw_count();
        // Simulate receiving a wake for a hidden session: must not rebuild CellGrid.
        let mut hangar = Hangar::new(vec![Workspace::new(
            "w",
            vec![
                {
                    let mut s = Session::new("/", None, Program::Shell, Status::Idle);
                    s.live = Some(0);
                    s
                },
                {
                    let mut s = Session::new("/", None, Program::Shell, Status::Idle);
                    s.live = Some(1);
                    s
                },
            ],
        )]);
        hangar.workspaces[0].selected = 1; // tab 0 is hidden!
        apply_wake_for_test(&mut hangar, 0, &live);
        assert_eq!(
            live.redraw_count(),
            before,
            "hidden tab must not rebuild CellGrid on wake"
        );
        assert_eq!(hangar.workspaces[0].sessions[0].status, Status::Running);
        assert_eq!(hangar.workspaces[0].sessions[0].program, Program::Claude);
        // Switching back to tab 0 refreshes its grid on demand.
        live.set_visible(true);
        assert!(live.redraw_count() > before);
    }

    #[test]
    fn transient_changes_do_not_trigger_redundant_saves() {
        let mut hangar = shown_hangar();
        let mut last = Some(hangar.saved());
        // Transient UI/status updates must not trigger a save.
        hangar.filter = "gam".into();
        assert!(next_if_changed(&mut last, &hangar).is_none());
        hangar.window = (1200., 800.);
        assert!(next_if_changed(&mut last, &hangar).is_none());
        hangar.workspaces[0].sessions[0].status = Status::Done;
        assert!(next_if_changed(&mut last, &hangar).is_none());
        hangar.sys_metrics = Some(SystemMetrics::default());
        assert!(next_if_changed(&mut last, &hangar).is_none());
        // Persistent change (selecting another tab) triggers one save.
        hangar.select_session(1);
        assert!(next_if_changed(&mut last, &hangar).is_some());
        // Repeating with no change triggers no save.
        assert!(next_if_changed(&mut last, &hangar).is_none());
    }

    #[test]
    fn shown_state_maps_claude_codex_agy_and_unknown_apps() {
        assert_eq!(Program::Claude.label(), "claude");
        assert_eq!(Program::Codex.label(), "codex");
        assert_eq!(Program::Agy.label(), "agy");
        assert_eq!(Program::Shell.label(), "shell");

        let report = |app: Option<&str>, state: State| ProgramStatus {
            state,
            app: app.map(str::to_owned),
            kind: None,
            title: None,
            message: None,
            progress: None,
            subtasks: 0,
        };

        for (app, expected) in [
            (Some("claude-code"), Program::Claude),
            (Some("codex"), Program::Codex),
            (Some("codex-cli"), Program::Codex),
            (Some("openai-codex"), Program::Codex),
            (Some("agy"), Program::Agy),
            (Some("agy-cli"), Program::Agy),
            (Some("antigravity"), Program::Agy),
            (Some("antigravity-cli"), Program::Agy),
            (Some("brew"), Program::Shell),
            (None, Program::Shell),
        ] {
            for (state, expected_status) in [
                (State::Idle, Status::Idle),
                (State::Working, Status::Running),
                (State::Done, Status::Done),
                (State::Error, Status::Failed),
                (State::Blocked, Status::Waiting),
            ] {
                let status = report(app, state);
                assert_eq!(
                    shown_state(None, Some(&status)),
                    (expected, expected_status),
                    "app={app:?} state={state:?}"
                );
            }
        }
    }

    #[test]
    fn failed_status_has_distinct_label_and_is_included_in_command_j_cycle() {
        assert_eq!(Status::Failed.label(), "Failed");
        let mut hangar = Hangar::new(vec![Workspace::new(
            "api",
            vec![
                Session::new("~/a", None, Program::Shell, Status::Idle),
                Session::new("~/b", None, Program::Agy, Status::Failed),
                Session::new("~/c", None, Program::Codex, Status::Waiting),
            ],
        )]);
        assert_eq!(hangar.count(Status::Failed), 1);
        assert_eq!(hangar.count(Status::Waiting), 1);
        hangar.select_next_waiting();
        assert_eq!(hangar.workspaces[0].selected, 1, "⌘J visits Failed tab");
        hangar.select_next_waiting();
        assert_eq!(hangar.workspaces[0].selected, 2, "⌘J visits Waiting tab");
        hangar.select_next_waiting();
        assert_eq!(hangar.workspaces[0].selected, 1, "⌘J wraps back to Failed");
    }

    #[test]
    fn review_and_diff_panes_render_findings_archive_paste_and_escape_closes_telemetry() {
        let mut s = Session::new(
            "~/dev/repo",
            Some("feature/cov"),
            Program::Claude,
            Status::Waiting,
        );
        s.live = Some(0);
        s.view = SessionView::Review;
        s.review = review::ReviewState {
            agent: review::ReviewAgent::Claude,
            findings: vec![
                review::Finding {
                    id: 1,
                    severity: review::Severity::High,
                    file: "src/a.rs".into(),
                    line: Some(12),
                    title: "Race condition".into(),
                    rationale: "Unlocked state".into(),
                    prompt: "Lock it".into(),
                    archived: false,
                },
                review::Finding {
                    id: 2,
                    severity: review::Severity::Medium,
                    file: "src/b.rs".into(),
                    line: None,
                    title: "Minor style".into(),
                    rationale: String::new(),
                    prompt: "Clean up".into(),
                    archived: false,
                },
                review::Finding {
                    id: 3,
                    severity: review::Severity::Low,
                    file: "src/c.rs".into(),
                    line: Some(4),
                    title: "Typo".into(),
                    rationale: "Spelling".into(),
                    prompt: "Fix".into(),
                    archived: false,
                },
            ],
            next_id: 4,
            running: false,
            error: Some("runner failed".into()),
        };

        let mut app_state = Hangar::new(vec![Workspace::new("dev", vec![s])]);
        app_state.telemetry_open = true;

        let weave_app = WeaveApp::new(
            || {},
            move |cx| {
                let (woken, _) = cx.channel();
                let (answered, _) = cx.channel();
                let (telemetry_tx, _) = cx.channel();
                let (sys_tx, _) = cx.channel();
                let sessions = Rc::new(Sessions::new(
                    || {
                        let mut opts = SpawnOptions::new("/bin/sh", "/")
                            .args(["-c", "echo ok; read x"])
                            .env("PATH", "/usr/bin:/bin");
                        opts.inherit_env = false;
                        Ok(Launch {
                            options: opts,
                            fallback: false,
                        })
                    },
                    Clipboard::memory(),
                    woken,
                    answered,
                    telemetry_tx,
                    sys_tx,
                    Arc::new(|_, _| {}),
                ));
                let opened = sessions.open(None, "dev");
                let mut h = app_state;
                h.workspaces[0].sessions[0].live = opened.live;
                h.workspaces[0].sessions[0].path = Some(PathBuf::from("/"));
                h.workspaces[0].sessions[0].auto_nudge_notice = Some(auto_nudge::AutoNudgeNotice {
                    reason: "explicit_choice_prompt".into(),
                    debounce_ms: 1500,
                });
                let (st, set_st) = signal(h);
                view_of(cx, (st, set_st), Some(sessions), opened.live)
            },
        );

        let mut rt = Runtime::new(weave_app).unwrap();
        // Escape closes open telemetry panel.
        let esc = KeyPress::new(Key::Escape, Modifiers::default());
        assert!(rt.shortcut(&esc).unwrap());
        assert!(rt.dom().by_id("telemetry-panel").is_none());

        // Review pane renders findings (High, Medium, Low), error banner, archive & paste buttons.
        assert!(rt.dom().by_id("worktree-review-pane").is_some());
        assert!(rt.dom().by_id("finding-1").is_some());
        assert!(rt.dom().by_id("finding-2").is_some());
        assert!(rt.dom().by_id("finding-3").is_some());
        rt.activate("finding-archive-1").unwrap();
        assert!(rt.dom().by_id("finding-1").is_none());
        rt.activate("finding-paste-2").unwrap();
        // Paste switches back to Chat view.
        assert!(rt.dom().by_id("worktree-review-pane").is_none());

        // Switch to Diff on clean / non-git dir exercises empty diff pane state.
        rt.activate("view-diff").unwrap();
        assert!(rt.dom().by_id("worktree-diff-pane").is_some());
        rt.activate("view-review").unwrap();
        // Triggering review run on non-existent agent records an error cleanly.
        rt.activate("review-agent-agy").unwrap();
        rt.activate("review-run").unwrap();
    }

    #[test]
    fn reattach_from_daemon_without_layout_groups_sessions_by_workspace() {
        let sock = PathBuf::from(format!(
            "/tmp/hg-reattach-nolayout-{}.sock",
            std::process::id()
        ));
        let server = daemon::DaemonServer::start(&sock).unwrap();
        let client = Arc::new(DaemonClient::connect(&sock).unwrap());
        let mut opts = SpawnOptions::new("/bin/sh", "/")
            .args(["-c", "echo hi; read x"])
            .env("PATH", "/usr/bin:/bin");
        opts.inherit_env = false;
        let req = daemon::SpawnSessionRequest::from_options("ws-one".into(), opts, true);
        let _s = client.spawn_session(req).unwrap();

        let status = client.status().unwrap();
        assert!(status.layout.is_none());

        let weave_app = live_app_auto_daemon(
            || {},
            || Err("should not spawn".into()),
            Clipboard::memory(),
            None,
            Arc::new(notify::NoopNotifier),
            sock.clone(),
        );
        let rt = Runtime::new(weave_app).unwrap();
        assert!(rt.dom().by_id("hangard-badge").is_some());
        assert!(rt.dom().by_id("workspace-0").is_some());
        drop(rt);

        client.shutdown().unwrap();
        server.join();
    }
}
