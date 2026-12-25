//! Versions shared by App settings and the local CLI. Rush is a separate executable.
use std::fmt;
use std::io::Read;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::rush_bridge::{self, TelemetrySnapshot};
use crate::terminal;

#[derive(Clone, Copy, serde::Serialize)]
pub(crate) struct Version<'a> {
    pub version: Option<&'a str>,
    pub git_sha: Option<&'a str>,
}

impl fmt::Display for Version<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.version.unwrap_or("unavailable"))?;
        if let Some(sha) = self.git_sha {
            write!(
                f,
                " ({sha:.8}{})",
                if sha.ends_with("-dirty") { "*" } else { "" }
            )?;
        }
        Ok(())
    }
}

pub(crate) const RUSTERM: Version<'static> = Version {
    version: Some(env!("CARGO_PKG_VERSION")),
    git_sha: Some(env!(crate::names::var!("GIT_SHA"))),
};

pub(crate) fn components(rush: Option<&str>) -> [(&'static str, Version<'_>); 3] {
    [
        (
            "Rush",
            Version {
                version: rush.map(|v| v.split('@').next().unwrap_or(v)),
                git_sha: rush.and_then(|v| v.split_once('@').map(|(_, sha)| sha)),
            },
        ),
        (
            "Weave",
            Version {
                version: Some(env!(crate::names::var!("WEAVE_VERSION"))),
                git_sha: option_env!(crate::names::var!("WEAVE_GIT_SHA")),
            },
        ),
        (
            "Surface",
            Version {
                version: Some(env!(crate::names::var!("SURFACE_VERSION"))),
                git_sha: option_env!(crate::names::var!("SURFACE_GIT_SHA")),
            },
        ),
    ]
}

/// What Settings knows of the Rush that new tabs run.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) enum Rush {
    /// It was not asked, or did not answer in time. This says nothing about it.
    #[default]
    NoAnswer,
    /// It is being asked.
    Asking,
    /// Its version, or `None` when there is no Rush that says one.
    Says(Option<String>),
}

impl Rush {
    /// What stands in the place of its version.
    pub(crate) fn version(&self) -> Option<&str> {
        match self {
            Self::NoAnswer => None,
            Self::Asking => Some("Checking…"),
            Self::Says(version) => version.as_deref(),
        }
    }

    /// Only an answer can say this.
    fn is_other_than(&self, commit: &str) -> bool {
        let Self::Says(version) = self else {
            return false;
        };
        let found = version.as_deref().and_then(|v| v.split_once('@'));
        found.is_none_or(|(_, found)| found != commit)
    }
}

/// The state of the Rush daemon in Settings. `expected` is the commit that the
/// app was built for.
pub(crate) fn rush_state<'a>(
    daemon: Option<&'a TelemetrySnapshot>,
    rush: &Rush,
    expected: Option<&str>,
) -> &'a str {
    match daemon {
        None => "Unavailable",
        Some(daemon) if daemon.sync_state.is_empty() => {
            concat!("Restart required · ", crate::names::daemon!())
        }
        Some(_) if expected.is_some_and(|commit| rush.is_other_than(commit)) => "Mismatch",
        Some(daemon) => &daemon.sync_state,
    }
}

/// Asks the Rush that new tabs run.
pub(crate) fn rush() -> Rush {
    rush_program().map_or(Rush::Says(None), |program| ask_rush(&program))
}

fn ask_rush(program: &std::path::Path) -> Rush {
    ask(program).map_or_else(|Late| Rush::NoAnswer, Rush::Says)
}

/// Use the same shell resolution as new tabs. Never run a login fallback,
/// another shell or the rush-agent shim (its argument would be a command).
fn rush_program() -> Option<std::path::PathBuf> {
    let shell = terminal::default_shell().ok()?;
    let runs = !shell.fallback
        && shell.program.is_absolute()
        && rush_bridge::is_rush_program(&shell.program)
        && !shell.program.ends_with("rush-agent");
    runs.then_some(shell.program)
}
/// A program did not answer in time. This says nothing about its version.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Late;

/// How long the app waits for a program or a daemon that answers one question.
/// A test that is not about time sets [`TEST_LIMIT`] for its own thread, so that
/// it does not depend on how fast a stand-in gets to run.
pub(crate) fn limit(usual: Duration) -> Duration {
    #[cfg(test)]
    if let Some(limit) = TEST_LIMIT.get() {
        return limit;
    }
    usual
}
#[cfg(test)]
thread_local! {
    pub(crate) static TEST_LIMIT: std::cell::Cell<Option<Duration>> =
        const { std::cell::Cell::new(None) };
}

