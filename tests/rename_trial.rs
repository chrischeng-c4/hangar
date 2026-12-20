//! The safety parts of `scripts/try-rename.sh`: what it cleans up, and which
//! folders it uses. Only processes and files of the test are touched.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

fn repo() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn fixture(name: &str) -> PathBuf {
    repo().join("tests/fixtures/rename").join(name)
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("rt-{name}-{}-{n}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Self(fs::canonicalize(path).unwrap())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Running(Child);

impl Running {
    fn sleeping_in(folder: &Path) -> Self {
        Self(
            Command::new("/bin/sleep")
                .arg("60")
                .current_dir(folder)
                .spawn()
                .unwrap(),
        )
    }

    fn ends(&mut self) -> bool {
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            if self.0.try_wait().unwrap().is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    fn lives(&mut self) -> bool {
        self.0.try_wait().unwrap().is_none()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `body` in `bash` with the functions of `guards.sh`.
fn guards(body: &str, args: &[&Path]) -> Output {
    Command::new("/bin/bash")
        .arg("-c")
        .arg(format!("set -euo pipefail\n. \"$1\"\nshift\n{body}\n"))
        .arg("guards")
        .arg(fixture("guards.sh"))
        .args(args)
        .output()
        .unwrap()
}

/// The script starts a child and makes a file and a folder of its own, and
/// then `end`s.
fn cleaned_after(end: &str) {
    let scratch = Scratch::new("cleanup");
    let file = scratch.0.join("probe file");
    let folder = scratch.0.join("trial folder");
    let pid_file = scratch.0.join("pid");
    let mut bystander = Running::sleeping_in(&scratch.0);
    let output = guards(
        &format!(
            "cleanup_on_exit\n\
             cleanup_add \"$1\"\ncleanup_add \"$2\"\n\
             : > \"$1\"\nmkdir \"$2\"\n: > \"$2/inside\"\n\
             /bin/sleep 60 >/dev/null 2>&1 &\n\
             echo $! > \"$3\"\n{end}"
        ),
        &[&file, &folder, &pid_file],
    );
    assert!(!output.status.success(), "{output:?}");
    assert!(!file.exists(), "{end}: the file stayed");
    assert!(!folder.exists(), "{end}: the folder stayed");
    let pid = fs::read_to_string(pid_file).unwrap();
    let alive = Command::new("/bin/kill")
        .args(["-0", pid.trim()])
        .output()
        .unwrap();
    assert!(!alive.status.success(), "{end}: the child still runs");
    assert!(bystander.lives(), "{end}: another process was ended");
}

#[test]
fn the_script_cleans_up_after_an_error() {
    cleaned_after("false");
}

#[test]
fn the_script_cleans_up_after_ctrl_c() {
    cleaned_after("kill -INT $$; /bin/sleep 5");
}

#[test]
fn the_script_cleans_up_after_sigterm() {
    cleaned_after("kill -TERM $$; /bin/sleep 5");
}

fn sweep(folder: &Path) -> Output {
    Command::new("/usr/bin/python3")
        .args(["-I", "-B"])
        .arg(fixture("sweep.py"))
        .arg(folder)
        .output()
        .unwrap()
}

#[test]
fn a_sweep_ends_only_what_runs_in_the_trial_folder() {
    let trial = Scratch::new("trial");
    let other = Scratch::new("other");
    let deeper = trial.0.join("case/home");
    fs::create_dir_all(&deeper).unwrap();
    let mut inside = Running::sleeping_in(&deeper);
    let mut outside = Running::sleeping_in(&other.0);
    let output = sweep(&trial.0);
    assert!(output.status.success(), "{output:?}");
    assert!(inside.ends(), "a process of the trial still runs");
    assert!(outside.lives(), "a process outside was ended");
}

#[test]
fn the_script_also_ends_what_left_its_parent_in_the_trial_folder() {
    let trial = Scratch::new("left");
    let pid_file = trial.0.join("pid");
    let output = guards(
        "cleanup_on_exit\n\
         cleanup_sweep \"$1\"\n\
         (cd \"$1\" && { /bin/sleep 60 >/dev/null 2>&1 & echo $! > \"$2\"; })\n\
         false",
        &[&trial.0, &pid_file],
    );
    assert!(!output.status.success(), "{output:?}");
    let pid = fs::read_to_string(pid_file).unwrap();
    let alive = Command::new("/bin/kill")
        .args(["-0", pid.trim()])
        .output()
        .unwrap();
    assert!(!alive.status.success(), "it still runs");
}

#[test]
fn a_sweep_refuses_a_folder_that_is_no_temporary_folder() {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap();
    for folder in [Path::new("/"), home.as_path(), Path::new("/private/tmp")] {
        assert!(!sweep(folder).status.success(), "{}", folder.display());
    }
}

fn git(folder: &Path, args: &[&str]) {
    let status = Command::new("/usr/bin/git")
        .arg("-C")
        .arg(folder)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .env_remove("GIT_DIR")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

#[test]
fn only_a_clone_of_this_repository_is_used() {
    let scratch = Scratch::new("clone");
    let ours = scratch.0.join("ours");
    let other = scratch.0.join("other");
    for folder in [&ours, &other] {
        fs::create_dir(folder).unwrap();
        git(folder, &["init", "-q"]);
        git(folder, &["commit", "-q", "--allow-empty", "-m", "first"]);
    }
    let clone = scratch.0.join("clone of ours");
    let foreign = scratch.0.join("clone of the other");
    git(&scratch.0, &["clone", "-q", "ours", "clone of ours"]);
    git(&scratch.0, &["clone", "-q", "other", "clone of the other"]);
    let plain = scratch.0.join("plain");
    fs::create_dir(&plain).unwrap();
    let usable = |folder: &Path| {
        guards("require_clone_of \"$1\" \"$2\"", &[&ours, folder])
            .status
            .success()
    };
    assert!(usable(&clone));
    assert!(usable(&scratch.0.join("not there yet")));
    for folder in [&foreign, &plain, &other] {
        assert!(!usable(folder), "{}", folder.display());
    }
}

#[test]
fn a_clone_of_a_given_address_is_used() {
    let scratch = Scratch::new("address");
    let folder = scratch.0.join("rush");
    fs::create_dir(&folder).unwrap();
    git(&folder, &["init", "-q"]);
    git(
        &folder,
        &["remote", "add", "origin", "https://example.invalid/r.git"],
    );
    let usable = |address: &str| {
        guards(
            "require_clone_of \"$1\" \"$2\"",
            &[Path::new(address), &folder],
        )
        .status
        .success()
    };
    assert!(usable("https://example.invalid/r.git"));
    assert!(!usable("https://example.invalid/other.git"));
}
