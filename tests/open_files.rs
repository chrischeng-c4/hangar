//! `rustermd` opens many tabs under the limit of open files that macOS gives
//! an app, and does not pass its own higher limit on (issue #192).
//!
//! Each test starts the real program as a child process with its own `HOME`
//! and socket, so no other `rustermd` of this Mac is touched.

#[path = "support/home.rs"]
mod home;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use home::Alone;
use rusterm::daemon::SpawnSessionRequest;
use rusterm::daemon_client::DaemonClient;
use rusterm::terminal::SpawnOptions;

const PATIENCE: Duration = Duration::from_secs(30);

static SEQ: AtomicU64 = AtomicU64::new(0);

/// Writes its soft and hard limit to `$1` and stays.
const TELLS_LIMITS: &str = "echo \"$(ulimit -Sn) $(ulimit -Hn)\" > \"$1.new\"; \
                            mv \"$1.new\" \"$1\"; exec /bin/sleep 120";

struct Daemon {
    dir: PathBuf,
    socket: PathBuf,
    child: Child,
}

impl Daemon {
    /// Starts `rustermd` after the shell command `limit`.
    fn start(limit: &str) -> Self {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        // Short, because the path of a socket has a small limit.
        let dir = PathBuf::from(format!("/tmp/hg-files-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("pty.sock");
        let child = Command::new("/bin/sh")
            .arg("-c")
            .arg(format!("{limit} && exec \"$0\" \"$@\""))
            .arg(env!("CARGO_BIN_EXE_rusterm"))
            .args(["daemon", "serve", "--socket"])
            .arg(&socket)
            .alone()
            .env("HOME", &dir)
            .env("TMPDIR", &dir)
            .env("PATH", "/usr/bin:/bin")
            .current_dir(&dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(fs::File::create(dir.join("stderr")).unwrap())
            .spawn()
            .unwrap();
        let daemon = Self { dir, socket, child };
        wait_for("rustermd did not start", || {
            DaemonClient::connect(&daemon.socket).ok()
        });
        daemon
    }

    fn open(&self, client: &DaemonClient, program: &Path, file: &Path) -> Result<(), String> {
        let mut options = SpawnOptions::new(program, "/")
            .args(["-c", TELLS_LIMITS, "sh", file.to_str().unwrap()])
            .env("PATH", "/usr/bin:/bin");
        options.alone();
        let request = SpawnSessionRequest::from_options("files".into(), options, false);
        client
            .spawn_session(request)
            .map(|_| ())
            .map_err(|err| err.to_string())
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        // It ends the programs of its tabs first.
        let _ = DaemonClient::connect(&self.socket).and_then(|client| client.shutdown());
        let deadline = Instant::now() + PATIENCE;
        while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn wait_for<T>(problem: &str, mut ready: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + PATIENCE;
    loop {
        if let Some(value) = ready() {
            return value;
        }
        assert!(Instant::now() < deadline, "{problem}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn limits_in(file: &Path) -> String {
    wait_for("the program did not write its limits", || {
        fs::read_to_string(file).ok()
    })
    .trim()
    .to_owned()
}

/// What a program sees that was started like `rustermd`, but without it.
fn limits_after(limit: &str) -> String {
    let out = Command::new("/bin/sh")
        .arg("-c")
        .arg(format!("{limit} && echo \"$(ulimit -Sn) $(ulimit -Hn)\""))
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

#[test]
fn a_hundred_tabs_run_under_the_limit_of_an_app() {
    const TABS: usize = 100;
    let daemon = Daemon::start("ulimit -Sn 256");
    let client = DaemonClient::connect(&daemon.socket).unwrap();
    let file = |n: usize| daemon.dir.join(format!("limits-{n}"));

    for n in 0..TABS {
        if let Err(err) = daemon.open(&client, Path::new("/bin/sh"), &file(n)) {
            panic!("tab {} did not open: {err}", n + 1);
        }
    }

    let expected = limits_after("ulimit -Sn 256");
    assert!(expected.starts_with("256 "), "{expected}");
    for n in 0..TABS {
        assert_eq!(limits_in(&file(n)), expected, "tab {}", n + 1);
    }
    let sessions = client.status().unwrap().sessions;
    assert_eq!(sessions.len(), TABS);
    // SAFETY: signal 0 only checks.
    let running = |pid: u32| unsafe { libc::kill(pid as libc::pid_t, 0) } == 0;
    assert!(sessions.iter().all(|s| s.pid.is_some_and(running)));
}

#[test]
fn the_rush_daemon_keeps_the_limit_that_rustermd_got() {
    let daemon = Daemon::start("ulimit -Sn 256");
    let told = daemon.dir.join("rush-limits");
    let rush = daemon.dir.join("rush");
    // A stand-in: as a daemon it writes its limits, as a shell it is `sh`.
    // It ends at once, so it is started again and may run twice at a time.
    fs::write(
        &rush,
        format!(
            "#!/bin/sh\nif [ \"$1\" = --daemon ]; then\n\
             echo \"$(ulimit -Sn) $(ulimit -Hn)\" > '{0}.new.'$$; mv '{0}.new.'$$ '{0}'; exit\n\
             fi\nexec /bin/sh \"$@\"\n",
            told.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&rush, fs::Permissions::from_mode(0o755)).unwrap();
    let client = DaemonClient::connect(&daemon.socket).unwrap();

    let tab = daemon.dir.join("tab-limits");
    daemon.open(&client, &rush, &tab).unwrap();

    let expected = limits_after("ulimit -Sn 256");
    assert_eq!(limits_in(&told), expected);
    assert_eq!(limits_in(&tab), expected);
}

#[test]
fn a_limit_that_cannot_be_raised_is_reported_and_rustermd_runs() {
    let daemon = Daemon::start("ulimit -Hn 256 -Sn 256");
    let client = DaemonClient::connect(&daemon.socket).unwrap();

    let tab = daemon.dir.join("tab-limits");
    daemon.open(&client, Path::new("/bin/sh"), &tab).unwrap();

    assert_eq!(limits_in(&tab), "256 256");
    let stderr = fs::read_to_string(daemon.dir.join("stderr")).unwrap();
    assert!(
        stderr.contains("open files") && stderr.contains("256"),
        "{stderr:?}"
    );
}
