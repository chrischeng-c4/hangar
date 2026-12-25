//! Opening the app while the old `rustermd` is still stopping (issue #175).
//!
//! Each test starts the real program as a child process with its own `HOME`
//! and socket, so no other `rustermd` of this Mac is touched.

#[path = "support/home.rs"]
mod home;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Once};
use std::time::{Duration, Instant};

use home::Alone;
use rusterm::daemon::SpawnSessionRequest;
use rusterm::daemon_client::DaemonClient;
use rusterm::terminal::SpawnOptions;
use surface_platform::Clipboard;
use weave_desktop::testing::Harness;

const PATIENCE: Duration = Duration::from_secs(30);
/// How long the slow stop takes: longer than the window waits for an answer
/// (10 s) and tries again (500 ms).
const SLOW: Duration = Duration::from_secs(12);

static SEQ: AtomicU64 = AtomicU64::new(0);

/// Ignores the hangup, writes its process id to its last argument and lives
/// for `$SECONDS_TO_LIVE`.
const CLAUDE: &str = "trap '' HUP; f=\"${@: -1}\"; echo $$ > \"$f.new\"; mv \"$f.new\" \"$f\"; \
                      /bin/sleep \"$SECONDS_TO_LIVE\"\n";

/// A conversation id in the form that Claude Code uses.
const ID: &str = "00000000-0000-4000-8000-000000000175";
/// The one of a job in the background: the tests run side by side.
const JOB: &str = "00000000-0000-4000-8000-000000000176";

/// Ignores the hangup, so a stop takes its whole grace time.
const STUBBORN: &str = "trap '' HUP; echo $$ > \"$1.new\"; mv \"$1.new\" \"$1\"; \
                        while :; do /bin/sleep 0.2; done";

