//! `scripts/bundle-app.sh --print-target-dirs`: the Cargo target folders that
//! the script would use for each checkout. The script exits before it builds,
//! so these tests run on any macOS machine without compiling anything.

#[path = "support/home.rs"]
mod home;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const RUSTERM_KEY: &str = "RUSTERM_TARGET_DIR";
const RUSH_KEY: &str = "RUSH_TARGET_DIR";

fn repo_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn script_path() -> PathBuf {
    repo_root().join("scripts/bundle-app.sh")
}

/// A temporary folder, removed when the test ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after 1970")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "rusterm-bundle-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create scratch folder");
        Scratch(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed in {}", dir.display());
}

/// A main checkout named `rusterm` with one commit, below `root`.
fn make_main_checkout(root: &Path) -> PathBuf {
    let main = root.join("rusterm");
    fs::create_dir_all(&main).expect("create checkout folder");
    git(&main, &["init", "-q"]);
    git(
        &main,
        &[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ],
    );
    main
}

/// A linked worktree of `main`, in a folder named `name`.
fn add_worktree(main: &Path, root: &Path, name: &str) -> PathBuf {
    let path = root.join("worktrees").join(name);
    fs::create_dir_all(path.parent().expect("parent")).expect("create worktrees folder");
    git(
        main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            name,
            path.to_str().expect("utf-8 path"),
        ],
    );
    path
}

/// Runs the script with `--print-target-dirs` for `checkout` and returns the
/// printed `KEY=value` pairs. The overrides from the caller's environment are
/// removed first, so only `extra_env` can set them.
fn print_target_dirs(checkout: &Path, extra_env: &[(&str, &str)]) -> BTreeMap<String, String> {
    let mut cmd = Command::new("bash");
    cmd.arg(script_path())
        .arg("--print-target-dirs")
        .env("RUSTERM_DIR", checkout)
        .env_remove(RUSTERM_KEY)
        .env_remove(RUSH_KEY);
    for (key, value) in extra_env {
        cmd.env(key, value);
    }
    let output = cmd.output().expect("run bundle-app.sh");
    let stdout = String::from_utf8(output.stdout).expect("utf-8 stdout");
    assert!(
        output.status.success(),
        "--print-target-dirs failed in {}:\n{}",
        checkout.display(),
        String::from_utf8_lossy(&output.stderr)
    );

    let mut dirs = BTreeMap::new();
    for line in stdout.lines() {
        let (key, value) = line
            .split_once('=')
            .unwrap_or_else(|| panic!("line is not KEY=value: {line:?}"));
        assert!(
            dirs.insert(key.to_string(), value.to_string()).is_none(),
            "{key} is printed twice"
        );
    }
    assert_eq!(dirs.len(), 2, "expected exactly two lines, got: {stdout:?}");
    dirs
}

/// The default `(rusterm, rush)` target folders of `checkout`.
fn default_dirs(checkout: &Path) -> (String, String) {
    let dirs = print_target_dirs(checkout, &[]);
    (dirs[RUSTERM_KEY].clone(), dirs[RUSH_KEY].clone())
}

fn assert_all_distinct(values: &[(&str, String)], what: &str) {
    for (i, (name_a, value_a)) in values.iter().enumerate() {
        for (name_b, value_b) in &values[i + 1..] {
            assert_ne!(
                value_a, value_b,
                "{what} of {name_a} and {name_b} are the same folder"
            );
        }
    }
}

#[test]
fn default_folders_differ_between_main_and_worktrees() {
    let root = Scratch::new("differ");
    let main = make_main_checkout(&root.0);
    let wt_a = add_worktree(&main, &root.0, "feature-a");
    let wt_b = add_worktree(&main, &root.0, "feature-b");

    let (rusterm_main, rush_main) = default_dirs(&main);
    let (rusterm_a, rush_a) = default_dirs(&wt_a);
    let (rusterm_b, rush_b) = default_dirs(&wt_b);

    assert_all_distinct(
        &[
            ("main", rusterm_main.clone()),
            ("feature-a", rusterm_a),
            ("feature-b", rusterm_b),
        ],
        "rusterm target folder",
    );
    assert_all_distinct(
        &[
            ("main", rush_main.clone()),
            ("feature-a", rush_a),
            ("feature-b", rush_b),
        ],
        "rush target folder",
    );
}

