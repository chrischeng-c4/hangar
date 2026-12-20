//! Opening the app while the old `hangard` is still stopping (issue #175).
//!
//! Each test starts the real program as a child process with its own `HOME`
//! and socket, so no other `hangard` of this Mac is touched.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Once};
use std::time::{Duration, Instant};

use hangar::daemon::SpawnSessionRequest;
use hangar::daemon_client::DaemonClient;
use hangar::terminal::SpawnOptions;
use surface_platform::Clipboard;
use weave_desktop::testing::Harness;

const PATIENCE: Duration = Duration::from_secs(30);
/// How long the slow stop takes: longer than the window waits for an answer
/// (10 s) and tries again (500 ms).
const SLOW: Duration = Duration::from_secs(12);

static SEQ: AtomicU64 = AtomicU64::new(0);

/// Ignores the hangup, writes its process id to `$1` and lives for 12 s.
const CLAUDE: &str = "#!/bin/sh\ntrap '' HUP\necho $$ > \"$1.new\"; mv \"$1.new\" \"$1\"\n\
                      /bin/sleep 12\n";

/// Ignores the hangup, so a stop takes its whole grace time.
const STUBBORN: &str = "trap '' HUP; echo $$ > \"$1.new\"; mv \"$1.new\" \"$1\"; \
                        while :; do /bin/sleep 0.2; done";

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
        let child = Command::new(env!("CARGO_BIN_EXE_hangar"))
            .args(["daemon", "serve", "--socket"])
            .arg(&socket)
            .env_clear()
            .env("HOME", &dir)
            .env("TMPDIR", &dir)
            .env("PATH", "/usr/bin:/bin")
            .current_dir(&dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pid_file = dir.join("pid");
        let daemon = Self {
            dir,
            socket,
            child,
            pid_file,
        };
        let deadline = Instant::now() + PATIENCE;
        while DaemonClient::connect(&daemon.socket).is_err() {
            assert!(Instant::now() < deadline, "hangard did not start");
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
        options.inherit_env = false;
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

fn alive(pid: libc::pid_t) -> bool {
    // SAFETY: signal 0 only checks.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// The window as `main` opens it, and how many shells it started itself.
fn app(socket: &Path) -> (Harness, Arc<AtomicUsize>) {
    let launched = Arc::new(AtomicUsize::new(0));
    let (count, socket) = (Arc::clone(&launched), socket.to_path_buf());
    let mut window = Harness::open(1280., 800., move |wake| {
        let count = Arc::clone(&count);
        hangar::live_app_auto_daemon(
            move || wake.wake(),
            move || {
                count.fetch_add(1, Ordering::SeqCst);
                Err("no shell in a test".to_owned())
            },
            Clipboard::system(),
            None,
            Arc::new(hangar::notify::NoopNotifier),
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
    let claude = daemon.dir.join("claude");
    fs::write(&claude, CLAUDE).unwrap();
    // Its own process group, as a job of an interactive shell has: hangard
    // ends without it.
    let pid = daemon.open(
        "/bin/bash",
        &[
            "-c",
            "set -m; /bin/sh \"$0\" \"$1\" </dev/null >/dev/null 2>&1 & wait",
            claude.to_str().unwrap(),
        ],
    );
    daemon.stop();
    let (window, launched) = app(&daemon.socket);
    assert!(alive(pid), "the stand-in ended too early to show anything");
    assert_waits(&window, &launched);
}

/// The waiting window with a time limit of its own, and how often it asked to
/// open Hangar again.
fn waiting(socket: &Path, limit: Duration) -> (Harness, Arc<AtomicUsize>) {
    let relaunched = Arc::new(AtomicUsize::new(0));
    let (count, socket) = (Arc::clone(&relaunched), socket.to_path_buf());
    let mut window = Harness::open(1280., 800., move |wake| {
        let count = Arc::clone(&count);
        hangar::still_stopping_app(
            move || wake.wake(),
            socket.clone(),
            move || {
                count.fetch_add(1, Ordering::SeqCst);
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
    let until = Instant::now() + PATIENCE;
    while !done(window) {
        assert!(Instant::now() < until, "timed out: {}", texts(window));
        window.take_wake(Duration::from_millis(20));
        window.draw();
    }
}

#[test]
fn it_goes_on_by_itself_once_after_the_old_programs_have_ended() {
    let daemon = Daemon::start();
    let claude = daemon.dir.join("claude");
    fs::write(&claude, CLAUDE).unwrap();
    let pid = daemon.open(
        "/bin/bash",
        &[
            "-c",
            "set -m; /bin/sh \"$0\" \"$1\" </dev/null >/dev/null 2>&1 & wait",
            claude.to_str().unwrap(),
        ],
    );
    daemon.stop();
    let (mut window, relaunched) = waiting(&daemon.socket, Duration::from_secs(1));
    let shown = texts(&window);
    assert!(shown.contains("This can take up to 30 seconds."), "{shown}");
    assert!(!shown.contains("Check again"), "{shown}");

    // After the time limit, with the program still there.
    wait_for(&mut window, |w| texts(w).contains("Check again"));
    let shown = texts(&window);
    assert!(
        shown.contains("If it stays like this, restart your Mac and open Hangar again."),
        "{shown}"
    );
    assert!(!shown.contains("This can take"), "{shown}");
    window.runtime_mut().activate("stopping-again").unwrap();
    window.draw();
    assert!(alive(pid));
    assert_eq!(relaunched.load(Ordering::SeqCst), 0);

    wait_for(&mut window, |_| relaunched.load(Ordering::SeqCst) == 1);
    assert!(!alive(pid), "it went on while the program lived");
    assert!(window.runtime_mut().take_close());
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
