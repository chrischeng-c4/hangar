//! hangar: a terminal for running many AI coding agents side by side.
//!
//! The model has two levels. A workspace is a group of sessions that the
//! user names; hangar does not assume it is a project or a repository. A
//! session is one working folder and the program that runs in it.

mod sample;
pub mod terminal;
mod view;

use surface_app::{Application, Key, Modifiers, Shortcut, View};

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    SelectWorkspace(usize),
    SelectSession(usize),
    /// Jump to the next waiting session, in any workspace.
    NextWaiting,
    PreviousWorkspace,
    NextWorkspace,
    Filter(String),
}

pub struct Hangar {
    pub workspaces: Vec<Workspace>,
    pub selected: usize,
    /// Text of the sidebar filter. It hides rows; it does not change `selected`.
    pub filter: String,
}

impl Default for Hangar {
    /// Sample data. hangar does not start real sessions yet.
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

impl Application for Hangar {
    type Message = Message;

    fn title(&self) -> &str {
        "hangar"
    }

    fn update(&mut self, message: Message) {
        match message {
            Message::SelectWorkspace(index) if index < self.workspaces.len() => {
                self.selected = index;
            }
            Message::SelectSession(index) => {
                if let Some(workspace) = self.workspaces.get_mut(self.selected) {
                    if index < workspace.sessions.len() {
                        workspace.selected = index;
                    }
                }
            }
            Message::NextWaiting => {
                if let Some((workspace, session)) = self.next_waiting() {
                    self.selected = workspace;
                    self.workspaces[workspace].selected = session;
                }
            }
            Message::PreviousWorkspace => self.step_workspace(false),
            Message::NextWorkspace => self.step_workspace(true),
            Message::Filter(text) => self.filter = text,
            Message::SelectWorkspace(_) => {}
        }
    }

    fn view(&self) -> View<Message> {
        view::window(self)
    }

    fn shortcuts(&self) -> Vec<Shortcut<Message>> {
        let command = Modifiers {
            meta: true,
            ..Modifiers::default()
        };
        let command_shift = Modifiers {
            shift: true,
            ..command
        };
        let key = |text: &str| Key::Character(text.to_owned());
        let mut shortcuts = vec![Shortcut::new(key("j"), command, Message::NextWaiting)];
        for digit in 1..=9 {
            shortcuts.push(Shortcut::new(
                key(&digit.to_string()),
                command,
                Message::SelectSession(digit - 1),
            ));
        }
        // Shift changes the character the layout reports, so both forms are listed.
        for (previous, next) in [("[", "]"), ("{", "}")] {
            shortcuts.push(Shortcut::new(
                key(previous),
                command_shift,
                Message::PreviousWorkspace,
            ));
            shortcuts.push(Shortcut::new(
                key(next),
                command_shift,
                Message::NextWorkspace,
            ));
        }
        shortcuts
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use surface_app::Runtime;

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
        app.update(Message::SelectWorkspace(9));
        app.update(Message::SelectSession(9));
        assert_eq!((app.selected, app.workspaces[0].selected), (0, 0));
    }

    #[test]
    fn each_workspace_remembers_its_tab() {
        let mut app = hangar();
        app.update(Message::SelectSession(1));
        app.update(Message::SelectWorkspace(2));
        app.update(Message::SelectWorkspace(0));
        assert_eq!(app.workspaces[0].selected, 1);
    }

    #[test]
    fn next_waiting_crosses_workspaces_and_wraps() {
        let mut app = hangar();
        let at = |app: &Hangar| (app.selected, app.workspaces[app.selected].selected);
        app.update(Message::NextWaiting);
        assert_eq!(at(&app), (0, 1));
        app.update(Message::NextWaiting);
        assert_eq!(at(&app), (2, 1));
        app.update(Message::NextWaiting);
        assert_eq!(at(&app), (0, 1));
    }

    #[test]
    fn next_waiting_does_nothing_when_no_session_waits() {
        let mut app = Hangar::new(vec![Workspace::new("only", vec![session(Status::Done)])]);
        app.update(Message::NextWaiting);
        assert_eq!(app.selected, 0);
        Hangar::new(Vec::new()).update(Message::NextWaiting);
    }

    #[test]
    fn workspace_steps_wrap_in_both_directions() {
        let mut app = hangar();
        app.update(Message::PreviousWorkspace);
        assert_eq!(app.selected, 2);
        app.update(Message::NextWorkspace);
        assert_eq!(app.selected, 0);
    }

    #[test]
    fn filter_hides_rows_without_changing_indexes() {
        let mut app = hangar();
        app.update(Message::Filter(" GAM ".into()));
        assert_eq!(app.visible(), vec![2]);
        app.update(Message::Filter(String::new()));
        assert_eq!(app.visible(), vec![0, 1, 2]);
    }

    #[test]
    fn counts_add_up_across_workspaces() {
        let app = hangar();
        assert_eq!(app.count(Status::Waiting), 2);
        assert_eq!(app.count(Status::Running), 1);
        assert_eq!(app.count(Status::Done), 1);
    }

    #[test]
    fn view_builds_a_runtime() {
        assert!(Runtime::new(Hangar::default()).is_ok());
        assert!(Runtime::new(Hangar::new(Vec::new())).is_ok());
    }
}
