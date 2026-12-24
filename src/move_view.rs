//! The window of the move: the approved screens, and the thread that does the
//! work behind them (docs/rename.md, 5 and 5.0).

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::OnceLock;
use std::time::Duration;

use surface::{Align, Color, Insets, Length, Node, Role, Style, TextSpan};
use surface_app::{CursorStyle, ModalDismissal, Queue, View};
use surface_material::{IconSize, MaterialSymbol, Theme, VectorIcon};
use weave_desktop::{action, Action, WeaveApp};
use weave_reactive::{signal, ReadSignal, WriteSignal};

use crate::look::*;
use crate::move_in::{
    is_in_use, unmerged_note, After, Around, Confirmation, Conversation, Env, Mover, OpenError,
    Progress, Refusal, Report, Screen, Step, Window,
};
use crate::names::{Names, CLI, OLD};
use crate::old_install::runs_in_old_tab;
use crate::old_rush::{Import, OldRush};
use crate::sessions::Sessions;
use crate::view::{group, inline, medium, pad, spacer, text, type_style, V};

/// How often a screen that waits for something outside looks again.
const AGAIN: Duration = Duration::from_secs(1);
const WIDTH: f32 = 600.;
/// The choice of the old app that keeps its tabs.
const KEEP_TABS: &str = "“僅關閉視窗（保留 Sessions）”";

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
    /// "Start without them" did not work. No tab was moved or stopped.
    NotOpened(String),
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
    /// The tabs that the move stops or stopped.
    fn stops(&self) -> usize;
    /// Rusterm's file is there and step 12 is not done.
    fn service_is_due(&self) -> bool;
    fn service(&mut self) -> Result<(), String>;
    /// Opens Rusterm again. `false` when that failed.
    fn leave(&mut self) -> bool;
    /// Makes the old data ready and opens the old app. `None` when that worked.
    fn open_old(&mut self) -> Option<Page>;
    fn start_without(&mut self) -> Result<(), String>;
}

/// Starts the new rush daemon with the records of the old one.
type Importer = Box<dyn Fn(&OldRush) -> Option<Import> + Send>;

/// What the move does outside its own folder.
pub struct Outside {
    /// Starts the new rush daemon with the records of the old one.
    pub import: Importer,
    /// Starts the background program.
    pub start_service: Box<dyn Fn() -> Result<(), String> + Send>,
    pub relaunch: Box<dyn Fn() -> bool + Send>,
    pub open_old: Box<dyn Fn() -> bool + Send>,
}

/// The move of this installation, for its window.
pub struct Moving {
    /// `None` only while another start of Rusterm may need the lock.
    mover: Option<Mover>,
    env: Env,
    outside: Outside,
}

impl Moving {
    pub fn new(mover: Mover, env: Env, outside: Outside) -> Self {
        Self {
            mover: Some(mover),
            env,
            outside,
        }
    }

    /// The lock is given up only to a new start, and taken again when that
    /// one did not come.
    fn mover(&mut self) -> Result<&mut Mover, String> {
        if self.mover.is_none() {
            let opened = Mover::open(self.env.clone());
            self.mover = Some(opened.map_err(|why| crate::cli::open_refusal(&why))?);
        }
        self.mover.as_mut().ok_or_else(String::new)
    }

    fn with(&mut self, work: impl FnOnce(&mut Mover) -> Screen) -> Screen {
        let old_file = self.env.old.file.clone();
        let mover = match self.mover() {
            Ok(mover) => mover,
            Err(reason) => return Screen::FailedAfter { reason },
        };
        match work(mover) {
            // The old file has its other name still, so the old app is no way
            // on, as that screen says it is. `move.json` alone does not tell:
            // on a full disk the file can be back and "idle" not written.
            Screen::FailedBefore { reason } if mover.under_way() && !old_file.exists() => {
                Screen::FailedAfter { reason }
            }
            screen => screen,
        }
    }
}

fn back_of(mover: &Mover) -> Back {
    match mover.way_back() {
        Ok(()) => Back::Free,
        Err(Refusal::Conversations { held }) => {
            Back::Held(held.iter().map(|one| held_by(mover, one)).collect())
        }
        Err(_) => Back::Refused,
    }
}

fn held_by(mover: &Mover, one: &Conversation) -> Held {
    let profile = (one.profile != crate::profiles::DEFAULT).then(|| {
        (
            mover
                .profile_name(&one.profile)
                .unwrap_or_else(|| one.profile.clone()),
            format!("~/.{}/profiles/{}/claude", OLD.cli, one.profile),
        )
    });
    Held {
        name: one.name.clone(),
        profile,
    }
}

impl Work for Moving {
    fn start(&mut self, steps: Steps) -> Screen {
        self.with(|mover| mover.start(&mut |at| steps(at)))
    }
    fn check(&mut self, steps: Steps) -> Screen {
        self.with(|mover| mover.check(&mut |at| steps(at)))
    }
    fn confirm(&mut self, steps: Steps) -> Screen {
        self.with(|mover| mover.confirm(&mut |at| steps(at)))
    }
    fn cancel(&mut self) -> Screen {
        self.with(Mover::cancel)
    }
    fn seen(&mut self, page: &Page) -> Seen {
        let Ok(mover) = self.mover() else {
            return Seen::default();
        };
        Seen {
            around: mover.around(),
            // Asking for each conversation takes time, so only where it counts.
            back: if offers_old(page) {
                back_of(mover)
            } else {
                Back::Refused
            },
        }
    }
    fn stops(&self) -> usize {
        self.mover.as_ref().map_or(0, Mover::moving)
    }
    fn service_is_due(&self) -> bool {
        let after = self.mover.as_ref().and_then(Mover::after);
        matches!(after, Some(After::Service | After::Tabs))
    }
    fn service(&mut self) -> Result<(), String> {
        let written = |error: std::io::Error| error.to_string();
        // The old records first: the new background program starts a daemon
        // of its own with its first tab, and that one would begin at zero.
        if let Some(old) = self.mover()?.pending_import() {
            let taken = (self.outside.import)(&old) == Some(Import::Ok);
            let mover = self.mover()?;
            if taken {
                mover.note_import().map_err(written)?;
            } else {
                mover.note_lost_import().map_err(written)?;
            }
        }
        (self.outside.start_service)()?;
        self.mover()?.set_after(Some(After::Tabs)).map_err(written)
    }
    fn leave(&mut self) -> bool {
        self.mover = None;
        (self.outside.relaunch)()
    }
    fn open_old(&mut self) -> Option<Page> {
        let failed = |reason: String| Some(Page::Screen(Screen::FailedAfter { reason }));
        let back = match self.mover() {
            Ok(mover) => mover.move_back(),
            Err(reason) => return failed(reason),
        };
        match back {
            Ok(_) if (self.outside.open_old)() => None,
            // The old data is ready, so the first screen is the true one.
            Ok(_) => Some(Page::Screen(self.start(&mut |_| {}))),
            Err(why) => failed(crate::cli::refusal(&why)),
        }
    }
    fn start_without(&mut self) -> Result<(), String> {
        self.mover()?.start_without().map_err(|e| e.to_string())
    }
}

/// The main window that shows the report first.
pub struct Arrival {
    mover: Mover,
}

