//! Bounded, cancellable subprocesses. Never pass prompts or inherited secrets in argv.
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::{error, Result};

pub fn command(path: &Path, cwd: &Path) -> Command {
    let mut cmd = Command::new(path);
    cmd.env_clear().current_dir(cwd);
    for name in [
        "HOME",
        "USER",
        "LOGNAME",
        "LANG",
        "TMPDIR",
        "__CF_USER_TEXT_ENCODING",
    ] {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
    let home = std::env::var("HOME").unwrap_or_default();
    cmd.env("PATH",format!("{home}/.local/bin:{home}/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"))
        .env("PWD",cwd).env("LC_CTYPE","UTF-8").env("GIT_TERMINAL_PROMPT","0")
        .env(crate::names::var!("HIVE_WORKER"),"1");
    cmd
}

pub struct Output {
    pub status: ExitStatus,
    pub stdout: String,
    pub stderr: String,
}

const LIMIT: usize = 64 * 1024;
fn append_tail(tail: &mut Vec<u8>, bytes: &[u8]) {
    tail.extend_from_slice(bytes);
    if tail.len() > LIMIT {
        tail.drain(..tail.len() - LIMIT);
    }
}

fn nonblocking(fd: &impl AsRawFd) -> Result<()> {
    // SAFETY: these privately held pipe ends stay open during both fcntls.
    unsafe {
        let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return Err(error(io::Error::last_os_error()));
        }
    }
    Ok(())
}

fn drain(stream: &mut impl Read, mut emit: impl FnMut(&[u8])) -> Result<bool> {
    let mut buf = [0; 16384];
    // Give cancellation and the opposite pipe a turn even for a noisy worker.
    for _ in 0..64 {
        match stream.read(&mut buf) {
            Ok(0) => return Ok(true),
            Ok(n) => emit(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(error(e)),
        }
    }
    Ok(false)
}

/// Read both pipes while writing stdin. The group belongs only to this attempt;
/// an inherited pipe held by a background child must never stall completion.
pub fn run(
    cmd: &mut Command,
    mut input: &[u8],
    timeout: Duration,
    cancel: &AtomicBool,
    mut observe: impl FnMut(bool, &[u8]),
) -> Result<Output> {
    if cancel.load(Ordering::Acquire) {
        return Err("Cancelled".into());
    }
    crate::open_files::restore(cmd);
    let mut child = cmd
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Cannot launch {}: {e}", cmd.get_program().to_string_lossy()))?;
    let start = Instant::now();
    let mut stdin = child.stdin.take();
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut exited = None;
    let result = (|| {
        nonblocking(stdin.as_ref().unwrap())?;
        nonblocking(&out)?;
        nonblocking(&err)?;
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err("Cancelled".into());
            }
            if start.elapsed() >= timeout {
                return Err(format!("Timed out after {}s", timeout.as_secs()));
            }
            if !input.is_empty() {
                match stdin.as_mut().unwrap().write(input) {
                    Ok(n) => input = &input[n..],
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                        ) => {}
                    Err(e) if e.kind() == io::ErrorKind::BrokenPipe => input = &[],
                    Err(e) => return Err(error(e)),
                }
            }
            if input.is_empty() {
                stdin.take();
            }
            let finished = child.try_wait().map_err(error)?;
            let out_eof = drain(&mut out, |s| {
                append_tail(&mut stdout, s);
                observe(false, s)
            })?;
            let err_eof = drain(&mut err, |s| {
                append_tail(&mut stderr, s);
                observe(true, s)
            })?;
            if let Some(status) = finished {
                // Reaping and EOF can arrive in separate scheduler slices. A
                // concurrent fork may also briefly hold a CLOEXEC pipe open.
                // Drain trailing events but never wait forever on a grandchild.
                if !out_eof || !err_eof {
                    if exited.get_or_insert_with(Instant::now).elapsed()
                        < Duration::from_millis(500)
                    {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    return Err("Worker left an output pipe open".into());
                }
                return Ok(Output {
                    status,
                    stdout: String::from_utf8_lossy(&stdout).into_owned(),
                    stderr: String::from_utf8_lossy(&stderr).into_owned(),
                });
            }
            std::thread::sleep(Duration::from_millis(if input.is_empty() { 15 } else { 2 }));
        }
    })();
    if result.is_err() {
        // SAFETY: the child was spawned in a fresh process group with this leader.
        unsafe {
            libc::kill(-(child.id() as i32), libc::SIGKILL);
        }
        let _ = child.wait();
    }
    result
}

pub fn excerpt(text: &str, limit: usize) -> String {
    clean(text, limit, false)
}

