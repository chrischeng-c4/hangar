//! Runs git for the app and for `wt new`: it asks for nothing, it has a time
//! limit, and only one worktree at a time is made in a repository. The rules
//! are in `docs/window-and-rustermd.md`.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const LOOK_AGAIN: Duration = Duration::from_millis(10);
/// How long git has to clean up after it was asked to stop.
const CLEANS_UP: Duration = Duration::from_secs(3);
/// A program that git left behind can hold a pipe open.
const LAST_WORDS: Duration = Duration::from_secs(2);

/// When all git calls of one command have to be done.
#[derive(Clone, Copy)]
pub(crate) struct Limit {
    whole: Duration,
    end: Instant,
}

impl Limit {
    pub(crate) fn of(whole: Duration) -> Self {
        Self {
            whole,
            end: Instant::now() + whole,
        }
    }

    fn is_over(&self) -> bool {
        Instant::now() >= self.end
    }
}

/// Runs git in `dir` and returns what it printed. Nothing is ever asked for.
pub(crate) fn git(
    env: &[(OsString, OsString)],
    dir: &Path,
    args: &[&OsStr],
    limit: Option<Limit>,
) -> Result<String, String> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("GIT_TERMINAL_PROMPT", "0")
        // No translation, also of what git writes into its folder. `LC_ALL`
        // would also take the character set from the hooks.
        .env("LANGUAGE", "C")
        .env("GIT_ASKPASS", "/usr/bin/false")
        .env("SSH_ASKPASS", "/usr/bin/false")
        .env("SSH_ASKPASS_REQUIRE", "force");
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
    ] {
        command.env_remove(name);
    }
    command.envs(env.iter().map(|(k, v)| (k, v)));
    // SAFETY: `setsid` is async-signal-safe. Without a terminal of its own, ssh
    // cannot ask on that of the caller, and the group can be ended as one.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("cannot run git: {e}"))?;
    let out = drain(child.stdout.take().expect("piped"));
    let err = drain(child.stderr.take().expect("piped"));
    let Some(status) = wait(&mut child, limit.map(|l| l.end)).map_err(|e| e.to_string())? else {
        stop(&mut child);
        let whole = limit.map_or(0, |l| l.whole.as_secs());
        return Err(format!("it took longer than {whole} seconds"));
    };
    let read = |pipe: mpsc::Receiver<Vec<u8>>| {
        let bytes = pipe.recv_timeout(LAST_WORDS).unwrap_or_default();
        String::from_utf8_lossy(&bytes).trim().to_owned()
    };
    let (out, err) = (read(out), read(err));
    if status.success() {
        Ok(out)
    } else if err.is_empty() {
        Err(format!("git ended with {status}"))
    } else {
        Err(err)
    }
}

fn drain(mut pipe: impl Read + Send + 'static) -> mpsc::Receiver<Vec<u8>> {
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = pipe.read_to_end(&mut bytes);
        let _ = send.send(bytes);
    });
    receive
}

/// `None` when it still runs at `end`.
fn wait(child: &mut Child, end: Option<Instant>) -> io::Result<Option<ExitStatus>> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if end.is_some_and(|end| Instant::now() >= end) {
            return Ok(None);
        }
        thread::sleep(LOOK_AGAIN);
    }
}

/// Ends git and what it started. After SIGTERM git removes a worktree that it
/// has not finished, after SIGKILL it cannot.
fn stop(child: &mut Child) {
    let group = -(child.id() as libc::pid_t);
    // SAFETY: the group that `setsid` made for this child, which is not yet
    // reaped.
    unsafe { libc::kill(group, libc::SIGTERM) };
    if !matches!(
        wait(child, Some(Instant::now() + CLEANS_UP)),
        Ok(Some(_status))
    ) {
        // SAFETY: as above.
        unsafe { libc::kill(group, libc::SIGKILL) };
        let _ = child.wait();
    }
}

/// Held while a worktree is made. It ends with the file.
pub(crate) struct Making(#[allow(dead_code)] File);

/// Waits until no other worktree is made in the repository with this common
/// git folder, here or in another process. The lock writes nothing. The file is
/// close-on-exec, so what git starts does not hold it.
pub(crate) fn one_worktree_at_a_time(common: &Path, limit: Limit) -> Result<Making, String> {
    let folder =
        File::open(common).map_err(|e| format!("cannot open {}: {e}", common.display()))?;
    loop {
        // SAFETY: the file is open.
        if unsafe { libc::flock(folder.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(Making(folder));
        }
        match io::Error::last_os_error() {
            error if error.kind() == io::ErrorKind::WouldBlock => {}
            error if error.kind() == io::ErrorKind::Interrupted => continue,
            // A disk without locks. git itself still refuses a folder twice.
            _ => return Ok(Making(folder)),
        }
        if limit.is_over() {
            return Err(format!(
                "another worktree of this repository is being made; it took longer than {} seconds",
                limit.whole.as_secs()
            ));
        }
        thread::sleep(LOOK_AGAIN * 5);
    }
}