/// How a start goes on.
pub enum Begin {
    /// As always.
    Usual(Option<Box<Arrival>>),
    Window(Box<Moving>),
    /// Another Rusterm goes on, and this one ends with the code.
    End(i32),
}

/// What a start does before it opens a window. `raise` brings the window of a
/// process to the front, `again` starts this program outside of the old tab.
pub fn begin(
    env: Option<Env>,
    outside: Outside,
    me: u32,
    raise: &dyn Fn(u32) -> bool,
    again: &dyn Fn() -> bool,
) -> Begin {
    let Some(env) = env else {
        return Begin::Usual(None);
    };
    if runs_in_old_tab(&env.old, env.machine.as_ref(), me) {
        return Begin::End(i32::from(!again()));
    }
    let mover = match Mover::open(env.clone()) {
        Ok(mover) => mover,
        Err(OpenError::Busy { pid }) => return Begin::End(i32::from(!pid.is_some_and(raise))),
        // A move that ended long ago keeps nobody from their tabs.
        Err(OpenError::Failed(why)) if is_in_use(&env) => {
            eprintln!("{CLI}: cannot open the lock of the move: {why}");
            return Begin::Usual(None);
        }
        // An empty Rusterm would write a file of its own, and the tabs would
        // never be offered again. The window tries again and says why.
        Err(OpenError::Failed(_)) => {
            return Begin::Window(Box::new(Moving {
                mover: None,
                env,
                outside,
            }))
        }
    };
    if mover.needs_window() {
        return Begin::Window(Box::new(Moving::new(mover, env, outside)));
    }
    Begin::Usual(mover.after().map(|_| Box::new(Arrival { mover })))
}

/// The start of this installation, before its window opens.
pub fn at_start() -> Begin {
    // The old names look at nothing, also not at the home folder.
    if crate::names::CURRENT == OLD {
        return Begin::Usual(None);
    }
    let env = match Env::of_this_installation() {
        Ok(env) => env,
        // Without a home folder there is no place for a window's file either.
        Err(why) => {
            eprintln!("{CLI}: cannot look for an old installation: {why}");
            return Begin::End(1);
        }
    };
    begin(
        env,
        Outside::of_this_mac(),
        std::process::id(),
        &bring_to_front,
        &start_outside,
    )
}

impl Outside {
    fn of_this_mac() -> Self {
        Self {
            import: Box::new(|old| {
                let dirs = crate::rush_bridge::default_dirs()?;
                let shell = crate::shell_launch().ok()?.options.program;
                if !crate::rush_bridge::is_rush_program(&shell) {
                    return None;
                }
                crate::old_rush::start_importing(&dirs.daemon, &shell, old)
            }),
            start_service: Box::new(|| {
                let socket = crate::daemon::default_pty_socket_path();
                crate::daemon_client::DaemonClient::connect_or_spawn(socket)
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            }),
            relaunch: Box::new(crate::daemon_upgrade::relaunch),
            open_old: Box::new(|| {
                let id = if crate::instance_name() == crate::names::CLI_PREVIEW {
                    format!("{}.preview", OLD.bundle_id)
                } else {
                    OLD.bundle_id.to_owned()
                };
                std::process::Command::new("/usr/bin/open")
                    .args(["-b", &id])
                    .status()
                    .is_ok_and(|status| status.success())
            }),
        }
    }
}

/// `false` when the process has no window: a command holds the lock.
fn bring_to_front(pid: u32) -> bool {
    use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
    let raised = i32::try_from(pid)
        .ok()
        .and_then(NSRunningApplication::runningApplicationWithProcessIdentifier)
        .is_some_and(|app| app.activateWithOptions(NSApplicationActivationOptions::empty()));
    if !raised {
        eprintln!("{CLI}: {}", crate::cli::RUNS);
    }
    raised
}

/// Starts this program again so that it is not below the old one (4.4).
fn start_outside() -> bool {
    let exe = std::env::current_exe().unwrap_or_default();
    // A bare program would end with the tab. Its new process still would be
    // below this one when it looks, and start another.
    if crate::daemon_upgrade::bundle_of(&exe).is_none() {
        eprintln!(
            "{CLI}: this tab belongs to {}, and the move ends it. Start {CLI} outside of it.",
            OLD.app
        );
        return false;
    }
    crate::daemon_upgrade::relaunch()
}

// ----- the main window after the move ----------------------------------------

thread_local! {
    /// The move whose report this window has to show.
    static ARRIVAL: RefCell<Option<Mover>> = const { RefCell::new(None) };
}

/// The next main window of this thread shows the report.
pub(crate) fn expect(arrival: Option<Box<Arrival>>) {
    ARRIVAL.set(arrival.map(|arrival| arrival.mover));
}

/// When the old tabs ended, once: the tabs of a later start were used since.
pub(crate) fn take_ended() -> Option<std::time::SystemTime> {
    ARRIVAL.with_borrow_mut(|mover| {
        let mover = mover.as_mut()?;
        let first = mover.after() == Some(After::Tabs);
        // Written before a tab opens. Without it the watch of the guard decides.
        mover.set_after(Some(After::Report)).ok()?;
        first.then(|| mover.ended()).flatten()
    })
}

/// Gives the window its report, once its tabs are open.
pub(crate) fn arrive(rusterm: &mut crate::Rusterm, sessions: &Sessions) {
    ARRIVAL.with_borrow(|mover| {
        if let Some(mover) = mover {
            let (report, statistics_lost) = mover.report();
            rusterm.arrive(&report, statistics_lost, sessions);
        }
    });
}

/// "Show my tabs": the move is over, and its lock is released.
pub(crate) fn report_was_seen() {
    if let Some(mut mover) = ARRIVAL.take() {
        if let Err(error) = mover.set_after(None) {
            eprintln!("{CLI}: the report of the move will be shown again: {error}");
        }
    }
}

impl crate::Rusterm {
    /// What became of the tabs of the move so far.
    pub(crate) fn arrive(&mut self, report: &Report, statistics_lost: bool, sessions: &Sessions) {
        let mut arrived = Arrived {
            sign_in_again: report.sign_in_again,
            statistics_lost,
            unmerged: report.unmerged.clone(),
            ..Arrived::default()
        };
        self.count_arrived(&mut arrived, sessions);
        self.show_report(Some(arrived));
    }

    /// Shows the report instead of the tabs, or the tabs again.
    pub(crate) fn show_report(&mut self, report: Option<Arrived>) {
        self.arrived = report;
        self.strip_is_gone();
    }

    /// The report, when the tabs have done something since: they start while
    /// it is shown.
    pub(crate) fn newer_report(&self, sessions: &Sessions) -> Option<Arrived> {
        let old = self.arrived.as_ref()?;
        let mut now = Arrived {
            sign_in_again: old.sign_in_again,
            statistics_lost: old.statistics_lost,
            unmerged: old.unmerged.clone(),
            ..Arrived::default()
        };
        self.count_arrived(&mut now, sessions);
        (now != *old).then_some(now)
    }

