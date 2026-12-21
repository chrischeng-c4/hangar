//! The window of the move: the approved screens, and the thread that does the
//! work behind them (docs/rename.md, 5 and 5.0).

use std::path::PathBuf;

use weave_desktop::{Action, WeaveApp};

use crate::move_in::{Around, Env, Mover, Progress, Screen, Step};
use crate::names::Names;
use crate::old_rush::{Import, OldRush};
use crate::view::V;

/// Where the work is, for "Moving your tabs".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Doing {
    Step(Step),
    /// The records of rush, then the background program.
    Service,
    /// Rusterm is opened again, and that one opens the tabs.
    Tabs,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Page {
    Screen(Screen),
    /// The background program of Rusterm did not start.
    NoService,
}

/// A conversation that keeps "Open Hangar" off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Held {
    pub name: String,
    /// The name of its profile and the folder with its sessions, unless it is
    /// the default one.
    pub profile: Option<(String, String)>,
}

/// Whether "Open Hangar" would work now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Back {
    Free,
    Held(Vec<Held>),
    #[default]
    Refused,
}

/// What a page says beside its own values.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Seen {
    pub around: Around,
    pub back: Back,
}

type Steps<'a> = &'a mut dyn FnMut(Progress);

/// What the thread behind the window can do. [`Moving`] does it; a test has
/// answers of its own.
pub(crate) trait Work: Send + 'static {
    fn start(&mut self, steps: Steps) -> Screen;
    fn check(&mut self, steps: Steps) -> Screen;
    fn confirm(&mut self, steps: Steps) -> Screen;
    fn cancel(&mut self) -> Screen;
    fn seen(&mut self, page: &Page) -> Seen;
    /// Rusterm's file is there and step 12 is not done.
    fn service_is_due(&self) -> bool;
    fn service(&mut self) -> Result<(), String>;
    /// Opens Rusterm again. `false` when that failed.
    fn leave(&mut self) -> bool;
    /// Makes the old data ready and opens the old app. `None` when that worked.
    fn open_old(&mut self) -> Option<Page>;
    fn start_without(&mut self) -> Result<(), String>;
}

/// What the move does outside its own folder.
pub struct Outside {
    /// Starts the new rush daemon with the records of the old one.
    pub import: Box<dyn Fn(&OldRush) -> Option<Import> + Send>,
    /// Starts the background program.
    pub start_service: Box<dyn Fn() -> Result<(), String> + Send>,
    pub relaunch: Box<dyn Fn() -> bool + Send>,
    pub open_old: Box<dyn Fn() -> bool + Send>,
}

/// The move of this installation, for its window.
pub struct Moving {
    _outside: Outside,
}

/// The main window that shows the report first.
pub struct Arrival {}

/// How a start goes on.
pub enum Begin {
    /// As always.
    Usual(Option<Arrival>),
    Window(Moving),
    /// Another Rusterm goes on, and this one ends with the code.
    End(i32),
}

/// What a start does before it opens a window. `raise` brings the window of a
/// process to the front, `again` starts this program outside of the old tab.
pub fn begin(
    _env: Option<Env>,
    _outside: Outside,
    _me: u32,
    _raise: &dyn Fn(u32) -> bool,
    _again: &dyn Fn() -> bool,
) -> Begin {
    Begin::End(1)
}

/// The window of the move.
pub fn app(
    wake: impl Fn() + Send + Sync + 'static,
    names: &'static Names,
    moving: Moving,
) -> WeaveApp {
    let _ = (moving, names);
    WeaveApp::new(wake, |_| || crate::view::text("", 12., crate::look::ERROR))
}

pub(crate) fn app_with(
    wake: impl Fn() + Send + Sync + 'static,
    _names: &'static Names,
    _work: impl Work,
) -> WeaveApp {
    WeaveApp::new(wake, |_| || crate::view::text("", 12., crate::look::ERROR))
}

/// What "Your tabs are now in Rusterm" says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Arrived {
    pub tabs: usize,
    pub resumed: usize,
    /// Conversations that still run, and those that nobody can tell.
    pub held: usize,
    pub unknown: Vec<String>,
    pub sign_in_again: bool,
    pub statistics_lost: bool,
    pub unmerged: Option<PathBuf>,
}

pub(crate) fn arrived_view(_names: &Names, _arrived: &Arrived, _show: Action) -> V {
    crate::view::text("", 12., crate::look::ERROR)
}

impl Moving {
    pub fn new(_mover: Mover, _env: Env, outside: Outside) -> Self {
        Self { _outside: outside }
    }
}

pub(crate) fn progress_view(_names: &Names, _doing: Doing, _tabs: usize) -> V {
    crate::view::text("", 12., crate::look::ERROR)
}

impl crate::Hangar {
    /// What became of the tabs of the move, once they were opened.
    pub(crate) fn arrive(&mut self, _report: &crate::move_in::Report, _statistics_lost: bool) {}
}
