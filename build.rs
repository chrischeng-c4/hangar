use std::fs;
use std::path::Path;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=.git/HEAD");
    if let Ok(head) = fs::read_to_string(".git/HEAD") {
        if let Some(ref_path) = head.trim().strip_prefix("ref: ") {
            let full = Path::new(".git").join(ref_path);
            if full.exists() {
                println!("cargo:rerun-if-changed={}", full.display());
            }
        }
    }

    let sha = Command::new("git")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_owned());

    println!("cargo:rustc-env=HANGAR_GIT_SHA={sha}");
}
