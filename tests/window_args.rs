//! The real program with an unknown argument. It runs with its own `HOME` and
//! its own sockets, so it can reach neither the user's data nor a running app.
#[path = "support/home.rs"]
mod home;

use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

#[path = "support/rusterm_bin.rs"]
mod rusterm_bin;

/// A temporary `HOME` with its own sockets, removed when the test ends.
struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "rusterm-window-args-{label}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).expect("create the test home");
        Self { root }
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn control_socket(&self) -> PathBuf {
        self.root.join("control.sock")
    }

    fn pty_socket(&self) -> PathBuf {
        self.root.join("pty.sock")
    }

    fn run(&self, args: &[&str]) -> Run {
        let mut child = rusterm_bin::command(env!("CARGO_BIN_EXE_rusterm"))
            .args(args)
            .env("HOME", self.home())
            .env("RUSTERM_SOCKET", self.control_socket())
            .env("RUSTERM_PTY_SOCKET", self.pty_socket())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start the built program");
        let status = wait_or_kill(&mut child, Duration::from_secs(20));
        let mut out = String::new();
        let mut err = String::new();
        if let Some(mut stdout) = child.stdout.take() {
            use std::io::Read;
            let _ = stdout.read_to_string(&mut out);
        }
        if let Some(mut stderr) = child.stderr.take() {
            use std::io::Read;
            let _ = stderr.read_to_string(&mut err);
        }
        Run { status, out, err }
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

struct Run {
    status: Option<ExitStatus>,
    out: String,
    err: String,
}

/// Waits for the child. A child that is still running after `limit` is
/// killed, so a window that opens by mistake cannot stay on the desktop.
fn wait_or_kill(child: &mut Child, limit: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn nothing_touched(sandbox: &Sandbox) -> bool {
    let leaves = |path: &Path| path.exists();
    !leaves(&sandbox.home().join("Library"))
        && !leaves(&sandbox.control_socket())
        && !leaves(&sandbox.pty_socket())
}

#[test]
fn an_unknown_argument_exits_2_and_opens_and_touches_nothing() {
    let sandbox = Sandbox::new("unknown");
    let run = sandbox.run(&["--list"]);
    assert_eq!(
        run.status.and_then(|s| s.code()),
        Some(2),
        "the program must end with exit code 2 (stderr: {})",
        run.err
    );
    assert!(run.err.contains("unknown argument '--list'"), "{}", run.err);
    assert!(run.err.contains("Usage:"), "{}", run.err);
    assert!(run.out.is_empty(), "{}", run.out);
    assert!(nothing_touched(&sandbox), "a file or socket was created");
}

#[test]
fn help_and_version_still_work_with_their_own_home() {
    let sandbox = Sandbox::new("help");
    for flag in ["--help", "--version"] {
        let run = sandbox.run(&[flag]);
        assert_eq!(
            run.status.and_then(|s| s.code()),
            Some(0),
            "{flag} (stderr: {})",
            run.err
        );
        assert!(!run.out.is_empty(), "{flag} prints nothing");
    }
    assert!(nothing_touched(&sandbox), "a file or socket was created");
}
