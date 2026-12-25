use super::*;
use crate::home::Alone;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;

const WAITS: Waits = Waits {
    answer: Duration::from_secs(20),
    idle: Duration::from_secs(8),
    end: Duration::from_secs(10),
};
const STAND_IN: &str = include_str!("../tests/fixtures/old_rush_daemon.py");

/// A folder of one test, short enough for a socket. Removed at the end.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "or-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn folder(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    fn script(&self) -> PathBuf {
        let path = self.0.join("daemon.py");
        fs::write(&path, STAND_IN).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A stand-in daemon that this test started, and ends.
struct Daemon {
    child: Child,
    dir: PathBuf,
    _scratch: Scratch,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Daemon {
    fn start(config: Value) -> Self {
        let scratch = Scratch::new();
        let dir = scratch.folder("rt");
        Self::start_in(scratch, dir, config)
    }

    fn start_in(scratch: Scratch, dir: PathBuf, config: Value) -> Self {
        fs::write(dir.join("stand-in.json"), config.to_string()).unwrap();
        let child = Command::new("/usr/bin/python3")
            .arg("-I")
            .arg(scratch.script())
            .args(["--daemon", "--dir"])
            .arg(&dir)
            .spawn()
            .unwrap();
        let daemon = Self {
            child,
            dir,
            _scratch: scratch,
        };
        let until = Instant::now() + Duration::from_secs(20);
        while !daemon.log().contains("started") {
            assert!(Instant::now() < until, "the stand-in did not start");
            thread::sleep(Duration::from_millis(10));
        }
        daemon
    }

    fn dirs(&self) -> RushDirs {
        RushDirs::under(&self.dir)
    }

    fn log(&self) -> String {
        fs::read_to_string(self.dir.join("stand-in.log")).unwrap_or_default()
    }

    fn requests(&self) -> Vec<String> {
        self.log().lines().skip(1).map(str::to_owned).collect()
    }

    fn lives(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none()
    }

    /// Whether it ends soon. The system stops describing a process a moment
    /// before its parent can wait for it.
    fn ends(&mut self) -> bool {
        let until = Instant::now() + Duration::from_secs(10);
        while self.lives() {
            if Instant::now() >= until {
                return false;
            }
            thread::sleep(Duration::from_millis(5));
        }
        true
    }

    /// Nothing but questions reached it.
    fn untouched(&mut self) {
        assert!(self.lives());
        assert!(
            self.requests().iter().all(|line| line == "status"),
            "{}",
            self.log()
        );
    }
}

/// The processes of the Mac, but only those of `.0` can be a background
/// conversation of Claude: the Mac of a test has its own.
struct Mine(Vec<u32>);

impl Table for Mine {
    fn list(&self) -> Option<Vec<Process>> {
        Mac.list()
    }

    fn one(&self, pid: u32) -> Option<Process> {
        Mac.one(pid)
    }

    fn launch(&self, pid: u32) -> Option<Launch> {
        Mac.launch(pid)
    }

    fn background(&self, process: &Process, args: &[String], folders: &[PathBuf]) -> bool {
        self.0.contains(&process.pid) && is_background(process, args, folders)
    }
}

/// The table of this Mac, with what a test changes about it.
#[derive(Default)]
struct Fake {
    uid_of_all: Option<u32>,
    no_list: bool,
    /// The read of this process fails.
    unreadable: Option<u32>,
    /// macOS hides the environment of this process. Said here, because a Mac
    /// without System Integrity Protection, as in CI, shows all of them.
    hides: Option<u32>,
    /// This process has ended by the time it is read.
    ends: Option<u32>,
}

impl Table for Fake {
    fn list(&self) -> Option<Vec<Process>> {
        if self.no_list {
            return None;
        }
        let mut all = Mac.list()?;
        all.extend(self.ends.map(|pid| Process {
            pid,
            uid: peer::own_uid(),
            ..Process::default()
        }));
        Some(all)
    }

    fn one(&self, pid: u32) -> Option<Process> {
        let mut found = Mac.one(pid)?;
        found.uid = self.uid_of_all.unwrap_or(found.uid);
        Some(found)
    }

    fn launch(&self, pid: u32) -> Option<Launch> {
        if self.unreadable == Some(pid) || self.ends == Some(pid) {
            None
        } else {
            let mut found = Mac.launch(pid)?;
            if self.hides == Some(pid) {
                found.rush_dir = Environment::Hidden;
            }
            Some(found)
        }
    }
}

/// A program that waits, started by this test and ended with it.
struct Other(Child);

impl Other {
    fn start(command: &mut Command) -> Self {
        let child = command
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        Self(child)
    }

