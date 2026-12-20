//! Moves the old installation into this one (docs/rename.md, 4.1 to 4.3.1, 4.7,
//! 4.9 and 4.10): a state machine whose state is in `move.json`. It draws
//! nothing. What a screen needs comes out as one [`Screen`].
//!
//! Every call blocks and can take long: the window runs it on a thread of its
//! own.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use crate::names::Names;
use crate::old_install::{Old, Processes};
use crate::old_rush::Stopped;
use crate::rush_bridge::RushDirs;

/// The process table, with the working folder of a process.
pub trait Machine: Processes + Send + Sync {
    fn cwd(&self, pid: u32) -> Option<PathBuf>;
}

pub trait Signals: Send + Sync {
    /// `SIGKILL` to one process.
    fn kill(&self, pid: u32) -> io::Result<()>;
}

pub trait Clock: Send + Sync {
    fn now(&self) -> SystemTime;
    fn sleep(&self, duration: Duration);
}

pub trait Disk: Send + Sync {
    /// The free bytes of the volume of `path`. `None` when it cannot be read.
    fn free(&self, path: &Path) -> Option<u64>;
    fn same_volume(&self, a: &Path, b: &Path) -> bool;
}

/// The steps of `move.json`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Idle,
    CopyFile,
    Check,
    Confirm,
    CopyProfiles,
    SetAside,
    LastCheck,
    StopSend,
    StopWait,
    StopRush,
    Commit,
    Restore,
    Done,
    MoveBack,
    MoveIn,
}

impl Step {
    /// As `move.json` and `RUSTERM_TRIAL_STOP` write it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::CopyFile => "copy_file",
            Self::Check => "check",
            Self::Confirm => "confirm",
            Self::CopyProfiles => "copy_profiles",
            Self::SetAside => "set_aside",
            Self::LastCheck => "last_check",
            Self::StopSend => "stop_send",
            Self::StopWait => "stop_wait",
            Self::StopRush => "stop_rush",
            Self::Commit => "commit",
            Self::Restore => "restore",
            Self::Done => "done",
            Self::MoveBack => "move_back",
            Self::MoveIn => "move_in",
        }
    }
}

/// The two points of a step where the move can be ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    /// The state is written, the action has not begun.
    Before,
    /// The action is done, the next state is not written.
    After,
    /// Inside `set_aside` and `move_back`, between their two writes. The trial
    /// has no name for it.
    Noted,
}

/// Called at each point. `false` ends the call there, as a crash would: nothing
/// more is written and nothing is cleaned up.
pub type Stops = Arc<dyn Fn(Step, Edge) -> bool + Send + Sync>;

/// Everything outside.
#[derive(Clone)]
pub struct Env {
    pub old: Old,
    pub home: PathBuf,
    /// Rusterm's data folder: `workspaces.json`, `move.json`, `move.lock`.
    pub data: PathBuf,
    /// The program of this installation, as the process table shows it.
    pub program: String,
    pub daemon_socket: PathBuf,
    pub control_socket: PathBuf,
    pub machine: Arc<dyn Machine>,
    pub signals: Arc<dyn Signals>,
    pub clock: Arc<dyn Clock>,
    pub disk: Arc<dyn Disk>,
    pub stop_rush: Arc<dyn Fn(&RushDirs) -> Stopped + Send + Sync>,
    pub stops: Stops,
    /// How long one request to a background program waits.
    pub answer_wait: Duration,
    /// How long a late answer is asked again.
    pub answer_limit: Duration,
}

impl Env {
    /// `None` when `current` has the old names: there is no old installation,
    /// and `move-in` and `move-back` refuse.
    pub fn of_this_mac(
        current: &Names,
        old: &Names,
        preview: bool,
        home: &Path,
        sockets: &Path,
        uid: u32,
    ) -> Option<Self> {
        todo!()
    }
}