    fn count_arrived(&self, arrived: &mut Arrived, sessions: &Sessions) {
        use crate::resume_guard::Why;
        for tab in self
            .profiles
            .iter()
            .flat_map(|desk| &desk.workspaces)
            .flat_map(|workspace| &workspace.sessions)
        {
            arrived.tabs += 1;
            match self.not_resumed(&tab.tab_id) {
                Some((_, Why::Held)) => arrived.held += 1,
                Some((_, Why::Unknown)) => arrived.unknown.push(tab.display_name().to_owned()),
                None => {
                    let checked = tab.starting.is_none_or(|start| start.checked);
                    // A shell that failed has a number too.
                    let runs = tab.live.is_some_and(|id| sessions.live(id).is_some());
                    arrived.resumed +=
                        usize::from(runs && checked && tab.claude_session_id.is_some());
                }
            }
        }
    }
}

// ----- the thread behind the window --------------------------------------------

/// What the window asks for. Each has the number of the press.
enum Ask {
    Start,
    /// "Stop all and move…". Without running tabs nothing is confirmed.
    Check {
        without_tabs: bool,
    },
    Confirm,
    Cancel,
    OpenOld,
    StartWithout,
}

enum Told {
    At(u64, Doing, usize),
    Now(u64, Page, Seen),
    /// Another program goes on. The window closes.
    Leave,
}

/// Does what the window asks for, until the window is gone.
fn run(mut work: impl Work, asks: &Receiver<(u64, Ask)>, tell: &dyn Fn(Told)) {
    let mut shown: Option<(u64, Page, Seen)> = None;
    loop {
        let waits = shown
            .as_ref()
            .is_some_and(|(_, page, seen)| waits(page, seen));
        let asked = if waits {
            match asks.recv_timeout(AGAIN) {
                Ok(asked) => Some(asked),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else {
            match asks.recv() {
                Ok(asked) => Some(asked),
                Err(_) => return,
            }
        };
        let (seq, page) = match (asked, &shown) {
            (Some((seq, ask)), _) => match answer(&mut work, seq, ask, tell) {
                Some(page) => (seq, page),
                None => return tell(Told::Leave),
            },
            // The old window is waited for. A move that was confirmed can go on
            // to its end now. Everything else is only looked at.
            (None, Some((seq, Page::Screen(screen), _))) if window_is_open(screen) => {
                let seq = *seq;
                let told = std::cell::Cell::new(false);
                let steps = |what| {
                    if matches!(&what, Told::At(_, doing, _) if from_the_stop_on(*doing)) {
                        told.set(true);
                        tell(what);
                    }
                };
                let page = answer(&mut work, seq, Ask::Start, &steps);
                if told.get() {
                    // The steps took the place of the page.
                    shown = None;
                }
                match page {
                    Some(page) => (seq, page),
                    None => return tell(Told::Leave),
                }
            }
            (None, Some((seq, page, _))) => (*seq, page.clone()),
            (None, None) => continue,
        };
        let seen = work.seen(&page);
        let now = (seq, page, seen);
        if shown.as_ref() != Some(&now) {
            tell(Told::Now(now.0, now.1.clone(), now.2.clone()));
            shown = Some(now);
        }
    }
}

/// `None` when another program goes on.
fn answer(work: &mut impl Work, seq: u64, ask: Ask, tell: &dyn Fn(Told)) -> Option<Page> {
    // A move that goes on after an interruption knows its tabs already.
    let mut count = work.stops();
    let at = |doing, count| tell(Told::At(seq, doing, count));
    let screen = match ask {
        Ask::Start => work.start(&mut |now| at(Doing::Step(now.step), count)),
        Ask::Check { without_tabs } => match work.check(&mut |_| {}) {
            Screen::Confirm(asked) if without_tabs && asked.tabs == 0 => {
                count = 0;
                work.confirm(&mut |now| at(Doing::Step(now.step), 0))
            }
            screen => screen,
        },
        Ask::Confirm => work.confirm(&mut |now| at(Doing::Step(now.step), count)),
        Ask::Cancel => work.cancel(),
        Ask::OpenOld => match work.open_old()? {
            Page::Screen(screen) => screen,
            page => return Some(page),
        },
        Ask::StartWithout => {
            return match work.start_without() {
                Ok(()) => (!work.leave()).then(|| Page::NotOpened(NOT_AGAIN.into())),
                Err(reason) => Some(Page::NotOpened(reason)),
            }
        }
    };
    let screen = match screen {
        // They ended by themselves: there is nothing to stop, and the first
        // screen says so.
        Screen::Confirm(asked) if asked.tabs == 0 => work.cancel(),
        screen => screen,
    };
    // Neither of the two is ever a page: another program goes on.
    let moved = matches!(screen, Screen::Moved(_));
    if !moved && screen != Screen::Normal {
        return Some(Page::Screen(screen));
    }
    if moved || work.service_is_due() {
        at(Doing::Service, count);
        if let Err(why) = work.service() {
            eprintln!("{CLI}: the background program did not start: {why}");
            return Some(Page::NoService);
        }
        at(Doing::Tabs, count);
    }
    leave(work)
}

fn leave(work: &mut impl Work) -> Option<Page> {
    (!work.leave()).then(|| {
        Page::Screen(Screen::FailedAfter {
            reason: NOT_AGAIN.into(),
        })
    })
}

const NOT_AGAIN: &str = "it could not be opened again";

fn window_is_open(screen: &Screen) -> bool {
    matches!(
        screen,
        Screen::Found {
            window: Window::Open | Window::OpenRunsTabs,
            ..
        } | Screen::FoundNoTabs { window_open: true }
    )
}

fn offers_old(page: &Page) -> bool {
    matches!(
        page,
        Page::NoService | Page::Screen(Screen::FailedAfter { .. } | Screen::OwnFileAppeared)
    )
}

/// Whether something outside turns a button of this page on.
fn waits(page: &Page, seen: &Seen) -> bool {
    match page {
        Page::Screen(screen) if window_is_open(screen) => true,
        page => offers_old(page) && seen.back != Back::Free,
    }
}

// ----- the window -------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq)]
enum Now {
    /// The first look is not done.
    #[default]
    Nothing,
    Doing(Doing, usize),
    Page(Page, Seen),
}

#[derive(Clone, Debug, Default)]
struct Shown {
    now: Now,
    /// "Stop all and move…" was pressed, and the answer is not there.
    checking: bool,
    /// The number of the last press. An answer to an earlier one is late.
    seq: u64,
}

type Shared = (ReadSignal<Shown>, WriteSignal<Shown>);
type Close = Rc<RefCell<Option<Box<dyn Fn()>>>>;

/// The window of the move.
pub fn app(
    wake: impl Fn() + Send + Sync + 'static,
    names: &'static Names,
    moving: Moving,
) -> WeaveApp {
    app_with(wake, names, moving)
}

pub(crate) fn app_with(
    wake: impl Fn() + Send + Sync + 'static,
    names: &'static Names,
    work: impl Work,
) -> WeaveApp {
    WeaveApp::new(wake, move |cx| {
        cx.title(names.app);
        let close: Close = Rc::default();
        let attached = Rc::clone(&close);
        cx.attach_queue(move |queue: Queue<Action>| {
            *attached.borrow_mut() = Some(Box::new(move || queue.close()));
        });
        let size = Rc::new(std::cell::Cell::new((1280., 800.)));
        let sized = Rc::clone(&size);
        cx.viewport_changed(move |width, height| sized.replace((width, height)) != (width, height));
        let state: Shared = signal(Shown::default());
        let (told, results) = cx.channel::<Told>();
        let (asks, asked) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            run(work, &asked, &|what| {
                told.send(what);
            });
        });
        let _ = asks.send((0, Ask::Start));
        let closing = Rc::clone(&close);
        cx.receive(results, move |told| match told {
            Told::Leave => {
                if let Some(close) = &*closing.borrow() {
                    close();
                }
            }
            Told::At(seq, doing, tabs) => state.1.update(|s| {
                if s.seq == seq && shows(doing) {
                    s.now = Now::Doing(doing, tabs);
                }
            }),
            Told::Now(seq, page, seen) => state.1.update(|s| {
                if s.seq == seq {
                    s.now = Now::Page(page, seen);
                    s.checking = false;
                }
            }),
        });
        let press = Press {
            state,
            asks,
            close: action(move || {
                if let Some(close) = &*close.borrow() {
                    close();
                }
            }),
        };
        move || view(names, &state.0.get(), size.get(), &press)
    })
}