    /// Waits until the system shows its arguments with `word`, and its
    /// with `env` also its environment: `/usr/bin/python3` is a program of
    /// macOS that starts the real one, whose environment can be read.
    fn started(self, word: &str, env: bool) -> Self {
        let until = Instant::now() + Duration::from_secs(20);
        while !Mac.launch(self.0.id()).is_some_and(|l| {
            l.args.iter().any(|a| a.to_string_lossy().contains(word))
                && (!env || l.rush_dir != Environment::Hidden)
        }) {
            assert!(Instant::now() < until, "it did not start");
            thread::sleep(Duration::from_millis(10));
        }
        self
    }
}

impl Drop for Other {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn left(stopped: Stopped) -> String {
    match stopped {
        Stopped::LeftRunning(why) => why,
        Stopped::Stopped => panic!("it was stopped"),
    }
}

/// `stop` without the folders of Claude: no background conversation is known.
fn stop(dirs: &RushDirs, table: &dyn Table, waits: Waits) -> Report {
    super::stop(dirs, table, waits, None)
}

fn stop_one(dirs: &RushDirs) -> Stopped {
    stop(dirs, &Mac, WAITS).stopped
}

fn stop_with(daemon: &Daemon, table: &dyn Table) -> Stopped {
    stop(&daemon.dirs(), table, WAITS).stopped
}

// Protocol 1 is what runs on the Macs that are moved: the stand-in is one
// unless a test says otherwise.
#[test]
fn protocol_1_gets_sigterm_and_only_that() {
    let mut daemon = Daemon::start(json!({}));
    assert_eq!(stop_one(&daemon.dirs()), Stopped::Stopped);
    assert!(daemon.ends());
    assert_eq!(daemon.requests(), ["status", "sigterm"]);
}

#[test]
fn protocol_2_is_asked_to_stop_first() {
    let mut daemon = Daemon::start(json!({"protocol": 2}));
    assert_eq!(stop_one(&daemon.dirs()), Stopped::Stopped);
    assert!(daemon.ends());
    assert_eq!(
        daemon.requests(),
        [
            "status",
            "prepare_upgrade",
            "shutdown_for_upgrade",
            "shutdown"
        ]
    );
}

#[test]
fn protocol_2_that_is_not_idle_yet_is_asked_again() {
    let mut daemon = Daemon::start(json!({"protocol": 2, "busy": 2}));
    assert_eq!(stop_one(&daemon.dirs()), Stopped::Stopped);
    assert!(daemon.ends());
    assert_eq!(
        daemon.requests(),
        [
            "status",
            "prepare_upgrade",
            "prepare_upgrade",
            "prepare_upgrade",
            "shutdown_for_upgrade",
            "shutdown"
        ]
    );
}

#[test]
fn protocol_2_that_stays_busy_gets_sigterm_after_the_wait() {
    let mut daemon = Daemon::start(json!({"protocol": 2, "busy": -1}));
    let waits = Waits {
        idle: Duration::from_secs(2),
        ..WAITS
    };
    let begun = Instant::now();
    assert_eq!(stop(&daemon.dirs(), &Mac, waits).stopped, Stopped::Stopped);
    assert!(begun.elapsed() >= waits.idle);
    assert!(daemon.ends());
    let requests = daemon.requests();
    assert!(
        requests.iter().filter(|r| *r == "prepare_upgrade").count() > 1,
        "{requests:?}"
    );
    // Asked once more whether it is idle, directly before the signal.
    assert_eq!(requests[requests.len() - 2..], ["status", "sigterm"]);
}

#[test]
fn a_command_that_starts_during_the_wait_leaves_it_running() {
    let mut daemon = Daemon::start(json!({
        "protocol": 2, "busy": -1, "status_after_refusal": {"gate_active": 1}
    }));
    let waits = Waits {
        idle: Duration::from_secs(1),
        ..WAITS
    };
    left(stop(&daemon.dirs(), &Mac, waits).stopped);
    assert!(daemon.lives());
    assert!(!daemon.log().contains("sigterm"));
}

#[test]
fn protocol_2_that_refuses_for_another_reason_gets_sigterm_at_once() {
    let mut daemon = Daemon::start(json!({"protocol": 2, "refusal": "checkpoint"}));
    assert_eq!(stop_one(&daemon.dirs()), Stopped::Stopped);
    assert!(daemon.ends());
    assert_eq!(
        daemon.requests(),
        ["status", "prepare_upgrade", "status", "sigterm"]
    );
}

#[test]
fn a_daemon_that_ignores_sigterm_is_never_killed() {
    let mut daemon = Daemon::start(json!({"ignore_term": true}));
    let waits = Waits {
        end: Duration::from_secs(1),
        ..WAITS
    };
    left(stop(&daemon.dirs(), &Mac, waits).stopped);
    assert!(daemon.lives());
    // The stand-in may note it a little later.
    let until = Instant::now() + Duration::from_secs(10);
    while daemon.requests().len() < 2 && Instant::now() < until {
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(daemon.requests(), ["status", "sigterm ignored"]);
}

#[test]
fn a_pid_file_that_differs_gets_no_signal() {
    let mut daemon = Daemon::start(json!({"pid_file": 1}));
    left(stop_one(&daemon.dirs()));
    daemon.untouched();
}

#[test]
fn a_status_that_names_another_process_gets_no_signal() {
    // Status and daemon.pid agree, the other end of the socket does not.
    let mut daemon = Daemon::start(json!({"claim_pid": 1}));
    left(stop_one(&daemon.dirs()));
    daemon.untouched();
}

#[test]
fn a_process_of_another_user_gets_no_signal() {
    let mut daemon = Daemon::start(json!({}));
    let fake = Fake {
        uid_of_all: Some(peer::own_uid() + 1),
        ..Fake::default()
    };
    left(stop_with(&daemon, &fake));
    daemon.untouched();
}

#[test]
fn a_running_command_leaves_it_running() {
    for status in [
        json!({"gate_active": 1}),
        json!({"gate_queued": 1}),
        json!({"active_commands": 1}),
        json!({"sessions": [{"id": "1", "active_cmds": 1}]}),
        // Nothing says that no command runs.
        json!({"sessions": null}),
    ] {
        let mut daemon = Daemon::start(json!({ "status": status }));
        left(stop_with(&daemon, &Fake::default()));
        daemon.untouched();
    }
}

#[test]
fn a_program_that_still_uses_the_folder_leaves_it_running() {
    let mut daemon = Daemon::start(json!({}));
    // Through another spelling of the same folder.
    let mut user = Other::start(
        Command::new("/usr/bin/python3")
            // It says when it runs: `python3` changes its program twice.
            .args([
                "-I",
                "-c",
                "import sys; print(flush=True); sys.stdin.read()",
            ])
            .env("RUSH_DAEMON_DIR", daemon.dir.join(".")),
    )
    .started("sys.stdin", true);
    // It says when it runs; the wait for it has a limit.
    let mut out = user.0.stdout.take().unwrap();
    in_time(move || out.read_exact(&mut [0; 1]).unwrap());
    let why = left(stop_one(&daemon.dirs()));
    let pid = user.0.id();
    let name = Mac.one(pid).unwrap().name;
    assert!(!name.is_empty());
    assert!(why.contains(&format!("process {pid} ({name})")), "{why}");
    daemon.untouched();
}

#[test]
fn a_hidden_environment_is_counted_and_says_nothing() {
    let mut daemon = Daemon::start(json!({}));
    let system = Other::start(
        Command::new("/bin/sleep")
            .arg("60")
            .env("RUSH_DAEMON_DIR", &daemon.dir),
    )
    .started("60", false);
    let fake = Fake {
        hides: Some(system.0.id()),
        ..Fake::default()
    };
    let report = stop(&daemon.dirs(), &fake, WAITS);
    assert_eq!(report.stopped, Stopped::Stopped);
    assert!(report.hidden >= 1);
    assert!(daemon.ends());
}

/// What `KERN_PROCARGS2` gives: the first argument starts at a multiple of
/// eight after the program.
fn procargs(program: &str, args: &[&str], tail: &[u8]) -> Vec<u8> {
    let mut buffer = i32::try_from(args.len()).unwrap().to_ne_bytes().to_vec();
    buffer.extend_from_slice(program.as_bytes());
    buffer.resize(4 + (program.len() + 1).next_multiple_of(8), 0);
    for arg in args {
        buffer.extend_from_slice(arg.as_bytes());
        buffer.push(0);
    }
    buffer.extend_from_slice(tail);
    buffer
}

#[test]
fn only_the_folder_is_taken_from_what_a_process_was_started_with() {
    let parse = |tail: &[u8]| {
        let launch = parse_launch(&procargs("/bin/sh", &["sh", "-c"], tail)).unwrap();
        assert_eq!(launch.args, ["sh", "-c"]);
        launch.rush_dir
    };
    // As macOS gives it for its own programs.
    assert_eq!(parse(b""), Environment::Hidden);
    assert_eq!(parse(b"\0"), Environment::Hidden);
    assert_eq!(parse(b"TOKEN=x\0\0"), Environment::Shown(None));
    assert_eq!(
        parse(b"TOKEN=x\0RUSH_DAEMON_DIR=/a b\0\0RUSH_DAEMON_DIR=/no\0"),
        Environment::Shown(Some("/a b".into()))
    );
}

#[test]
fn a_hidden_program_below_one_with_the_old_folder_leaves_it_running() {
    let mut daemon = Daemon::start(json!({}));
    let parent = Other::start(
        Command::new("/usr/bin/python3")
            .args([
                "-I",
                "-c",
                "import subprocess, sys; c = subprocess.Popen(['/bin/sleep', '60']); sys.stdin.read(); c.kill(); c.wait()",
            ])
            .env("RUSH_DAEMON_DIR", &daemon.dir),
    )
    .started("subprocess", true);
    let report = stop(&daemon.dirs(), &Mac, WAITS);
    let why = left(report.stopped);
    assert!(why.contains(&parent.0.id().to_string()), "{why}");
    daemon.untouched();
    // It ends its child when its input closes.
    let mut parent = parent;
    drop(parent.0.stdin.take());
    let _ = parent.0.wait();
}

#[test]
fn a_hidden_program_that_names_the_old_folder_leaves_it_running() {
    let mut daemon = Daemon::start(json!({}));
    let shim = daemon.dir.join("shims/sh");
    // Whether macOS hides the environment of its own shell depends on System
    // Integrity Protection. It never hides the one of a copy.
    let copy = daemon.dir.join("a-shell");
    fs::copy("/bin/bash", &copy).unwrap();
    for (program, shown) in [(Path::new("/bin/sh"), false), (&copy, true)] {
        let system = Other::start(
            Command::new(program)
                .args(["-c", "read line"])
                .arg(&shim)
                .alone(),
        )
        .started("shims/sh", shown);
        let fake = Fake {
            hides: Some(system.0.id()),
            ..Fake::default()
        };
        let why = left(stop_with(&daemon, &fake));
        assert!(why.contains(&system.0.id().to_string()), "{why}");
        // The reason says how many could not be asked.
        assert!(why.contains("hid the environment"), "{why}");
        daemon.untouched();
    }
}

#[test]
fn a_name_that_only_begins_like_the_old_folder_is_not_it() {
    let folder = Path::new("/a/hangar/rush");
    let names = |arg: &str| names_folder(OsStr::new(arg), folder);
    for arg in [
        "/a/hangar/rush",
        "/a/hangar/rush/shims/sh",
        "--dir=/a/hangar/rush",
        "PATH=/a/hangar/rush/shims:/bin",
    ] {
        assert!(names(arg), "{arg}");
    }
    // No folder is named by every word.
    assert!(!names_folder(OsStr::new("/a"), Path::new("")));
    for arg in [
        "/a/hangar/rush-old",
        "/a/hangar/rusher/sh",
        "/a/hangar",
        "rush",
    ] {
        assert!(!names(arg), "{arg}");
    }
}

#[test]
fn a_read_that_fails_for_a_living_process_counts_as_used() {
    let mut daemon = Daemon::start(json!({}));
    let other = Other::start(Command::new("/bin/sleep").arg("60"));
    let fake = Fake {
        unreadable: Some(other.0.id()),
        ..Fake::default()
    };
    left(stop_with(&daemon, &fake));
    daemon.untouched();
}

#[test]
fn a_process_that_ended_while_it_was_read_counts_as_nothing() {
    let daemon = Daemon::start(json!({}));
    let mut gone = Command::new("/usr/bin/true").spawn().unwrap();
    let pid = gone.id();
    gone.wait().unwrap();
    let fake = Fake {
        ends: Some(pid),
        ..Fake::default()
    };
    assert_eq!(stop_with(&daemon, &fake), Stopped::Stopped);
}

#[test]
fn a_process_list_that_cannot_be_read_counts_as_used() {
    let mut daemon = Daemon::start(json!({}));
    let fake = Fake {
        no_list: true,
        ..Fake::default()
    };
    left(stop_with(&daemon, &fake));
    daemon.untouched();
}

#[test]
fn a_late_answer_is_waited_for() {
    let mut daemon = Daemon::start(json!({"delay": 3}));
    assert_eq!(stop_one(&daemon.dirs()), Stopped::Stopped);
    assert!(daemon.ends());
}

#[test]
fn an_answer_that_does_not_come_is_not_no_daemon() {
    let mut daemon = Daemon::start(json!({"delay": 30}));
    let waits = Waits {
        answer: Duration::from_secs(1),
        ..WAITS
    };
    left(stop(&daemon.dirs(), &Mac, waits).stopped);
    daemon.untouched();
}

#[test]
fn a_taken_lock_without_a_socket_is_left_alone() {
    let mut daemon = Daemon::start(json!({}));
    fs::remove_file(daemon.dir.join("rpc.sock")).unwrap();
    let waits = Waits {
        answer: Duration::from_secs(1),
        ..WAITS
    };
    left(stop(&daemon.dirs(), &Mac, waits).stopped);
    assert!(daemon.lives());
}

#[test]
fn no_daemon_counts_as_stopped() {
    let scratch = Scratch::new();
    // No folder at all.
    assert_eq!(
        stop_one(&RushDirs::under(scratch.0.join("none"))),
        Stopped::Stopped
    );
    // What a daemon that was killed leaves behind.
    let dir = scratch.folder("rt");
    drop(UnixListener::bind(dir.join("rpc.sock")).unwrap());
    fs::write(dir.join("daemon.lock"), "").unwrap();
    fs::write(dir.join("daemon.pid"), "1\n").unwrap();
    assert_eq!(stop_one(&RushDirs::under(&dir)), Stopped::Stopped);
}

/// A home folder and a `/tmp` of a test.
struct Places {
    scratch: Scratch,
    home: PathBuf,
    tmp: PathBuf,
}

impl Places {
    fn new() -> Self {
        let scratch = Scratch::new();
        let home = scratch.folder("h");
        let tmp = scratch.folder("t");
        Self { scratch, home, tmp }
    }

    /// Writes `file`, last changed `age` seconds ago.
    fn file(&self, file: PathBuf, age: u64) {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let out = fs::File::create(file).unwrap();
        out.set_modified(SystemTime::now() - Duration::from_secs(age))
            .unwrap();
    }

    fn support(&self) -> PathBuf {
        self.home.join("Library/Application Support")
    }

    fn take(&self, channel: &str) -> OldRush {
        self.take_with(channel, &Mine(Vec::new()))
    }

    fn take_with(&self, channel: &str, table: &dyn Table) -> OldRush {
        take_over(&self.home, &self.tmp, channel, table, WAITS)
    }

    fn source(&self, channel: &str) -> Option<PathBuf> {
        self.take(channel).source
    }

    /// The runtime folder in `/tmp`, of versions before 0.6.0.
    fn tmp_runtime(&self) -> PathBuf {
        self.tmp.join(format!("hangar-rush-{}", peer::own_uid()))
    }

    /// A stand-in daemon that runs in `dir`.
    fn daemon(&self, dir: PathBuf, config: Value) -> Daemon {
        fs::create_dir_all(&dir).unwrap();
        Daemon::start_in(Scratch::new(), dir, config)
    }
}

#[test]
fn the_old_folders_of_a_channel() {
    let home = Path::new("/Users/a");
    let dirs = |channel| -> Vec<PathBuf> {
        old_runtime_dirs(home, Path::new("/tmp"), channel, 501)
            .into_iter()
            .map(|d| d.daemon)
            .collect()
    };
    assert_eq!(
        dirs("hangar"),
        [
            home.join("Library/Application Support/hangar/rush"),
            home.join(".hangar/rush"),
            "/tmp/hangar-rush-501".into(),
        ]
    );
    assert_eq!(
        dirs("hangar-preview"),
        [
            home.join("Library/Application Support/hangar-preview/rush"),
            home.join(".hangar-preview/rush"),
        ]
    );
}

#[test]
fn nothing_old_gives_no_source() {
    assert_eq!(Places::new().source("hangar"), None);
}

#[test]
fn without_a_daemon_the_newest_state_is_the_source() {
    let places = Places::new();
    let current = places.support().join("hangar/rush");
    let first = places.support().join("Rush/hangar");
    let tmp = places.tmp_runtime();
    places.file(current.join("state/state.json"), 900);
    places.file(first.join("state.json"), 500);
    assert_eq!(places.source("hangar"), Some(first.clone()));
    // A runtime folder with counters only.
    places.file(tmp.join("stats.json"), 100);
    assert_eq!(places.source("hangar"), Some(tmp.clone()));
    places.file(current.join("state/state.json"), 10);
    places.file(current.join("stats.json"), 10);
    assert_eq!(places.source("hangar"), Some(current.join("state")));
}

#[test]
fn counters_that_are_newer_than_the_state_are_the_source() {
    let places = Places::new();
    let current = places.support().join("hangar/rush");
    places.file(current.join("state/state.json"), 5000);
    places.file(current.join("stats.json"), 10);
    assert_eq!(places.source("hangar"), Some(current));
}

#[test]
fn preview_takes_nothing_of_the_stable_channel() {
    let places = Places::new();
    places.file(places.support().join("Rush/hangar/state.json"), 1);
    places.file(places.tmp.join("hangar-rush-501/stats.json"), 1);
    assert_eq!(places.source("hangar-preview"), None);
}

#[test]
fn the_folder_of_the_daemon_that_ran_wins_over_a_newer_one() {
    let places = Places::new();
    let state = places.support().join("Rush/hangar");
    places.file(state.join("state.json"), 900);
    places.file(places.support().join("hangar/rush/state/state.json"), 1);
    let mut daemon = places.daemon(places.tmp_runtime(), json!({}));
    let old = places.take("hangar");
    assert_eq!(old.stopped, Stopped::Stopped);
    assert!(daemon.ends());
    assert_eq!(old.source, Some(state));
}

#[test]
fn the_folder_of_a_daemon_that_stays_is_still_the_source() {
    let places = Places::new();
    places.file(places.support().join("Rush/hangar/state.json"), 1);
    // The short folder: the other one is too long for a socket here.
    let runtime = places.home.join(".hangar/rush");
    let mut daemon = places.daemon(runtime.clone(), json!({"status": {"gate_active": 1}}));
    places.file(runtime.join("stats.json"), 900);
    let old = places.take("hangar");
    left(old.stopped);
    daemon.untouched();
    // The new daemon then says `locked`.
    assert_eq!(old.source, Some(runtime));
}

#[test]
fn without_any_daemon_nothing_is_left_running() {
    let places = Places::new();
    let old = places.take("hangar");
    assert_eq!(old.stopped, Stopped::Stopped);
    assert_eq!(old.source, None);
}

#[test]
fn work_on_its_way_leaves_a_daemon_of_protocol_2_running() {
    for status in [
        json!({"http_pending": 1}),
        // A field that is missing counts as running.
        json!({"http_pending": null}),
        json!({"active_commands": null}),
    ] {
        let mut daemon = Daemon::start(json!({"protocol": 2, "status": status}));
        left(stop_one(&daemon.dirs()));
        daemon.untouched();
    }
}

#[test]
fn a_daemon_that_was_prepared_and_stays_is_released() {
    let mut daemon = Daemon::start(json!({
        "protocol": 2, "shutdown_refusal": "stale", "ignore_term": true
    }));
    let waits = Waits {
        end: Duration::from_secs(1),
        ..WAITS
    };
    left(stop(&daemon.dirs(), &Mac, waits).stopped);
    assert!(daemon.lives());
    let requests = daemon.requests();
    assert!(
        requests.iter().any(|r| r == "cancel_upgrade"),
        "{requests:?}"
    );
}

#[test]
fn a_refused_stop_is_cancelled_before_it_is_asked_again() {
    let daemon = Daemon::start(json!({"protocol": 2, "shutdown_refusal": "busy"}));
    let waits = Waits {
        idle: Duration::from_secs(1),
        ..WAITS
    };
    assert_eq!(stop(&daemon.dirs(), &Mac, waits).stopped, Stopped::Stopped);
    let requests = daemon.requests();
    assert_eq!(
        requests[1..5],
        [
            "prepare_upgrade",
            "shutdown_for_upgrade",
            "cancel_upgrade",
            "prepare_upgrade"
        ],
        "{requests:?}"
    );
}

/// A named pipe that nobody writes: a plain open of it waits for ever.
fn pipe(path: &Path) {
    let _ = fs::remove_file(path);
    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: `name` is a NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
}

/// Runs `work` and fails when it does not come back.
fn in_time<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let (done, wait) = std::sync::mpsc::channel();
    thread::spawn(move || done.send(work()));
    wait.recv_timeout(Duration::from_secs(30))
        .expect("it waits for a pipe")
}

#[test]
fn a_pipe_in_place_of_a_file_is_not_waited_for() {
    let waits = Waits {
        answer: Duration::from_secs(1),
        ..WAITS
    };
    let scratch = Scratch::new();
    let dir = scratch.folder("rt");
    pipe(&dir.join("daemon.lock"));
    let dirs = RushDirs::under(&dir);
    left(in_time(move || stop(&dirs, &Mac, waits).stopped));

    let mut daemon = Daemon::start(json!({}));
    pipe(&daemon.dir.join("daemon.pid"));
    let dirs = daemon.dirs();
    left(in_time(move || stop(&dirs, &Mac, waits).stopped));
    daemon.untouched();

    let places = Places::new();
    let state = places.support().join("hangar/rush/state");
    fs::create_dir_all(&state).unwrap();
    pipe(&state.join("state.json"));
    assert_eq!(places.source("hangar"), None);
}

#[test]
fn an_empty_first_argument_shifts_nothing() {
    let launch = parse_launch(&procargs("/bin/x", &["", "-c"], b"RUSH_DAEMON_DIR=/a\0\0")).unwrap();
    assert_eq!(launch.args, ["", "-c"]);
    assert_eq!(launch.rush_dir, Environment::Shown(Some("/a".into())));
}

/// What a stop found, with this folder to import from.
fn found(source: Option<&Path>) -> OldRush {
    OldRush {
        stopped: Stopped::Stopped,
        source: source.map(Path::to_path_buf),
    }
}

/// A `rush` that says it is `version` and whose daemon is the stand-in.
fn rush(places: &Places, version: &str) -> PathBuf {
    let path = places.scratch.0.join("rush");
    let text = format!(
        "#!/bin/sh\nif [ \"$1\" = --version ]; then\n  echo '{{\"version\":\"{version}\"}}'\n  exit 0\nfi\necho \"$@\" >> '{}'\nexec /usr/bin/python3 -I '{}' \"$@\"\n",
        places.scratch.0.join("rush.args").display(),
        places.scratch.script().display(),
    );
    fs::write(&path, text).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    ready(&path);
    path
}

/// Waits until the program can be started. A test that runs at the same time
/// can fork while the file is still open for writing in its child: "text file
/// busy", for a moment. It is started and ended at once, so that a program
/// that never ends is no problem.
fn ready(path: &Path) {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        // `--version` ends at once and writes no file.
        match Command::new(path)
            .arg("--version")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .spawn()
        {
            Ok(mut child) => {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
            Err(error) if error.raw_os_error() == Some(libc::ETXTBSY) => {
                assert!(Instant::now() < until, "text file busy for too long");
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("{}: {error}", path.display()),
        }
    }
}

/// A program of a test that does `body` when it is asked for its version.
fn version_program(places: &Places, body: &str) -> PathBuf {
    let path = places.scratch.0.join("versions");
    fs::write(
        &path,
        format!("#!/bin/sh\nif [ \"$1\" = --version ]; then\n{body}\nfi\n"),
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    ready(&path);
    path
}

#[test]
fn a_version_that_never_comes_ends_at_the_time_limit() {
    let places = Places::new();
    let program = version_program(&places, "exec /bin/sleep 3600");
    let (took, found) = in_time(move || {
        let start = Instant::now();
        let found = version(&program, start + Duration::from_secs(2));
        (start.elapsed(), found)
    });
    assert_eq!(found, None);
    assert!(took < Duration::from_secs(8), "{took:?}");
}

#[test]
fn a_program_that_keeps_the_pipe_open_is_not_waited_for() {
    let places = Places::new();
    // The answer is there and the program has ended, but a child of it holds
    // the output open for a while.
    let program = version_program(
        &places,
        "echo '{\"version\":\"0.7.1\"}'\n/bin/sleep 8 &\nexit 0",
    );
    let (took, found) = in_time(move || {
        let start = Instant::now();
        let found = version(&program, start + Duration::from_secs(20));
        (start.elapsed(), found)
    });
    assert_eq!(found, Some([0, 7, 1]));
    assert!(took < Duration::from_secs(5), "{took:?}");
}

/// Ends the stand-in that `start_importing` started, by the id that only it
/// wrote in the folder of this test.
fn end_new(dir: &Path) {
    let lock = dir.join("daemon.lock");
    let pid: i32 = fs::read_to_string(dir.join("daemon.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(locked(dir), "{lock:?}");
    // SAFETY: the process holds the lock of a folder of this test.
    unsafe { libc::kill(pid, libc::SIGTERM) };
}

#[test]
fn a_new_enough_rush_gets_the_source_and_the_result_is_passed_on() {
    for (word, result) in [
        ("ok", Import::Ok),
        ("none", Import::None),
        ("locked", Import::Locked),
        ("invalid", Import::Invalid),
    ] {
        let places = Places::new();
        let dir = places.scratch.folder("new");
        fs::write(
            dir.join("stand-in.json"),
            json!({"import": word}).to_string(),
        )
        .unwrap();
        let source = places.scratch.folder("old state");
        let program = rush(&places, "0.7.1");
        let got = start_importing(&dir, &program, &found(Some(&source)));
        assert_eq!(got, Some(result));
        assert_eq!(import_result(&dir), Some(result));
        // A second call starts no second daemon.
        assert_eq!(
            start_importing(&dir, &program, &found(Some(&source))),
            Some(result)
        );
        end_new(&dir);
        let args = fs::read_to_string(places.scratch.0.join("rush.args")).unwrap();
        assert_eq!(
            args,
            format!(
                "--daemon --dir {} --import-state {}\n",
                dir.display(),
                source.display()
            )
        );
    }
}

#[test]
fn an_older_rush_gets_no_new_option() {
    for version in ["0.7.0", "0.3.3"] {
        let places = Places::new();
        let dir = places.scratch.folder("new");
        let program = rush(&places, version);
        assert_eq!(
            start_importing(&dir, &program, &found(Some(&places.home))),
            None
        );
        assert!(!places.scratch.0.join("rush.args").exists());
    }
}

#[test]
fn without_a_source_there_is_nothing_to_import() {
    let places = Places::new();
    let dir = places.scratch.folder("new");
    let program = rush(&places, "0.7.1");
    assert_eq!(
        start_importing(&dir, &program, &found(None)),
        Some(Import::None)
    );
    assert!(!places.scratch.0.join("rush.args").exists());
}

/// With a real rush of protocol 1 as the old daemon and rush 0.7.1 as the new
/// one, both with a HOME and folders of this test:
/// `TEST_RUSH_OLD=… TEST_RUSH_NEW=… cargo test --lib real_old_rush -- --ignored`
#[test]
#[ignore = "needs two rush programs"]
fn real_old_rush_is_stopped_and_its_state_imported() {
    let old = PathBuf::from(std::env::var_os("TEST_RUSH_OLD").unwrap());
    let new = PathBuf::from(std::env::var_os("TEST_RUSH_NEW").unwrap());
    let places = Places::new();
    // The short folder: the other one is too long for a socket here.
    let dirs = RushDirs::under(places.home.join(".hangar/rush"));
    fs::create_dir_all(dirs.daemon.parent().unwrap()).unwrap();
    let mut daemon = Other::start(
        Command::new(&old)
            .args(["--daemon", "--dir"])
            .arg(&dirs.daemon)
            .alone()
            .env("HOME", &places.home),
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    while ask(&dirs.daemon, &json!({"op": "status"}), deadline)
        .ok()
        .flatten()
        .is_none()
    {
        assert!(Instant::now() < deadline, "the old daemon did not start");
        thread::sleep(Duration::from_millis(50));
    }
    ask(
        &dirs.daemon,
        &json!({"op": "set_gate", "limit": 3}),
        deadline,
    )
    .unwrap();
    let old = places.take("hangar");
    assert_eq!(old.stopped, Stopped::Stopped);
    let _ = daemon.0.wait();
    // The folder itself, or its `state`: what the old version wrote last.
    let source = old.source.as_deref().unwrap();
    assert!(source.starts_with(&dirs.daemon), "{source:?}");

    fs::create_dir_all(places.home.join(".rusterm")).unwrap();
    let fresh = places.home.join(".rusterm/rush");
    let program = places.scratch.0.join("rush");
    fs::write(
        &program,
        format!(
            "#!/bin/sh\nHOME='{}' exec '{}' \"$@\"\n",
            places.home.display(),
            new.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    let got = start_importing(&fresh, &program, &old);
    let status = ask(&fresh, &json!({"op": "status"}), deadline);
    end_new(&fresh);
    assert_eq!(got, Some(Import::Ok));
    assert_eq!(status.unwrap().unwrap().1["gate_limit"], 3);
}

#[test]
fn a_saved_result_of_a_stop_starts_the_new_daemon_as_before() {
    let old = OldRush::restore(Stopped::Stopped, Some("/a/state".into()));
    assert_eq!(old.stopped, Stopped::Stopped);
    assert_eq!(old.source(), Some(Path::new("/a/state")));
    let none = OldRush::restore(Stopped::LeftRunning("why".into()), None);
    assert_eq!(left(none.stopped.clone()), "why");
    assert_eq!(none.source(), None);
}

/// A stand-in for the service of Claude Code: a program with the arguments
/// `.../claude daemon`.
fn claude_daemon(scratch: &Scratch) -> Other {
    let dir = scratch.folder("c");
    fs::write(dir.join("daemon"), "read x\n").unwrap();
    Other::start(
        Command::new("/bin/sh")
            .arg0(dir.join("claude"))
            .arg("daemon")
            .current_dir(&dir),
    )
    .started("daemon", false)
}

fn sleeper() -> Other {
    Other::start(Command::new("/bin/sleep").arg("60")).started("60", false)
}

const BACKGROUND: &str = "a background conversation of Claude may still use it: process ";

#[test]
fn a_service_of_claude_keeps_a_daemon_of_protocol_1() {
    let places = Places::new();
    let mut daemon = places.daemon(places.home.join(".hangar/rush"), json!({}));
    let claude = claude_daemon(&places.scratch);
    let why = left(
        places
            .take_with("hangar", &Mine(vec![claude.0.id()]))
            .stopped,
    );
    assert!(
        why.contains(&format!("{BACKGROUND}{} (", claude.0.id())),
        "{why}"
    );
    daemon.untouched();
}

#[test]
fn a_background_job_keeps_a_daemon_of_protocol_1() {
    let places = Places::new();
    let mut daemon = places.daemon(places.home.join(".hangar/rush"), json!({}));
    let job = sleeper();
    let file = places
        .home
        .join(format!(".claude/sessions/{}.json", job.0.id()));
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, r#"{"kind": "interactive"}"#).unwrap();
    // A session that is not a background job says nothing.
    let mine = Mine(vec![job.0.id()]);
    assert_eq!(places.take_with("hangar", &mine).stopped, Stopped::Stopped);
    assert!(daemon.ends());

    // The log of the first one would say that the second has started.
    let folder = places.home.join(".hangar/rush");
    fs::remove_file(folder.join("stand-in.log")).unwrap();
    let mut daemon = places.daemon(folder, json!({}));
    fs::write(&file, r#"{"kind": "bg"}"#).unwrap();
    let why = left(places.take_with("hangar", &mine).stopped);
    assert!(
        why.contains(&format!("{BACKGROUND}{} (", job.0.id())),
        "{why}"
    );
    daemon.untouched();
}

#[test]
fn a_service_of_claude_does_not_keep_a_daemon_of_protocol_2() {
    let places = Places::new();
    let mut daemon = places.daemon(places.home.join(".hangar/rush"), json!({"protocol": 2}));
    let claude = claude_daemon(&places.scratch);
    let mine = Mine(vec![claude.0.id()]);
    assert_eq!(places.take_with("hangar", &mine).stopped, Stopped::Stopped);
    assert!(daemon.ends());
}

#[test]
fn every_reason_names_its_folder() {
    let places = Places::new();
    let (first, second) = (places.home.join(".hangar/rush"), places.tmp_runtime());
    let busy = json!({"status": {"gate_active": 1}});
    let mut one = places.daemon(first.clone(), busy.clone());
    let mut two = places.daemon(second.clone(), busy);
    let why = left(places.take("hangar").stopped);
    for folder in [first, second] {
        assert!(why.contains(&folder.display().to_string()), "{why}");
    }
    one.untouched();
    two.untouched();
}

#[test]
fn the_arguments_that_the_kernel_gives_are_read_as_they_are() {
    let scratch = Scratch::new();
    let dir = scratch.folder("k");
    let mut lengths = HashSet::new();
    // Names of eight lengths in a row: each remainder of the path length.
    for length in 1..=8 {
        let program = dir.join("s".repeat(length));
        fs::copy("/bin/sleep", &program).unwrap();
        lengths.insert(fs::canonicalize(&program).unwrap().as_os_str().len() % 8);
        for first in ["sleeper", ""] {
            let other = Other::start(
                Command::new(&program)
                    .arg0(first)
                    .arg("60")
                    .alone()
                    .env("RUSH_DAEMON_DIR", &dir),
            )
            .started("60", true);
            let launch = Mac.launch(other.0.id()).unwrap();
            assert_eq!(launch.args, [first, "60"], "{}", program.display());
            assert_eq!(
                launch.rush_dir,
                Environment::Shown(Some(dir.clone().into_os_string()))
            );
        }
    }
    assert_eq!(lengths.len(), 8);
}