pub(crate) fn probe(path: &std::path::Path) -> Option<String> {
    ask(path).ok().flatten()
}
fn ask(path: &std::path::Path) -> Result<Option<String>, Late> {
    // The second try after a late answer asks for the same: macOS looks at a new
    // program before its first run, and the line for people has no commit.
    let json = read_version(path, true, &[]).or_else(|Late| read_version(path, true, &[]))?;
    let line = match json {
        Some(line) => Some(line),
        None => read_version(path, false, &[])?,
    };
    Ok(line.and_then(|line| version_of(&line)))
}
fn version_of(line: &str) -> Option<String> {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
        let version = validate(v["version"].as_str()?)?;
        let sha = v["git_sha"].as_str()?;
        if sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(format!(
                "{version}@{sha}{}",
                if v["dirty"].as_bool() == Some(false) {
                    ""
                } else {
                    "-dirty"
                }
            ));
        }
        return Some(version);
    }
    validate(
        line.strip_suffix('\n')
            .unwrap_or(line)
            .strip_prefix("rush ")?,
    )
}
/// The commit that the rush at `path` reports, with `-dirty` when it was built
/// from changed files.
#[cfg(test)]
pub(crate) fn revision(path: &std::path::Path) -> Option<String> {
    ask_revision(path).ok().flatten()
}
/// As [`revision`], and tells a program that did not answer in time from one
/// that is not there or names no commit.
pub(crate) fn ask_revision(path: &std::path::Path) -> Result<Option<String>, Late> {
    let version = ask(path)?;
    Ok(version.and_then(|v| v.split_once('@').map(|(_, commit)| commit.to_owned())))
}
fn read_version(
    path: &std::path::Path,
    json: bool,
    env: &[(&str, &str)],
) -> Result<Option<String>, Late> {
    let Some((mut child, reader)) = start_version(path, json, env) else {
        return Ok(None);
    };
    let deadline = Instant::now() + limit(Duration::from_millis(500));
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return Ok(None),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(2)),
            state => {
                let _ = child.kill();
                let _ = child.wait();
                return if state.is_ok() { Err(Late) } else { Ok(None) };
            }
        }
    }
    let mut line = Vec::new();
    match reader.take(1024).read_to_end(&mut line) {
        // The program has ended, so its answer is complete. Another one still has
        // the output open: a descendant, or a program that another thread started
        // before the socket was marked to be closed for it.
        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {}
        Err(_) => return Ok(None),
        Ok(_) => {}
    }
    Ok(String::from_utf8(line).ok())
}
fn start_version(
    path: &std::path::Path,
    json: bool,
    env: &[(&str, &str)],
) -> Option<(std::process::Child, UnixStream)> {
    // A wrapper may hang, flood stdout or leave it open in a descendant.
    // A version fits in the socket buffer. Read only after exit, without blocking.
    let (reader, writer) = UnixStream::pair().ok()?;
    reader.set_nonblocking(true).ok()?;
    let child = Command::new(path)
        .arg("--version")
        .args(json.then_some("--json"))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(OwnedFd::from(writer))
        .spawn()
        .ok()?;
    Some((child, reader))
}
fn validate(version: &str) -> Option<String> {
    // Only display a short version, never arbitrary output or control sequences.
    let core = version.split(['-', '+']).next()?;
    let mut fields = core.split('.');
    if version.len() > 24
        || fields.clone().count() != 3
        || !fields.all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        || !version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
    {
        return None;
    }
    Some(version.to_owned())
}

/// Environment variable that tells `rusterm --version --json` not to start the
/// rush probe. The probe of an installed bundle sets it: the install checks
/// do not need rush's version, and a stuck rush must not hold them up.
pub(crate) const SKIP_RUSH_ENV: &str = crate::names::var!("VERSION_SKIP_RUSH");

/// The rush version for `--version`, or `None` when the query asks to skip it.
/// `probe` runs only when it is not skipped.
pub(crate) fn rush_for_query_with(
    skip: bool,
    probe: impl FnOnce() -> Option<String>,
) -> Option<String> {
    if skip {
        None
    } else {
        probe()
    }
}

/// The rush version for `rusterm --version --json`. Skipped when the caller set
/// [`SKIP_RUSH_ENV`]; the installed-build probe always does.
pub(crate) fn rush_for_query() -> Option<String> {
    let skip = std::env::var_os(SKIP_RUSH_ENV).is_some_and(|v| !v.is_empty());
    rush_for_query_with(skip, || probe(&rush_program()?))
}

