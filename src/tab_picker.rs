//! The tab picker (`⌘⌥T`): the folders of a workspace to open a tab in. It
//! opens with what the window knows, and a thread looks at the disk
//! (`docs/window-and-rustermd.md`, "The tab picker").

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use weave_desktop::{action, Action};

use crate::discover::{self, Discovery};
use crate::live::SessionId;
use crate::names::CLI;
use crate::sessions::Sessions;
use crate::{new_session, open_paths, show, tabs_in};
use crate::{OpenPath, Rusterm, Shared, Ui, WorkspaceId};

/// The tabs of a workspace that run or resume when they are shown, and their
/// folders.
type Open = Vec<OpenPath>;
/// A tab: its number, or the id of a saved Claude tab that has not started.
type TabKey = Result<SessionId, String>;

/// What the folder of a workspace is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The disk has not answered yet.
    Unknown,
    Repo,
    Group,
    Folder,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    /// Names the entry as long as the picker is open, so the focus stays on
    /// it when others come or go.
    pub(crate) number: usize,
    pub(crate) label: String,
    pub(crate) icon: Icon,
    pub(crate) branch: Option<String>,
    pub(crate) open: bool,
    pub(crate) path: PathBuf,
    /// The tab that is shown instead of a new one.
    pub(crate) existing: Option<TabKey>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Icon {
    Root,
    Folder,
    Worktree,
}

/// State of the picker while it is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct QuickTabPicker {
    /// Another one for each opening.
    opening: u64,
    pub(crate) workspace: WorkspaceId,
    pub(crate) workspace_name: String,
    /// The folder of the workspace as it is written there.
    root: PathBuf,
    pub(crate) kind: Kind,
    pub(crate) rows: Vec<Row>,
    next_row: usize,
    /// The main checkout of a repository.
    pub(crate) main: Option<PathBuf>,
    pub(crate) new_worktree_name: String,
    pub(crate) error: Option<String>,
    /// git makes a worktree, and a tab opens after that.
    making: bool,
}

/// What the window knows of the folders of its workspaces.
#[derive(Default)]
pub(crate) struct Folders(HashMap<PathBuf, Known>);

#[derive(Default)]
struct Known {
    found: Option<Discovery>,
    looking: bool,
    /// Somebody wants a newer answer than the one that is on its way.
    again: bool,
}

struct Found {
    workspace: WorkspaceId,
    root: PathBuf,
    discovery: Discovery,
    /// With the paths as the disk has them.
    open: Open,
}

/// Reads the disk.
fn scan(workspace: WorkspaceId, root: PathBuf, open: Open) -> Found {
    let real = |(id, path): (_, PathBuf)| (id, crate::canonical_or_self(&path));
    let open: Open = open.into_iter().map(real).collect();
    let mut discovery = discover::discover_workspace(&root);
    crate::enrich_discovery(&mut discovery, &open, crate::canonical_or_self);
    Found {
        workspace,
        root,
        discovery,
        open,
    }
}

/// Asks a thread for the folder. One at a time looks at a folder, so a disk
/// that does not answer holds one thread and not one for each opening.
fn look(sessions: &Sessions, workspace: WorkspaceId, root: PathBuf, open: Open) {
    let Some(steps) = sessions.steps() else {
        return;
    };
    let mut folders = sessions.folders.borrow_mut();
    let known = folders.0.entry(root.clone()).or_default();
    if known.looking {
        known.again = true;
        return;
    }
    let looks = std::thread::Builder::new()
        .name("tab picker".into())
        .spawn(move || {
            let found = scan(workspace, root, open);
            steps.send(Box::new(move |shared, sessions| {
                arrived(shared, sessions, found);
            }));
        });
    known.looking = looks.is_ok();
}

/// Looks at the folder of the workspace that is shown, the first time.
pub(crate) fn look_once(rusterm: &Rusterm, sessions: &Sessions) {
    if sessions.steps().is_none() {
        return;
    }
    let Some((workspace, _, root, open)) = context(rusterm, Some(sessions)) else {
        return;
    };
    if !sessions.folders.borrow().0.contains_key(&root) {
        look(sessions, workspace, root, open);
    }
}

