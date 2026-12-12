//! The sessions of the window that run a program, by ID.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use surface::CellGridFit;
use surface_app::Queue;
use surface_platform::Clipboard;
use weave_desktop::{Action, Sender};

use crate::live::{Live, SessionId};
use crate::{folder, Launch, Program, Session, Status};

/// The window closes. All programs are told to end before any is waited for,
/// so that ones that ignore SIGHUP cost half a second together, not each.
impl Drop for Sessions {
    fn drop(&mut self) {
        let live = self.all_live();
        for live in &live {
            live.end();
        }
        for live in &live {
            live.wait_for_end();
        }
    }
}

/// What is behind a tab.
#[derive(Clone)]
pub(crate) enum Tab {
    Running {
        live: Rc<Live>,
        /// The shell that runs because rush was not found.
        fallback: Option<PathBuf>,
    },
    /// Why the shell did not start.
    Failed(Rc<str>),
}

pub(crate) struct Sessions {
    tabs: RefCell<BTreeMap<SessionId, Tab>>,
    next: Cell<SessionId>,
    launch: Box<dyn Fn() -> Result<Launch, String>>,
    clipboard: Clipboard,
    /// The home folder, with its links resolved.
    home: Option<PathBuf>,
    woken: Sender<SessionId>,
    queue: RefCell<Option<Queue<Action>>>,
}

impl Sessions {
    pub fn new(
        launch: impl Fn() -> Result<Launch, String> + 'static,
        clipboard: Clipboard,
        woken: Sender<SessionId>,
    ) -> Self {
        Self {
            tabs: RefCell::default(),
            next: Cell::new(0),
            launch: Box::new(launch),
            clipboard,
            home: std::env::var_os("HOME")
                .map(|home| std::fs::canonicalize(&home).unwrap_or_else(|_| home.into())),
            woken,
            queue: RefCell::new(None),
        }
    }

    /// Starts a shell and returns the tab that shows it.
    pub fn open(&self) -> Session {
        let id = self.next.get();
        self.next.set(id + 1);
        let tab = match self.start(id) {
            Ok(tab) => tab,
            Err(error) => Tab::Failed(error.into()),
        };
        let status = match tab {
            Tab::Running { .. } => Status::Running,
            Tab::Failed(_) => Status::Idle,
        };
        let folder = match &tab {
            Tab::Running { live, .. } => self.shown_folder(&live.folder()),
            Tab::Failed(_) => "~".to_owned(),
        };
        self.tabs.borrow_mut().insert(id, tab);
        let mut session = Session::new(&folder, None, Program::Shell, status);
        session.live = Some(id);
        session
    }

    /// A folder as a tab writes it, with `~` for the home folder.
    pub fn shown_folder(&self, path: &Path) -> String {
        folder::shown(path, self.home.as_deref())
    }

    fn start(&self, id: SessionId) -> Result<Tab, String> {
        let launch = (self.launch)()?;
        let fallback = launch.fallback.then(|| launch.options.program.clone());
        let woken = self.woken.clone();
        let live = Live::start(id, launch.options, self.clipboard.clone(), move |id| {
            woken.send(id);
        })?;
        if let Some(queue) = &*self.queue.borrow() {
            live.attach(queue.clone());
        }
        Ok(Tab::Running { live, fallback })
    }

    pub fn tab(&self, id: SessionId) -> Option<Tab> {
        self.tabs.borrow().get(&id).cloned()
    }

    pub fn live(&self, id: SessionId) -> Option<Rc<Live>> {
        match self.tab(id)? {
            Tab::Running { live, .. } => Some(live),
            Tab::Failed(_) => None,
        }
    }

    fn all_live(&self) -> Vec<Rc<Live>> {
        self.tabs
            .borrow()
            .values()
            .filter_map(|tab| match tab {
                Tab::Running { live, .. } => Some(Rc::clone(live)),
                Tab::Failed(_) => None,
            })
            .collect()
    }

    pub fn attach(&self, queue: Queue<Action>) {
        for live in self.all_live() {
            live.attach(queue.clone());
        }
        *self.queue.borrow_mut() = Some(queue);
    }

    /// Gives the keyboard to the terminal of `id`, if it has one.
    pub fn focus(&self, id: Option<SessionId>) {
        if let Some(live) = id.and_then(|id| self.live(id)) {
            live.focus();
        }
    }

    /// Says which session the window shows.
    pub fn show(&self, visible: Option<SessionId>) {
        let shown = visible.and_then(|id| self.live(id));
        for live in self.all_live() {
            live.set_visible(shown.as_ref().is_some_and(|shown| Rc::ptr_eq(shown, &live)));
        }
    }

    /// The fit of a grid. Returns true when the view must be built again.
    pub fn fit(&self, node: &str, fit: CellGridFit) -> bool {
        self.all_live()
            .iter()
            .find(|live| live.grid_id() == node)
            .is_some_and(|live| live.fit(fit))
    }

    /// Ends the program of `id` and forgets the session.
    pub fn close(&self, id: SessionId) {
        let tab = self.tabs.borrow_mut().remove(&id);
        if let Some(Tab::Running { live, .. }) = tab {
            live.end();
        }
    }
}
