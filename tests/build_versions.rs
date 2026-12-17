//! Build versions are part of the executable and work outside a checkout.
use std::process::Command;

use serde_json::Value;

fn run(args: &[&str]) -> String {
    let mut command = Command::new(env!("CARGO_BIN_EXE_hangar"));
    command
        .args(args)
        .current_dir(std::env::temp_dir())
        .env_clear()
        .env("PATH", "/no-build-tools");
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
    assert_eq!(info["name"], "hangar");
    assert_eq!(info["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(info["git_sha"], env!("HANGAR_GIT_SHA"));

    let mut lines = plain.lines();
    let first = format!(
        "hangar {} ({})",
        env!("CARGO_PKG_VERSION"),
        env!("HANGAR_GIT_SHA")
    );
    assert_eq!(lines.next(), Some(first.as_str()));
    for (key, label) in [("rust", "Rust"), ("weave", "Weave"), ("surface", "Surface")] {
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

#[test]
fn rust_metadata_matches_the_toolchain_running_the_tests() {
    let info: Value = serde_json::from_str(&run(&["-V", "--json"])).unwrap();
    let compiler = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let output = Command::new(compiler).arg("-vV").output().unwrap();
    assert!(output.status.success());
    let details = String::from_utf8(output.stdout).unwrap();
    let field = |prefix: &str| details.lines().find_map(|line| line.strip_prefix(prefix));
    assert_eq!(info["rust"]["version"].as_str(), field("release: "));
    assert_eq!(
        info["rust"]["git_sha"].as_str(),
        field("commit-hash: ").filter(|hash| *hash != "unknown")
    );
}