/// The JSON of `rusterm --version --json`: the build and the rustermd protocol.
pub(crate) fn version_json(rush: Option<&str>, rustermd_protocol: u32) -> serde_json::Value {
    let mut info = serde_json::json!({
        "name": crate::names::CLI,
        "version": RUSTERM.version,
        "git_sha": RUSTERM.git_sha,
        "expected_rush_sha": option_env!(crate::names::var!("RUSH_SHA")),
        "expected_rush_tag": option_env!(crate::names::var!("RUSH_TAG")),
        "rustermd_protocol": rustermd_protocol,
    });
    for (name, version) in components(rush) {
        info[name.to_ascii_lowercase()] = serde_json::json!(version);
    }
    if let Some(sha) = components(rush)[0].1.git_sha {
        info["rush"]["git_sha"] = serde_json::json!(sha.trim_end_matches("-dirty"));
        info["rush"]["dirty"] = serde_json::json!(sha.ends_with("-dirty"));
    }
    if crate::instance_name() != crate::names::CLI {
        info["instance"] = serde_json::json!(crate::instance_name());
    }
    info
}

/// Reads what an installed Rusterm reports with `--version --json`, without
/// starting its window: the build and the rustermd protocol. A program that
/// does not answer in time, exits with an error or reports no protocol is
/// `None`.
pub(crate) fn probe_installed(path: &std::path::Path) -> Option<crate::restart::InstalledBuild> {
    let answer = read_version(path, true, &[(SKIP_RUSH_ENV, "1")]).ok()?;
    crate::restart::parse_version(&answer?)
}

