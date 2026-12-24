//! Restarting the window (#125): the handoff between the old and the new
//! window, the installed build and the checks that say it is complete, and the
//! answer that `rusterm restart` gets. Pure decisions live here, so the window
//! and the CLI share them and the tests need no window, socket or `open`.
//!
//! Nothing in this module starts a process, opens a socket or reads the real
//! Application Support folder: every path comes from the caller.

use std::collections::BTreeSet;
use std::io;
use std::path::Path;
use std::time::Duration;
#[cfg(test)]
use std::time::SystemTime;

/// The lock that one restart at a time holds, next to the handoff file.
pub(crate) const LOCK_FILE: &str = "restart.lock";
/// The handoff file, next to `workspaces.json` in the channel folder.
pub(crate) const MARKER_FILE: &str = "restart.json";
/// The build the user chose to dismiss with "Later".
pub(crate) const DISMISSED_FILE: &str = "dismissed-build.json";
/// A marker older than this is ignored: it is left over from a crash.
pub(crate) const MARKER_MAX_AGE: Duration = Duration::from_secs(300);
/// How long the old window waits for the new one to say it has started.
pub(crate) const START_TIMEOUT: Duration = Duration::from_secs(12);
/// An install is not complete while its binary is younger than this.
pub(crate) const INSTALL_QUIET: Duration = Duration::from_secs(10);

/// The state of one restart, as the new window and the CLI read it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum State {
    Requested,
    Started,
    Attached,
    /// The new window failed after it started.
    Failed,
    /// The new window never said it had started; nothing was restarted.
    #[serde(rename = "not_started")]
    NotStarted,
}

/// The old window's process, identified by its pid and start time together,
/// because a pid can be reused.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct OldProcess {
    pub pid: u32,
    pub started: u64,
}

/// The content of `restart.json`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Marker {
    pub token: String,
    pub old: OldProcess,
    pub build: String,
    pub state: State,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default)]
    pub tabs: usize,
    /// Unix seconds when the old window wrote `requested`.
    pub created: u64,
}

/// The build and protocol that an installed bundle reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InstalledBuild {
    pub version: String,
    pub git_sha: String,
    /// `None` for an old build that does not report its protocol: unknown, never
    /// taken as the same protocol.
    pub protocol: Option<u32>,
}

/// What the update notice shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Notice {
    None,
    Normal,
    StopAll,
}

/// The answer that `rusterm restart` gives, and its exit code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Attached,
    /// Only the tests name it: the window answers a cancel with an error.
    #[allow(dead_code)]
    Cancelled,
    NotStarted,
    Failed,
}

