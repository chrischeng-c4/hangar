//! hangar: a terminal for running many AI coding agents side by side.
//!
//! The model has two levels. A workspace is a group of sessions that the
//! user names; hangar does not assume it is a project or a repository. A
//! session is one working folder and the program that runs in it.
//!
//! Weave is the framework and Surface is the component library. [`Hangar`] is
//! plain data with no signals; [`app`] puts it in one Weave signal, and the
//! view reads that signal.

mod cells;
mod input;
mod live;
mod look;
mod sample;
pub mod terminal;
mod view;
mod wake;

use std::path::PathBuf;
use std::rc::Rc;

use surface_app::{Key, Modifiers, Shortcut};
use surface_platform::Clipboard;
use weave_desktop::{action, Action, Setup, WeaveApp};
use weave_reactive::{signal, WriteSignal};

use live::{Live, SessionId};
pub use look::{FONT_FAMILY, FONT_FILE};
use terminal::{default_shell, SpawnOptions};

/// What a session is doing now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// The agent is working.
    Running,
    /// The agent waits for an answer from the user.
    Waiting,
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
            Status::Done => "Done",
            Status::Idle => "Idle",
        }
    }
}

/// The program that runs in a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Program {
    Claude,
    Codex,
    Shell,
}

impl Program {
    pub fn label(self) -> &'static str {
        match self {
            Program::Claude => "claude",
            Program::Codex => "codex",
            Program::Shell => "shell",
        }
    }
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
}