#[cfg(test)]
mod restart_probe_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const SHA: &str = "abc1234def5678abc1234def5678abc1234def56";

    fn stub(name: &str, body: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("rusterm-probe-test-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rusterm");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// A probe that has to answer. A fork of another test can still hold the
    /// script open for writing (ETXTBSY), and a loaded machine can take longer
    /// than the probe waits. Try again.
    fn probed(path: &std::path::Path) -> crate::restart::InstalledBuild {
        (0..20)
            .find_map(|_| {
                probe_installed(path).or_else(|| {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    None
                })
            })
            .expect("a build")
    }

    #[test]
    fn the_probe_reads_the_build_and_the_protocol_of_a_stub() {
        let path = stub(
            "reads",
            &format!(r#"echo '{{"version":"0.6.3","git_sha":"{SHA}","rustermd_protocol":2}}'"#),
        );
        let built = probed(&path);
        assert_eq!(built.version, "0.6.3");
        assert_eq!(built.git_sha, SHA);
        assert_eq!(built.protocol, Some(2));
    }

    #[test]
    fn a_program_that_hangs_is_not_waited_for() {
        let path = stub("hangs", "sleep 5");
        let started = std::time::Instant::now();
        assert!(probe_installed(&path).is_none());
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn an_error_exit_is_none() {
        let failing = stub(
            "fails",
            &format!(
                r#"echo '{{"version":"0.6.3","git_sha":"{SHA}","rustermd_protocol":2}}'; exit 1"#
            ),
        );
        assert!(probe_installed(&failing).is_none());
    }

    #[test]
    fn the_probe_asks_the_installed_program_not_to_start_rush() {
        let path = stub(
            "no-rush",
            &format!(
                r#"if [ -z "$RUSTERM_VERSION_SKIP_RUSH" ]; then exit 1; fi; echo '{{"version":"0.6.3","git_sha":"{SHA}","rustermd_protocol":2}}'"#
            ),
        );
        let built = probed(&path);
        assert_eq!(built.protocol, Some(2));
    }

    #[test]
    fn an_old_build_without_a_protocol_is_known_but_its_protocol_is_unknown() {
        let old = stub(
            "old-proto",
            &format!(r#"echo '{{"version":"0.6.3","git_sha":"{SHA}"}}'"#),
        );
        let built = probed(&old);
        assert_eq!(built.protocol, None);
    }

    #[test]
    fn a_missing_program_is_none() {
        assert!(probe_installed(std::path::Path::new("/nonexistent/rusterm-probe")).is_none());
    }
}

#[cfg(test)]
mod revision_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A rush of the commit `c` * 40. `first` runs before each answer.
    fn rush(name: &str, first: &str, after: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("rusterm-revision-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rush");
        let commit = "c".repeat(40);
        let script = format!(
            "#!/bin/sh\n{first}\nif [ \"$2\" = --json ]; then\n  \
             echo '{{\"version\":\"0.9.0\",\"git_sha\":\"{commit}\",\"dirty\":false}}'\n\
             else\n  echo 'rush 0.9.0'\nfi\n{after}\n"
        );
        // Another program writes it. A file that this process has open for
        // writing can be open in a program of another test too, and is not run.
        let text = dir.join("text");
        std::fs::write(&text, script).unwrap();
        let copied = Command::new("/bin/cp").arg(&text).arg(&path).status();
        assert!(copied.unwrap().success());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// The line for people has no commit, so it is no second try for the commit.
    #[test]
    fn a_rush_that_is_late_once_still_says_its_commit() {
        // The first answer of each of them is late, so one question gets the commit
        // only with its second try. On a very busy machine that one can be late
        // too. Then the next program is asked, and never the same one again.
        let commit = (0..20).find_map(|n| {
            let late = r#"mkdir "$0.asked" 2>/dev/null && exec sleep 5"#;
            ask_revision(&rush(&format!("late-{n}"), late, "")).ok()
        });
        assert_eq!(commit, Some(Some("c".repeat(40))));
    }

    #[test]
    fn a_program_that_is_late_is_told_from_one_that_is_not_there() {
        let path = rush("stuck", "exec sleep 5", "");
        assert_eq!(ask_revision(&path), Err(Late));
        assert_eq!(ask_revision(&path.with_extension("gone")), Ok(None));
    }

    /// The state in Settings for an app that was built for the commit `c` * 40,
    /// and whose daemon was found to be of that commit.
    fn shown(rush: &Rush) -> String {
        let daemon = TelemetrySnapshot {
            sync_state: "Synced".into(),
            ..Default::default()
        };
        rush_state(Some(&daemon), rush, Some(&"c".repeat(40))).to_owned()
    }

    #[test]
    fn settings_shows_the_known_state_for_a_rush_that_is_late_twice() {
        // It never answers, so the second question is late too.
        let late = ask_rush(&rush("late-twice", "exec sleep 5", ""));
        assert_eq!(shown(&late), "Synced");
        assert_eq!(late.version(), None, "the line of Rush says unavailable");
    }

    #[test]
    fn settings_shows_the_known_state_while_rush_is_asked_and_when_nobody_asked() {
        assert_eq!(shown(&Rush::Asking), "Synced");
        assert_eq!(shown(&Rush::default()), "Synced");
        assert_eq!(Rush::Asking.version(), Some("Checking…"));
    }

    #[test]
    fn settings_shows_a_mismatch_for_a_rush_that_is_not_the_expected_one() {
        TEST_LIMIT.set(Some(Duration::from_secs(60)));
        let path = rush("in-time", "", "");
        assert_eq!(shown(&ask_rush(&path)), "Synced");
        let gone = ask_rush(&path.with_extension("gone"));
        assert_eq!(shown(&gone), "Mismatch", "there is no rush");
        for version in ["0.9.0".to_owned(), format!("0.9.0@{}", "d".repeat(40))] {
            assert_eq!(shown(&Rush::Says(Some(version))), "Mismatch");
        }
    }

    #[test]
    fn settings_shows_a_daemon_that_is_not_there_or_too_old_before_the_rush() {
        let commit = "c".repeat(40);
        let state = |daemon| rush_state(daemon, &Rush::Says(None), Some(&commit)).to_owned();
        assert_eq!(state(None), "Unavailable");
        let old = TelemetrySnapshot::default();
        assert_eq!(state(Some(&old)), "Restart required · rustermd");
        // An app that was built for no commit compares nothing.
        let mut daemon = old;
        daemon.sync_state = "Update pending".into();
        let shown = rush_state(Some(&daemon), &Rush::Says(None), None);
        assert_eq!(shown, "Update pending");
    }

    /// Any program that the app starts at the same moment on another thread can
    /// get a copy of the open output, and keeps it for as long as it runs.
    #[test]
    fn an_answer_counts_while_another_program_holds_the_output_open() {
        TEST_LIMIT.set(Some(Duration::from_secs(60)));
        let path = rush("held", "", "sleep 5 &");
        assert_eq!(revision(&path), Some("c".repeat(40)));
    }
}

#[cfg(test)]
mod version_query_tests {
    use super::*;

    #[test]
    fn the_version_json_names_the_rustermd_protocol() {
        let json = version_json(None, 2);
        assert_eq!(json["rustermd_protocol"], 2);
        assert_eq!(json["version"], env!("CARGO_PKG_VERSION"));
        assert!(json.get("git_sha").is_some());
    }

    #[test]
    fn a_skipped_rush_probe_is_not_started() {
        let mut ran = false;
        let rush = rush_for_query_with(true, || {
            ran = true;
            Some("0.1.0".to_owned())
        });
        assert_eq!(rush, None);
        assert!(!ran);
    }

    #[test]
    fn a_stuck_rush_is_not_waited_for_when_skipped() {
        let started = std::time::Instant::now();
        let rush = rush_for_query_with(true, || {
            std::thread::sleep(std::time::Duration::from_secs(5));
            Some("0.1.0".to_owned())
        });
        assert_eq!(rush, None);
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }

    #[test]
    fn rush_is_asked_when_not_skipped() {
        assert_eq!(
            rush_for_query_with(false, || Some("0.1.0".to_owned())),
            Some("0.1.0".to_owned())
        );
    }
}
