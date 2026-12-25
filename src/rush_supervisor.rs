// Runs on the single RushBridge polling thread, never on the UI or PTY threads.
use super::*;
use crate::build_info::{ask_revision, limit, Late};
#[cfg(test)]
use crate::build_info::{revision, TEST_LIMIT};
use serde_json::{json, Value};

/// How often the versions are compared.
const COMPARE: Duration = Duration::from_secs(30);
/// How soon a program that did not answer in time is asked again. The wait
/// doubles while it stays silent.
const ASK_AGAIN: Duration = Duration::from_secs(2);
/// How many waits are shorter than [`COMPARE`]: 2, 4, 8 and 16 s.
const SHORT_WAITS: u32 = 4;

/// The time. A test puts it ahead with [`AHEAD`] in place of waiting.
fn now() -> Instant {
    #[cfg(test)]
    return Instant::now() + AHEAD.get();
    #[cfg(not(test))]
    Instant::now()
}
/// Whether the time of a step is over. With [`HELD`] it is over when that file
/// is there, and not before, so that a test does not depend on the machine.
fn over(until: Instant) -> bool {
    #[cfg(test)]
    if let Some(held) = HELD.with_borrow(Clone::clone) {
        return held.exists();
    }
    now() >= until
}
#[cfg(test)]
thread_local! {
    static AHEAD: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) };
    static HELD: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[derive(Default)]