fn serve(dir: &Path, socket: &Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_rusterm"))
        .args(["daemon", "serve", "--socket"])
        .arg(socket)
        .alone()
        .env("HOME", dir)
        .env("TMPDIR", dir)
        .env("PATH", "/usr/bin:/bin")
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

struct Daemon {
    dir: PathBuf,
    socket: PathBuf,
    child: Child,
    pid_file: PathBuf,
}

impl Daemon {
    fn start() -> Self {
        // The window of this process must not see the real home.
        static HOME: Once = Once::new();
        HOME.call_once(|| {
            let home = format!("/tmp/hg-re-{}-home", std::process::id());
            fs::create_dir_all(&home).unwrap();
            std::env::set_var("HOME", home);
        });
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        // Short, because the path of a socket has a small limit.
        let dir = PathBuf::from(format!("/tmp/hg-re-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("pty.sock");
        let child = serve(&dir, &socket);
        let pid_file = dir.join("pid");
        let daemon = Self {
            dir,
            socket,
            child,
            pid_file,
        };
        let deadline = Instant::now() + PATIENCE;
        while DaemonClient::connect(&daemon.socket).is_err() {
            assert!(Instant::now() < deadline, "rustermd did not start");
            std::thread::sleep(Duration::from_millis(10));
        }
        daemon
    }

    /// Opens a tab that runs `program` and waits for the process id in the
    /// file that is its last argument.
    fn open(&self, program: &str, args: &[&str]) -> libc::pid_t {
        let file = self.pid_file.to_str().unwrap();
        let mut options = SpawnOptions::new(program, "/")
            .args(args.iter().copied().chain([file]))
            .env("PATH", "/usr/bin:/bin");
        options.alone();
        let request = SpawnSessionRequest::from_options("reopen".into(), options, false);
        DaemonClient::connect(&self.socket)
            .unwrap()
            .spawn_session(request)
            .unwrap();
        let deadline = Instant::now() + PATIENCE;
        loop {
            if let Some(pid) = read_pid(&self.pid_file) {
                return pid;
            }
            assert!(Instant::now() < deadline, "the program did not start");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Opens a tab with a `claude` below its shell, in a process group of its
    /// own, as a job of an interactive shell has: rustermd ends without it.
    /// `script` is the file name of the stand-in, which is its first argument.
    fn open_claude(&self, script: &str, args: &str, seconds: u32) -> libc::pid_t {
        fs::write(self.dir.join(script), CLAUDE).unwrap();
        let line = format!(
            "set -m; cd \"$0\" && (SECONDS_TO_LIVE={seconds} exec -a claude /bin/bash {script} \
             {args} \"$1\") </dev/null >/dev/null 2>&1 & wait"
        );
        self.open("/bin/bash", &["-c", &line, self.dir.to_str().unwrap()])
    }

    /// As `open_claude`, below a program that does not ask how its children
    /// ended. The process id stays in use after the stand-in has ended, as it
    /// does for a moment when the system is slow to clear an orphan away. That
    /// program ends when the folder of the test is gone.
    fn open_claude_that_nobody_waits_for(&self, seconds: u32) -> libc::pid_t {
        fs::write(self.dir.join("standin"), CLAUDE).unwrap();
        let line = format!(
            "set -m; cd \"$0\" && (SECONDS_TO_LIVE={seconds} exec /usr/bin/perl -e \
             '$SIG{{HUP}} = \"IGNORE\"; if (!fork) {{ exec {{\"/bin/bash\"}} \"claude\", @ARGV }} \
             for (1..40) {{ last if !-e $ARGV[0]; sleep 1 }}' standin \"$1\") </dev/null >/dev/null 2>&1 & wait"
        );
        self.open("/bin/bash", &["-c", &line, self.dir.to_str().unwrap()])
    }

    fn record(&self) -> PathBuf {
        self.dir.join("pty.sock.stopping")
    }

    /// As if the stop had been sent `by` ago.
    fn age_record(&self, by: Duration) {
        fs::File::options()
            .write(true)
            .open(self.record())
            .unwrap()
            .set_modified(std::time::SystemTime::now() - by)
            .unwrap();
    }

    fn wait_for_end(&mut self) {
        let deadline = Instant::now() + PATIENCE;
        while self.child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "rustermd did not end");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A new rustermd at the same socket.
    fn serve_again(&mut self) {
        self.child = serve(&self.dir, &self.socket);
        let deadline = Instant::now() + PATIENCE;
        while DaemonClient::connect(&self.socket).is_err() {
            assert!(Instant::now() < deadline, "rustermd did not start");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn stop(&self) {
        DaemonClient::connect(&self.socket)
            .unwrap()
            .shutdown()
            .unwrap();
    }

    fn signal(&self, signal: libc::c_int) {
        // SAFETY: the process is a child of this test that it has not waited
        // for.
        unsafe { libc::kill(self.child.id() as libc::pid_t, signal) };
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.signal(libc::SIGCONT);
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(pid) = read_pid(&self.pid_file) {
            // SAFETY: plain system calls on a process that this test started.
            unsafe {
                if libc::getpgid(pid) == pid {
                    libc::killpg(pid, libc::SIGKILL);
                }
            }
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn read_pid(file: &Path) -> Option<libc::pid_t> {
    fs::read_to_string(file).ok()?.trim().parse().ok()
}

/// The state that `ps` shows for a process; empty when there is none.
fn state_of(pid: libc::pid_t) -> String {
    let shown = Command::new("/bin/ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let state = String::from_utf8_lossy(&shown.stdout).trim().to_owned();
    // `ps` ends with 1 and says nothing when there is no such process.
    let none = shown.status.code() == Some(1) && shown.stderr.is_empty();
    assert!(none || !state.is_empty(), "ps does not work: {shown:?}");
    state
}

/// A program that has ended keeps its process id until its parent, or the system
/// for an orphan, asks how it ended. It is not alive then, for the app neither.
fn alive(pid: libc::pid_t) -> bool {
    let state = state_of(pid);
    !state.is_empty() && !state.starts_with('Z')
}

/// The window as `main` opens it, and how many shells it started itself.
fn app(socket: &Path) -> (Harness, Arc<AtomicUsize>) {
    let launched = Arc::new(AtomicUsize::new(0));
    let (count, socket) = (Arc::clone(&launched), socket.to_path_buf());
    let mut window = Harness::open(1280., 800., move |wake| {
        let count = Arc::clone(&count);
        rusterm::live_app_auto_daemon(
            move || wake.wake(),
            move || {
                count.fetch_add(1, Ordering::SeqCst);
                Err("no shell in a test".to_owned())
            },
            Clipboard::system(),
            None,
            Arc::new(rusterm::notify::NoopNotifier),
            socket.clone(),
        )
    });
    window.draw();
    window.draw();
    (window, launched)
}

fn texts(window: &Harness) -> String {
    let dom = window.runtime().dom();
    let mut stack = vec![dom.by_id("window").expect("window node")];
    let mut out = String::new();
    while let Some(node) = stack.pop() {
        out.push_str(dom.get(node).unwrap().name());
        out.push('\n');
        stack.extend(dom.children(node));
    }
    out
}

/// The window says that it waits, and it has started no shell.
#[track_caller]
fn assert_waits(window: &Harness, launched: &AtomicUsize) {
    assert_eq!(
        launched.load(Ordering::SeqCst),
        0,
        "the window opened a tab itself"
    );
    let shown = texts(window);
    assert!(shown.contains("Your tabs are still ending"), "{shown}");
}

#[test]
fn a_reopen_during_a_slow_stop_opens_no_tabs() {
    let daemon = Daemon::start();
    daemon.open("/bin/sh", &["-c", STUBBORN, "sh"]);
    daemon.stop();
    // Held still after the stop has begun, so that it takes 12 s.
    std::thread::sleep(Duration::from_millis(500));
    daemon.signal(libc::SIGSTOP);
    let child = daemon.child.id() as libc::pid_t;
    let resume = std::thread::spawn(move || {
        std::thread::sleep(SLOW);
        // SAFETY: the test waits for this thread before it ends the child.
        unsafe { libc::kill(child, libc::SIGCONT) };
    });
    let asked = Instant::now();
    let (window, launched) = app(&daemon.socket);
    let took = asked.elapsed();
    assert_waits(&window, &launched);
    assert!(
        took < Duration::from_secs(5),
        "the window came after {took:?}"
    );
    drop(window);
    resume.join().unwrap();
}

#[test]
fn a_reopen_while_a_claude_of_a_tab_lives_opens_no_tabs() {
    let daemon = Daemon::start();
    let pid = daemon.open_claude("standin", "", 12);
    daemon.stop();
    let (window, launched) = app(&daemon.socket);
    assert!(alive(pid), "the stand-in ended too early to show anything");
    assert_waits(&window, &launched);
}

/// The waiting window with a time limit of its own, and how often it asked to
/// open Rusterm again.
fn waiting(socket: &Path, limit: Duration) -> (Harness, Arc<AtomicUsize>) {
    let relaunched = Arc::new(AtomicUsize::new(0));
    let (count, socket) = (Arc::clone(&relaunched), socket.to_path_buf());
    let mut window = Harness::open(1280., 800., move |wake| {
        let count = Arc::clone(&count);
        rusterm::still_stopping_app(
            move || wake.wake(),
            socket.clone(),
            move || {
                count.fetch_add(1, Ordering::SeqCst);
                true
            },
            limit,
        )
    });
    window.draw();
    window.draw();
    (window, relaunched)
}

#[track_caller]
fn wait_for(window: &mut Harness, mut done: impl FnMut(&Harness) -> bool) {
    let until = Instant::now() + PATIENCE * 2;
    while !done(window) {
        assert!(Instant::now() < until, "timed out: {}", texts(window));
        window.take_wake(Duration::from_millis(20));
        window.draw();
    }
}

#[test]
fn it_goes_on_by_itself_once_after_the_old_programs_have_ended() {
    let daemon = Daemon::start();
    let pid = daemon.open_claude_that_nobody_waits_for(12);
    daemon.stop();
    let record = fs::read_to_string(daemon.record());
    let (mut window, relaunched) = waiting(&daemon.socket, PATIENCE);
    let shown = texts(&window);
    assert!(shown.contains("This can take up to 30 seconds."), "{shown}");
    wait_for(&mut window, |_| relaunched.load(Ordering::SeqCst) == 1);
    assert!(
        !alive(pid),
        "it went on while the program lived: {pid} is {:?}, the record was {record:?}",
        state_of(pid)
    );
    assert!(window.runtime_mut().take_close());
}

/// The time limit and the second screen are for a rustermd that does not end.
#[test]
fn after_the_limit_a_rustermd_that_still_lives_is_said() {
    let daemon = Daemon::start();
    daemon.open("/bin/sh", &["-c", STUBBORN, "sh"]);
    daemon.stop();
    std::thread::sleep(Duration::from_millis(500));
    daemon.signal(libc::SIGSTOP);
    let (mut window, relaunched) = waiting(&daemon.socket, Duration::from_secs(1));
    wait_for(&mut window, |w| texts(w).contains("Check again"));
    let shown = texts(&window);
    assert!(
        shown.contains("If it stays like this, restart your Mac and open Rusterm again."),
        "{shown}"
    );
    assert!(!shown.contains("This can take"), "{shown}");
    window.runtime_mut().activate("stopping-again").unwrap();
    window.draw();
    assert_eq!(relaunched.load(Ordering::SeqCst), 0);
    daemon.signal(libc::SIGCONT);
    wait_for(&mut window, |_| relaunched.load(Ordering::SeqCst) == 1);
}

#[test]
fn a_program_that_lives_on_shuts_nobody_out() {
    let daemon = Daemon::start();
    let pid = daemon.open_claude("standin", "", 60);
    daemon.stop();
    let (mut window, relaunched) = waiting(&daemon.socket, Duration::from_secs(3));
    wait_for(&mut window, |_| relaunched.load(Ordering::SeqCst) == 1);
    assert!(alive(pid));
    assert!(window.runtime_mut().take_close());
}

/// What Claude Code runs in the background lives on by design.
#[test]
fn the_service_and_the_jobs_of_claude_are_not_waited_for() {
    for job in [false, true] {
        let daemon = Daemon::start();
        // `daemon` is the service; a job says in its session file what it is.
        let pid = daemon.open_claude(if job { "standin" } else { "daemon" }, "", 60);
        let sessions = PathBuf::from(std::env::var_os("HOME").unwrap()).join(".claude/sessions");
        let file = sessions.join(format!("{pid}.json"));
        if job {
            fs::create_dir_all(&sessions).unwrap();
            fs::write(&file, format!(r#"{{"kind":"bg","sessionId":"{JOB}"}}"#)).unwrap();
        }
        daemon.stop();
        let (mut window, relaunched) = waiting(&daemon.socket, PATIENCE);
        let asked = Instant::now();
        wait_for(&mut window, |_| relaunched.load(Ordering::SeqCst) == 1);
        assert!(asked.elapsed() < Duration::from_secs(10), "job: {job}");
        assert!(alive(pid), "job: {job}");
        let _ = fs::remove_file(file);
    }
}

#[test]
fn a_record_beside_a_rustermd_that_serves_does_not_block() {
    let daemon = Daemon::start();
    daemon.open("/bin/sh", &["-c", STUBBORN, "sh"]);
    let process = rusterm::old_install::MacProcesses
        .one(daemon.child.id())
        .unwrap();
    fs::write(
        daemon.record(),
        format!("daemon {} {}\n", process.pid, process.started_us),
    )
    .unwrap();
    daemon.age_record(Duration::from_secs(5));
    let (window, launched) = app(&daemon.socket);
    assert_eq!(launched.load(Ordering::SeqCst), 0);
    let shown = texts(&window);
    assert!(!shown.contains("still ending"), "{shown}");
}

#[test]
fn of_two_waiting_windows_only_one_goes_on() {
    let daemon = Daemon::start();
    daemon.open_claude("standin", "", 4);
    daemon.stop();
    let (mut first, one) = waiting(&daemon.socket, PATIENCE);
    let (mut second, two) = waiting(&daemon.socket, PATIENCE);
    let (mut closed_first, mut closed_second) = (false, false);
    let until = Instant::now() + PATIENCE;
    while !(closed_first && closed_second) {
        assert!(Instant::now() < until, "timed out");
        for window in [&mut first, &mut second] {
            window.take_wake(Duration::from_millis(20));
            window.draw();
        }
        closed_first |= first.runtime_mut().take_close();
        closed_second |= second.runtime_mut().take_close();
    }
    assert_eq!(one.load(Ordering::SeqCst) + two.load(Ordering::SeqCst), 1);
}

#[test]
fn a_record_that_cannot_be_written_is_said() {
    let daemon = Daemon::start();
    // A folder with a file in it cannot be replaced by the record.
    fs::create_dir_all(daemon.record().join("full")).unwrap();
    let done = Command::new(env!("CARGO_BIN_EXE_rusterm"))
        .args(["daemon", "stop", "--socket"])
        .arg(&daemon.socket)
        .alone()
        .env("HOME", &daemon.dir)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&done.stderr);
    assert!(
        said.contains("the stop of rustermd is not recorded"),
        "{said}"
    );
    assert!(done.status.success(), "{said}");
}

/// A conversation that another `claude` still has is not resumed.
#[test]
fn the_conversation_of_a_program_that_lives_on_is_not_resumed() {
    let mut daemon = Daemon::start();
    let pid = daemon.open_claude("standin", &format!("--resume {ID}"), 60);
    daemon.stop();
    daemon.wait_for_end();
    daemon.age_record(Duration::from_secs(31));
    daemon.serve_again();
    let file = daemon.dir.join("workspaces.json");
    let folder = daemon.dir.to_str().unwrap();
    fs::write(
        &file,
        format!(
            r#"{{"version":1,"selected":0,"workspaces":[{{"name":"home","folder":"{folder}",
            "selected":0,"tabs":[{{"folder":"{folder}","program":"claude",
            "claude_session_id":"{ID}"}}]}}]}}"#
        ),
    )
    .unwrap();
    // Its shells find no `claude`, so a resume that is typed runs nothing.
    let (socket, kept) = (daemon.socket.clone(), file.clone());
    let home = daemon.dir.clone();
    let mut window = Harness::open(1280., 800., move |wake| {
        let home = home.clone();
        rusterm::live_app_auto_daemon(
            move || wake.wake(),
            move || {
                let mut options = SpawnOptions::new("/bin/sh", &home).env("PATH", "/usr/bin:/bin");
                options.alone();
                Ok(rusterm::Launch {
                    options,
                    fallback: false,
                })
            },
            Clipboard::system(),
            Some(kept.clone()),
            Arc::new(rusterm::notify::NoopNotifier),
            socket.clone(),
        )
    });
    // The tab keeps the conversation as one that waits.
    let waits = format!(r#""waiting_claude_session_id":"{ID}""#);
    wait_for(&mut window, |_| {
        fs::read_to_string(&file).is_ok_and(|text| text.replace([' ', '\n'], "").contains(&waits))
    });
    assert!(alive(pid));
}

#[test]
fn close_window_stops_and_opens_nothing() {
    let daemon = Daemon::start();
    let pid = daemon.open("/bin/sh", &["-c", STUBBORN, "sh"]);
    daemon.stop();
    let (mut window, relaunched) = waiting(&daemon.socket, PATIENCE);
    window.runtime_mut().activate("stopping-close").unwrap();
    window.draw();
    assert!(window.runtime_mut().take_close());
    assert!(alive(pid));
    assert_eq!(relaunched.load(Ordering::SeqCst), 0);
}

/// Draws until the window says `words`, pressing the stop button again when
/// the look for Claude sessions asks for it.
#[track_caller]
fn press_until(window: &mut Harness, words: &str) {
    let until = Instant::now() + PATIENCE * 2;
    while !texts(window).contains(words) {
        assert!(Instant::now() < until, "timed out: {}", texts(window));
        if window.runtime().dom().by_id("stop-confirm").is_some() {
            // Disabled while it checks; then this does nothing.
            let _ = window.runtime_mut().activate("stop-confirm");
        }
        window.take_wake(Duration::from_millis(20));
        window.draw();
    }
}

/// The quit dialog of a window over a real rustermd, and "stop all" pressed
/// after `held` was done to rustermd.
fn press_stop_all(daemon: &Daemon, held: bool) -> Harness {
    let (mut window, _) = app(&daemon.socket);
    assert!(!window.runtime_mut().request_close().unwrap());
    window.draw();
    if held {
        // What the window still has to draw is drawn first: it asks rustermd
        // for the screen on the thread that draws, stop or no stop, and so
        // freezes with a rustermd that does not answer (#174). Only the stop
        // itself is looked at here.
        let quiet = Instant::now() + Duration::from_secs(2);
        while Instant::now() < quiet {
            window.take_wake(Duration::from_millis(20));
            window.draw();
        }
        daemon.signal(libc::SIGSTOP);
    }
    window.runtime_mut().activate("quit-stop-all").unwrap();
    window.draw();
    press_until(
        &mut window,
        "Stopping rustermd… This can take up to 30 seconds.",
    );
    window
}

#[test]
fn stop_all_and_quit_closes_once_rustermd_has_stopped() {
    let daemon = Daemon::start();
    let pid = daemon.open("/bin/sh", &["-c", STUBBORN, "sh"]);
    let mut window = press_stop_all(&daemon, false);
    assert!(!window.runtime_mut().take_close(), "closed before the stop");
    wait_for(&mut window, |_| !alive(pid));
    let until = Instant::now() + PATIENCE;
    while !window.runtime_mut().take_close() {
        assert!(Instant::now() < until, "timed out: {}", texts(&window));
        window.take_wake(Duration::from_millis(20));
        window.draw();
    }
}

#[test]
fn a_rustermd_that_does_not_answer_traps_nobody_and_stops_nothing_later() {
    let daemon = Daemon::start();
    let pid = daemon.open("/bin/sh", &["-c", STUBBORN, "sh"]);
    let pressed = Instant::now();
    let mut window = press_stop_all(&daemon, true);
    // The window still draws and answers, and does not close meanwhile.
    assert!(window.runtime().dom().by_id("stop-confirm").is_none());
    assert!(window.runtime().dom().by_id("stop-cancel").is_none());
    let asked = Instant::now();
    assert!(!window.runtime_mut().request_close().unwrap());
    window.draw();
    assert!(
        asked.elapsed() < Duration::from_secs(2),
        "the window is stuck"
    );
    assert!(!window.runtime_mut().take_close());

    wait_for(&mut window, |w| {
        texts(w).contains("Could not stop rustermd")
    });
    assert!(pressed.elapsed() >= Duration::from_secs(30));
    assert!(!window.runtime_mut().take_close(), "closed without a stop");

    // Cancel, close the window as usual, and keep the sessions.
    window.runtime_mut().activate("stop-cancel").unwrap();
    window.draw();
    assert!(!window.runtime_mut().request_close().unwrap());
    window.draw();
    window.runtime_mut().activate("quit-detach").unwrap();
    assert!(window.runtime_mut().take_close());
    daemon.signal(libc::SIGCONT);
    std::thread::sleep(Duration::from_secs(3));
    assert!(alive(pid), "a stop arrived later");
    assert!(DaemonClient::connect(&daemon.socket).is_ok());
}