fn arrived((state, set_state): Shared, sessions: &Rc<Sessions>, found: Found) {
    let again = {
        let mut folders = sessions.folders.borrow_mut();
        let known = folders.0.entry(found.root.clone()).or_default();
        known.found = Some(found.discovery.clone());
        known.looking = false;
        std::mem::take(&mut known.again)
    };
    let picker = state.with(|h| {
        let picker = h.quick_tab_picker.as_ref()?;
        (picker.root == found.root).then_some(picker.workspace)
    });
    let Some(workspace) = picker else {
        return;
    };
    let root = found.root.clone();
    // Two workspaces can have one folder, and each has its own tabs.
    if workspace == found.workspace {
        set_state.update(|h| {
            if let Some(picker) = &mut h.quick_tab_picker {
                picker.take(&found);
            }
        });
    }
    if again {
        let open = state.with(|h| {
            let ws = h.workspaces.iter().find(|ws| ws.id == workspace);
            ws.map(|ws| open_paths(ws, Some(sessions)))
        });
        look(sessions, workspace, root, open.unwrap_or_default());
    }
}

fn context(
    rusterm: &Rusterm,
    sessions: Option<&Sessions>,
) -> Option<(WorkspaceId, String, PathBuf, Open)> {
    let ws = rusterm.current()?;
    let home = || sessions.and_then(Sessions::home).map(Path::to_path_buf);
    let root = ws
        .folder
        .clone()
        .or_else(home)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))?;
    Some((ws.id, ws.name.clone(), root, open_paths(ws, sessions)))
}

impl QuickTabPicker {
    /// With what the window knows, without a look at the disk.
    fn new(
        workspace: WorkspaceId,
        workspace_name: String,
        root: PathBuf,
        known: Option<Discovery>,
        open: Open,
    ) -> Self {
        static OPENING: AtomicU64 = AtomicU64::new(0);
        let mut picker = Self {
            opening: OPENING.fetch_add(1, Ordering::Relaxed),
            workspace,
            workspace_name,
            root: root.clone(),
            kind: Kind::Unknown,
            rows: Vec::new(),
            next_row: 0,
            main: None,
            new_worktree_name: String::new(),
            error: None,
            making: false,
        };
        match known {
            Some(mut discovery) => {
                crate::enrich_discovery(&mut discovery, &open, Path::to_path_buf);
                picker.take(&Found {
                    workspace,
                    root,
                    discovery,
                    open,
                });
            }
            None => picker.put(folders_of_tabs(&root, &open)),
        }
        picker
    }

    fn take(&mut self, found: &Found) {
        let discovery = &found.discovery;
        self.kind = match discovery.kind.as_str() {
            "repo" => Kind::Repo,
            "group" => Kind::Group,
            _ => Kind::Folder,
        };
        let main = discovery.worktrees.iter().find(|tree| tree.is_main);
        self.main = main.map(|tree| tree.path.clone());
        // The disk may have another path for the same folder.
        for row in &mut self.rows {
            if row.path == self.root {
                row.path.clone_from(&discovery.root);
            }
        }
        let rows = entries(self.kind, discovery, &found.open, &self.workspace_name);
        self.put(rows);
    }

    /// An entry that was there keeps its place, and new ones come after it.
    fn put(&mut self, mut fresh: Vec<Row>) {
        let mut rows = Vec::with_capacity(fresh.len());
        for old in self.rows.drain(..) {
            if let Some(at) = fresh.iter().position(|row| row.path == old.path) {
                let number = old.number;
                rows.push(Row {
                    number,
                    ..fresh.remove(at)
                });
            }
        }
        for row in fresh {
            let number = self.next_row;
            self.next_row += 1;
            rows.push(Row { number, ..row });
        }
        self.rows = rows;
    }
}

/// `tabs`: the numbers and the ids of the tabs there. One that runs comes first.
fn entry(label: String, icon: Icon, path: &Path, tabs: (&[SessionId], &[String])) -> Row {
    let running = tabs.0.first().map(|number| Ok(*number));
    let existing = running.or_else(|| tabs.1.first().map(|id| Err(id.clone())));
    Row {
        number: 0,
        label,
        icon,
        branch: None,
        open: existing.is_some(),
        path: path.to_owned(),
        existing,
    }
}

/// The folder of the workspace and those of its tabs.
fn folders_of_tabs(root: &Path, open: &Open) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for path in std::iter::once(root).chain(open.iter().map(|(_, path)| &**path)) {
        if rows.iter().all(|row| row.path != path) {
            let label = path.file_name().unwrap_or(path.as_os_str());
            let label = label.to_string_lossy().into_owned();
            let (live, ids) = tabs_in(open, |of| of == path);
            rows.push(entry(label, Icon::Folder, path, (&live, &ids)));
        }
    }
    rows
}

