//! `scripts/bundle-app.sh` takes programs out of its build folders, so it uses
//! only folders that no other account can write. Every run here ends before an
//! app is assembled or installed.

use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

fn script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/bundle-app.sh")
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("hangar-folders-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn folder(&self, name: &str, mode: u32) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Runs the script with its home and its stage folder in `scratch`, and no
/// program to find in the build folders. Returns what it wrote to stderr.
fn run(scratch: &Scratch, arguments: &[&str], hangar: &Path, rush: &Path) -> String {
    let output = Command::new("/bin/bash")
        .arg(script())
        .args(arguments)
        .env("HOME", &scratch.0)
        .env("HANGAR_TARGET_DIR", hangar)
        .env("RUSH_TARGET_DIR", rush)
        .env("HANGAR_SIGN_IDENTITY", "no-such-identity-for-a-test")
        .output()
        .unwrap();
    assert!(!output.status.success(), "the script went on");
    assert!(
        !scratch.0.join("Applications").exists(),
        "something was installed"
    );
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The app-only run that stops at the missing program when `hangar` is fine.
fn staged(scratch: &Scratch, hangar: &Path) -> String {
    let stage = scratch.0.join("stage");
    let arguments = ["--skip-build", "--stage-dir", stage.to_str().unwrap()];
    run(scratch, &arguments, hangar, &scratch.0.join("rush"))
}

#[test]
fn a_folder_of_this_user_is_used() {
    let scratch = Scratch::new("own");
    let error = staged(&scratch, &scratch.folder("target", 0o755));
    assert!(error.contains("built hangar binary missing"), "{error}");
}

#[test]
fn a_folder_that_others_can_write_is_refused() {
    let scratch = Scratch::new("open");
    let open = scratch.folder("target", 0o777);
    let error = staged(&scratch, &open);
    assert!(error.contains("others can write"), "{error}");
    let link = scratch.0.join("link");
    symlink(&open, &link).unwrap();
    let error = staged(&scratch, &link);
    assert!(error.contains("others can write"), "{error}");
}

#[test]
fn a_folder_below_one_that_others_can_write_is_refused() {
    let scratch = Scratch::new("parent");
    scratch.folder("open", 0o777);
    let error = staged(&scratch, &scratch.folder("open/target", 0o755));
    assert!(error.contains("others can write"), "{error}");
}

#[test]
fn a_link_into_a_folder_that_others_can_write_is_refused() {
    let scratch = Scratch::new("into");
    scratch.folder("open", 0o777);
    let link = scratch.0.join("link");
    symlink(scratch.folder("open/target", 0o755), &link).unwrap();
    let error = staged(&scratch, &link);
    assert!(error.contains("others can write"), "{error}");
}

#[test]
fn a_folder_of_another_user_is_refused() {
    let scratch = Scratch::new("owner");
    let error = staged(&scratch, Path::new("/usr/share"));
    assert!(error.contains("belongs to another user"), "{error}");
}

#[test]
fn the_rush_folder_is_looked_at_too() {
    let scratch = Scratch::new("rush");
    let open = scratch.folder("rush", 0o777);
    let error = run(
        &scratch,
        &["--skip-build"],
        &scratch.folder("target", 0o755),
        &open,
    );
    assert!(error.contains("others can write"), "{error}");
}

#[test]
fn the_script_shares_no_fixed_cache_folder_in_tmp() {
    let text = fs::read_to_string(script()).unwrap();
    assert!(!text.contains("/tmp/swift-module-cache"));
}
