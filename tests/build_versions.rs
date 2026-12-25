//! Rusterm and its dependencies are built in. Rush is resolved at runtime.
#[path = "support/home.rs"]
mod home;

use home::Alone;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::Value;

#[path = "support/rusterm_bin.rs"]
mod rusterm_bin;

fn run(args: &[&str]) -> String {
    run_with(args, &[])
}

fn run_with(args: &[&str], env: &[(&str, &Path)]) -> String {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rusterm"));
    command
        .args(args)
        .current_dir(std::env::temp_dir())
        .alone()
        .env("PATH", "/no-build-tools")
        .envs(env.iter().copied());
    // Coverage-instrumented children must write their counters to the CI run.
    if let Some(profile) = std::env::var_os("LLVM_PROFILE_FILE") {
        command.env("LLVM_PROFILE_FILE", profile);
    }
    let output = command.output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn version_aliases_report_the_same_build_without_external_tools() {
    let plain = run(&["--version"]);
    let json = run(&["--version", "--json"]);
    for alias in ["-V", "version"] {
        assert_eq!(run(&[alias]), plain);
        assert_eq!(run(&[alias, "--json"]), json);
    }

    let info: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(info["name"], "rusterm");
    assert_eq!(info["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(info["git_sha"], env!("RUSTERM_GIT_SHA"));

    let mut lines = plain.lines();
    let first = format!(
        "rusterm {} ({})",
        env!("CARGO_PKG_VERSION"),
        env!("RUSTERM_GIT_SHA")
    );
    assert_eq!(lines.next(), Some(first.as_str()));
    assert_eq!(lines.next(), Some("Rush unavailable"));
    assert_eq!(
        info["rush"],
        serde_json::json!({"version":null, "git_sha":null})
    );
    assert!(info.get("rust").is_none());
    for (key, label) in [("weave", "Weave"), ("surface", "Surface")] {
        let component = &info[key];
        let version = component["version"].as_str().expect("component version");
        assert!(
            version.starts_with(|c: char| c.is_ascii_digit()),
            "{component}"
        );
        let mut expected = format!("{label} {version}");
        if let Some(sha) = component["git_sha"].as_str() {
            assert!(sha.len() >= 8 && sha.bytes().all(|b| b.is_ascii_hexdigit()));
            expected.push_str(&format!(" ({:.8})", sha));
        }
        assert_eq!(lines.next(), Some(expected.as_str()));
    }
    assert_eq!(lines.next(), None);
}

#[test]
fn dependency_versions_match_the_resolved_packages() {
    let info: Value = serde_json::from_str(&run(&["version", "--json"])).unwrap();
    let lock = include_str!("../Cargo.lock");
    for (key, package) in [("weave", "weave-desktop"), ("surface", "surface")] {
        let version = info[key]["version"].as_str().unwrap();
        let entry = lock
            .split("[[package]]")
            .find(|entry| {
                entry
                    .trim_start()
                    .starts_with(&format!("name = \"{package}\"\nversion = \"{version}\""))
            })
            .expect("version from the package's own lock entry");
        let source = entry
            .lines()
            .find(|line| line.starts_with("source = \"git+"));
        let sha = source
            .and_then(|line| line.trim_end_matches('"').rsplit_once('#'))
            .map(|(_, sha)| sha);
        assert_eq!(info[key]["git_sha"].as_str(), sha, "{package}");
    }
}

/// The versions of issue 325. From here on an application can read the text that
/// an input method composes. Since those of issue 233 (v0.20.0) the thread of the
/// window does not wait for a late GPU or display.
#[test]
fn weave_and_surface_are_at_least_the_versions_of_rusterm_0_9_0() {
    let info: Value = serde_json::from_str(&run(&["version", "--json"])).unwrap();
    for (key, at_least) in [("weave", (0, 21, 0)), ("surface", (0, 21, 0))] {
        let version = info[key]["version"].as_str().unwrap();
        let mut parts = version.split('.').map(|part| part.parse::<u64>().unwrap());
        let mut next = || parts.next().unwrap();
        assert!((next(), next(), next()) >= at_least, "{key} {version}");
    }
}

/// Two revisions of Surface would give two copies of its types.
#[test]
fn every_surface_crate_is_locked_once_from_one_revision() {
    let lock = include_str!("../Cargo.lock");
    let mut names = Vec::new();
    let mut sources = Vec::new();
    for entry in lock.split("[[package]]") {
        let value = |key: &str| {
            entry
                .lines()
                .find_map(|line| line.strip_prefix(key)?.strip_prefix(" = \""))
                .map(|rest| rest.trim_end_matches('"'))
        };
        let Some(source) = value("source") else {
            continue;
        };
        if source.contains("/chrischeng-c4/surface?") {
            names.push(value("name").unwrap());
            sources.push(source);
        }
    }
    assert!(names.contains(&"surface"));
    let count = names.len();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), count, "a Surface crate is locked twice");
    sources.sort_unstable();
    sources.dedup();
    assert_eq!(sources.len(), 1, "{sources:?}");
}

struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("rusterm-version-{name}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn executable(&self, path: &str, script: &str) -> PathBuf {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        path
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn rush_follows_session_shell_precedence_and_replacement() {
    let f = Fixture::new("resolution");
    f.executable("rush", "echo rush 1.0.0");
    let path = ("PATH", f.0.as_path());
    let home = ("HOME", f.0.as_path());
    let plain = |env: &[(&str, &Path)]| run_with(&["-V"], env).lines().nth(1).unwrap().to_owned();
    assert_eq!(plain(&[path]), "Rush 1.0.0");
    f.executable(".local/bin/rush", "echo rush 2.0.0");
    assert_eq!(plain(&[path, home]), "Rush 2.0.0");
    let program = f.executable(
        "with spaces/rush-dev",
        r#"
        [ "$#" = 1 ] && [ "$1" = "--version" ] || exit 1
        echo rush 3.0.0-rc.1
    "#,
    );
    let env = [path, home, ("RUSTERM_SHELL", program.as_path())];
    assert_eq!(plain(&env), "Rush 3.0.0-rc.1");
    f.executable("with spaces/rush-dev", "echo rush 3.0.1");
    let info: Value = serde_json::from_str(&run_with(&["version", "--json"], &env)).unwrap();
    assert_eq!(
        info["rush"],
        serde_json::json!({"version":"3.0.1", "git_sha":null})
    );
    assert!(run(&["--help"]).contains("Rusterm, Rush, Weave and Surface"));
}

#[test]
fn never_runs_a_login_fallback_another_shell_or_an_agent_prefix() {
    let f = Fixture::new("fallback");
    let script = r#"echo called > "$0.called"; echo rush 9.0.0"#;
    for (key, name) in [
        ("SHELL", "rush"),
        ("RUSTERM_SHELL", "other"),
        ("RUSTERM_SHELL", "rush-agent"),
    ] {
        let program = f.executable(name, script);
        let text = run_with(&["--version"], &[(key, &program)]);
        assert_eq!(text.lines().nth(1), Some("Rush unavailable"));
        assert!(!program.with_extension("called").exists());
    }
}

#[test]
fn failing_noisy_or_slow_rush_does_not_break_rusterm_version() {
    let f = Fixture::new("failures");
    for script in [
        "echo rush 1.2.3; echo private >&2; exit 7",
        "echo other 1.2.3",
        "echo rush 1",
        "echo rush private",
        "echo rush 1.2.3.4",
        "echo rush 1.2.3; echo private",
        r#"printf 'rush 1.2.3\033[31m\n'"#,
        "while true; do echo rush 1.2.3; done",
        "exec /bin/sleep 10",
    ] {
        let program = f.executable("rush", script);
        let start = Instant::now();
        let text = run_with(&["--version"], &[("RUSTERM_SHELL", &program)]);
        assert!(start.elapsed() < Duration::from_secs(5));
        assert_eq!(text.lines().nth(1), Some("Rush unavailable"), "{script}");
        assert_eq!(text.lines().count(), 4);
    }
}

#[test]
fn reports_expected_rush_revision() {
    let out = rusterm_bin::command(env!("CARGO_BIN_EXE_rusterm"))
        .args(["--version", "--json"])
        .output()
        .unwrap();
    let info: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(info.get("expected_rush_sha").is_some());
    assert!(info.get("expected_rush_tag").is_some());
}

/// The version, the rush build and the names belong together. From 0.7.0 the
/// pair tag is `v` plus the version of the app, and the version is 0.7.1 or
/// later: rush 0.7.1 is the first one that reads the new variables. The commit
/// is checked for its form only, because it changes at each release.
#[test]
fn the_version_the_rush_build_and_the_names_changed_together() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let read = |name: &str| std::fs::read_to_string(root.join(name)).unwrap();
    assert_eq!(rusterm::names::CURRENT, rusterm::names::NEW);
    let version = env!("CARGO_PKG_VERSION");
    let numbers: Vec<u32> = version
        .split('.')
        .map(|part| part.parse().unwrap_or_else(|_| panic!("{version}")))
        .collect();
    assert_eq!(numbers.len(), 3, "{version}");
    assert!(
        (numbers[0], numbers[1], numbers[2]) >= (0, 7, 1),
        "{version}"
    );
    let pair = read("rush.pair");
    assert!(pair.contains(&format!("\ntag=v{version}\n")), "{pair}");
    let commit = pair
        .lines()
        .find_map(|line| line.strip_prefix("commit="))
        .unwrap_or("");
    assert!(
        commit.len() == 40
            && commit
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "{pair}"
    );
    assert!(read("scripts/names.sh").contains("NAMES_BUILT_PROGRAM=\"rusterm\""));
}