/// The steps that the user sees. The others are looks that take a moment.
fn shows(doing: Doing) -> bool {
    match doing {
        Doing::Step(step) => rank(step) > 0,
        Doing::Service | Doing::Tabs => true,
    }
}

/// A look that nobody pressed for shows these only: before them it may end
/// where it began, each second.
fn from_the_stop_on(doing: Doing) -> bool {
    match doing {
        Doing::Step(step) => rank(step) >= rank(Step::StopSend),
        Doing::Service | Doing::Tabs => true,
    }
}

/// The place of a step in the move. The steps before the confirmation and
/// those of the way back have none.
fn rank(step: Step) -> usize {
    match step {
        Step::CopyProfiles => 1,
        Step::SetAside => 2,
        Step::LastCheck => 3,
        Step::StopSend => 4,
        Step::StopWait => 5,
        Step::StopRush => 6,
        Step::Commit => 7,
        Step::Idle
        | Step::CopyFile
        | Step::Check
        | Step::Confirm
        | Step::Restore
        | Step::Done
        | Step::MoveBack
        | Step::MoveIn => 0,
    }
}

/// What the buttons do.
struct Press {
    state: Shared,
    asks: Sender<(u64, Ask)>,
    close: Action,
}

impl Press {
    fn ask(
        &self,
        ask: impl Fn() -> Ask + 'static,
        change: impl Fn(&mut Shown) + 'static,
    ) -> Action {
        let (state, asks) = (self.state, self.asks.clone());
        action(move || {
            let seq = state.0.with(|s| s.seq) + 1;
            state.1.update(|s| {
                s.seq = seq;
                change(s);
            });
            let _ = asks.send((seq, ask()));
        })
    }
}

fn view(names: &Names, shown: &Shown, size: (f32, f32), press: &Press) -> V {
    let (page, seen) = match &shown.now {
        Now::Nothing => return frame(names, size, Vec::new(), None),
        Now::Doing(doing, tabs) => return progress(names, *doing, *tabs, size),
        Now::Page(page, seen) => (page, seen),
    };
    let around = &seen.around;
    let (body, dialog) = match page {
        Page::Screen(Screen::Found { tabs, window }) => (
            found(names, *tabs, *window, press),
            shown.checking.then(|| {
                let asked = Confirmation {
                    tabs: *tabs,
                    resumable: around.resumable,
                    others: around.others,
                    ..Confirmation::default()
                };
                dialog(names, &asked, true, size, press)
            }),
        ),
        Page::Screen(Screen::Confirm(asked)) => (
            found(names, asked.tabs, Window::Closed, press),
            Some(dialog(names, asked, false, size, press)),
        ),
        Page::Screen(Screen::FoundNoTabs { window_open }) => (
            found_no_tabs(names, *window_open, shown.checking, press),
            None,
        ),
        Page::Screen(screen) => (stopped(names, screen, seen, press), None),
        Page::NoService => (no_service(names, seen, press), None),
        Page::NotOpened(reason) => (not_opened(names, reason, seen, press), None),
    };
    frame(names, size, body, dialog)
}

/// A part that scrolls when the window is too small for it.
fn scrolls(id: &str, max_height: f32, gap: f32, style: Style, children: Vec<V>) -> V {
    View::new(Node::new(Role::Group, "").id(id).styled(Style {
        max_height: Length::Px(max_height.max(0.)),
        ..style.clip(true)
    }))
    .children([group("", Style::column().gap(gap), children)])
    .vertical_touch_scroll()
    .accessibility_scroll_pages()
}

/// The window with the body in its middle.
fn frame(names: &Names, size: (f32, f32), body: Vec<V>, over: impl IntoIterator<Item = V>) -> V {
    let width = (size.0 - 48.).clamp(280., WIDTH);
    // The padding has the place of the focus ring.
    let style = Style::column().width(Length::Px(width + 8.)).padding(4.);
    let body = scrolls("move-body", size.1 - 24., 18., style, body);
    View::new(
        Node::new(Role::Window, names.app).id("window").styled(
            Style::column()
                .background(SURFACE)
                .align(Align::Center)
                .justify(Align::Center),
        ),
    )
    .children(std::iter::once(body).chain(over))
}

fn tabs(count: usize) -> String {
    match count {
        1 => "1 tab".to_owned(),
        n => format!("{n} tabs"),
    }
}

fn conversations(count: usize) -> String {
    match count {
        1 => "1 Claude conversation".to_owned(),
        n => format!("{n} Claude conversations"),
    }
}

fn icon(id: &str, artwork: &VectorIcon, size: IconSize, color: Color) -> V {
    static THEME: OnceLock<Theme> = OnceLock::new();
    THEME
        .get_or_init(Theme::dark)
        .decorative_icon_with_color(id, artwork, size, color)
}

fn heading(artwork: &VectorIcon, words: &str) -> [V; 2] {
    [
        group(
            "",
            Style::row().height(Length::Px(56.)),
            [group(
                "",
                Style::row()
                    .width(Length::Px(56.))
                    .height(Length::Px(56.))
                    .radius(20.)
                    .align(Align::Center)
                    .justify(Align::Center)
                    .background(SECONDARY_CONTAINER),
                [icon(
                    "move-icon",
                    artwork,
                    IconSize::Dp24,
                    ON_SECONDARY_CONTAINER,
                )],
            )],
        ),
        medium(words, 22., ON_SURFACE),
    ]
}

fn explanation(words: &str) -> V {
    text(words, 14., ON_SURFACE_VARIANT)
}

fn small(words: &str) -> V {
    text(words, 12., ON_SURFACE_VARIANT)
}

/// A line with a dot. Its first sentence is `strong`.
fn line(dot: Color, strong: &str, words: &str) -> V {
    let between = if strong.is_empty() || words.is_empty() {
        ""
    } else {
        " "
    };
    let rest = format!("{between}{words}");
    let whole = format!("{strong}{rest}");
    let spans = [TextSpan::new(strong).medium(), TextSpan::new(rest)];
    let spans = spans.into_iter().filter(|span| !span.text.is_empty());
    group(
        "",
        Style::row().gap(10.),
        [
            group(
                "",
                Style::column().width(Length::Px(8.)),
                [
                    crate::view::gap(5.),
                    group(
                        "",
                        Style::default()
                            .width(Length::Px(8.))
                            .height(Length::Px(8.))
                            .radius(4.)
                            .background(dot),
                        [],
                    ),
                ],
            ),
            View::new(
                Node::new(Role::Text, whole)
                    .shrink_to_fit_width()
                    .text_spans(spans)
                    .styled(type_style(13., ON_SURFACE, UI_FONT_FAMILY).grow(1.)),
            ),
        ],
    )
}

