//! `scripts/bundle-app.sh` takes programs out of its build folders, so it uses
//! only folders that no other account can write. Every run here ends before an
//! app is assembled or installed.

#[path = "support/home.rs"]
mod home;

mod bundle_support;
use bundle_support::Stand;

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
            std::env::temp_dir().join(format!("rusterm-folders-{tag}-{}", std::process::id()));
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
fn run(scratch: &Scratch, arguments: &[&str], rusterm: &Path, rush: &Path) -> String {
    // The rush source is a stand-in checkout (RUSH_DIR), so that nothing is fetched.
    let stand = Stand::bare_at(scratch.0.clone());
    // The rush of the pair is in its folder, when that folder can be used.
    let usable = fs::metadata(rush).map_or(true, |m| m.permissions().mode() & 0o022 == 0);
    if usable {
        fs::create_dir_all(rush.join("release")).unwrap();
        fs::copy(scratch.0.join("made/rush"), rush.join("release/rush")).unwrap();
    }
    let output = stand
        .command(arguments)
        .env("RUSTERM_TARGET_DIR", rusterm)
        .env("RUSH_TARGET_DIR", rush)
        .output()
        .unwrap();
    assert!(!output.status.success(), "the script went on");
    assert!(
        !scratch.0.join("Applications").exists(),
        "something was installed"
    );
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The app-only run that stops at the missing program when `rusterm` is fine.
fn staged(scratch: &Scratch, rusterm: &Path) -> String {
    let stage = scratch.0.join("stage");
    let arguments = ["--skip-build", "--stage-dir", stage.to_str().unwrap()];
    run(scratch, &arguments, rusterm, &scratch.0.join("rush"))
}

#[test]
fn a_folder_of_this_user_is_used() {
    let scratch = Scratch::new("own");
    let error = staged(&scratch, &scratch.folder("target", 0o755));
    assert!(error.contains("built rusterm binary missing"), "{error}");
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

#[test]
fn every_folder_on_the_way_of_a_link_is_looked_at() {
    let scratch = Scratch::new("chain");
    scratch.folder("open", 0o777);
    let target = scratch.folder("target", 0o755);
    symlink(&target, scratch.0.join("open/second")).unwrap();
    let first = scratch.0.join("first");
    symlink(scratch.0.join("open/second"), &first).unwrap();
    let error = staged(&scratch, &first);
    assert!(error.contains("others can write"), "{error}");
}

#[test]
fn the_system_link_to_tmp_is_followed() {
    let scratch = Scratch(PathBuf::from(format!(
        "/tmp/hg-folders-{}",
        std::process::id()
    )));
    let error = staged(&scratch, &scratch.folder("target", 0o755));
    assert!(error.contains("built rusterm binary missing"), "{error}");
}

#[test]
fn a_release_folder_that_others_can_write_is_refused() {
    let scratch = Scratch::new("release");
    let target = scratch.folder("target", 0o755);
    scratch.folder("target/release", 0o777);
    let error = staged(&scratch, &target);
    assert!(error.contains("others can write"), "{error}");
}

#[test]
fn a_stage_folder_that_others_can_write_is_refused() {
    let scratch = Scratch::new("stage");
    scratch.folder("stage", 0o777);
    let error = staged(&scratch, &scratch.folder("target", 0o755));
    assert!(error.contains("others can write"), "{error}");
}

/// The script reads the whole output of the program before it judges it.
#[test]
fn a_long_version_report_does_not_end_the_script() {
    let scratch = Scratch::new("pipe");
    scratch.folder("target", 0o755);
    scratch.folder("target/release", 0o755);
    let stand = Stand::at(scratch.0.clone());
    let program = scratch.0.join("target/release/rusterm");
    fs::write(
        &program,
        format!(
            "#!/bin/sh\necho '{{\"expected_rush_sha\":\"{}\"}}'\nhead -c 300000 /dev/zero | tr '\\0' ' '\n",
            stand.commit
        ),
    )
    .unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let stage = scratch.0.join("stage");
    let output = stand
        .command(&["--skip-build", "--stage-dir", stage.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{:?}: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Runs an app-only build with a `cargo` of its own, which says that its build
/// folder is `build`, or names none as an older `cargo` does. Returns what the
/// script wrote to stderr and whether it went on to build.
fn build_with(scratch: &Scratch, build: Option<&Path>) -> (String, bool) {
    scratch.folder("target", 0o755);
    scratch.folder(".cargo", 0o755);
    scratch.folder(".cargo/bin", 0o755);
    let report = match build {
        Some(build) => format!("{{\"build_directory\": \"{}\"}}", build.display()),
        None => "{}".to_owned(),
    };
    let built = scratch.0.join("built");
    let cargo = scratch.0.join(".cargo/bin/cargo");
    fs::write(
        &cargo,
        format!(
            "#!/bin/sh\ncase \"$1\" in\nmetadata) echo '{report}' ;;\n\
             build) : > '{}'; exit 42 ;;\n*) exit 43 ;;\nesac\n",
            built.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();
    let stage = scratch.0.join("stage");
    let error = run(
        scratch,
        &["--app-only", "--stage-dir", stage.to_str().unwrap()],
        &scratch.0.join("target"),
        &scratch.0.join("rush"),
    );
    (error, built.exists())
}

#[test]
fn a_build_folder_of_this_user_is_built_in() {
    let scratch = Scratch::new("build-own");
    let build = scratch.0.join("intermediate/0a1b");
    let (error, built) = build_with(&scratch, Some(&build));
    assert!(built, "{error}");
    assert!(build.is_dir(), "a missing folder is made");
}

#[test]
fn a_build_folder_that_others_can_write_is_refused() {
    let scratch = Scratch::new("build-open");
    let (error, built) = build_with(&scratch, Some(&scratch.folder("intermediate", 0o777)));
    assert!(!built && error.contains("others can write"), "{error}");
}

#[test]
fn a_missing_build_folder_below_an_open_one_is_refused() {
    let scratch = Scratch::new("build-parent");
    let open = scratch.folder("open", 0o777);
    let (error, built) = build_with(&scratch, Some(&open.join("b0/0a1b")));
    assert!(!built && error.contains("others can write"), "{error}");
}

#[test]
fn a_cargo_that_names_no_build_folder_builds_in_the_target_folder() {
    let scratch = Scratch::new("build-old");
    let (error, built) = build_with(&scratch, None);
    assert!(built, "{error}");
}

#[test]
fn the_build_folder_of_rush_is_looked_at_too() {
    let scratch = Scratch::new("build-rush");
    scratch.folder("rush-source", 0o755);
    fs::write(scratch.0.join("rush-source/Cargo.toml"), "").unwrap();
    // RUSH_DIR must be a clean git checkout, as the script requires.
    let git = |args: &[&str]| {
        assert!(Command::new("git")
            .arg("-C")
            .arg(scratch.0.join("rush-source"))
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .status()
            .unwrap()
            .success())
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&[
        "-c",
        "user.name=test",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "-q",
        "-m",
        "init",
    ]);
    let open = scratch.folder("intermediate", 0o777);
    scratch.folder(".cargo", 0o755);
    scratch.folder(".cargo/bin", 0o755);
    let cargo = scratch.0.join(".cargo/bin/cargo");
    fs::write(
        &cargo,
        format!(
            "#!/bin/sh\ncase \"$1\" in\nmetadata) echo '{{\"build_directory\": \"{}\"}}' ;;\n\
             *) exit 42 ;;\nesac\n",
            open.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();
    let output = Command::new("/bin/bash")
        .arg(script())
        .env("HOME", &scratch.0)
        .env("RUSH_DIR", scratch.0.join("rush-source"))
        .env("RUSTERM_TARGET_DIR", scratch.folder("target", 0o755))
        .env("RUSH_TARGET_DIR", scratch.folder("rush", 0o755))
        .env("RUSTERM_SIGN_IDENTITY", "no-such-identity-for-a-test")
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{error}");
    assert!(error.contains("others can write"), "{error}");
    assert!(!scratch.0.join("Applications").exists());
}