/// Reads `restart.json` in `dir`. A missing or damaged file is `None`.
pub(crate) fn read_marker(dir: &Path) -> Option<Marker> {
    let bytes = std::fs::read(dir.join(MARKER_FILE)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Replaces `restart.json` in `dir` in one step (temporary file, then rename).
pub(crate) fn write_marker(dir: &Path, marker: &Marker) -> io::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(dir)?;
    let bytes = serde_json::to_vec_pretty(marker).map_err(io::Error::other)?;
    let temporary = dir.join(format!("{MARKER_FILE}.{}.tmp", std::process::id()));
    let result = (|| {
        let mut file = std::fs::File::create(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        std::fs::rename(&temporary, dir.join(MARKER_FILE))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

/// The lock of a handoff. The old window holds it until its process ends, so
/// the kernel releases it also after a crash.
pub(crate) fn lock(dir: &Path) -> Option<std::fs::File> {
    std::fs::create_dir_all(dir).ok()?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(LOCK_FILE))
        .ok()?;
    file.try_lock().ok()?;
    Some(file)
}

/// True when a restart is already waiting: `requested` or `started`, and not
/// older than [`MARKER_MAX_AGE`]. A second restart is refused then.
pub(crate) fn blocks_new_restart(existing: Option<&Marker>, now_secs: u64) -> bool {
    match existing {
        Some(m) if matches!(m.state, State::Requested | State::Started) => {
            now_secs.saturating_sub(m.created) <= MARKER_MAX_AGE.as_secs()
        }
        _ => false,
    }
}

/// True when the old process has gone: no such pid, or a pid with another
/// start time (the pid was reused).
pub(crate) fn old_is_gone(start_time_of: impl Fn(u32) -> Option<u64>, old: &OldProcess) -> bool {
    match start_time_of(old.pid) {
        None => true,
        Some(started) => started != old.started,
    }
}

/// Exact equality of the tab ids before and after the restart. A count that
/// happens to match is not enough.
pub(crate) fn tabs_attached(saved: &BTreeSet<String>, running: &BTreeSet<String>) -> bool {
    saved == running
}

/// Same rule as the rush version probe: short, dotted numbers only.
fn valid_version(version: &str) -> bool {
    let core = version.split(['-', '+']).next().unwrap_or("");
    let fields: Vec<&str> = core.split('.').collect();
    version.len() <= 24
        && fields.len() == 3
        && fields
            .iter()
            .all(|f| !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()))
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
}

/// Reads the output of `rusterm --version --json`. A valid version and a
/// 40-character hex sha are required; the protocol is optional (old builds).
pub(crate) fn parse_version(json: &str) -> Option<InstalledBuild> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let version = value["version"].as_str()?;
    let git_sha = value["git_sha"].as_str()?;
    // A build from before the rename has the field under the old name.
    let old_name = format!("{}_protocol", crate::names::OLD.daemon);
    let field = value
        .get("rustermd_protocol")
        .or_else(|| value.get(&old_name));
    let protocol = match field {
        None | Some(serde_json::Value::Null) => None,
        Some(v) => match u32::try_from(v.as_u64()?).ok() {
            Some(0) | None => return None,
            known => known,
        },
    };
    if !valid_version(version)
        || git_sha.len() != 40
        || !git_sha.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    Some(InstalledBuild {
        version: version.to_owned(),
        git_sha: git_sha.to_owned(),
        protocol,
    })
}

/// The build as the notice and the plist name it: `<version>+<short sha>`.
pub(crate) fn key(installed: &InstalledBuild) -> String {
    format!("{}+{}", installed.version, &installed.git_sha[..7])
}

/// True when the plist build (`<version>+<short sha>`) is the build the binary
/// reports. The plist has a short sha, the binary a full one.
pub(crate) fn plist_matches(plist_build: &str, installed: &InstalledBuild) -> bool {
    match plist_build.split_once('+') {
        Some((version, sha)) => {
            version == installed.version && sha.len() >= 7 && installed.git_sha.starts_with(sha)
        }
        None => false,
    }
}

/// Whether the bundle needs a probe at all: only when its plist build differs
/// from the build of the running window.
pub(crate) fn needs_probe(plist_build: &str, running_build: &str) -> bool {
    plist_build != running_build
}

/// What the update notice shows for `installed`, given the running window and
/// rustermd and the build the user dismissed with "Later".
pub(crate) fn notice_for(
    installed: &InstalledBuild,
    running_build: &str,
    running_protocol: u32,
    dismissed: Option<&str>,
) -> Notice {
    let build = key(installed);
    if build == running_build || dismissed == Some(build.as_str()) {
        return Notice::None;
    }
    if installed.protocol != Some(running_protocol) {
        Notice::StopAll
    } else {
        Notice::Normal
    }
}

/// The facts that say an install is finished.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct InstallFacts {
    pub staging_file_present: bool,
    pub codesign_ok: bool,
    pub plist_matches_binary: bool,
    pub binary_age: Duration,
}

/// True when every check of the install holds.
pub(crate) fn install_complete(facts: &InstallFacts) -> bool {
    !facts.staging_file_present
        && facts.codesign_ok
        && facts.plist_matches_binary
        && facts.binary_age >= INSTALL_QUIET
}

/// The notice appears only after two polls in a row say the same build is
/// installed and complete.
#[derive(Debug, Default)]
pub(crate) struct Stability {
    last: Option<bool>,
}

impl Stability {
    /// Records one poll and returns true when the answer has held twice.
    pub(crate) fn poll(&mut self, answer: bool) -> bool {
        let held = answer && self.last == Some(true);
        self.last = Some(answer);
        held
    }
}

/// The exit code of `rusterm restart`.
pub(crate) fn exit_code(outcome: Outcome) -> i32 {
    match outcome {
        Outcome::Attached => 0,
        Outcome::Cancelled => 1,
        Outcome::NotStarted => 2,
        Outcome::Failed => 3,
    }
}

/// Starts a restart for the old window: writes `requested`. Refused while a
/// restart is already waiting.
pub(crate) fn begin(
    dir: &Path,
    old: OldProcess,
    build: &str,
    token: &str,
    now_secs: u64,
) -> io::Result<Marker> {
    if blocks_new_restart(read_marker(dir).as_ref(), now_secs) {
        return Err(io::Error::other("a restart is already waiting"));
    }
    let marker = Marker {
        token: token.to_owned(),
        old,
        build: build.to_owned(),
        state: State::Requested,
        reason: None,
        tabs: 0,
        created: now_secs,
    };
    write_marker(dir, &marker)?;
    Ok(marker)
}

/// The new window says it has started. Only the marker with `token` changes.
pub(crate) fn mark(
    dir: &Path,
    token: &str,
    state: State,
    reason: Option<&str>,
    tabs: usize,
) -> io::Result<()> {
    let mut marker = read_marker(dir)
        .filter(|m| m.token == token)
        .ok_or_else(|| io::Error::other("no restart with this token"))?;
    marker.state = state;
    marker.reason = reason.map(str::to_owned);
    marker.tabs = tabs;
    write_marker(dir, &marker)
}

/// Waits until the marker with `token` is in one of `wanted`, or until
/// `timeout`. Returns the marker it saw, or `None` at the timeout.
pub(crate) fn await_state(
    dir: &Path,
    token: &str,
    wanted: &[State],
    timeout: Duration,
) -> Option<Marker> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if let Some(m) = read_marker(dir).filter(|m| m.token == token && wanted.contains(&m.state))
        {
            return Some(m);
        }
        if std::time::Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The answer that the CLI or the old window gives for a finished marker.
pub(crate) fn outcome(marker: &Marker) -> Outcome {
    match marker.state {
        State::Attached => Outcome::Attached,
        State::Requested | State::Started | State::NotStarted => Outcome::NotStarted,
        State::Failed => Outcome::Failed,
    }
}

/// What the old window needs to start a restart.
pub(crate) struct OldWindow<'a> {
    pub dir: &'a Path,
    pub old: OldProcess,
    pub build: &'a str,
    pub token: &'a str,
    pub now_secs: u64,
    /// True when some tab would end: the user is asked first.
    pub needs_confirm: bool,
    /// True when the protocol differs: rustermd is stopped before the restart.
    pub stops_rustermd: bool,
    pub start_timeout: Duration,
}

/// Why a restart did not happen, or did not finish.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    AlreadyWaiting,
    Cancelled,
    StopFailed(String),
    OpenFailed(String),
    NotStarted,
}