fn lines(lines: impl IntoIterator<Item = V>) -> V {
    card(Length::Auto, lines)
}

fn card(width: Length, lines: impl IntoIterator<Item = V>) -> V {
    group(
        "",
        Style {
            max_width: Length::Percent(1.),
            ..Style::column()
                .gap(8.)
                .padding(16.)
                .radius(16.)
                .background(SURFACE_LOWEST)
                .align_self(Align::Start)
                .width(width)
        },
        lines,
    )
}

/// A button. Without `press` it is off.
fn button(id: &str, label: &str, (fill, ink): (Color, Color), press: Option<Action>) -> V {
    let style = Style::row()
        .height(Length::Px(36.))
        .radius(18.)
        .align(Align::Center);
    let node = Node::new(Role::Button, label).id(id);
    let words = |ink| [pad(18.), medium(label, 12., ink), pad(18.)];
    match press {
        Some(press) => {
            View::new(node.styled(style.background(fill).foreground(ink).state_layer(ink)))
                .children(words(ink))
                .cursor(CursorStyle::Pointer)
                .on_press(press)
        }
        None => View::new(node.disabled(true).styled(style.background(SURFACE_HIGH)))
            .children(words(ON_SURFACE_VARIANT)),
    }
}

const QUIET: (Color, Color) = (SECONDARY_CONTAINER, ON_SECONDARY_CONTAINER);
const MAIN: (Color, Color) = (PRIMARY, SURFACE_LOWEST);
const DANGER: (Color, Color) = (ERROR, SURFACE_LOWEST);

fn close_button(press: &Press) -> V {
    button(
        "move-close",
        "Close window",
        QUIET,
        Some(press.close.clone()),
    )
}

/// "9 tabs are still running. …"
fn still_running(count: usize) -> V {
    let (are, them) = if count == 1 {
        ("is", "it")
    } else {
        ("are", "them")
    };
    line(
        DONE,
        &format!("{} {are} still running.", tabs(count)),
        &format!("Closing this window does not stop {them}."),
    )
}

/// The last lines of the first screens.
fn afterwards(names: &Names) -> [V; 2] {
    [
        small(&format!(
            "Afterwards {} reopens your tabs. A tab with a saved Claude session ID runs \
             claude --resume. All other tabs reopen as plain shells in the same folder.",
            names.app
        )),
        small(&format!("{} and its data stay on this Mac.", OLD.app)),
    ]
}

fn found(names: &Names, count: usize, window: Window, press: &Press) -> Vec<V> {
    let (new, old) = (names.app, OLD.app);
    let open = format!("{old} is still open.");
    let mut said = Vec::new();
    // The tabs of a window that runs them itself end with it.
    if window != Window::OpenRunsTabs {
        let what = if count == 1 {
            "your tab".to_owned()
        } else {
            format!("all {}", tabs(count))
        };
        said.push(still_running(count));
        said.push(line(
            WAITING,
            "",
            &format!("Moving stops {what}. Running commands and agent turns end."),
        ));
    }
    match window {
        Window::Closed => {}
        Window::Open => said.push(line(
            WAITING,
            &open,
            &format!("Quit it and choose {KEEP_TABS}. Your tabs keep running."),
        )),
        Window::OpenRunsTabs => said.push(line(
            WAITING,
            &open,
            "Quit it first. Its tabs end when it closes.",
        )),
    }
    let stop = (window == Window::Closed).then(|| {
        press.ask(
            || Ask::Check {
                without_tabs: false,
            },
            |s| s.checking = true,
        )
    });
    let mut body = Vec::from(heading(
        folder_move(),
        &format!("{new} found your {old} tabs"),
    ));
    body.extend([
        explanation(&format!(
            "{old} is now called {new}. Your tabs still run in the old version. {new} can \
             copy your workspaces and settings, and open the same tabs here."
        )),
        lines(said),
        inline(
            10.,
            [
                close_button(press),
                button("move-stop", "Stop all and move…", MAIN, stop),
            ],
        ),
    ]);
    body.extend(afterwards(names));
    body
}

fn found_no_tabs(names: &Names, window_open: bool, checking: bool, press: &Press) -> Vec<V> {
    let (new, old) = (names.app, OLD.app);
    let mut said = vec![line(
        DONE,
        &format!("No tabs are running in {old}."),
        "Nothing has to stop.",
    )];
    if window_open {
        said.push(line(
            WAITING,
            &format!("{old} is still open."),
            "Quit it first.",
        ));
    }
    let go = (!window_open && !checking)
        .then(|| press.ask(|| Ask::Check { without_tabs: true }, |s| s.checking = true));
    let mut body = Vec::from(heading(
        folder_move(),
        &format!("{new} found your {old} workspaces"),
    ));
    body.extend([
        explanation(&format!(
            "{old} is now called {new}. {new} can copy your workspaces and settings, and open \
             the same tabs here."
        )),
        lines(said),
        inline(
            10.,
            [
                close_button(press),
                button("move-stop", &format!("Move to {new}"), MAIN, go),
            ],
        ),
    ]);
    body.extend(afterwards(names));
    body
}