fn entries(kind: Kind, discovery: &Discovery, open: &Open, workspace: &str) -> Vec<Row> {
    let root = &discovery.root;
    let (live, ids) = tabs_in(open, |path| path == root);
    let in_root = (&live[..], &ids[..]);
    match kind {
        Kind::Repo => {
            let trees = discovery.worktrees.iter();
            trees
                .map(|tree| {
                    let (label, icon) = match tree.is_main {
                        true => (format!("Main checkout ({})", tree.name), Icon::Folder),
                        false => (tree.name.clone(), Icon::Worktree),
                    };
                    let tabs = (&tree.open_session_ids[..], &tree.not_started_tab_ids[..]);
                    let row = entry(label, icon, &tree.path, tabs);
                    let branch = tree.branch.clone();
                    Row { branch, ..row }
                })
                .collect()
        }
        Kind::Group => {
            let first = entry(format!("Root ({workspace})"), Icon::Root, root, in_root);
            let repos = discovery.repos.iter().map(|repo| {
                let tabs = (&repo.open_session_ids[..], &repo.not_started_tab_ids[..]);
                let row = entry(repo.name.clone(), Icon::Folder, &repo.path, tabs);
                let branch = repo.branch.clone();
                Row { branch, ..row }
            });
            std::iter::once(first).chain(repos).collect()
        }
        // The only entry opens a new tab also when there is one.
        Kind::Folder | Kind::Unknown => vec![Row {
            existing: None,
            ..entry(root.display().to_string(), Icon::Folder, root, in_root)
        }],
    }
}

/// Opens the picker for the workspace that is shown.
pub(crate) fn open((state, set_state): Shared, ui: &Ui) -> Action {
    let ui = ui.clone();
    action(move || {
        let sessions = ui.as_deref();
        let Some((workspace, name, root, open)) = state.with(|h| context(h, sessions)) else {
            return;
        };
        let known = sessions.and_then(|sessions| {
            let folders = sessions.folders.borrow();
            folders.0.get(&root)?.found.clone()
        });
        let mut picker = QuickTabPicker::new(workspace, name, root.clone(), known, open.clone());
        match sessions.filter(|sessions| sessions.steps().is_some()) {
            Some(sessions) => look(sessions, workspace, root, open),
            // No window that a thread could answer to.
            None => picker.take(&scan(workspace, root, open)),
        }
        set_state.update(|rusterm| {
            rusterm.tab_list = false;
            rusterm.quick_tab_picker = Some(picker);
        });
    })
}

/// Closes the picker without a tab. git goes on with a worktree.
pub(crate) fn close((_, set_state): Shared, ui: &Ui) {
    let mut shown = None;
    set_state.update(|rusterm| {
        rusterm.quick_tab_picker = None;
        shown = rusterm.shown_live();
    });
    if let Some(sessions) = ui {
        sessions.focus(shown);
    }
}

/// Shows the tab `existing`, or opens one in `target`, in the workspace of
/// the picker.
pub(crate) fn pick(shared: Shared, ui: &Ui, target: PathBuf, existing: Option<&TabKey>) {
    let (state, set_state) = shared;
    let context = state.with(|rusterm| {
        let picker = rusterm.quick_tab_picker.as_ref()?;
        let mut all = rusterm.workspaces.iter();
        let place = all.position(|ws| ws.id == picker.workspace)?;
        let ws = &rusterm.workspaces[place];
        let is_it = |tab: &crate::Session| match existing {
            Some(Ok(number)) => tab.live == Some(*number),
            Some(Err(id)) => tab.tab_id == *id,
            None => false,
        };
        let tab = ws.sessions.iter().position(is_it);
        Some((place, ws.name.clone(), tab))
    });
    let Some((place, name, tab)) = context else {
        return close(shared, ui);
    };
    if let Some(tab) = tab {
        return show(set_state, ui, |rusterm| {
            rusterm.quick_tab_picker = None;
            rusterm.select_workspace(place);
            rusterm.select_session(tab);
        });
    }
    let binding = state.with(|h| h.profile.binding());
    let session = new_session(ui, Some(target), Some(&name), binding);
    show(set_state, ui, |rusterm| {
        rusterm.quick_tab_picker = None;
        rusterm.select_workspace(place);
        rusterm.open_session(session);
    });
}

fn say(shared: Shared, error: String) {
    shared.1.update(|rusterm| {
        if let Some(picker) = &mut rusterm.quick_tab_picker {
            picker.error = Some(error);
        }
    });
}