/// The old window's side: asks, stops rustermd when the protocol differs,
/// writes `requested`, opens the new window and waits for `started`. Nothing
/// is stopped before the user confirms, and a failure leaves the old window
/// and its tabs as they were.
pub(crate) fn request_restart(
    window: OldWindow,
    confirm: impl FnOnce() -> bool,
    stop: impl FnOnce() -> Result<(), String>,
    open: impl FnOnce(&str) -> Result<(), String>,
) -> Result<Marker, Refusal> {
    if blocks_new_restart(read_marker(window.dir).as_ref(), window.now_secs) {
        return Err(Refusal::AlreadyWaiting);
    }
    if window.needs_confirm && !confirm() {
        return Err(Refusal::Cancelled);
    }
    if window.stops_rustermd {
        stop().map_err(Refusal::StopFailed)?;
    }
    let marker = begin(
        window.dir,
        window.old.clone(),
        window.build,
        window.token,
        window.now_secs,
    )
    .map_err(|_| Refusal::AlreadyWaiting)?;
    if let Err(reason) = open(window.token) {
        let _ = mark(
            window.dir,
            window.token,
            State::NotStarted,
            Some(&reason),
            0,
        );
        return Err(Refusal::OpenFailed(reason));
    }
    match await_state(
        window.dir,
        window.token,
        &[State::Started, State::Attached],
        window.start_timeout,
    ) {
        Some(started) => Ok(started),
        None => {
            let _ = mark(
                window.dir,
                window.token,
                State::NotStarted,
                Some("the new window did not start"),
                0,
            );
            let _ = marker;
            Err(Refusal::NotStarted)
        }
    }
}

/// The new window says it has started, if a restart with `token` waits.
pub(crate) fn new_window_starts(dir: &Path, token: &str) -> Result<Marker, String> {
    let marker = read_marker(dir)
        .filter(|m| m.token == token && m.state == State::Requested)
        .ok_or_else(|| "no restart waits for this window".to_owned())?;
    mark(dir, token, State::Started, None, 0).map_err(|e| e.to_string())?;
    Ok(Marker {
        state: State::Started,
        ..marker
    })
}