fn dialog(
    names: &Names,
    asked: &Confirmation,
    checking: bool,
    size: (f32, f32),
    press: &Press,
) -> V {
    let new = names.app;
    let (title, all) = if asked.tabs == 1 {
        (
            format!("Stop 1 tab and move to {new}?"),
            "Your tab stops now.".to_owned(),
        )
    } else {
        (
            format!("Stop all {} and move to {new}?", tabs(asked.tabs)),
            format!("All {} stop now.", tabs(asked.tabs)),
        )
    };
    let grey = |words: &str| text(words, 13., ON_SURFACE_VARIANT);
    let amber = |words: &str| medium(words, 13., WAITING);
    let mut said = vec![
        medium(&title, 19., ON_SURFACE),
        text(
            &format!("{all} Unsaved work in running programs is lost. This cannot be undone."),
            13.,
            ON_SURFACE,
        ),
        grey(&match asked.resumable {
            1 => "1 tab has a saved Claude session ID and resumes its conversation.".to_owned(),
            n => format!("{n} tabs have a saved Claude session ID and resume their conversation."),
        }),
    ];
    match asked.others {
        0 => {}
        1 => said.push(grey("1 tab has none and reopens as a plain shell.")),
        n => said.push(grey(&format!(
            "{n} tabs have none and reopen as plain shells."
        ))),
    }
    if checking {
        said.push(medium(
            "Checking Claude conversations…",
            13.,
            ON_SURFACE_VARIANT,
        ));
    }
    if asked.changed {
        said.push(amber(
            "Something changed since the last check. Nothing was stopped.",
        ));
    }
    if asked.unchecked.is_some() {
        said.push(amber(&format!(
            "{new} could not check the Claude conversations. Some may not be resumed \
             automatically."
        )));
    }
    let doubt: Vec<&str> = asked
        .no_id
        .iter()
        .chain(&asked.unsure)
        .map(String::as_str)
        .collect();
    if !doubt.is_empty() {
        said.push(amber(&format!(
            "{} may not be resumed automatically: {}.",
            conversations(doubt.len()),
            doubt.join(", ")
        )));
    }
    match asked.background.len() {
        0 => {}
        1 => said.push(amber(&format!(
            "1 Claude conversation runs in the background. {new} does not open it a second time."
        ))),
        n => said.push(amber(&format!(
            "{} run in the background. {new} does not open them a second time.",
            conversations(n)
        ))),
    }
    let cancel = || press.ask(|| Ask::Cancel, |s| s.checking = false);
    let go = (!checking).then(|| {
        let tabs = asked.tabs;
        press.ask(
            || Ask::Confirm,
            move |s| s.now = Now::Doing(Doing::Step(Step::CopyProfiles), tabs),
        )
    });
    let buttons = inline(
        8.,
        [
            spacer(),
            button("move-dialog-cancel", "Cancel", QUIET, Some(cancel())),
            button(
                "move-dialog-confirm",
                &format!("Stop {} and move", tabs(asked.tabs)),
                DANGER,
                go,
            ),
        ],
    );
    let width = (size.0 - 24.).clamp(280., 480.);
    let top = ((size.1 - 290.) / 2.).max(12.);
    // The buttons stay visible: the texts above them scroll.
    let height = size.1 - top - 12. - 2. * 22. - 10. - 36.;
    let said = scrolls("move-dialog-body", height, 10., Style::column(), said);
    let panel = View::new(
        Node::new(Role::Dialog, title).id("move-dialog").styled(
            Style::column()
                .padding(22.)
                .gap(10.)
                .width(Length::Px(width))
                .radius(22.)
                .background(DIALOG)
                .absolute(Insets {
                    left: Length::Px((size.0 - width) / 2.),
                    top: Length::Px(top),
                    right: Length::Auto,
                    bottom: Length::Auto,
                }),
        ),
    )
    .children([said, buttons]);
    let backdrop = Node::new(Role::Group, "").id("move-backdrop").styled(
        Style::default()
            .background(Color(0, 0, 0, 152))
            .absolute(Insets::all(0.)),
    );
    panel
        .modal_with_backdrop(backdrop, cancel())
        .modal_dismissal(ModalDismissal::Escape)
        .modal_initial_focus("move-dialog-cancel")
}

#[cfg(test)]
pub(crate) fn progress_view(names: &Names, doing: Doing, tabs: usize, size: (f32, f32)) -> V {
    progress(names, doing, tabs, size)
}

fn progress(names: &Names, doing: Doing, count: usize, size: (f32, f32)) -> V {
    // One item is under way at each step.
    let under_way = match doing {
        Doing::Step(step) => match rank(step) {
            0..=3 => 0,
            4 | 5 => 2,
            _ => 3,
        },
        Doing::Service => 3,
        Doing::Tabs => 4,
    };
    // The conversations are saved before the confirmation.
    let done = |at: usize| at < under_way || at == 1;
    let stop = match under_way {
        2 => format!("Stopping {}… This can take up to 30 seconds.", tabs(count)),
        0 | 1 => format!("Stop {}", tabs(count)),
        _ => format!("{} stopped", tabs(count)),
    };
    let items = [
        "Workspaces and settings copied".to_owned(),
        "Claude conversations saved".to_owned(),
        stop,
        format!("Start the service that runs your tabs ({})", names.daemon),
        "Open your tabs again".to_owned(),
    ];
    let item = |at: usize, words: &str| {
        let (artwork, color) = if done(at) {
            (MaterialSymbol::CheckCircle.icon(), DONE)
        } else if at == under_way {
            (open_ring(), PRIMARY)
        } else {
            (ring(), OUTLINE)
        };
        let (ink, weight) = if at == under_way {
            (ON_SURFACE, 500)
        } else if done(at) {
            (ON_SURFACE, 400)
        } else {
            (ON_SURFACE_VARIANT, 400)
        };
        let words = View::new(
            Node::new(Role::Text, words)
                .text(words)
                .shrink_to_fit_width()
                .styled(type_style(13., ink, UI_FONT_FAMILY).font_weight(weight)),
        );
        let id = format!("move-item-{at}");
        inline(10., [icon(&id, artwork, IconSize::Dp20, color), words])
    };
    let shown = items
        .iter()
        .enumerate()
        .filter(|(at, _)| *at != 2 || count > 0)
        .map(|(at, words)| item(at, words));
    let mut body = Vec::from(heading(
        folder_move(),
        &format!("Moving your tabs to {}", names.app),
    ));
    body.extend([
        explanation(&format!(
            "Keep this window open, and do not open {} until this is finished.",
            OLD.app
        )),
        // As wide at each step, although the texts change.
        card(Length::Px(560.), shown),
        small(&format!("If this window closes, open {} again.", names.app)),
    ]);
    frame(names, size, body, None)
}

const KEPT: &str = "Your workspaces, settings and saved Claude conversations are still there.";

/// The number of tabs that run in the old app, when there are any.
fn running(seen: &Seen) -> Option<usize> {
    seen.around.running.filter(|count| *count > 0)
}

fn again(label: &str, press: &Press, ask: fn() -> Ask) -> V {
    button("move-again", label, MAIN, Some(press.ask(ask, |_| {})))
}

/// The screens of a move that did not go on.
fn stopped(names: &Names, screen: &Screen, seen: &Seen, press: &Press) -> Vec<V> {
    match screen {
        Screen::FailedBefore { reason } => failed_before(names, reason, seen, press),
        Screen::CannotReach => cannot_reach(names, seen, press),
        Screen::FileMissing => no_file(names, true, seen, press),
        Screen::FileUnreadable => no_file(names, false, seen, press),
        Screen::StillStopping => still_stopping(names, press),
        Screen::HangarOpened { tabs } => hangar_opened(names, *tabs, press),
        Screen::OwnFileAppeared => own_file_appeared(names, seen, press),
        Screen::FailedAfter { reason } => {
            let new = names.app;
            let why = if seen.around.running == Some(0) {
                let reason = reason.trim_end_matches('.');
                format!("Your tabs were stopped, but {new} did not open them yet: {reason}.")
            } else {
                not_yet(new, reason)
            };
            not_finished(&why, seen, press)
        }
        // The other screens are drawn elsewhere, or never stay.
        Screen::Normal
        | Screen::Moved(_)
        | Screen::Found { .. }
        | Screen::FoundNoTabs { .. }
        | Screen::Confirm(_) => Vec::new(),
    }
}

/// Says nothing about a stop.
fn not_yet(new: &str, reason: &str) -> String {
    let reason = reason.trim_end_matches('.');
    format!("{new} did not open your tabs yet: {reason}.")
}

fn not_opened(names: &Names, reason: &str, seen: &Seen, press: &Press) -> Vec<V> {
    let mut body = error_heading("The move did not finish");
    body.push(explanation(&not_yet(names.app, reason)));
    body.extend(running(seen).map(|count| lines([still_running(count)])));
    body.push(inline(
        10.,
        [
            close_button(press),
            again("Try again", press, || Ask::Start),
        ],
    ));
    body
}

