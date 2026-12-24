//! The tab picker of `⌘⌥T`. It opens at once with what the window knows, and a
//! thread reads the disk, runs git and asks `rustermd`. The rules are in
//! `docs/window-and-rustermd.md`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use weave_desktop::{action, Action};

use crate::later::off_window;
use crate::sessions::Sessions;
use crate::{
    canonical_or_self, discover, new_session, show, tab_id, Rusterm, Session, SessionId, Shared, Ui,
};

/// What a thread has read of a workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Look {
    /// The folder that was asked about.
    asked: PathBuf,
    discovery: discover::Discovery,
    /// Where the folders of its tabs really are.
    resolved: HashMap<PathBuf, PathBuf>,
    /// The folders of its tabs that are not there.
    missing: HashSet<PathBuf>,
}

fn look(root: &Path, folders: Vec<PathBuf>) -> Look {
    Look {
        asked: root.to_path_buf(),
        discovery: discover::discover_workspace(root),
        missing: folders
            .iter()
            .filter(|folder| !folder.is_dir())
            .cloned()
            .collect(),
        resolved: folders
            .into_iter()
            .map(|folder| {
                let real = canonical_or_self(&folder);
                (folder, real)
            })
            .collect(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The folder of a group, or a folder that is no repository.
    Root,
    Repo,
    Main,
    Worktree,
    /// The folder of an open tab, while nothing else is known.
    Tab,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    /// Names the row for as long as the picker is open, so that the keyboard
    /// stays on it when another one leaves.
    pub number: usize,
    pub path: PathBuf,
    pub label: String,
    pub kind: Kind,
    pub branch: Option<String>,
}

/// State of the `⌘⌥T` Quick Tab Picker dialog while it is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct QuickTabPicker {
    pub workspace_index: usize,
    pub workspace_name: String,
    workspace: u64,
    /// Another one for each time the picker is opened.
    serial: u64,
    pub root: PathBuf,
    /// `None` until the disk was read once.
    pub kind: Option<String>,
    /// New entries come at the end, and those that are gone leave.
    pub rows: Vec<Target>,
    /// The number of the next row.
    next: usize,
    resolved: HashMap<PathBuf, PathBuf>,
    pub new_worktree_name: String,
    pub error: Option<String>,
    /// A worktree is being made.
    making: bool,
}

/// The tabs of a row.
#[derive(Default)]
pub(crate) struct Open {
    pub any: bool,
    pub number: Option<SessionId>,
    /// A saved Claude tab there that starts when it is shown.
    pub not_started: Option<String>,
}

impl QuickTabPicker {
    /// Whether the field for a new worktree is there.
    pub(crate) fn has_field(&self) -> bool {
        self.kind.as_deref().is_none_or(|kind| kind == "repo")
    }

    fn real<'a>(&'a self, folder: &'a Path) -> &'a Path {
        self.resolved.get(folder).map_or(folder, PathBuf::as_path)
    }

    /// The path that the field gives, from what was read.
    pub(crate) fn place(&self, layout: discover::WorktreeLayout) -> Option<PathBuf> {
        let main = self.rows.iter().find(|row| row.kind == Kind::Main);
        let main = main.map_or(&self.root, |row| &row.path);
        discover::worktree_place(main, self.new_worktree_name.trim(), layout)
    }

    /// The tabs of the workspace that are in the folder of the row.
    pub(crate) fn open(&self, rusterm: &Rusterm, ui: &Ui, row: &Target) -> Open {
        let mut open = Open::default();
        let Some(ws) = rusterm.workspaces.get(self.workspace_index) else {
            return open;
        };
        // A folder that is no repository always opens a new tab.
        let plain = self.kind.as_deref() == Some("folder");
        for tab in &ws.sessions {
            let Some(folder) = folder_of(ui, tab) else {
                continue;
            };
            if tab.live.is_none() && !tab.has_conversation() {
                continue;
            }
            let folder = self.real(&folder);
            let there = match row.kind {
                Kind::Root | Kind::Tab => folder == row.path || folder == self.real(&row.path),
                _ => folder.starts_with(&row.path),
            };
            if !there {
                continue;
            }
            open.any = true;
            if plain {
                continue;
            }
            match tab.live {
                Some(number) => open.number = open.number.or(Some(number)),
                None => {
                    open.not_started.get_or_insert_with(|| tab.tab_id.clone());
                }
            }
        }
        open
    }

    fn add(&mut self, mut row: Target) {
        row.number = self.next;
        self.next += 1;
        self.rows.push(row);
    }

    /// Takes what was read. A row that is still there keeps its place among
    /// the others, and one that is gone leaves.
    fn take(&mut self, look: &Look, ui: &Ui) {
        self.resolved.extend(look.resolved.clone());
        let discovery = &look.discovery;
        self.root.clone_from(&discovery.root);
        let found = targets(discovery, &self.workspace_name, ui);
        let mut rows = std::mem::take(&mut self.rows);
        rows.retain(|row| {
            let listed = found.iter().any(|t| t.path == self.real(&row.path));
            // The folder of an open tab need not be in the list.
            listed || (row.kind == Kind::Tab && !look.missing.contains(&row.path))
        });
        self.rows = rows;
        for mut target in found {
            let same = self
                .rows
                .iter()
                .position(|row| self.real(&row.path) == target.path);
            match same {
                Some(at) => {
                    target.number = self.rows[at].number;
                    self.rows[at] = target;
                }
                None => self.add(target),
            }
        }
        self.kind = Some(discovery.kind.clone());
    }
}

pub(crate) fn row_id(row: &Target) -> String {
    format!("quick-tab-row-{}", row.number)
}

/// The rows of what was read, in their usual order.
fn targets(discovery: &discover::Discovery, workspace: &str, ui: &Ui) -> Vec<Target> {
    let target = |path: &Path, label: String, kind, branch: &Option<String>| Target {
        number: 0,
        path: path.to_path_buf(),
        label,
        kind,
        branch: branch.clone(),
    };
    match discovery.kind.as_str() {
        "group" => {
            let label = format!("Root ({workspace})");
            let root = target(&discovery.root, label, Kind::Root, &None);
            let repos = discovery
                .repos
                .iter()
                .map(|repo| target(&repo.path, repo.name.clone(), Kind::Repo, &repo.branch));
            std::iter::once(root).chain(repos).collect()
        }
        "repo" => discovery
            .worktrees
            .iter()
            .map(|wt| {
                let (label, kind) = match wt.is_main {
                    true => (format!("Main checkout ({})", wt.name), Kind::Main),
                    false => (wt.name.clone(), Kind::Worktree),
                };
                target(&wt.path, label, kind, &wt.branch)
            })
            .collect(),
        _ => {
            let label = ui
                .as_ref()
                .map(|sessions| sessions.shown_folder(&discovery.root))
                .unwrap_or_else(|| discovery.root.display().to_string());
            vec![target(&discovery.root, label, Kind::Root, &None)]
        }
    }
}

fn folder_of(ui: &Ui, tab: &Session) -> Option<PathBuf> {
    let live = tab.live.and_then(|id| ui.as_ref()?.live(id));
    live.map(|live| live.folder()).or_else(|| tab.path.clone())
}

/// The folder of the shown workspace, and those of its tabs.
fn what_to_read(rusterm: &Rusterm, ui: &Ui) -> Option<(u64, PathBuf, Vec<PathBuf>)> {
    let ws = rusterm.current()?;
    let root = ws
        .folder
        .clone()
        .or_else(|| ui.as_ref().and_then(|s| s.home()).map(Path::to_path_buf))
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))?;
    let folders = ws
        .sessions
        .iter()
        .filter_map(|tab| folder_of(ui, tab))
        .collect();
    Some((ws.key.number(), root, folders))
}