/// The new window waits until the old process is gone. On timeout it records
/// `failed` and returns the reason.
pub(crate) fn wait_for_old_window(
    dir: &Path,
    token: &str,
    start_time_of: impl Fn(u32) -> Option<u64>,
    timeout: Duration,
) -> Result<(), String> {
    let deadline = std::time::Instant::now() + timeout;
    let Some(marker) = read_marker(dir).filter(|m| m.token == token) else {
        return Err("no restart waits for this window".to_owned());
    };
    loop {
        // The lock says it for certain: `ps` can also fail.
        if old_is_gone(&start_time_of, &marker.old) && lock(dir).is_some() {
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            let reason = "the previous window did not close".to_owned();
            let _ = mark(dir, token, State::Failed, Some(&reason), 0);
            return Err(reason);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The new window attaches and checks that the same tab ids are back. Any
/// difference or error is recorded as `failed`.
pub(crate) fn attach_and_check(
    dir: &Path,
    token: &str,
    saved: &BTreeSet<String>,
    attach: impl FnOnce() -> Result<BTreeSet<String>, String>,
) -> Result<usize, String> {
    let fail = |reason: String| {
        let _ = mark(dir, token, State::Failed, Some(&reason), 0);
        Err(reason)
    };
    let running = match attach() {
        Ok(ids) => ids,
        Err(reason) => return fail(reason),
    };
    if !tabs_attached(saved, &running) {
        return fail("the tabs differ from the ones before the restart".to_owned());
    }
    mark(dir, token, State::Attached, None, running.len()).map_err(|e| e.to_string())?;
    Ok(running.len())
}

/// A number that tells one process start from another, from the text that
/// `ps -o lstart=` prints for it.
pub(crate) fn stamp(lstart: &str) -> u64 {
    // FNV-1a: stable across runs, unlike the standard hasher.
    lstart.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Collects the install facts of the bundle at `bundle`: a staging file of an
/// install in progress, the age of the binary `exe`, and the probed build.
/// `codesign_ok` is the result of `codesign --verify`, run by the caller.
pub(crate) fn gather_install_facts(
    bundle: &Path,
    exe: &str,
    plist_build: &str,
    probed: Option<&InstalledBuild>,
    codesign_ok: bool,
    now: std::time::SystemTime,
) -> InstallFacts {
    let macos = bundle.join("Contents/MacOS");
    let staging_file_present = std::fs::read_dir(&macos)
        .map(|entries| {
            entries.filter_map(Result::ok).any(|e| {
                e.file_name().to_string_lossy().starts_with(concat!(
                    ".",
                    crate::names::cli!(),
                    ".tmp."
                ))
            })
        })
        .unwrap_or(true);
    let binary_age = std::fs::metadata(macos.join(exe))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|modified| now.duration_since(modified).ok())
        .unwrap_or(Duration::ZERO);
    InstallFacts {
        staging_file_present,
        codesign_ok,
        plist_matches_binary: probed.is_some_and(|built| plist_matches(plist_build, built)),
        binary_age,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::UNIX_EPOCH;

    fn scratch(name: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "rusterm-restart-test-{}-{name}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn marker(state: State, created: u64) -> Marker {
        Marker {
            token: "t0k3n".to_owned(),
            old: OldProcess {
                pid: 4120,
                started: 1_700_000_000,
            },
            build: "0.6.3+abc1234".to_owned(),
            state,
            reason: None,
            tabs: 3,
            created,
        }
    }

    fn installed(sha: &str, protocol: u32) -> InstalledBuild {
        InstalledBuild {
            version: "0.6.3".to_owned(),
            git_sha: sha.to_owned(),
            protocol: Some(protocol),
        }
    }

    const FULL_SHA: &str = "abc1234def5678abc1234def5678abc1234def56";

    #[test]
    fn marker_round_trips_and_a_missing_file_is_none() {
        let dir = scratch("roundtrip");
        assert_eq!(read_marker(&dir), None);
        let written = marker(State::Requested, 1_700_000_100);
        write_marker(&dir, &written).unwrap();
        assert_eq!(read_marker(&dir), Some(written));
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(leftovers.len(), 1, "no temporary file is left behind");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_marker_is_none() {
        let dir = scratch("damaged");
        std::fs::write(dir.join(MARKER_FILE), b"{ not json").unwrap();
        assert_eq!(read_marker(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_fresh_requested_or_started_marker_blocks_a_second_restart() {
        let now = 1_700_000_200;
        assert!(blocks_new_restart(
            Some(&marker(State::Requested, now - 10)),
            now
        ));
        assert!(blocks_new_restart(
            Some(&marker(State::Started, now - 10)),
            now
        ));
    }

    #[test]
    fn a_finished_or_stale_marker_does_not_block() {
        let now = 1_700_000_200;
        assert!(!blocks_new_restart(None, now));
        assert!(!blocks_new_restart(
            Some(&marker(State::Attached, now - 10)),
            now
        ));
        assert!(!blocks_new_restart(
            Some(&marker(State::Failed, now - 10)),
            now
        ));
        assert!(!blocks_new_restart(
            Some(&marker(State::Requested, now - 301)),
            now
        ));
    }

    #[test]
    fn the_old_process_is_gone_when_no_pid_or_another_start_time_answers() {
        let old = OldProcess {
            pid: 4120,
            started: 1_700_000_000,
        };
        assert!(old_is_gone(|_| None, &old));
        assert!(old_is_gone(|_| Some(1_700_000_999), &old), "pid reused");
        assert!(!old_is_gone(|_| Some(1_700_000_000), &old));
    }

    #[test]
    fn tabs_are_attached_only_when_the_ids_are_the_same_set() {
        let saved: BTreeSet<String> = ["7", "8", "9"].iter().map(|s| s.to_string()).collect();
        assert!(tabs_attached(&saved, &saved.clone()));
        let other: BTreeSet<String> = ["7", "8", "10"].iter().map(|s| s.to_string()).collect();
        assert!(!tabs_attached(&saved, &other), "same count, other id");
        let fewer: BTreeSet<String> = ["7", "8"].iter().map(|s| s.to_string()).collect();
        assert!(!tabs_attached(&saved, &fewer));
    }

    #[test]
    fn the_protocol_of_a_build_with_the_old_name_is_read() {
        for field in ["rustermd_protocol", "hangard_protocol"] {
            let json = format!(r#"{{"version":"0.6.3","git_sha":"{FULL_SHA}","{field}":3}}"#);
            assert_eq!(parse_version(&json).unwrap().protocol, Some(3), "{field}");
        }
    }

    #[test]
    fn version_json_is_parsed_and_checked() {
        let good = format!(r#"{{"version":"0.6.3","git_sha":"{FULL_SHA}","rustermd_protocol":2}}"#);
        assert_eq!(parse_version(&good), Some(installed(FULL_SHA, 2)));
        let bad_sha = r#"{"version":"0.6.3","git_sha":"nothex","rustermd_protocol":2}"#;
        assert_eq!(parse_version(bad_sha), None);
        let bad_version =
            format!(r#"{{"version":"x\u001b[31m","git_sha":"{FULL_SHA}","rustermd_protocol":2}}"#);
        assert_eq!(parse_version(&bad_version), None);
        let no_protocol = format!(r#"{{"version":"0.6.3","git_sha":"{FULL_SHA}"}}"#);
        assert_eq!(
            parse_version(&no_protocol),
            Some(InstalledBuild {
                version: "0.6.3".to_owned(),
                git_sha: FULL_SHA.to_owned(),
                protocol: None,
            }),
            "an old build is known, its protocol is not"
        );
        let zero = format!(r#"{{"version":"0.6.3","git_sha":"{FULL_SHA}","rustermd_protocol":0}}"#);
        assert_eq!(parse_version(&zero), None);
        assert_eq!(parse_version("0.6.3"), None);
    }

    #[test]
    fn the_plist_build_must_match_the_binary_by_short_sha() {
        assert!(plist_matches("0.6.3+abc1234", &installed(FULL_SHA, 2)));
        assert!(!plist_matches("0.6.3+fff0000", &installed(FULL_SHA, 2)));
        assert!(!plist_matches("0.6.3+unknown", &installed(FULL_SHA, 2)));
        assert!(!plist_matches("0.6.2+abc1234", &installed(FULL_SHA, 2)));
    }

    #[test]
    fn the_bundle_is_probed_only_when_its_build_differs() {
        assert!(!needs_probe("0.6.3+abc1234", "0.6.3+abc1234"));
        assert!(needs_probe("0.6.3+abc1234", "0.6.2+f00ba11"));
        assert!(
            needs_probe("0.6.3+def5678", "0.6.3+abc1234"),
            "same version"
        );
    }

    #[test]
    fn the_notice_follows_the_build_the_protocol_and_the_dismissal() {
        let same = installed(FULL_SHA, 2);
        assert_eq!(notice_for(&same, "0.6.3+abc1234", 2, None), Notice::None);
        let newer = installed("1111111aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", 2);
        assert_eq!(notice_for(&newer, "0.6.3+abc1234", 2, None), Notice::Normal);
        assert_eq!(
            notice_for(&newer, "0.6.3+abc1234", 2, Some("0.6.3+1111111")),
            Notice::None,
            "dismissed for that build"
        );
        assert_eq!(
            notice_for(&newer, "0.6.3+abc1234", 2, Some("0.6.2+0000000")),
            Notice::Normal,
            "another build dismissed"
        );
        let unknown = InstalledBuild {
            protocol: None,
            ..installed("1111111aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", 2)
        };
        assert_eq!(
            notice_for(&unknown, "0.6.3+abc1234", 2, None),
            Notice::StopAll,
            "an unknown protocol is never taken as the same"
        );
        let other_protocol = installed("1111111aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", 3);
        assert_eq!(
            notice_for(&other_protocol, "0.6.3+abc1234", 2, None),
            Notice::StopAll
        );
    }

    #[test]
    fn an_install_is_complete_only_when_every_check_holds() {
        let ok = InstallFacts {
            staging_file_present: false,
            codesign_ok: true,
            plist_matches_binary: true,
            binary_age: Duration::from_secs(60),
        };
        assert!(install_complete(&ok));
        assert!(!install_complete(&InstallFacts {
            staging_file_present: true,
            ..ok
        }));
        assert!(!install_complete(&InstallFacts {
            codesign_ok: false,
            ..ok
        }));
        assert!(!install_complete(&InstallFacts {
            plist_matches_binary: false,
            ..ok
        }));
        assert!(!install_complete(&InstallFacts {
            binary_age: Duration::from_secs(3),
            ..ok
        }));
    }

    #[test]
    fn the_notice_needs_two_polls_in_a_row() {
        let mut s = Stability::default();
        assert!(!s.poll(true), "one poll is not enough");
        assert!(s.poll(true), "the second one holds");
        assert!(!s.poll(false), "a change starts over");
        assert!(!s.poll(true));
    }

    #[test]
    fn begin_writes_requested_and_refuses_a_second_restart_while_it_waits() {
        let dir = scratch("begin");
        let old = OldProcess {
            pid: 4120,
            started: 1_700_000_000,
        };
        let first = begin(&dir, old.clone(), "0.6.3+abc1234", "tok-1", 1_700_000_100).unwrap();
        assert_eq!(first.state, State::Requested);
        assert_eq!(read_marker(&dir), Some(first));
        let second = begin(&dir, old.clone(), "0.6.3+abc1234", "tok-2", 1_700_000_110);
        assert!(second.is_err(), "a second restart waits for the first");
        let later = begin(&dir, old, "0.6.3+abc1234", "tok-3", 1_700_000_500).unwrap();
        assert_eq!(later.token, "tok-3", "a stale marker does not block");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mark_changes_only_the_marker_with_the_same_token() {
        let dir = scratch("mark");
        let old = OldProcess {
            pid: 4120,
            started: 1_700_000_000,
        };
        begin(&dir, old, "0.6.3+abc1234", "tok-1", 1_700_000_100).unwrap();
        assert!(mark(&dir, "someone-else", State::Started, None, 0).is_err());
        assert_eq!(read_marker(&dir).unwrap().state, State::Requested);
        mark(&dir, "tok-1", State::Started, None, 0).unwrap();
        assert_eq!(read_marker(&dir).unwrap().state, State::Started);
        mark(&dir, "tok-1", State::Attached, None, 3).unwrap();
        let done = read_marker(&dir).unwrap();
        assert_eq!((done.state, done.tabs), (State::Attached, 3));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn await_state_sees_the_new_window_within_the_timeout() {
        let dir = scratch("await");
        let old = OldProcess {
            pid: 4120,
            started: 1_700_000_000,
        };
        begin(&dir, old, "0.6.3+abc1234", "tok-1", 1_700_000_100).unwrap();
        let writer_dir = dir.clone();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            mark(&writer_dir, "tok-1", State::Started, None, 0).unwrap();
        });
        let seen = await_state(
            &dir,
            "tok-1",
            &[State::Started, State::Failed],
            Duration::from_secs(5),
        );
        writer.join().unwrap();
        assert_eq!(seen.map(|m| m.state), Some(State::Started));
        assert!(await_state(
            &dir,
            "tok-1",
            &[State::Attached],
            Duration::from_millis(150)
        )
        .is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_start_that_never_comes_is_recorded_as_failed_and_stops_blocking() {
        let dir = scratch("timeout");
        let old = OldProcess {
            pid: 4120,
            started: 1_700_000_000,
        };
        let now = 1_700_000_100;
        begin(&dir, old, "0.6.3+abc1234", "tok-1", now).unwrap();
        assert!(
            await_state(&dir, "tok-1", &[State::Started], Duration::from_millis(100)).is_none()
        );
        mark(
            &dir,
            "tok-1",
            State::NotStarted,
            Some("the new window did not start"),
            0,
        )
        .unwrap();
        let failed = read_marker(&dir).unwrap();
        assert_eq!(outcome(&failed), Outcome::NotStarted);
        assert!(!blocks_new_restart(Some(&failed), now + 1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn outcomes_follow_the_final_state() {
        let old = OldProcess { pid: 1, started: 1 };
        let mut m = Marker {
            token: "t".into(),
            old,
            build: "0.6.3+abc1234".into(),
            state: State::Attached,
            reason: None,
            tabs: 2,
            created: 1,
        };
        assert_eq!(outcome(&m), Outcome::Attached);
        m.state = State::Failed;
        m.reason = Some("the tabs differ".into());
        assert_eq!(outcome(&m), Outcome::Failed);
    }

    fn bundle_with(name: &str, exe: &str, age: Duration) -> std::path::PathBuf {
        let bundle = scratch(name).join("Rusterm.app");
        let macos = bundle.join("Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        let binary = macos.join(exe);
        std::fs::write(&binary, b"bin").unwrap();
        let when = SystemTime::now() - age;
        std::fs::File::options()
            .write(true)
            .open(&binary)
            .unwrap()
            .set_modified(when)
            .unwrap();
        bundle
    }

    #[test]
    fn a_finished_install_gathers_facts_that_pass() {
        let bundle = bundle_with("facts-ok", "rusterm", Duration::from_secs(60));
        let built = installed(FULL_SHA, 2);
        let facts = gather_install_facts(
            &bundle,
            "rusterm",
            "0.6.3+abc1234",
            Some(&built),
            true,
            SystemTime::now(),
        );
        assert!(install_complete(&facts));
        let _ = std::fs::remove_dir_all(bundle.parent().unwrap());
    }

    #[test]
    fn a_staging_file_or_a_fresh_binary_or_a_mismatch_keeps_the_install_open() {
        let built = installed(FULL_SHA, 2);
        let staged = bundle_with("facts-staged", "rusterm", Duration::from_secs(60));
        std::fs::write(staged.join("Contents/MacOS/.rusterm.tmp.123"), b"x").unwrap();
        let facts = gather_install_facts(
            &staged,
            "rusterm",
            "0.6.3+abc1234",
            Some(&built),
            true,
            SystemTime::now(),
        );
        assert!(facts.staging_file_present);
        assert!(!install_complete(&facts));
        let _ = std::fs::remove_dir_all(staged.parent().unwrap());

        let fresh = bundle_with("facts-fresh", "rusterm", Duration::from_secs(2));
        let facts = gather_install_facts(
            &fresh,
            "rusterm",
            "0.6.3+abc1234",
            Some(&built),
            true,
            SystemTime::now(),
        );
        assert!(
            !install_complete(&facts),
            "binary younger than the quiet period"
        );
        let _ = std::fs::remove_dir_all(fresh.parent().unwrap());

        let mismatch = bundle_with("facts-mismatch", "rusterm", Duration::from_secs(60));
        let facts = gather_install_facts(
            &mismatch,
            "rusterm",
            "0.6.2+fff0000",
            Some(&built),
            true,
            SystemTime::now(),
        );
        assert!(!install_complete(&facts));
        let _ = std::fs::remove_dir_all(mismatch.parent().unwrap());

        let unsigned = bundle_with("facts-unsigned", "rusterm", Duration::from_secs(60));
        let facts = gather_install_facts(
            &unsigned,
            "rusterm",
            "0.6.3+abc1234",
            Some(&built),
            false,
            SystemTime::now(),
        );
        assert!(!install_complete(&facts));
        let _ = std::fs::remove_dir_all(unsigned.parent().unwrap());

        let no_probe = bundle_with("facts-noprobe", "rusterm", Duration::from_secs(60));
        let facts = gather_install_facts(
            &no_probe,
            "rusterm",
            "0.6.3+abc1234",
            None,
            true,
            SystemTime::now(),
        );
        assert!(!install_complete(&facts), "the binary reports nothing");
        let _ = std::fs::remove_dir_all(no_probe.parent().unwrap());
    }

    fn window<'a>(dir: &'a Path, token: &'a str, now: u64) -> OldWindow<'a> {
        OldWindow {
            dir,
            old: OldProcess {
                pid: 4120,
                started: 1_700_000_000,
            },
            build: "0.6.3+abc1234",
            token,
            now_secs: now,
            needs_confirm: false,
            stops_rustermd: false,
            start_timeout: Duration::from_millis(150),
        }
    }

    fn tabs(ids: &[&str]) -> BTreeSet<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_restart_that_the_new_window_starts_is_requested_then_started() {
        let dir = scratch("flow-happy");
        let writer = dir.clone();
        let new_side = std::thread::spawn(move || {
            while new_window_starts(&writer, "tok").is_err() {
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        let mut w = window(&dir, "tok", 1_700_000_100);
        w.start_timeout = Duration::from_secs(5);
        let marker = request_restart(w, || true, || Ok(()), |_| Ok(())).unwrap();
        new_side.join().unwrap();
        assert_eq!(
            marker.state,
            State::Started,
            "returned once the new window said so"
        );
        assert_eq!(read_marker(&dir).unwrap().state, State::Started);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancelling_the_question_changes_nothing() {
        let dir = scratch("flow-cancel");
        let mut w = window(&dir, "tok", 1_700_000_100);
        w.needs_confirm = true;
        w.stops_rustermd = true;
        let mut stopped = false;
        let mut opened = false;
        let result = request_restart(
            w,
            || false,
            || {
                stopped = true;
                Ok(())
            },
            |_| {
                opened = true;
                Ok(())
            },
        );
        assert_eq!(result.unwrap_err(), Refusal::Cancelled);
        assert!(!stopped && !opened);
        assert_eq!(read_marker(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_stop_of_rustermd_restarts_nothing() {
        let dir = scratch("flow-stop");
        let mut w = window(&dir, "tok", 1_700_000_100);
        w.stops_rustermd = true;
        let mut opened = false;
        let result = request_restart(
            w,
            || true,
            || Err("rustermd did not answer".into()),
            |_| {
                opened = true;
                Ok(())
            },
        );
        assert_eq!(
            result.unwrap_err(),
            Refusal::StopFailed("rustermd did not answer".into())
        );
        assert!(!opened);
        assert_eq!(read_marker(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_second_restart_while_one_waits_is_refused_without_asking() {
        let dir = scratch("flow-second");
        begin(
            &dir,
            OldProcess {
                pid: 4120,
                started: 1_700_000_000,
            },
            "0.6.3+abc1234",
            "first",
            1_700_000_100,
        )
        .unwrap();
        let mut asked = false;
        let result = request_restart(
            window(&dir, "second", 1_700_000_110),
            || {
                asked = true;
                true
            },
            || Ok(()),
            |_| Ok(()),
        );
        assert_eq!(result.unwrap_err(), Refusal::AlreadyWaiting);
        assert!(!asked);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_window_that_cannot_be_opened_leaves_the_old_one_open_and_says_why() {
        let dir = scratch("flow-open");
        let result = request_restart(
            window(&dir, "tok", 1_700_000_100),
            || true,
            || Ok(()),
            |_| Err("open failed: no bundle".into()),
        );
        assert_eq!(
            result.unwrap_err(),
            Refusal::OpenFailed("open failed: no bundle".into())
        );
        let failed = read_marker(&dir).unwrap();
        assert_eq!(failed.state, State::NotStarted);
        assert!(
            !blocks_new_restart(Some(&failed), 1_700_000_101),
            "does not block the next try"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_window_that_never_says_started_is_not_started_after_the_timeout() {
        let dir = scratch("flow-never");
        let result = request_restart(
            window(&dir, "tok", 1_700_000_100),
            || true,
            || Ok(()),
            |_| Ok(()),
        );
        assert_eq!(result.unwrap_err(), Refusal::NotStarted);
        assert_eq!(read_marker(&dir).unwrap().state, State::NotStarted);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_new_window_only_starts_a_restart_with_its_own_token() {
        let dir = scratch("flow-token");
        begin(
            &dir,
            OldProcess {
                pid: 4120,
                started: 1_700_000_000,
            },
            "0.6.3+abc1234",
            "tok",
            1_700_000_100,
        )
        .unwrap();
        assert!(new_window_starts(&dir, "someone-else").is_err());
        assert_eq!(read_marker(&dir).unwrap().state, State::Requested);
        assert!(new_window_starts(&dir, "tok").is_ok());
        assert!(new_window_starts(&dir, "tok").is_err(), "already started");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_new_window_waits_for_the_old_one_and_gives_up_when_it_stays() {
        let dir = scratch("flow-wait");
        begin(
            &dir,
            OldProcess {
                pid: 4120,
                started: 1_700_000_000,
            },
            "0.6.3+abc1234",
            "tok",
            1_700_000_100,
        )
        .unwrap();
        new_window_starts(&dir, "tok").unwrap();
        let alive = wait_for_old_window(
            &dir,
            "tok",
            |_| Some(1_700_000_000),
            Duration::from_millis(100),
        );
        assert!(alive.is_err());
        assert_eq!(read_marker(&dir).unwrap().state, State::Failed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_new_window_goes_on_once_the_old_pid_is_gone() {
        let dir = scratch("flow-gone");
        begin(
            &dir,
            OldProcess {
                pid: 4120,
                started: 1_700_000_000,
            },
            "0.6.3+abc1234",
            "tok",
            1_700_000_100,
        )
        .unwrap();
        new_window_starts(&dir, "tok").unwrap();
        assert!(wait_for_old_window(&dir, "tok", |_| None, Duration::from_millis(100)).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn attaching_with_the_same_tab_ids_is_attached() {
        let dir = scratch("flow-attached");
        begin(
            &dir,
            OldProcess {
                pid: 4120,
                started: 1_700_000_000,
            },
            "0.6.3+abc1234",
            "tok",
            1_700_000_100,
        )
        .unwrap();
        new_window_starts(&dir, "tok").unwrap();
        let saved = tabs(&["7", "8", "9"]);
        assert_eq!(
            attach_and_check(&dir, "tok", &saved, || Ok(saved.clone())),
            Ok(3)
        );
        let done = read_marker(&dir).unwrap();
        assert_eq!((done.state, done.tabs), (State::Attached, 3));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn attaching_with_other_tab_ids_or_an_error_is_failed() {
        let dir = scratch("flow-differ");
        begin(
            &dir,
            OldProcess {
                pid: 4120,
                started: 1_700_000_000,
            },
            "0.6.3+abc1234",
            "tok",
            1_700_000_100,
        )
        .unwrap();
        new_window_starts(&dir, "tok").unwrap();
        let saved = tabs(&["7", "8", "9"]);
        let differ = attach_and_check(&dir, "tok", &saved, || Ok(tabs(&["7", "8", "10"])));
        assert_eq!(
            differ,
            Err("the tabs differ from the ones before the restart".into())
        );
        assert_eq!(read_marker(&dir).unwrap().state, State::Failed);
        let _ = std::fs::remove_dir_all(&dir);

        let dir = scratch("flow-attach-error");
        begin(
            &dir,
            OldProcess {
                pid: 4120,
                started: 1_700_000_000,
            },
            "0.6.3+abc1234",
            "tok",
            1_700_000_100,
        )
        .unwrap();
        new_window_starts(&dir, "tok").unwrap();
        let error = attach_and_check(
            &dir,
            "tok",
            &saved,
            || Err("rustermd did not answer".into()),
        );
        assert_eq!(error, Err("rustermd did not answer".into()));
        assert_eq!(read_marker(&dir).unwrap().state, State::Failed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_whole_restart_from_request_to_attached() {
        let dir = scratch("flow-whole");
        let saved = tabs(&["7", "8"]);
        let new_dir = dir.clone();
        let new_saved = saved.clone();
        let new_side = std::thread::spawn(move || {
            while new_window_starts(&new_dir, "tok").is_err() {
                std::thread::sleep(Duration::from_millis(5));
            }
            wait_for_old_window(&new_dir, "tok", |_| None, Duration::from_secs(5)).unwrap();
            attach_and_check(&new_dir, "tok", &new_saved, || Ok(new_saved.clone())).unwrap()
        });
        let mut w = window(&dir, "tok", 1_700_000_100);
        w.start_timeout = Duration::from_secs(5);
        request_restart(w, || true, || Ok(()), |_| Ok(())).unwrap();
        assert_eq!(new_side.join().unwrap(), 2);
        assert_eq!(read_marker(&dir).unwrap().state, State::Attached);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_process_start_stamp_is_stable_and_tells_starts_apart() {
        let a = stamp("Sat Dec 19 23:10:01 2026");
        assert_eq!(a, stamp("Sat Dec 19 23:10:01 2026"));
        assert_ne!(a, stamp("Sat Dec 19 23:10:02 2026"));
        assert_ne!(a, 0);
    }

    #[test]
    fn exit_codes_are_0_to_3() {
        assert_eq!(exit_code(Outcome::Attached), 0);
        assert_eq!(exit_code(Outcome::Cancelled), 1);
        assert_eq!(exit_code(Outcome::NotStarted), 2);
        assert_eq!(exit_code(Outcome::Failed), 3);
    }
}

#[cfg(test)]
mod handoff {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("rusterm-handoff-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The environment variable that lets the next test run.
    const LOCK_PROBE: &str = "RUSTERM_LOCK_PROBE";

    /// Run by the test after it, in a process of its own: a program that another
    /// test starts would have a copy of the lock for a moment.
    #[test]
    #[ignore = "a probe that another test runs in its own process"]
    fn lock_probe() {
        if std::env::var_os(LOCK_PROBE).is_none() {
            return;
        }
        let dir = scratch("one");
        let held = lock(&dir).expect("free");
        assert!(lock(&dir).is_none());
        drop(held);
        assert!(lock(&dir).is_some());

        // Why it must be alone: the lock is held as long as any copy is open.
        let held = lock(&dir).expect("free");
        let start = StartedProgram::before_its_exec();
        drop(held);
        assert!(lock(&dir).is_none());
        drop(start);
        assert!(lock(&dir).is_some());
        println!("lock-probe-ran");
    }

    #[test]
    fn one_holds_the_lock_at_a_time_and_a_dropped_lock_is_free() {
        let module = module_path!().split_once("::").expect("a module path").1;
        let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .arg(format!("{module}::lock_probe"))
            .args(["--exact", "--ignored", "--nocapture", "--test-threads=1"])
            .env(LOCK_PROBE, "1")
            .output()
            .expect("run the probe");
        let said = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && said.contains("lock-probe-ran"),
            "{said}{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// A program that another thread starts, stopped between `fork` and `exec`:
    /// until its `exec` it has a copy of every open file of this process.
    struct StartedProgram {
        pid: libc::pid_t,
        go_on: Option<std::os::fd::OwnedFd>,
    }

    impl StartedProgram {
        fn before_its_exec() -> Self {
            use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
            let mut ends = [0; 2];
            // SAFETY: `ends` has room for the two descriptors.
            assert_eq!(unsafe { libc::pipe(ends.as_mut_ptr()) }, 0);
            // SAFETY: both are open and belong to nobody else.
            let [wait, go_on] = ends.map(|fd| unsafe { OwnedFd::from_raw_fd(fd) });
            let (wait_fd, go_on_fd) = (wait.as_raw_fd(), go_on.as_raw_fd());
            // SAFETY: the child calls only functions that are safe after a fork.
            let pid = unsafe { libc::fork() };
            if pid == 0 {
                // SAFETY: as above; `read` ends when the parent closes its end.
                unsafe {
                    libc::close(go_on_fd);
                    libc::read(wait_fd, (&mut [0u8; 1]).as_mut_ptr().cast(), 1);
                    libc::_exit(0);
                }
            }
            assert!(pid > 0);
            Self {
                pid,
                go_on: Some(go_on),
            }
        }
    }

    impl Drop for StartedProgram {
        fn drop(&mut self) {
            drop(self.go_on.take());
            // SAFETY: a child of this process that nobody else waits for.
            unsafe { libc::waitpid(self.pid, std::ptr::null_mut(), 0) };
        }
    }

    #[test]
    fn the_new_window_waits_while_the_old_one_holds_the_lock() {
        let dir = scratch("waits");
        let old = OldProcess { pid: 1, started: 1 };
        begin(&dir, old, "build", "tok", 100).unwrap();
        let held = lock(&dir);
        // As when `ps` fails: the process seems gone.
        let result = wait_for_old_window(&dir, "tok", |_| None, Duration::from_millis(100));
        assert!(result.is_err());
        drop(held);
    }
}