fn error_heading(words: &str) -> Vec<V> {
    Vec::from(heading(MaterialSymbol::Error.icon(), words))
}

fn failed_before(names: &Names, reason: &str, seen: &Seen, press: &Press) -> Vec<V> {
    let old = OLD.app;
    let left = match running(seen) {
        Some(1) => format!("Your tab is still running in {old}."),
        Some(n) => format!("Your {} are still running in {old}.", tabs(n)),
        None => String::new(),
    };
    let mut body = error_heading("Your tabs were not moved");
    body.extend([
        explanation(&format!(
            "{} could not copy your workspaces and settings: {}.",
            names.app,
            reason.trim_end_matches('.')
        )),
        lines([line(DONE, "Nothing was stopped.", &left)]),
        inline(
            10.,
            [
                close_button(press),
                again("Try again", press, || Ask::Start),
            ],
        ),
        small(&format!(
            "To go on working now, open {old}. Your workspaces and settings there have not \
             changed."
        )),
    ]);
    body
}

fn cannot_reach(names: &Names, seen: &Seen, press: &Press) -> Vec<V> {
    let daemon = OLD.daemon;
    let mut body = Vec::from(heading(
        sync_problem(),
        &format!("{} cannot reach {daemon}", names.app),
    ));
    body.extend([
        explanation(&format!(
            "The service that runs your tabs ({daemon}) is there but does not answer."
        )),
        explanation("Nothing was started or stopped. Your tabs may still be running."),
    ]);
    if let Some(seconds) = seen.around.unanswered {
        body.push(text(
            &format!("{daemon} did not answer within {seconds} seconds."),
            13.,
            ERROR,
        ));
    }
    body.push(inline(
        10.,
        [
            close_button(press),
            again("Try again", press, || Ask::Start),
        ],
    ));
    body
}

fn no_file(names: &Names, missing: bool, seen: &Seen, press: &Press) -> Vec<V> {
    let (new, old) = (names.app, OLD.app);
    let mut body = error_heading(&format!("{new} cannot read your {old} workspaces"));
    body.push(explanation(&if missing {
        "The file with your workspaces and settings is missing.".to_owned()
    } else {
        format!("The file with your workspaces and settings is damaged. {new} did not change it.")
    }));
    body.extend(running(seen).map(|count| lines([still_running(count)])));
    body.push(inline(
        10.,
        [
            close_button(press),
            button(
                "move-without",
                "Start without them",
                MAIN,
                Some(press.ask(|| Ask::StartWithout, |_| {})),
            ),
        ],
    ));
    if missing {
        body.push(small(&format!(
            "Open {old} once. Then quit it and choose {KEEP_TABS}. {old} writes the file from \
             the tabs that are running. Then open {new} again."
        )));
    }
    body.push(small(&format!(
        "“Start without them” opens an empty {new}. {old} and its tabs stay as they are."
    )));
    body
}

fn still_stopping(names: &Names, press: &Press) -> Vec<V> {
    let old = OLD.app;
    let mut body = error_heading("The move did not finish");
    body.extend([
        explanation(&format!(
            "{old} was told to stop, but not all of its programs have ended yet."
        )),
        lines([
            line(
                WAITING,
                &format!("All tabs in {old} are ending."),
                "This can no longer be cancelled.",
            ),
            line(DONE, "", KEPT),
        ]),
        inline(
            10.,
            [
                close_button(press),
                again("Check again", press, || Ask::Start),
            ],
        ),
        small(&format!(
            "“Check again” goes on with the move when they have ended. Do not open {old} yet."
        )),
        small(&format!(
            "If it stays like this, restart your Mac and open {} again.",
            names.app
        )),
    ]);
    body
}

fn hangar_opened(names: &Names, tabs: usize, press: &Press) -> Vec<V> {
    let (new, old) = (names.app, OLD.app);
    let quit = if tabs > 0 {
        format!("Quit it and choose {KEEP_TABS}, then try again.")
    } else {
        "Quit it, then try again.".to_owned()
    };
    let mut body = error_heading("The move did not finish");
    body.extend([
        explanation(&format!(
            "Your tabs were stopped, but {new} did not open them yet."
        )),
        lines([
            line(
                WAITING,
                &format!("{old} was opened during the move."),
                &quit,
            ),
            line(DONE, "", KEPT),
        ]),
        inline(
            10.,
            [
                close_button(press),
                again("Try again", press, || Ask::Start),
            ],
        ),
    ]);
    if tabs > 0 {
        body.push(small(&format!(
            "{new} asks again before it stops the tabs that run there now."
        )));
    }
    body
}

fn own_file_appeared(names: &Names, seen: &Seen, press: &Press) -> Vec<V> {
    let new = names.app;
    let mut said = vec![
        line(
            WAITING,
            &format!("{new} found workspaces that were not there before."),
            "They were not overwritten.",
        ),
        line(DONE, "", KEPT),
    ];
    said.extend(held_line(&seen.back));
    // It can appear before the stop too.
    let running = running(seen);
    said.extend(running.map(still_running));
    let mut body = error_heading("The move did not finish");
    body.extend([
        explanation(&if seen.around.running == Some(0) {
            format!("Your tabs were stopped, but {new} did not open them yet.")
        } else {
            format!("{new} did not open your tabs yet.")
        }),
        lines(said),
        old_or_again(seen, press),
        small(&format!(
            "Move the file workspaces.json out of the folder ~/Library/Application Support/{}, \
             then try again.",
            names.cli
        )),
    ]);
    body.extend(held_notes(&seen.back));
    body
}

fn no_service(names: &Names, seen: &Seen, press: &Press) -> Vec<V> {
    let why = format!(
        "Your tabs were stopped, but the service that runs your tabs in {} ({}) did not start.",
        names.app, names.daemon
    );
    not_finished(&why, seen, press)
}

/// "The move did not finish", with the way back.
fn not_finished(why: &str, seen: &Seen, press: &Press) -> Vec<V> {
    let old = OLD.app;
    let mut said = Vec::new();
    if let Some(count) = running(seen) {
        said.push(still_running(count));
    } else if seen.around.running.is_none() {
        // Nothing is known of the old app.
        said.extend(held_line(&seen.back));
    } else {
        said.push(line(DONE, &format!("{old} still works."), KEPT));
        said.extend(match &seen.back {
            Back::Free => Some(line(
                WAITING,
                "",
                &format!("Open {old} to get your tabs back, or try again here. Do not do both."),
            )),
            back => held_line(back),
        });
    }
    let mut body = error_heading("The move did not finish");
    body.push(explanation(why));
    if !said.is_empty() {
        body.push(lines(said));
    }
    body.push(old_or_again(seen, press));
    if seen.back == Back::Free {
        body.push(small(&format!(
            "{old} reopens your tabs. A tab with a saved Claude session ID runs claude --resume. \
             All other tabs reopen as plain shells in the same folder."
        )));
    }
    body.extend(held_notes(&seen.back));
    body
}

fn old_or_again(seen: &Seen, press: &Press) -> V {
    let old = (seen.back == Back::Free).then(|| press.ask(|| Ask::OpenOld, |_| {}));
    inline(
        10.,
        [
            button("move-open-old", &format!("Open {}", OLD.app), QUIET, old),
            again("Try again", press, || Ask::Start),
        ],
    )
}