/// Reads the shown workspace on a thread of its own, keeps what was read, and
/// gives it to the picker when that shows this workspace.
pub(crate) fn read_workspace(shared: Shared, ui: &Ui) {
    let Some(sessions) = ui else {
        return;
    };
    let Some((key, root, folders)) = shared.0.with(|h| what_to_read(h, ui)) else {
        return;
    };
    // The next look reads it, and the log says why.
    let _ = off_window(
        shared,
        sessions,
        move || look(&root, folders),
        move |(state, set_state), sessions, look| {
            let ui = Some(sessions.clone());
            let shows = state.with(|h| {
                let picker = h.quick_tab_picker.as_ref()?;
                (picker.workspace == key).then_some(picker.kind.is_none())
            });
            if let Some(had_field) = shows {
                set_state.update(|h| {
                    if let Some(picker) = &mut h.quick_tab_picker {
                        picker.take(&look, &ui);
                    }
                });
                // The field had the keyboard, and it is gone.
                let (gone, first) = state.with(|h| {
                    let picker = h.quick_tab_picker.as_ref();
                    let gone = picker.is_some_and(|picker| !picker.has_field());
                    (gone, picker.and_then(|p| p.rows.first()).map(row_id))
                });
                if let Some(first) = first.filter(|_| had_field && gone) {
                    sessions.focus_node(&first);
                }
            }
            sessions.looked.borrow_mut().insert(key, look);
        },
    );
}