impl Session {
    pub fn new(folder: &str, branch: Option<&str>, program: Program, status: Status) -> Self {
        Self {
            folder: folder.to_owned(),
            branch: branch.map(str::to_owned),
            program,
            status,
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
}

impl Workspace {
    pub fn new(name: &str, sessions: Vec<Session>) -> Self {
        Self {
            name: name.to_owned(),
            sessions,
            selected: 0,
        }
    }

    pub fn count(&self, status: Status) -> usize {
        self.sessions.iter().filter(|s| s.status == status).count()
    }

    pub fn current(&self) -> Option<&Session> {
        self.sessions.get(self.selected)
    }
}

pub struct Hangar {
    pub workspaces: Vec<Workspace>,
    pub selected: usize,
    /// Text of the sidebar filter. It hides rows; it does not change `selected`.
    pub filter: String,
}

impl Default for Hangar {
    /// Sample data only. [`app_with_shell`] makes the first session a live one.
    fn default() -> Self {
        Self::new(sample::workspaces())
    }
}

impl Hangar {
    pub fn new(workspaces: Vec<Workspace>) -> Self {
        Self {
            workspaces,
            selected: 0,
            filter: String::new(),
        }
    }

    pub fn current(&self) -> Option<&Workspace> {
        self.workspaces.get(self.selected)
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

    /// Jumps to the next waiting session, in any workspace.
    pub fn select_next_waiting(&mut self) {
        if let Some((workspace, session)) = self.next_waiting() {
            self.selected = workspace;
            self.workspaces[workspace].selected = session;
        }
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
            .find(|&(w, s)| self.workspaces[w].sessions[s].status == Status::Waiting)
    }

    fn step_workspace(&mut self, forward: bool) {
        let count = self.workspaces.len();
        if count > 0 {
            let step = if forward { 1 } else { count - 1 };
            self.selected = (self.selected + step) % count;
        }
    }
}

/// The workspace and the tab that run a real program. The other sessions
/// are still samples.
const LIVE: (usize, usize) = (0, 0);

/// The ID of that session.
const LIVE_SESSION: SessionId = 0;

/// The real program of the session at [`LIVE`], or why it did not start.
/// `None` when the window shows samples only.
type LiveSession = Option<Result<Rc<Live>, String>>;

/// The application with sample sessions only. `wake` must ask the event loop
/// of the window host to call `Application::wake`.
pub fn app(wake: impl Fn() + Send + Sync + 'static, hangar: Hangar) -> WeaveApp {
    WeaveApp::new(wake, |cx| view_of(cx, hangar, None))
}

/// The shell of a new session: the user's shell in their home folder.
pub fn shell_options() -> Result<SpawnOptions, String> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or("HOME is not set, so there is no home folder")?;
    let shell = default_shell().map_err(|error| error.to_string())?;
    Ok(SpawnOptions::new(shell, home))
}

/// The application in which the first session of the first workspace runs
/// `shell`. An error is shown in that tab.
pub fn app_with_shell(
    wake: impl Fn() + Send + Sync + 'static,
    mut hangar: Hangar,
    shell: Result<SpawnOptions, String>,
    clipboard: Clipboard,
) -> WeaveApp {
    let first = hangar
        .workspaces
        .get_mut(LIVE.0)
        .and_then(|workspace| workspace.sessions.get_mut(LIVE.1));
    if let Some(session) = first {
        *session = Session::new("~", None, Program::Shell, Status::Idle);
    }
    WeaveApp::new(wake, |cx| {
        // A terminal calls this from its I/O thread. It only queues the ID of
        // the session and wakes the host.
        let (woken, inbox) = cx.channel::<SessionId>();
        let live = shell.and_then(|options| {
            Live::start(LIVE_SESSION, options, clipboard, move |session| {
                woken.send(session);
            })
        });
        // Output can arrive far more often than the window draws.
        cx.wake_on_redraw();
        if let Ok(live) = &live {
            let screen = Rc::clone(live);
            cx.receive(inbox, move |session| {
                if session == LIVE_SESSION {
                    screen.refresh();
                }
            });
            let screen = Rc::clone(live);
            cx.cell_grid_fit_changed(move |id, fit| id == screen.grid_id() && screen.fit(fit));
            let screen = Rc::clone(live);
            cx.attach_queue(move |queue| screen.attach(queue));
        }
        view_of(cx, hangar, Some(live))
    })
}

fn view_of(cx: &mut Setup, hangar: Hangar, live: LiveSession) -> impl Fn() -> view::V {
    let (state, set_state) = signal(hangar);
    cx.title("hangar");
    let shortcut_session = live.clone();
    cx.shortcuts(move || shortcuts(set_state, &shortcut_session));
    move || state.with(|hangar| view::window(hangar, set_state, &live))
}

/// An action that applies one change to the state.
fn change(state: WriteSignal<Hangar>, apply: impl Fn(&mut Hangar) + 'static) -> Action {
    action(move || state.update(|hangar| apply(hangar)))
}

/// An action that changes which session is shown. When that is the running
/// one, it also takes the keyboard.
fn select(
    state: WriteSignal<Hangar>,
    live: &LiveSession,
    apply: impl Fn(&mut Hangar) + 'static,
) -> Action {
    let Some(Ok(live)) = live else {
        return change(state, apply);
    };
    let live = Rc::clone(live);
    action(move || {
        let mut shown = false;
        state.update(|hangar| {
            apply(hangar);
            let tab = hangar.current().map(|workspace| workspace.selected);
            shown = tab.map(|tab| (hangar.selected, tab)) == Some(LIVE);
        });
        if shown {
            live.focus();
        }
    })
}

fn shortcuts(state: WriteSignal<Hangar>, live: &LiveSession) -> Vec<Shortcut<Action>> {
    let command = Modifiers {
        meta: true,
        ..Modifiers::default()
    };
    let command_shift = Modifiers {
        shift: true,
        ..command
    };
    let key = |text: &str| Key::Character(text.to_owned());
    let mut shortcuts = vec![Shortcut::new(
        key("j"),
        command,
        select(state, live, Hangar::select_next_waiting),
    )];
    for digit in 1..=9 {
        shortcuts.push(Shortcut::new(
            key(&digit.to_string()),
            command,
            select(state, live, move |hangar| hangar.select_session(digit - 1)),
        ));
    }
    // Shift changes the character the layout reports, so both forms are listed.
    for (previous, next) in [("[", "]"), ("{", "}")] {
        shortcuts.push(Shortcut::new(
            key(previous),
            command_shift,
            select(state, live, Hangar::previous_workspace),
        ));
        shortcuts.push(Shortcut::new(
            key(next),
            command_shift,
            select(state, live, Hangar::next_workspace),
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

    #[test]
    fn command_digits_select_tabs() {
        let mut ui = runtime(shown_hangar());
        assert!(chord(&mut ui, "2", false));
        assert_eq!(shown(&ui), "shell in ~/a2");
        chord(&mut ui, "9", false);
        assert_eq!(shown(&ui), "shell in ~/a2", "there is no ninth tab");
        assert!(chord(&mut ui, "1", false));
        assert_eq!(shown(&ui), "shell in ~/a1");
    }

    #[test]
    fn command_shift_brackets_step_workspaces() {
        let mut ui = runtime(shown_hangar());
        for (previous, next) in [("[", "]"), ("{", "}")] {
            assert!(chord(&mut ui, previous, true));
            assert_eq!(shown(&ui), "shell in ~/g1");
            assert!(chord(&mut ui, next, true));
            assert_eq!(shown(&ui), "shell in ~/a1");
        }
        assert!(!chord(&mut ui, "]", false), "Shift is part of the chord");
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
}
