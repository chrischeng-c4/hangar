use std::fs;
use std::path::Path;
use std::process::Command;

fn output(command: &mut Command) -> Option<String> {
    let output = command.output().ok()?;
    output.status.success().then_some(())?;
    String::from_utf8(output.stdout).ok()
}

fn rusterm_revision() -> Option<String> {
    // In a linked worktree HEAD and the branch ref live in different directories.
    let data = output(
        Command::new("git")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args([
                "rev-parse",
                "--git-path",
                "HEAD",
                "--git-common-dir",
                "--short",
                "HEAD",
            ]),
    )?;
    let mut lines = data.lines();
    let head_path = lines.next()?;
    let common = Path::new(lines.next()?);
    println!("cargo:rerun-if-changed={head_path}");
    if let Ok(head) = fs::read_to_string(head_path) {
        if let Some(reference) = head.trim().strip_prefix("ref: ") {
            println!(
                "cargo:rerun-if-changed={}",
                common.join(reference).display()
            );
        }
    }
    lines.next().map(str::to_owned)
}

fn component(name: &str, version: &str, revision: Option<&str>) {
    println!("cargo:rustc-env=RUSTERM_{name}_VERSION={version}");
    if let Some(sha) = revision.filter(|s| s.len() >= 8 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        println!("cargo:rustc-env=RUSTERM_{name}_GIT_SHA={sha}");
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=RUSTERM_RUSH_SHA");
    if let Ok(sha) = std::env::var("RUSTERM_RUSH_SHA") {
        assert!(sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()));
        println!("cargo:rustc-env=RUSTERM_RUSH_SHA={sha}");
    }
    println!("cargo:rerun-if-env-changed=RUSTERM_RUSH_TAG");
    if let Ok(tag) = std::env::var("RUSTERM_RUSH_TAG") {
        // Empty when the tag was not checked (a development override).
        if !tag.is_empty() {
            let digits = tag.strip_prefix('v').is_some_and(|v| {
                v.split('.').count() == 3
                    && v.split('.')
                        .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            });
            assert!(digits, "RUSTERM_RUSH_TAG must look like v0.7.0");
            println!("cargo:rustc-env=RUSTERM_RUSH_TAG={tag}");
        }
    }
    println!("cargo:rerun-if-changed=Cargo.lock");
    let sha = rusterm_revision().unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=RUSTERM_GIT_SHA={sha}");

    let lock = fs::read_to_string("Cargo.lock").expect("read Rusterm's Cargo.lock");
    let lock = toml_edit::Document::parse(lock).expect("parse Cargo.lock");
    let packages = lock["package"]
        .as_array_of_tables()
        .expect("locked packages");
    for (name, package) in [("WEAVE", "weave-desktop"), ("SURFACE", "surface")] {
        let mut entries = packages
            .iter()
            .filter(|p| p["name"].as_str() == Some(package));
        let entry = entries
            .next()
            .unwrap_or_else(|| panic!("missing {package} in Cargo.lock"));
        assert!(
            entries.next().is_none(),
            "ambiguous {package} in Cargo.lock"
        );
        let version = entry["version"].as_str().expect("locked package version");
        // A branch, tag or rev query may differ from the resolved Git commit.
        let revision = entry
            .get("source")
            .and_then(|item| item.as_str())
            .and_then(|source| source.strip_prefix("git+"))
            .and_then(|source| source.rsplit_once('#'))
            .map(|(_, hash)| hash);
        component(name, version, revision);
    }
}