pub(super) struct Supervisor {
    pub(super) active_id: String,
    check: Option<Instant>,
    /// How long after `check` the next one comes.
    wait: Duration,
    /// How many times in a row a program did not answer in time.
    late: u32,
    state: String,
    failed: bool,
}
fn rpc(dir: &Path, op: &str, pid: u32) -> bool {
    rpc_roundtrip(dir, &json!({"op":op,"pid":pid}))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .is_some_and(|v| v["ok"] == true)
}
fn start(dir: &Path, path: &Path, sha: &str, candidate: bool) -> bool {
    let mut command = Command::new(path);
    command
        .arg("--daemon")
        .args(candidate.then_some("--candidate"))
        .arg("--dir")
        .arg(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    crate::open_files::restore(&mut command);
    let Ok(mut child) = command.spawn() else {
        return false;
    };
    let until = now() + limit(Duration::from_secs(5));
    while !over(until) {
        if !matches!(child.try_wait(), Ok(None)) {
            return false;
        }
        if let Ok(s) = fetch_status(dir) {
            if s.ok && s.state_ok && s.daemon_pid == child.id() && s.build["build_id"] == sha {
                if candidate
                    && (!s.candidate || !rpc(dir, "activate", s.daemon_pid))
                    && !fetch_status(dir)
                        .is_ok_and(|v| v.daemon_pid == child.id() && v.state_ok && !v.candidate)
                {
                    continue;
                }
                thread::spawn(move || {
                    let _ = child.wait();
                });
                return true;
            }
        }
        thread::sleep(Duration::from_millis(50));
    }
    // Never signal an unrelated PID or a daemon that may have admitted work.
    if !candidate || fetch_status(dir).is_ok_and(|s| s.daemon_pid == child.id() && !s.candidate) {
        thread::spawn(move || {
            let _ = child.wait();
        });
    } else {
        let _ = child.kill();
        let _ = child.wait();
    }
    false
}
impl Supervisor {
    pub(super) fn tick(&mut self, dir: &Path, program: &Path, s: &TelemetrySnapshot) -> String {
        if !s.ok {
            return "Unavailable".into();
        }
        if s.build["protocol_version"] != 2 {
            return "Restart required".into();
        }
        if !s.state_ok {
            return "Mismatch".into();
        }
        if self.failed
            || (s.build["build_id"] == self.active_id.as_str()
                && self.check.is_some_and(|t| now() < t + self.wait))
        {
            return self.state.clone();
        }
        let id = s.build["build_id"].as_str().unwrap_or_default();
        let known = self.active_id == id && !self.state.is_empty();
        if self.active_id != id {
            self.late = 0;
        }
        self.active_id = id.into();
        self.check = Some(now());
        match self.check_build(dir, program, s) {
            Ok(state) => {
                self.state = state.into();
                self.wait = COMPARE;
                self.late = 0;
            }
            // No answer is no state: what was known about this daemon still
            // holds, until all the short waits have passed without one.
            Err(Late) => {
                if !known || self.late == SHORT_WAITS {
                    self.state = "Unavailable".into();
                }
                self.wait = (ASK_AGAIN * 2u32.pow(self.late)).min(COMPARE);
                self.late = (self.late + 1).min(SHORT_WAITS);
            }
        }
        self.state.clone()
    }
    /// The state of the daemon, or `Late` when a program did not say in time
    /// which version it is.
    fn check_build(
        &mut self,
        dir: &Path,
        program: &Path,
        s: &TelemetrySnapshot,
    ) -> Result<&'static str, Late> {
        let Some(old) = s.build["build_id"].as_str() else {
            return Ok("Restart required");
        };
        let Some(new) = ask_revision(program)? else {
            return Ok("Unavailable");
        };
        let manifest = fs::read_to_string(program.with_extension("sha")).ok();
        let expected = manifest
            .as_deref()
            .map(str::trim)
            .or(option_env!(crate::names::var!("RUSH_SHA")));
        if fs::read_to_string(dir.join("upgrade-error"))
            .is_ok_and(|s| s.starts_with(&format!("Failed {new},")))
        {
            self.failed = true;
            return Ok("Mismatch");
        }
        if expected.is_some_and(|id| id != new) || !s.state_ok {
            return Ok("Mismatch");
        }
        if old == new {
            return Ok(if new.ends_with("-dirty") {
                "Mismatch"
            } else {
                "Synced"
            });
        }
        let previous = program.with_extension("previous");
        if expected.is_none()
            || new.ends_with("-dirty")
            || s.build["state_schema_version"] != 1
            || ask_revision(&previous)?.as_deref() != Some(old)
        {
            return Ok("Restart required");
        }
        if !rpc(dir, "prepare_upgrade", s.daemon_pid) {
            return Ok("Update pending");
        }
        let still = ask_revision(program);
        if still.as_ref().map(Option::as_ref) != Ok(Some(&new))
            || !rpc(dir, "shutdown_for_upgrade", s.daemon_pid)
        {
            rpc(dir, "cancel_upgrade", s.daemon_pid);
            still?;
            return Ok("Update pending");
        }
        let until = now() + limit(Duration::from_secs(5));
        while dir.join("daemon.pid").exists() && !over(until) {
            thread::sleep(Duration::from_millis(25))
        }
        if !dir.join("daemon.pid").exists() && start(dir, program, &new, true) {
            self.active_id = new;
            return Ok("Synced");
        }
        self.failed = true;
        let restored = fetch_status(dir).is_ok_and(|s| s.build["build_id"] == old)
            || start(dir, &previous, old, false);
        let _ = fs::write(
            dir.join("upgrade-error"),
            format!("Failed {new}, rollback {old}, restored={restored}\n"),
        );
        Ok(if restored { "Mismatch" } else { "Unavailable" })
    }
}
#[cfg(test)]
#[path = "rush_handover_tests.rs"]
mod handover_tests;

#[cfg(test)]
#[test]
fn legacy_never_shuts_down() {
    let s = TelemetrySnapshot {
        ok: true,
        ..Default::default()
    };
    assert_eq!(
        Supervisor::default().tick(Path::new("/nonexistent"), Path::new("/missing"), &s),
        "Restart required"
    );
}