#[test]
fn default_folders_are_named_after_repo_and_checkout() {
    let root = Scratch::new("names");
    let main = make_main_checkout(&root.0);
    let wt = add_worktree(&main, &root.0, "feature-a");

    assert_eq!(
        default_dirs(&main),
        (
            "/tmp/cargo-target/rusterm-main".to_string(),
            "/tmp/cargo-target/rush-for-rusterm-main".to_string(),
        )
    );
    // The repo name comes from the main checkout, not from the worktree folder.
    assert_eq!(
        default_dirs(&wt),
        (
            "/tmp/cargo-target/rusterm-feature-a".to_string(),
            "/tmp/cargo-target/rush-for-rusterm-feature-a".to_string(),
        )
    );
}

#[test]
fn repeated_runs_in_one_checkout_print_the_same_folders() {
    let root = Scratch::new("stable");
    let main = make_main_checkout(&root.0);
    let wt = add_worktree(&main, &root.0, "feature-a");

    assert_eq!(default_dirs(&main), default_dirs(&main));
    assert_eq!(default_dirs(&wt), default_dirs(&wt));
}

#[test]
fn default_folders_are_below_cargo_target() {
    let root = Scratch::new("below");
    let main = make_main_checkout(&root.0);
    let wt = add_worktree(&main, &root.0, "feature-a");

    for checkout in [&main, &wt] {
        let (rusterm, rush) = default_dirs(checkout);
        assert!(
            rusterm.starts_with("/tmp/cargo-target/"),
            "rusterm folder {rusterm} is not below /tmp/cargo-target/"
        );
        assert!(
            rush.starts_with("/tmp/cargo-target/"),
            "rush folder {rush} is not below /tmp/cargo-target/"
        );
    }
}

#[test]
fn environment_overrides_are_printed_as_given() {
    let root = Scratch::new("override");
    let main = make_main_checkout(&root.0);

    let dirs = print_target_dirs(
        &main,
        &[
            (RUSTERM_KEY, "/Users/example/custom/rusterm-target"),
            (RUSH_KEY, "/var/tmp/custom-rush-target"),
        ],
    );
    assert_eq!(dirs[RUSTERM_KEY], "/Users/example/custom/rusterm-target");
    assert_eq!(dirs[RUSH_KEY], "/var/tmp/custom-rush-target");
}

#[test]
fn printing_does_not_build() {
    let root = Scratch::new("nobuild");
    let main = make_main_checkout(&root.0);
    let rusterm_out = root.0.join("rusterm-out");
    let rush_out = root.0.join("rush-out");

    print_target_dirs(
        &main,
        &[
            (RUSTERM_KEY, rusterm_out.to_str().expect("utf-8 path")),
            (RUSH_KEY, rush_out.to_str().expect("utf-8 path")),
        ],
    );
    assert!(!rusterm_out.exists(), "printing created the rusterm folder");
    assert!(!rush_out.exists(), "printing created the rush folder");
}

#[test]
fn docs_and_script_drop_the_fixed_shared_folders() {
    let fixed = [
        "/tmp/cargo-target/rusterm/main",
        "/tmp/cargo-target/rush/main",
    ];
    for file in ["README.md", "AGENTS.md", "scripts/bundle-app.sh"] {
        let text = fs::read_to_string(repo_root().join(file)).expect("read file");
        for shared in fixed {
            assert!(
                !text.contains(shared),
                "{file} still names the shared folder {shared}"
            );
        }
    }
}

#[test]
fn help_prints_the_usage_and_exits_zero() {
    let output = Command::new("bash")
        .arg(script_path())
        .arg("-h")
        .output()
        .expect("run bundle-app.sh");
    let stdout = String::from_utf8(output.stdout).expect("utf-8 stdout");
    assert!(
        output.status.success(),
        "-h failed with {}:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(stdout.contains("Usage:"), "no usage text in:\n{stdout}");
    assert!(
        stdout.contains("--print-target-dirs"),
        "usage misses --print-target-dirs:\n{stdout}"
    );
}