/// Opens the `⌘⌥T` Quick Tab Picker for the currently selected workspace.
pub(crate) fn open_quick_tab_picker((state, set_state): Shared, ui: &Ui) -> Action {
    static OPENED: AtomicU64 = AtomicU64::new(0);
    let ui = ui.clone();
    action(move || {
        let Some((key, root, folders)) = state.with(|h| what_to_read(h, &ui)) else {
            return;
        };
        let (index, name) = state.with(|h| {
            let name = h.current().map(|ws| ws.name.clone()).unwrap_or_default();
            (h.selected, name)
        });
        let mut picker = QuickTabPicker {
            workspace_index: index,
            workspace_name: name,
            workspace: key,
            serial: OPENED.fetch_add(1, Ordering::Relaxed),
            root: root.clone(),
            kind: None,
            rows: Vec::new(),
            next: 0,
            resolved: HashMap::new(),
            new_worktree_name: String::new(),
            error: None,
            making: false,
        };
        // What was read of another folder of the workspace says nothing.
        let known = ui.as_ref().and_then(|s| {
            let looked = s.looked.borrow();
            looked.get(&key).filter(|look| look.asked == root).cloned()
        });
        match (&known, &ui) {
            (Some(known), _) => picker.take(known, &ui),
            // A window of sample tabs has no thread to read with.
            (None, None) => picker.take(&look(&root, folders), &ui),
            (None, Some(_)) => {
                state.with(|h| {
                    let tabs = h.current().into_iter().flat_map(|ws| &ws.sessions);
                    for tab in tabs.filter(|tab| tab.tty_parent.is_none()) {
                        let Some(path) = folder_of(&ui, tab) else {
                            continue;
                        };
                        if picker.rows.iter().any(|row| row.path == path) {
                            continue;
                        }
                        let label = path.file_name().unwrap_or(path.as_os_str());
                        picker.add(Target {
                            number: 0,
                            label: label.to_string_lossy().into_owned(),
                            kind: Kind::Tab,
                            branch: tab.branch.clone(),
                            path,
                        });
                    }
                });
            }
        }
        set_state.update(|rusterm| {
            rusterm.tab_list = false;
            rusterm.quick_tab_picker = Some(picker);
        });
        read_workspace((state, set_state), &ui);
    })
}

/// Closes the Quick Tab Picker and returns focus to the active terminal. A
/// worktree that is being made is made to the end, and gets no tab.
pub(crate) fn close_quick_tab_picker((_, set_state): Shared, ui: &Ui) {
    let mut shown = None;
    set_state.update(|rusterm| {
        rusterm.quick_tab_picker = None;
        shown = rusterm.shown_live();
    });
    if let Some(sessions) = ui {
        sessions.focus(shown);
    }
}

/// Picks an entry in the Quick Tab Picker: focuses the `existing` tab, by its
/// number or its tab id, if it is still present in that workspace, otherwise
/// opens a new tab in `target`.
pub(crate) fn pick_quick_tab_target(
    (state, set_state): Shared,
    ui: &Ui,
    target: PathBuf,
    (number, tab_id): &(Option<SessionId>, Option<String>),
) {
    let context = state.with(|rusterm| {
        let picker = rusterm.quick_tab_picker.as_ref()?;
        let ws_idx = rusterm.workspace_of(picker.workspace)?;
        let ws = &rusterm.workspaces[ws_idx];
        let existing_tab = ws.sessions.iter().position(|s| match number {
            Some(_) => s.live == *number,
            None => Some(&s.tab_id) == tab_id.as_ref(),
        });
        Some((ws_idx, ws.name.clone(), existing_tab))
    });
    let Some((ws_idx, ws_name, existing_tab)) = context else {
        close_quick_tab_picker((state, set_state), ui);
        return;
    };
    if let Some(tab_idx) = existing_tab {
        show(set_state, ui, |rusterm| {
            rusterm.quick_tab_picker = None;
            rusterm.select_workspace(ws_idx);
            rusterm.select_session(tab_idx);
        });
    } else {
        let session = new_session(
            ui,
            Some(target),
            Some(&ws_name),
            state.with(|h| h.profile.binding()),
        );
        add_tab((state, set_state), ui, ws_idx, session);
    }
}

