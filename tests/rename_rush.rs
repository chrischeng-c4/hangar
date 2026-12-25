//! The recordings of the old rush daemons (0.3.2, 0.3.3 and 0.7.0) and of the
//! import by rush 0.7.1 say what sections 1.3 and 4.5 of `docs/rename.md`
//! say.

#[path = "support/home.rs"]
mod home;

use std::fs;
use std::path::Path;

use serde_json::Value;

const OLD: [&str; 3] = ["0.3.2", "0.3.3", "0.7.0"];
/// The last commit before `build` and the protocol were added to `status`
/// (version 0.2.0): a daemon of protocol 1, as it can still run.
const FIRST: &str = "protocol-1";

fn every() -> impl Iterator<Item = &'static str> {
    OLD.into_iter().chain([FIRST])
}

fn recording(version: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/rename/recorded/rush")
        .join(format!("{version}.json"));
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap()
}

#[test]
fn the_process_of_the_daemon_can_be_told_for_sure() {
    for version in every() {
        let r = recording(version);
        // Step 3 of 4.5: the peer of the socket, `status` and `daemon.pid`.
        assert_eq!(r["peer_pid_is_daemon_pid"], true, "{version}");
        assert_eq!(r["pid_file_is_daemon_pid"], true, "{version}");
        assert_eq!(r["lock_held_while_running"], true, "{version}");
    }
}

/// Section 4.5 says that protocol 2 begins with v0.3.3. Measured, 0.3.2
/// has it too: what counts is `status`, not the version.
#[test]
fn each_of_them_knows_a_request_to_stop() {
    for version in OLD {
        let r = recording(version);
        assert_eq!(r["built_version"], version);
        assert_eq!(r["protocol_version"], 2, "{version}");
        assert_eq!(r["upgrade"]["prepare"]["ok"], true, "{version}");
        assert_eq!(r["upgrade"]["shutdown"]["ok"], true, "{version}");
        assert_eq!(r["upgrade"]["gone"], true, "{version}");
        // It needs 10 s without work.
        assert_eq!(r["upgrade"]["prepare_at_once"]["ok"], false, "{version}");
    }
}

#[test]
fn sigterm_ends_each_one_and_keeps_the_counters() {
    for version in every() {
        let r = recording(version);
        assert!(
            r["sigterm"]["gone_after_ms"].as_f64().unwrap() < 2000.0,
            "{version}"
        );
        assert_eq!(r["sigterm"]["lock_free"], true, "{version}");
        assert!(r["calls_before"].as_u64().unwrap() > 0, "{version}");
    }
}

#[test]
fn the_new_daemon_imports_only_from_a_stopped_one() {
    for version in every() {
        let r = recording(version);
        assert_eq!(r["import_while_it_runs"]["import"], "locked", "{version}");
        assert_eq!(r["import_while_it_runs"]["calls"], 0, "{version}");
        let after = &r["import_after_the_stop"];
        assert_eq!(after["import"], "ok", "{version}");
        assert_eq!(after["gate_limit"], r["gate_limit_before"], "{version}");
        assert_eq!(after["calls"], r["calls_before"], "{version}");
        assert_eq!(after["source_unchanged"], true, "{version}");
    }
}

#[test]
fn a_daemon_of_protocol_1_knows_no_request_to_stop() {
    let r = recording(FIRST);
    assert_eq!(r["protocol_version"], Value::Null);
    assert_eq!(r["built_version"], Value::Null);
    assert_eq!(r["upgrade"]["prepare"]["ok"], false);
    assert_eq!(r["upgrade"]["shutdown"], Value::Null);
    // It keeps only `stats.json`, so the import is of its runtime folder.
    assert_eq!(r["import_source"], "runtime folder");
}