/// Like [`excerpt`], but keeps the tabs that source code depends on.
pub fn excerpt_code(text: &str, limit: usize) -> String {
    clean(text, limit, true)
}

fn clean(text: &str, limit: usize, tabs: bool) -> String {
    let mut safe = String::new();
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        if [
            "bearer ",
            "authorization:",
            "token=",
            "password=",
            "api_key",
            "sk-ant-",
            "sk-proj-",
            "glpat-",
            "ghp_",
            "ya29.",
            "private key-----",
        ]
        .iter()
        .any(|p| lower.contains(p))
        {
            safe.push_str("[redacted]");
        } else {
            safe.extend(
                line.chars()
                    .filter(|c| !c.is_control() || (tabs && *c == '\t'))
                    .take(limit),
            );
        }
        safe.push('\n');
        if safe.len() >= limit {
            break;
        }
    }
    safe.truncate(safe.floor_char_boundary(limit.min(safe.len())));
    safe.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_worker_keeps_the_limit_of_open_files_that_rustermd_got() {
        const NAME: &str =
            "hive::process::tests::a_worker_keeps_the_limit_of_open_files_that_rustermd_got";
        const INNER: &str = "OPEN_FILES_TEST_INNER";
        // The limit belongs to the whole process, so this runs in its own.
        if std::env::var_os(INNER).is_none() {
            let out = Command::new("/bin/sh")
                .args(["-c", "ulimit -Sn 256 && exec \"$0\" --exact \"$1\""])
                .arg(std::env::current_exe().unwrap())
                .arg(NAME)
                .env(INNER, "1")
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && text.contains("1 passed"), "{text}");
            return;
        }
        crate::open_files::raise().unwrap();
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: the pointer is to a valid `rlimit`.
        assert_eq!(
            unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) },
            0
        );
        assert_eq!(limit.rlim_cur, 1_024, "raised for this process");

        let mut c = command(Path::new("/bin/sh"), Path::new("/"));
        c.args(["-c", "ulimit -Sn"]);
        let cancel = AtomicBool::new(false);
        let out = run(&mut c, &[], Duration::from_secs(5), &cancel, |_, _| {}).unwrap();

        assert_eq!(out.stdout.trim(), "256");
    }
    #[test]
    fn bounds_output_drains_both_pipes_and_never_drops_stdin() {
        let mut c = command(Path::new("/bin/sh"), Path::new("/"));
        c.args(["-c", "head -c 150000 /dev/zero >&2; cat; echo FIN"]);
        let input = vec![b'X'; 180000];
        let mut written = 0;
        let out = run(
            &mut c,
            &input,
            Duration::from_secs(5),
            &AtomicBool::new(false),
            |err, bytes| {
                if !err {
                    written += bytes.len()
                }
            },
        )
        .unwrap();
        assert!(out.status.success());
        assert_eq!(written, input.len() + 4);
        assert!(out.stdout.ends_with("FIN\n"));
        assert_eq!(out.stderr.len(), LIMIT);
        assert_eq!(out.stdout.len(), LIMIT);
    }
    #[test]
    fn terminates_slow_and_cancelled_commands_and_redacts_output() {
        let cancelled = AtomicBool::new(true);
        let mut cmd = command(Path::new("/bin/sleep"), Path::new("/"));
        cmd.arg("30");
        assert!(run(&mut cmd, &[], Duration::ZERO, &cancelled, |_, _| {})
            .err()
            .unwrap()
            .contains("Cancelled"));
        cancelled.store(false, Ordering::Release);
        let err = run(
            &mut cmd,
            &[],
            Duration::from_millis(80),
            &cancelled,
            |_, _| {},
        )
        .err()
        .unwrap();
        assert!(err.contains("Timed out"));
        assert_eq!(
            excerpt("Authorization: Bearer test\nOK", 128),
            "[redacted]\nOK"
        );
        assert_eq!(excerpt("流程完成", 7), "流程");
    }

    #[test]
    fn drains_late_writes_but_does_not_wait_on_an_orphan() {
        let execute = |script: &str| {
            let mut cmd = command(Path::new("/bin/sh"), Path::new("/"));
            cmd.args(["-c", script]);
            run(
                &mut cmd,
                &[],
                Duration::from_secs(3),
                &AtomicBool::new(false),
                |_, _| {},
            )
        };
        assert_eq!(
            execute("(sleep .06; echo trailing) &").unwrap().stdout,
            "trailing\n"
        );
        assert!(execute("sleep 10 &").err().unwrap().contains("pipe"));
    }
}
