//! The safety parts of `scripts/try-rename.sh`: what it cleans up, and which
//! folders it uses. Only processes and files of the test are touched.

#[path = "support/home.rs"]
mod home;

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
    // A home of nobody: with a mistake in the check, the sweep would end what
    // works in the real one.
    for folder in ["/", "/Users/nobody-has-this-name", "/private/tmp"] {
        assert!(!sweep(Path::new(folder)).status.success(), "{folder}");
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

/// What runs under `sandbox.sb` below: terminals of its own are fine, the one
/// named by the argument is not.
const TERMINALS: &str = r#"
import os, pty, sys

def refused(flags):
    try:
        os.close(os.open(sys.argv[1], flags | os.O_NOCTTY))
    except PermissionError:
        return True
    return False

master, slave = os.openpty()
os.close(os.open(os.ttyname(slave), os.O_RDWR | os.O_NOCTTY))
pid, fd = pty.fork()
if pid == 0:
    os.execv("/bin/sh", ["sh", "-c", ": > /dev/tty && : > $(tty)"])
own = os.waitpid(pid, 0)[1] == 0
print(own, refused(os.O_WRONLY), refused(os.O_RDONLY))
"#;

#[test]
fn the_sandbox_reaches_no_terminal_from_outside_the_trial() {
    let scratch = Scratch::new("tty");
    // A terminal of the test stands for one of the user.
    let outside = r#"
import os, subprocess, sys
master, slave = os.openpty()
sys.exit(subprocess.run(sys.argv[1:] + [os.ttyname(slave)],
                        start_new_session=True, timeout=30).returncode)
"#;
    let define = |name: &str, value: &Path| format!("{name}={}", value.display());
    let output = Command::new("/usr/bin/python3")
        .args(["-I", "-B", "-c", outside, "/usr/bin/sandbox-exec", "-D"])
        .arg(define("ROOT", &scratch.0))
        .arg("-D")
        .arg(define("HOME", &scratch.0.join("home")))
        .arg("-f")
        .arg(fixture("sandbox.sb"))
        .args(["/usr/bin/python3", "-I", "-B", "-c", TERMINALS])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "True True True",
        "{output:?}"
    );
}

#[test]
fn the_probe_of_the_real_home_creates_nothing_and_stops_at_once() {
    let scratch = Scratch::new("home");
    for name in [".claude", "Library/Application Support/hangar"] {
        fs::create_dir_all(scratch.0.join(name)).unwrap();
    }
    // Without a sandbox, so the first look already fails.
    let output = Command::new("/usr/bin/python3")
        .args(["-I", "-B"])
        .arg(fixture("probe.py"))
        .arg("real")
        .arg(&scratch.0)
        .arg("t")
        .output()
        .unwrap();
    assert!(!output.status.success(), "{output:?}");
    let said = String::from_utf8_lossy(&output.stdout);
    assert_eq!(said.matches("FAIL ").count(), 1, "{said}");
    assert!(
        !said.contains("rt-probe"),
        "it tried to make a file: {said}"
    );
}

#[test]
fn a_name_that_is_already_there_is_not_taken_and_not_removed() {
    let scratch = Scratch::new("claim");
    let there = scratch.0.join("there");
    let new = scratch.0.join("new");
    fs::create_dir(&there).unwrap();
    fs::write(there.join("kept"), "x").unwrap();
    let claim = |path: &Path| guards("cleanup_on_exit\nclaim_new \"$1\"\nmkdir \"$1\"", &[path]);
    assert!(!claim(&there).status.success());
    assert!(there.join("kept").exists());
    assert!(claim(&new).status.success());
    assert!(!new.exists(), "its own folder stayed");
}

/// A checkout writes the index, and then cargo builds rush again.
#[test]
fn a_clone_that_is_at_its_commit_is_not_touched() {
    let scratch = Scratch::new("clone-again");
    let clone = scratch.0.join("clone");
    let ask = |ref_: &str| {
        let output = guards(&format!("clone_at \"$1\" \"$2\" {ref_}"), &[repo(), &clone]);
        assert!(output.status.success(), "{output:?}");
        let git = clone.join(".git");
        let written = |file: &str| fs::metadata(git.join(file)).unwrap().modified().unwrap();
        (
            fs::read_to_string(git.join("HEAD")).unwrap(),
            written("HEAD"),
            written("index"),
        )
    };
    // What the script asks for: a commit, not the branch of the clone.
    let commit = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(repo())
        .output()
        .unwrap();
    let commit = String::from_utf8(commit.stdout).unwrap();
    let first = ask(commit.trim());
    assert_eq!(first.0.trim(), commit.trim());
    std::thread::sleep(std::time::Duration::from_millis(20));
    assert_eq!(ask(commit.trim()), first);
}

#[test]
fn a_clone_with_changes_is_left_as_it_is() {
    let scratch = Scratch::new("dirty");
    let ours = scratch.0.join("ours");
    fs::create_dir(&ours).unwrap();
    git(&ours, &["init", "-q"]);
    for text in ["one", "two"] {
        fs::write(ours.join("file"), text).unwrap();
        git(&ours, &["add", "file"]);
        git(&ours, &["commit", "-q", "-m", text]);
    }
    let clone = scratch.0.join("clone");
    let at = |ref_: &str| guards(&format!("clone_at \"$1\" \"$2\" {ref_}"), &[&ours, &clone]);
    assert!(at("HEAD~1").status.success());
    assert_eq!(fs::read_to_string(clone.join("file")).unwrap(), "one");
    fs::write(clone.join("file"), "changed").unwrap();
    // git would carry the change over to a ref with the same file.
    assert!(!at("HEAD").status.success());
    let head = |folder: &Path| {
        let output = Command::new("/usr/bin/git")
            .arg("-C")
            .arg(folder)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap()
    };
    assert_ne!(head(&clone), head(&ours), "it was checked out");
}