/// Makes the worktree that is named in the field, and then opens a tab in it.
pub(crate) fn create_worktree(shared: Shared, ui: &Ui) {
    let (state, set_state) = shared;
    let asked = state.with(|rusterm| {
        let picker = rusterm.quick_tab_picker.as_ref()?;
        let mut all = rusterm.workspaces.iter();
        let ws = all.find(|ws| ws.id == picker.workspace)?;
        let name = picker.new_worktree_name.trim().to_owned();
        let asked = (picker.opening, picker.root.clone(), name);
        (!picker.making).then_some((asked, ws.worktree_layout))
    });
    let Some(((opening, root, name), layout)) = asked else {
        return;
    };
    if name.is_empty() {
        return say(shared, "Worktree name must not be empty".to_owned());
    }
    let make = move || discover::ensure_worktree(&root, &name, None, None, layout);
    let Some(steps) = ui.as_ref().and_then(|sessions| sessions.steps()) else {
        return made(shared, ui, opening, make());
    };
    let begun = std::thread::Builder::new()
        .name("worktree".into())
        .spawn(move || {
            let result = make();
            steps.send(Box::new(move |shared, sessions| {
                made(shared, &Some(Rc::clone(sessions)), opening, result);
            }));
        });
    match begun {
        Err(error) => say(shared, format!("cannot start a thread: {error}")),
        Ok(_) => set_state.update(|rusterm| {
            if let Some(picker) = &mut rusterm.quick_tab_picker {
                picker.making = true;
            }
        }),
    }
}

/// Only for the picker that asked for it: the user has left another one.
fn made(shared: Shared, ui: &Ui, opening: u64, result: Result<PathBuf, String>) {
    let asked = |h: &Rusterm| {
        let picker = h.quick_tab_picker.as_ref();
        picker.is_some_and(|picker| picker.opening == opening)
    };
    if !shared.0.with(asked) {
        if let Err(error) = result {
            eprintln!("{CLI}: a worktree was not made: {error}");
        }
        return;
    }
    shared.1.update(|rusterm| {
        if let Some(picker) = &mut rusterm.quick_tab_picker {
            picker.making = false;
        }
    });
    match result {
        Ok(path) => pick(shared, ui, path, None),
        Err(error) => say(shared, error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(workspace: WorkspaceId, kind: &str, trees: &[&str]) -> Found {
        let tree = |name: &&str| discover::WorktreeEntry {
            name: (*name).to_owned(),
            path: Path::new("/real").join(name),
            branch: None,
            is_main: *name == "main",
            open_session_ids: Vec::new(),
            not_started_tab_ids: Vec::new(),
        };
        Found {
            workspace,
            root: "/link/main".into(),
            discovery: Discovery {
                kind: kind.to_owned(),
                root: "/real/main".into(),
                worktrees: trees.iter().map(tree).collect(),
                repos: Vec::new(),
            },
            open: vec![(Ok(7), "/real/main".into())],
        }
    }

    fn rows(picker: &QuickTabPicker) -> Vec<(usize, &str)> {
        let rows = picker.rows.iter();
        rows.map(|row| (row.number, row.path.to_str().unwrap()))
            .collect()
    }

    #[test]
    fn an_entry_keeps_its_number_and_a_number_is_used_once() {
        let id = WorkspaceId::next();
        let saved = "saved".to_owned();
        let open = vec![
            (Ok(7), "/link/main".into()),
            (Err(saved.clone()), "/real/b".into()),
        ];
        let root = PathBuf::from("/link/main");
        let mut picker = QuickTabPicker::new(id, "w".into(), root, None, open);
        assert_eq!(picker.kind, Kind::Unknown);
        assert_eq!(rows(&picker), [(0, "/link/main"), (1, "/real/b")]);
        assert_eq!(picker.rows[0].existing, Some(Ok(7)));
        // A saved Claude tab that has not started is a tab there too.
        assert_eq!(picker.rows[1].existing, Some(Err(saved)));

        // The disk has another path for the same folder.
        picker.take(&found(id, "repo", &["main", "a", "b"]));
        let all = [(0, "/real/main"), (1, "/real/b"), (2, "/real/a")];
        assert_eq!(rows(&picker), all);
        assert_eq!(picker.main.as_deref(), Some(Path::new("/real/main")));

        // One that is gone leaves no number to a new one.
        picker.take(&found(id, "repo", &["main", "c", "a"]));
        let all = [(0, "/real/main"), (2, "/real/a"), (3, "/real/c")];
        assert_eq!(rows(&picker), all);
    }

    #[test]
    fn a_folder_without_a_repository_has_one_entry_for_a_new_tab() {
        let id = WorkspaceId::next();
        let root = PathBuf::from("/link/main");
        let mut picker = QuickTabPicker::new(id, "w".into(), root, None, Vec::new());
        picker.take(&found(id, "folder", &[]));
        assert_eq!(picker.kind, Kind::Folder);
        assert_eq!(rows(&picker), [(0, "/real/main")]);
        let only = &picker.rows[0];
        assert_eq!((only.open, &only.existing), (true, &None));
    }
}
