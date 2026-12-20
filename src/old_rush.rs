//! The rush daemon of the old installation (docs/rename.md, 1.3 and 4.5).
use crate::old_install::{MacProcesses, Process, Processes};
use crate::peer;
use crate::rush_bridge::RushDirs;
use serde_json::{json, Value};
use std::ffi::{OsStr, OsString};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

/// What became of the old rush daemon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stopped {
    Stopped,
    /// No signal was sent, or it did not end. The reason.
    LeftRunning(String),
}

/// What the new daemon says that it did with the old state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Import {
    Ok,
    None,
    Locked,
    Invalid,
}

#[derive(Clone, Copy)]
struct Waits {
    answer: Duration,
    end: Duration,
}

trait Table {
    fn list(&self) -> Option<Vec<Process>>;
    fn one(&self, pid: u32) -> Option<Process>;
    /// `None` when the read fails.
    fn launch(&self, pid: u32) -> Option<Launch>;
}

/// What a process was started with, as far as it matters here.
struct Launch {
    args: Vec<OsString>,
    rush_dir: Environment,
}

#[derive(Debug, PartialEq, Eq)]
enum Environment {
    /// macOS does not show it.
    Hidden,
    /// The value of `RUSH_DAEMON_DIR`. Nothing else of it is kept.
    Shown(Option<OsString>),
}

struct Report {
    stopped: Stopped,
    /// The processes whose environment macOS hides.
    hidden: usize,
}

struct Mac;

impl Table for Mac {
    fn list(&self) -> Option<Vec<Process>> {
        MacProcesses.list()
    }
    fn one(&self, pid: u32) -> Option<Process> {
        MacProcesses.one(pid)
    }
    fn launch(&self, _pid: u32) -> Option<Launch> {
        None
    }
}

/// Stops the rush daemon of `dirs`. Until it is implemented it sends nothing.
pub fn stop_old_rush(dirs: &RushDirs) -> Stopped {
    stop(
        dirs,
        &Mac,
        Waits {
            answer: Duration::ZERO,
            end: Duration::ZERO,
        },
    )
    .stopped
}

fn stop(_dirs: &RushDirs, _table: &dyn Table, _waits: Waits) -> Report {
    Report {
        stopped: Stopped::LeftRunning("not implemented".into()),
        hidden: 0,
    }
}

fn names_folder(_arg: &OsStr, _folder: &Path) -> bool {
    false
}

fn locked(_dir: &Path) -> bool {
    false
}

pub fn old_runtime_dirs(_home: &Path, _tmp: &Path, _channel: &str, _uid: u32) -> Vec<RushDirs> {
    Vec::new()
}

pub fn import_source(_home: &Path, _tmp: &Path, _channel: &str, _uid: u32) -> Option<PathBuf> {
    None
}

pub fn start_importing(_dir: &Path, _rush: &Path, _source: Option<&Path>) -> Option<Import> {
    None
}

pub fn import_result(_dir: &Path) -> Option<Import> {
    None
}

#[cfg(test)]
#[path = "old_rush_tests.rs"]
mod tests;