/// Another Rusterm holds `move.lock`.
#[derive(Debug, PartialEq, Eq)]
pub enum OpenError {
    Busy { pid: Option<u32> },
    Failed(String),
}

/// What the old window means for the first screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Window {
    Closed,
    Open,
    /// It runs its tabs itself: they end when it closes.
    OpenRunsTabs,
}

/// The dialog of step 6.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Confirmation {
    pub tabs: usize,
    /// Step 9a or "Try again" found a difference.
    pub changed: bool,
    /// Claude tabs without a saved id.
    pub no_id: Vec<String>,
    /// Tabs that may not be resumed automatically.
    pub unsure: Vec<String>,
    /// Why nothing could be checked.
    pub unchecked: Option<String>,
}

/// One value for each approved screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Screen {
    /// Nothing to move, or the move is over: a normal start.
    Normal,
    Found {
        tabs: usize,
        window: Window,
    },
    FoundNoTabs {
        window_open: bool,
    },
    CannotReach,
    FileUnreadable,
    FileMissing,
    Confirm(Confirmation),
    /// "Your tabs were not moved": all tabs run.
    FailedBefore {
        reason: String,
    },
    /// "The move did not finish": the tabs were stopped, or may have been.
    FailedAfter {
        reason: String,
    },
    StillStopping,
    HangarOpened {
        tabs: usize,
    },
    OwnFileAppeared,
    /// Step 11 is done. Steps 12 and 13 are the window's.
    Moved(Report),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// A custom profile was copied.
    pub sign_in_again: bool,
    /// Why the old rush daemon was left running: its records are lost.
    pub rush_left: Option<String>,
}

/// Where the work is, for the screens "checking" and "progress".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub step: Step,
}

/// What the guard says about one saved conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resume {
    /// The end of its chain can be resumed.
    Free {
        end: String,
    },
    Held,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conversation {
    pub tab_id: Option<String>,
    pub name: String,
    pub profile: String,
    pub id: String,
    pub answer: Resume,
}

/// Why `move-back` or `move-in` changed nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    OldNames,
    /// rustermd or a Rusterm window runs.
    RustermRuns,
    /// An old window or background program runs; its tabs.
    HangarRuns {
        tabs: Vec<String>,
    },
    /// Hangar would open these a second time.
    Conversations {
        held: Vec<Conversation>,
    },
    OldFile(String),
    /// `move-in` was not confirmed: tabs made in Rusterm are in its file.
    NotConfirmed,
    Failed(String),
}

/// What `move-back` did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Returned {
    /// Ids that are newer than those of the old file, to resume by hand.
    pub newer: Vec<(String, String)>,
}

/// The holder of `move.lock`.
pub struct Mover {
    env: Env,
    lock: File,
}

impl Mover {
    pub fn open(env: Env) -> Result<Self, OpenError> {
        todo!()
    }

    /// A start of Rusterm: goes on after an interruption (4.3), or looks for
    /// the old installation. Changes nothing before the user confirmed.
    pub fn start(&mut self, progress: &mut dyn FnMut(Progress)) -> Screen {
        todo!()
    }

    /// "Stop all and move…": steps 4 and 5.
    pub fn check(&mut self, progress: &mut dyn FnMut(Progress)) -> Screen {
        todo!()
    }

    /// "Stop N tabs and move": steps 7 to 11.
    pub fn confirm(&mut self, progress: &mut dyn FnMut(Progress)) -> Screen {
        todo!()
    }

    pub fn cancel(&mut self) -> Screen {
        todo!()
    }

    /// The conversations of the moved tabs, after [`Screen::Moved`].
    pub fn conversations(&self) -> Vec<Conversation> {
        todo!()
    }

    pub fn move_back(&mut self) -> Result<Returned, Refusal> {
        todo!()
    }

    pub fn move_in(&mut self, confirmed: bool) -> Result<(), Refusal> {
        todo!()
    }
}
