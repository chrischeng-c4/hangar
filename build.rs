use std::env;
use std::fs;
use std::path::Path;
use std::process::Command;

fn output(command: &mut Command) -> Option<String> {
    let output = command.output().ok()?;
    output.status.success().then_some(())?;
    String::from_utf8(output.stdout).ok()
}

fn hangar_revision() -> Option<String> {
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
    println!("cargo:rustc-env=HANGAR_{name}_VERSION={version}");
    if let Some(sha) = revision.filter(|s| s.len() >= 8 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        println!("cargo:rustc-env=HANGAR_{name}_GIT_SHA={sha}");
    }
}

fn main() {
    println!("cargo:rerun-if-changed=Cargo.lock");
    println!("cargo:rerun-if-changed=rust-toolchain.toml");
    println!("cargo:rerun-if-env-changed=RUSTC");
    let sha = hangar_revision().unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=HANGAR_GIT_SHA={sha}");

    // Cargo selects the compiler. The toolchain file is only a request to rustup.
    let rustc = env::var_os("RUSTC").expect("Cargo sets RUSTC");
    let details = output(Command::new(rustc).arg("-vV")).expect("query the build compiler");
    let field = |prefix: &str| details.lines().find_map(|line| line.strip_prefix(prefix));
    component(
        "RUST",
        field("release: ").unwrap_or("unknown"),
        field("commit-hash: "),
    );

    let lock = fs::read_to_string("Cargo.lock").expect("read Hangar's Cargo.lock");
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