fn add_tab((_, set_state): Shared, ui: &Ui, ws_idx: usize, session: Session) {
    show(set_state, ui, |rusterm| {
        rusterm.quick_tab_picker = None;
        rusterm.select_workspace(ws_idx);
        rusterm.open_session(session);
    });
}

/// The picker that was opened as `serial`, if it is still open.
fn still_open(rusterm: &Rusterm, serial: u64) -> Option<usize> {
    let picker = rusterm.quick_tab_picker.as_ref()?;
    (picker.serial == serial)
        .then(|| rusterm.workspace_of(picker.workspace))
        .flatten()
}

fn say((_, set_state): Shared, error: String) {
    set_state.update(|rusterm| {
        if let Some(picker) = &mut rusterm.quick_tab_picker {
            picker.error = Some(error);
            picker.making = false;
        }
    });
}

/// Creates a sibling git worktree from the Quick Tab Picker's "New worktree"
/// input and opens a new tab in it. The picker stays open until the shell of
/// the tab runs, so that nothing typed goes into another tab.
pub(crate) fn create_quick_tab_worktree((state, set_state): Shared, ui: &Ui) {
    let info = state.with(|rusterm| {
        let picker = rusterm.quick_tab_picker.as_ref().filter(|p| !p.making)?;
        let ws = &rusterm.workspaces[rusterm.workspace_of(picker.workspace)?];
        Some((
            picker.serial,
            picker.workspace,
            picker.root.clone(),
            picker.new_worktree_name.trim().to_owned(),
            ws.worktree_layout,
        ))
    });
    let Some((serial, key, root, name, layout)) = info else {
        return;
    };
    if name.is_empty() {
        say((state, set_state), "Worktree name must not be empty".into());
        return;
    }
    let folders = state
        .with(|h| what_to_read(h, ui))
        .map(|(_, _, folders)| folders)
        .unwrap_or_default();
    set_state.update(|rusterm| {
        if let Some(picker) = &mut rusterm.quick_tab_picker {
            picker.making = true;
            picker.error = None;
        }
    });
    let make = move || {
        let made = discover::ensure_worktree(&root, &name, None, None, layout);
        made.map(|path| (path, look(&root, folders)))
    };
    let Some(sessions) = ui else {
        match make() {
            Ok((path, _)) => open_in((state, set_state), ui, serial, path),
            Err(error) => say((state, set_state), error),
        }
        return;
    };
    let started = off_window(
        (state, set_state),
        sessions,
        make,
        move |shared, sessions, made| {
            let ui = Some(sessions.clone());
            match made {
                Ok((path, look)) => {
                    sessions.looked.borrow_mut().insert(key, look);
                    open_in(shared, &ui, serial, path);
                }
                Err(error) => {
                    if shared.0.with(|h| still_open(h, serial)).is_some() {
                        say(shared, error);
                    }
                }
            }
        },
    );
    if let Err(error) = started {
        say((state, set_state), error);
    }
}

/// The new tab of the worktree at `path`, unless the picker was closed.
fn open_in((state, set_state): Shared, ui: &Ui, serial: u64, path: PathBuf) {
    let Some(ws_idx) = state.with(|h| still_open(h, serial)) else {
        return;
    };
    let name = state.with(|h| h.workspaces[ws_idx].name.clone());
    let binding = state.with(|h| h.profile.binding());
    let Some(sessions) = ui.as_ref().filter(|sessions| sessions.has_daemon()) else {
        let session = new_session(ui, Some(path), Some(&name), binding);
        add_tab((state, set_state), ui, ws_idx, session);
        return;
    };
    let id = tab_id::new();
    let asker = match sessions.asker(&id, &name, &binding) {
        Ok(Some(asker)) => asker,
        Ok(None) => return,
        Err(error) => return say((state, set_state), error),
    };
    let folder = path.clone();
    let counted = sessions.shell_on_the_way();
    let started = off_window(
        (state, set_state),
        sessions,
        move || asker.ask(Some(&folder), None),
        move |shared, sessions: &std::rc::Rc<Sessions>, shell| {
            drop(counted);
            let ui = Some(sessions.clone());
            let Some(ws_idx) = shared.0.with(|h| still_open(h, serial)) else {
                if let Ok(info) = shell {
                    sessions.close_unused(info.id);
                }
                return;
            };
            match shell {
                Ok(info) => {
                    let mut tab = sessions.attach_spawned(&id, Some(&path), Ok(info));
                    tab.auth_source = binding.auth_source;
                    add_tab(shared, &ui, ws_idx, tab);
                }
                Err(error) => say(shared, error),
            }
        },
    );
    if let Err(error) = started {
        say((state, set_state), error);
    }
}