#[cfg(test)]
#[test]
#[ignore = "Requires two distinct, clean Rush v2 binaries"]
fn real_upgrade_and_rollback() {
    let old = PathBuf::from(std::env::var_os("TEST_RUSH_OLD").unwrap());
    let new = PathBuf::from(std::env::var_os("TEST_RUSH_NEW").unwrap());
    check_handoff(&old, &new, Duration::from_millis(10300));
}

/// These tests are about the order of a handover, not about how fast a stand-in
/// gets to run: the limits only end a test that hangs.
#[cfg(test)]
fn no_hurry() {
    HELD.set(None);
    TEST_LIMIT.set(Some(Duration::from_secs(60)));
}

/// Exercise the same supervisor paths on CI without downloading an external build.
#[cfg(test)]
#[test]
fn protocol_handoff_and_rollback() {
    no_hurry();
    let dir = PathBuf::from(format!("/tmp/hv1-bin-{}", std::process::id()));
    DirBuilder::new().mode(0o700).create(&dir).unwrap();
    check_handoff(&stand_in(&dir, "a"), &stand_in(&dir, "b"), Duration::ZERO);
    fs::remove_dir_all(dir).unwrap();
}

/// A rush that does not answer in time says nothing about its version. The app
/// keeps what it knew and asks again soon, not after the usual 30 s.
#[cfg(test)]
#[test]
fn a_rush_that_answers_late_changes_no_state_and_is_asked_again_soon() {
    let dir = PathBuf::from(format!("/tmp/hv1-late-{}", std::process::id()));
    DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let (old, new) = (stand_in(&dir, "a"), stand_in(&dir, "b"));
    let previous = new.with_extension("previous");
    symlink(old, &previous).unwrap();
    fs::write(new.with_extension("sha"), "b".repeat(40)).unwrap();
    // No daemon is there, so an update that is ready stays pending.
    let running = TelemetrySnapshot {
        ok: true,
        state_ok: true,
        build: json!({"build_id":"a".repeat(40),"protocol_version":2,"state_schema_version":1}),
        ..Default::default()
    };
    let usual = || TEST_LIMIT.set(None);

    no_hurry();
    let mut supervisor = Supervisor::default();
    assert_eq!(supervisor.tick(&dir, &new, &running), "Update pending");
    assert_eq!(supervisor.wait, COMPARE);
    for (program, wait) in [(&new, 2), (&previous, 4)] {
        fs::write(beside(program, ".late"), "").unwrap();
        supervisor.check = None;
        usual();
        let state = supervisor.tick(&dir, &new, &running);
        assert_eq!(state, "Update pending", "{} is late", program.display());
        assert_eq!(supervisor.wait, Duration::from_secs(wait));
        fs::remove_file(beside(program, ".late")).unwrap();
        no_hurry();
    }

    // One that never answers is not there for the app: what was known is old
    // after half a minute. An answer in time begins the count again.
    supervisor.check = None;
    assert_eq!(supervisor.tick(&dir, &new, &running), "Update pending");
    fs::write(beside(&new, ".late"), "").unwrap();
    TEST_LIMIT.set(Some(Duration::from_millis(50)));
    for (state, wait) in [
        ("Update pending", 2),
        ("Update pending", 4),
        ("Update pending", 8),
        ("Update pending", 16),
        ("Unavailable", 30),
        ("Unavailable", 30),
    ] {
        supervisor.check = None;
        assert_eq!(supervisor.tick(&dir, &new, &running), state);
        assert_eq!(supervisor.wait, Duration::from_secs(wait));
    }
    // Another daemon was never asked, so its waits begin again.
    let mut other = running.clone();
    other.build["build_id"] = json!("c".repeat(40));
    assert_eq!(supervisor.tick(&dir, &new, &other), "Unavailable");
    assert_eq!(supervisor.wait, ASK_AGAIN);
    fs::remove_file(beside(&new, ".late")).unwrap();

    // Late at the first question: nothing is known yet.
    let mut supervisor = Supervisor::default();
    fs::write(beside(&new, ".late"), "").unwrap();
    usual();
    assert_eq!(supervisor.tick(&dir, &new, &running), "Unavailable");
    fs::remove_file(beside(&new, ".late")).unwrap();
    no_hurry();
    supervisor.check = Instant::now().checked_sub(Duration::from_secs(3));
    assert_eq!(supervisor.tick(&dir, &new, &running), "Update pending");
    fs::remove_dir_all(dir).unwrap();
}