/// The conversations that the old app would open a second time.
fn held_line(back: &Back) -> Option<V> {
    let Back::Held(held) = back else { return None };
    let names: Vec<&str> = held.iter().map(|one| one.name.as_str()).collect();
    let (runs, them) = if held.len() == 1 {
        ("runs", "it")
    } else {
        ("run", "them")
    };
    Some(line(
        WAITING,
        "",
        &format!(
            "{} still {runs} in the background: {}. {} would open {them} a second time.",
            conversations(held.len()),
            names.join(", "),
            OLD.app
        ),
    ))
}

fn held_notes(back: &Back) -> Vec<V> {
    let Back::Held(held) = back else {
        return Vec::new();
    };
    let one = held.len() == 1;
    let what = if one {
        "this conversation"
    } else {
        "these conversations"
    };
    let mut notes = vec![small(&format!(
        "To use {} again, first end {what} with claude agents.",
        OLD.app
    ))];
    notes.extend(held.iter().filter_map(|held| {
        let (profile, folder) = held.profile.as_ref()?;
        let who = if one { "It" } else { &held.name };
        Some(small(&format!(
            "{who} belongs to the profile {profile}. To see it there, run: \
             CLAUDE_CONFIG_DIR={folder} claude agents"
        )))
    }));
    notes
}

// ----- the report --------------------------------------------------------------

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

/// `over` is what lies over it: a question of the main window.
pub(crate) fn arrived_view(
    names: &Names,
    arrived: &Arrived,
    size: (f32, f32),
    show: Action,
    over: impl IntoIterator<Item = V>,
) -> V {
    let (new, old) = (names.app, OLD.app);
    let resumed = match arrived.resumed {
        0 => String::new(),
        1 => "1 Claude conversation was resumed.".to_owned(),
        n => format!("{} were resumed.", conversations(n)),
    };
    let are = if arrived.tabs == 1 { "is" } else { "are" };
    let mut said = vec![line(
        DONE,
        &format!("{} {are} open again.", tabs(arrived.tabs)),
        &resumed,
    )];
    match arrived.held {
        0 => {}
        1 => said.push(line(
            WAITING,
            "",
            "1 Claude conversation still runs in the background. It was not opened a second time.",
        )),
        n => said.push(line(
            WAITING,
            "",
            &format!(
                "{} still run in the background. They were not opened a second time.",
                conversations(n)
            ),
        )),
    }
    if !arrived.unknown.is_empty() {
        let (was, it, id) = if arrived.unknown.len() == 1 {
            ("was", "it still runs", "its ID")
        } else {
            ("were", "they still run", "their IDs")
        };
        said.push(line(
            WAITING,
            "",
            &format!(
                "{} {was} not resumed, because {new} could not tell whether {it}: {}. {new} \
                 keeps {id} and checks again at the next start.",
                conversations(arrived.unknown.len()),
                arrived.unknown.join(", ")
            ),
        ));
    }
    if arrived.sign_in_again {
        said.push(line(
            OUTLINE,
            "",
            "Sign in again in each profile that you added.",
        ));
    }
    if arrived.statistics_lost {
        said.push(line(
            OUTLINE,
            "",
            "The command statistics of rush start at zero. The old ones could not be read.",
        ));
    }
    if let Some(kept) = &arrived.unmerged {
        said.push(line(OUTLINE, "", &unmerged_note(kept)));
    }
    let mut body = Vec::from(heading(
        MaterialSymbol::CheckCircle.icon(),
        &format!("Your tabs are now in {new}"),
    ));
    body.extend([
        explanation(&format!(
            "{old} and its data are still on this Mac. Do not use both at the same time."
        )),
        lines(said),
        inline(10., [button("move-show", "Show my tabs", MAIN, Some(show))]),
        small(&format!(
            "macOS may ask again for access to your folders, because {new} is a new app for it."
        )),
        small(&format!(
            "In scripts, use the command {} instead of {}.",
            names.cli, OLD.cli
        )),
    ]);
    frame(names, size, body, over)
}

// ----- symbols that Surface does not have -----------------------------------------

/// A part of a ring around the middle, from and to an angle in degrees.
fn arc(outer: f32, inner: f32, from: f32, to: f32) -> Vec<[f32; 2]> {
    const PARTS: u16 = 24;
    let at = |radius: f32, part: u16| {
        let angle = (from + (to - from) * f32::from(part) / f32::from(PARTS)).to_radians();
        [12. + radius * angle.cos(), 12. + radius * angle.sin()]
    };
    let there = (0..=PARTS).map(|part| at(outer, part));
    there
        .chain((0..=PARTS).rev().map(|part| at(inner, part)))
        .collect()
}

fn rect(left: f32, top: f32, right: f32, bottom: f32) -> Vec<[f32; 2]> {
    vec![[left, top], [right, top], [right, bottom], [left, bottom]]
}

/// Material's "drive_file_move".
fn folder_move() -> &'static VectorIcon {
    static ICON: OnceLock<VectorIcon> = OnceLock::new();
    ICON.get_or_init(|| {
        VectorIcon::from_contours([
            vec![
                [2., 4.],
                [10., 4.],
                [12., 6.],
                [22., 6.],
                [22., 20.],
                [2., 20.],
            ],
            rect(4., 8., 20., 18.),
            vec![
                [8., 12.],
                [12., 12.],
                [12., 9.],
                [16., 13.],
                [12., 17.],
                [12., 14.],
                [8., 14.],
            ],
        ])
        .expect("a folder with an arrow")
    })
}

/// Material's "sync_problem".
fn sync_problem() -> &'static VectorIcon {
    static ICON: OnceLock<VectorIcon> = OnceLock::new();
    ICON.get_or_init(|| {
        let on = |radius: f32, angles: [f32; 5]| {
            angles.map(|angle| {
                let angle = angle.to_radians();
                [12. + radius * angle.cos(), 12. + radius * angle.sin()]
            })
        };
        // An arc that ends in an arrow, and the same turned around the middle.
        let mut left = Vec::from(on(9., [249., 232., 215., 198., 180.]));
        left.extend(on(9., [172., 164., 156., 148., 140.]));
        left.extend([[3., 20.], [9., 20.], [9., 14.]]);
        left.extend(on(7., [141., 150., 160., 170., 180.]));
        left.extend(on(7., [195., 208., 220., 232., 245.]));
        let right = left.iter().map(|[x, y]| [24. - x, 24. - y]).collect();
        VectorIcon::from_contours([
            left,
            right,
            rect(11., 7., 13., 13.),
            rect(11., 15., 13., 17.),
        ])
        .expect("two arrows and a mark")
    })
}

/// Material's "progress_activity".
fn open_ring() -> &'static VectorIcon {
    static ICON: OnceLock<VectorIcon> = OnceLock::new();
    ICON.get_or_init(|| VectorIcon::new(arc(10., 8., 0., 270.)).expect("a part of a ring"))
}

/// Material's "radio_button_unchecked".
fn ring() -> &'static VectorIcon {
    static ICON: OnceLock<VectorIcon> = OnceLock::new();
    ICON.get_or_init(|| {
        VectorIcon::from_contours([arc(10., 8., 0., 180.), arc(10., 8., 180., 360.)])
            .expect("two halves of a ring")
    })
}
