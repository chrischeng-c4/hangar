// Runs on the single RushBridge polling thread, never on the UI or PTY threads.
use super::*;
use serde_json::{json, Value};

#[derive(Default)]
pub(super) struct Supervisor {
    check: Option<Instant>,
    state: String,
    failed: bool,
}
fn revision(path: &Path) -> Option<String> {
    crate::build_info::probe(path)?
        .split_once('@')
        .map(|(_, id)| id.to_string())
}
fn rpc(dir: &Path, op: &str, pid: u32) -> bool {
    rpc_roundtrip(dir, &json!({"op":op,"pid":pid}))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .is_some_and(|v| v["ok"] == true)
}
fn start(dir: &Path, path: &Path, sha: &str) -> bool {
    let Ok(mut child) = Command::new(path)
        .arg("--daemon")
        .arg("--dir")
        .arg(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < until {
        if !matches!(child.try_wait(), Ok(None)) {
            return false;
        }
        if let Ok(s) = fetch_status(dir) {
            if s.ok && s.state_ok && s.daemon_pid == child.id() && s.build["build_id"] == sha {
                thread::spawn(move || {
                    let _ = child.wait();
                });
                return true;
            }
        }
        thread::sleep(Duration::from_millis(50));
    }
    // Never signal an unrelated PID or a daemon that may have admitted work.
    if fetch_status(dir).is_ok_and(|s| s.daemon_pid == child.id() && s.state_ok) {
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
        if self.failed
            || self
                .check
                .is_some_and(|t| t.elapsed() < Duration::from_secs(30))
        {
            return self.state.clone();
        }
        self.check = Some(Instant::now());
        self.state = self.check_build(dir, program, s).into();
        self.state.clone()
    }
    fn check_build(&mut self, dir: &Path, program: &Path, s: &TelemetrySnapshot) -> &'static str {
        let Some(old) = s.build["build_id"].as_str() else {
            return "Restart required";
        };
        let Some(new) = revision(program) else {
            return "Unavailable";
        };
        let manifest = fs::read_to_string(program.with_extension("sha")).ok();
        let expected = manifest
            .as_deref()
            .map(str::trim)
            .or(option_env!("HANGAR_RUSH_SHA"));
        if expected.is_some_and(|id| id != new) || !s.state_ok {
            return "Mismatch";
        }
        if old == new {
            return if new.ends_with("-dirty") {
                "Mismatch"
            } else {
                "Synced"
            };
        }
        let previous = program.with_extension("previous");
        if expected.is_none()
            || new.ends_with("-dirty")
            || revision(&previous).as_deref() != Some(old)
            || s.build["state_schema_version"] != 1
        {
            return "Restart required";
        }
        if !rpc(dir, "prepare_upgrade", s.daemon_pid) {
            return "Update pending";
        }
        if revision(program).as_deref() != Some(&new)
            || !rpc(dir, "shutdown_for_upgrade", s.daemon_pid)
        {
            rpc(dir, "cancel_upgrade", s.daemon_pid);
            return "Update pending";
        }
        let until = Instant::now() + Duration::from_secs(5);
        while dir.join("daemon.pid").exists() && Instant::now() < until {
            thread::sleep(Duration::from_millis(25))
        }
        if !dir.join("daemon.pid").exists() && start(dir, program, &new) {
            return "Synced";
        }
        self.failed = true;
        let restored = fetch_status(dir).is_ok_and(|s| s.build["build_id"] == old)
            || start(dir, &previous, old);
        let _ = fs::write(
            dir.join("upgrade-error"),
            format!("Failed {new}, rollback {old}, restored={restored}\n"),
        );
        if restored {
            "Mismatch"
        } else {
            "Unavailable"
        }
    }
}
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