/// The daemon takes no more work once it is prepared. When the new rush is late
/// then, the app has to let the daemon go on.
#[cfg(test)]
#[test]
fn a_rush_that_is_late_after_the_daemon_is_prepared_lets_it_go_on() {
    no_hurry();
    let dir = PathBuf::from(format!("/tmp/hv1-prepared-{}", std::process::id()));
    DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let run = dir.join("run");
    DirBuilder::new().mode(0o700).create(&run).unwrap();
    let (old, new) = (stand_in(&dir, "a"), stand_in(&dir, "b"));
    symlink(&old, new.with_extension("previous")).unwrap();
    fs::write(new.with_extension("sha"), "b".repeat(40)).unwrap();
    assert!(start(&run, &old, &"a".repeat(40), false));
    let running = fetch_status(&run).unwrap();
    // The daemon makes this file when it is prepared, before it says so.
    let name = beside(&new, ".late")
        .into_os_string()
        .into_string()
        .unwrap();
    fs::write(run.join("late-when-prepared"), name).unwrap();

    let mut supervisor = Supervisor::default();
    let until = Instant::now() + Duration::from_secs(60);
    // An answer that is late for another reason ends a turn before that point.
    while !beside(&new, ".was-late").exists() {
        assert!(Instant::now() < until, "never late after the preparation");
        let _ = fs::remove_file(beside(&new, ".late"));
        TEST_LIMIT.set(Some(Duration::from_secs(2)));
        supervisor.check = None;
        supervisor.tick(&run, &new, &running);
    }
    no_hurry();
    // Only a daemon that is still prepared ends for an update.
    let ends = rpc(&run, "shutdown_for_upgrade", running.daemon_pid);
    // This private runtime is created exclusively by the test.
    unsafe {
        libc::kill(running.daemon_pid as _, libc::SIGTERM);
    }
    assert!(!ends, "the daemon still waits for the update");
    assert_eq!(supervisor.state, "Update pending");
    assert!(supervisor.wait < COMPARE);
    fs::remove_dir_all(dir).unwrap();
}

/// The path of a program with `end` behind it.
#[cfg(test)]
fn beside(program: &Path, end: &str) -> PathBuf {
    let mut path = program.as_os_str().to_owned();
    path.push(end);
    path.into()
}

/// A program below `dir` that answers as the Rush of the commit `name` * 40,
/// and too late while there is a file `<program>.late`. It then leaves a file
/// `<program>.was-late`.
#[cfg(test)]
fn stand_in(dir: &Path, name: &str) -> PathBuf {
    let fixture = dir.join("daemon.py");
    fs::write(&fixture, include_str!("../tests/fixtures/rush_daemon.py")).unwrap();
    let exe = dir.join(name);
    let sha = name.repeat(40);
    let info = json!({"git_sha":sha,"version":"0.2.0","dirty":false});
    fs::write(
        &exe,
        format!(
            r#"#!/bin/sh
if [ "$1" = "--version" ]; then
  [ -e "$0.late" ] && {{ : > "$0.was-late"; exec sleep 5; }}
  echo '{info}'
  exit 0
fi
exec /usr/bin/python3 -I '{}' {sha} "$@"
"#,
            fixture.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
    exe
}

/// The copies that the app makes (docs/bundled-rush.md) hand the daemon over:
/// to a new version, and back to the one before.
#[cfg(test)]
#[test]
fn the_copies_of_the_app_hand_the_daemon_over_and_back() {
    no_hurry();
    let dir = PathBuf::from(format!("/tmp/hv1-copies-{}", std::process::id()));
    DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let runtime = dir.join("run");
    DirBuilder::new().mode(0o700).create(&runtime).unwrap();
    let copy = |name: &str| {
        let bytes = fs::read(stand_in(&dir, name)).unwrap();
        let commit = name.repeat(40);
        let bin = dir.join("bin");
        crate::app_rush::install_bytes(&bytes, &bin, &commit, None, &revision).unwrap()
    };
    let status = || fetch_status(&runtime).unwrap();
    assert!(start(&runtime, &copy("a"), &"a".repeat(40), false));
    for name in ["b", "a"] {
        let program = copy(name);
        let before = status();
        let mut supervisor = Supervisor::default();
        // The stand-in is busy when it is asked the first time.
        assert_eq!(
            supervisor.tick(&runtime, &program, &before),
            "Update pending",
            "to {name}"
        );
        supervisor.check = None;
        assert_eq!(
            supervisor.tick(&runtime, &program, &before),
            "Synced",
            "to {name}"
        );
        assert_eq!(status().build["build_id"], name.repeat(40));
    }
    // This private runtime is created exclusively by the test.
    unsafe {
        libc::kill(status().daemon_pid as _, libc::SIGTERM);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(test)]
fn check_handoff(old: &Path, new: &Path, delay: Duration) {
    let old_id = revision(old).unwrap();
    let id = revision(new).unwrap();
    assert_ne!(old_id, id);
    for fail in [true, false] {
        let dir = PathBuf::from(format!(
            "/tmp/hv1-{}-{fail}-{}",
            std::process::id(),
            delay.as_millis()
        ));
        DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let program = dir.join("rush");
        symlink(old, dir.join("rush.previous")).unwrap();
        if fail {
            let info = Command::new(new)
                .args(["--version", "--json"])
                .output()
                .unwrap();
            fs::write(
                &program,
                format!(
                    "#!/bin/sh\n[ \"$1\" = --version ] || exit 1\necho '{}'\n",
                    String::from_utf8(info.stdout).unwrap().trim()
                ),
            )
            .unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        } else {
            symlink(new, &program).unwrap();
        }
        fs::write(dir.join("rush.sha"), &id).unwrap();
        assert!(start(&dir, old, &old_id, false));
        set_gate(&dir, 17).unwrap();
        let before = fetch_status(&dir).unwrap();
        let mut probe = Supervisor::default();
        assert_eq!(
            probe.tick(&dir, &program, &TelemetrySnapshot::default()),
            "Unavailable"
        );
        let mut invalid = before.clone();
        invalid.state_ok = false;
        assert_eq!(probe.tick(&dir, &program, &invalid), "Mismatch");
        fs::write(dir.join("rush.sha"), &old_id).unwrap();
        assert_eq!(probe.tick(&dir, &program, &before), "Mismatch");
        fs::write(dir.join("rush.sha"), &id).unwrap();
        let mut sup = Supervisor::default();
        assert_eq!(sup.tick(&dir, &program, &before), "Update pending");
        thread::sleep(delay);
        sup.check = None;
        let status = sup.tick(&dir, &program, &before);
        let after = fetch_status(&dir).unwrap();
        // This private runtime is created exclusively by the test.
        unsafe {
            libc::kill(after.daemon_pid as _, libc::SIGTERM);
        }
        assert_eq!(status, if fail { "Mismatch" } else { "Synced" });
        assert_ne!(before.daemon_pid, after.daemon_pid);
        assert_eq!(Supervisor::default().tick(&dir, &program, &after), status);
        assert_eq!(
            after.build["build_id"],
            if fail { old_id.as_str() } else { id.as_str() }
        );
        assert_eq!(after.gate_limit, 17);
        assert!(!after.candidate);
        for _ in 0..100 {
            if !dir.join("daemon.pid").exists() {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
