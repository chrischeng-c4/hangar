//! The Rush build that `scripts/bundle-app.sh` installs, named by `rush.pair`.
//!
//! Rush is a local repository here, and cargo is a stub on `PATH`. No network,
//! no real HOME, no keychain: every run gets its own HOME, its own cache folder
//! and stub `security`, `codesign` and `cargo` programs.

#[path = "support/home.rs"]
mod home;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::Instant;
use std::time::{SystemTime, UNIX_EPOCH};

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
            "rusterm-rush-pair-{tag}-{}-{nanos}",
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

fn write_executable(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().expect("parent")).expect("create folder");
    fs::write(path, text).expect("write stub");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("chmod stub");
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?} failed in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .expect("utf-8")
        .trim()
        .to_string()
}

/// A Rush repository with commits and tags, a Rusterm checkout that names a
/// pair in `rush.pair`, and the stubs. `rush` is the Rush repository, and
/// `commits` holds the commit ids in order: `commits[0]` is v0.3.3's commit.
struct Env {
    scratch: Scratch,
    home: PathBuf,
    cache: PathBuf,
    rusterm: PathBuf,
    rush: PathBuf,
    commits: Vec<String>,
}

impl Env {
    fn new(tag: &str) -> Self {
        let scratch = Scratch::new(tag);
        let root = scratch.0.clone();
        let home = root.join("home");
        let cache = root.join("cache");
        let rusterm = root.join("rusterm");
        let rush = root.join("rush-remote");
        fs::create_dir_all(&home).expect("home");
        fs::create_dir_all(&rusterm).expect("rusterm");
        fs::create_dir_all(&rush).expect("rush");

        // The Rush remote: two commits, and tags on both kinds.
        git(&rush, &["init", "-q"]);
        git(
            &rush,
            &["config", "uploadpack.allowReachableSHA1InWant", "true"],
        );
        let mut commits = Vec::new();
        for (i, version) in ["0.3.3", "0.3.2"].iter().enumerate() {
            fs::write(
                rush.join("Cargo.toml"),
                format!("[package]\nname = \"rush\"\nversion = \"{version}\"\n"),
            )
            .expect("write Cargo.toml");
            fs::write(rush.join("main.rs"), format!("// commit {i}\n")).expect("write source");
            git(&rush, &["add", "-A"]);
            git(
                &rush,
                &[
                    "-c",
                    "user.name=test",
                    "-c",
                    "user.email=test@example.invalid",
                    "-c",
                    "commit.gpgsign=false",
                    "commit",
                    "-q",
                    "-m",
                    &format!("commit {i}"),
                ],
            );
            commits.push(git(&rush, &["rev-parse", "HEAD"]));
        }
        // v0.3.3 is lightweight on the first commit, v0.3.1 is annotated on it, and v0.3.2 is lightweight on the second.
        git(&rush, &["tag", "v0.3.3", &commits[0]]);
        git(
            &rush,
            &[
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "tag.gpgsign=false",
                "tag",
                "-a",
                "-m",
                "release 0.3.1",
                "v0.3.1",
                &commits[0],
            ],
        );
        git(&rush, &["tag", "v0.3.2", &commits[1]]);

        // The Rusterm checkout: a Cargo.toml named rusterm, and a pair file.
        write_rusterm_version(&rusterm, "0.6.2");
        git(&rusterm, &["init", "-q"]);

        Env {
            scratch,
            home,
            cache,
            rusterm,
            rush,
            commits,
        }
    }

    fn write_pair(&self, tag: &str, commit: &str) {
        fs::write(
            self.rusterm.join("rush.pair"),
            format!("tag={tag}\ncommit={commit}\n"),
        )
        .expect("write rush.pair");
    }

    fn stub_bin(&self) -> PathBuf {
        self.scratch.0.join("stubs")
    }

    /// Makes the stub programs: `security` and `codesign` log nothing and succeed,
    /// and `cargo` builds a fake `rush` in the Rush copy. The fake answers
    /// `--version --json` with the values of the STUB_RUSH_* variables.
    fn install_stubs(&self) {
        let stubs = self.stub_bin();
        write_executable(&stubs.join("security"), "#!/bin/sh\nexit 0\n");
        write_executable(&stubs.join("codesign"), "#!/bin/sh\nexit 0\n");
        write_executable(
            &self.home.join(".cargo/bin/cargo"),
            r##"#!/bin/bash
fd9_is_lock() {
  lock_ino="$(stat -f %i "$TEST_LOCK_FILE" 2>/dev/null)"
  fd_ino="$(stat -L -f %i /dev/fd/9 2>/dev/null)"
  [ -n "$lock_ino" ] && [ "$lock_ino" = "$fd_ino" ]
}
case "$1" in
  metadata) echo '{"packages":[],"resolve":{"root":"root 1.0.0 (stand)","nodes":[]}}'; exit 0 ;;
  build)
    echo "$PWD $*" >> "$HOME/cargo.log"
    if fd9_is_lock; then echo "cargo fd9 open" >> "$HOME/cargo.log"; fi ;;
  *) exit 0 ;;
esac
target=""
prev=""
for arg in "$@"; do
  if [ "$prev" = "--target-dir" ]; then target="$arg"; fi
  prev="$arg"
done
if grep -q 'name = "rush"' Cargo.toml 2>/dev/null; then
  ver="${STUB_RUSH_VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)}"
  sha="${STUB_RUSH_SHA:-$(git rev-parse HEAD)}"
  dirty="${STUB_RUSH_DIRTY:-false}"
  mkdir -p "$target/release"
  cat > "$target/release/rush" <<EOF
#!/bin/sh
echo '{"name":"rush","version":"$ver","git_sha":"$sha","dirty":$dirty,"protocol_version":2}'
EOF
  chmod 755 "$target/release/rush"
fi
exit 0
"##,
        );
    }

    /// Runs `scripts/bundle-app.sh` with `args` in this environment. The
    /// overrides of the caller's environment are removed first.
    fn command(&self, args: &[&str], extra: &[(&str, &str)]) -> Command {
        let path = format!(
            "{}:{}",
            self.stub_bin().display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let mut cmd = Command::new("/bin/bash");
        cmd.arg(script_path())
            .args(args)
            .env("HOME", &self.home)
            .env("PATH", path)
            .env("RUSTERM_DIR", &self.rusterm)
            .env("RUSH_REMOTE", &self.rush)
            .env("RUSTERM_RUSH_CACHE", &self.cache)
            .env("TEST_LOCK_FILE", self.cache.join(".lock"))
            .env("RUSTERM_TARGET_DIR", self.scratch.0.join("target-rusterm"))
            .env("RUSH_TARGET_DIR", self.scratch.0.join("target-rush"))
            .env("RUSTERM_SIGN_IDENTITY", "no-such-identity-for-a-test");
        for key in [
            "RUSH_DIR",
            "RUSH_SHA",
            "RUSTERM_RUSH_SHA",
            "RUSTERM_RUSH_TAG",
        ] {
            cmd.env_remove(key);
        }
        for (key, value) in extra {
            cmd.env(key, value);
        }
        cmd
    }

    fn run(&self, args: &[&str], extra: &[(&str, &str)]) -> Output {
        self.command(args, extra)
            .output()
            .expect("run bundle-app.sh")
    }

    /// Runs `--prepare-rush` and returns the output.
    fn prepare(&self, extra: &[(&str, &str)]) -> Output {
        self.run(&["--prepare-rush"], extra)
    }

    /// The folder that `--prepare-rush` prints: a fresh checkout made from the cache.
    fn work_folder(&self) -> PathBuf {
        self.cache.join("work/rush")
    }

    /// The bare repository of the cache, which holds the fetched objects only.
    fn bare(&self) -> PathBuf {
        self.cache.join("rush.git")
    }

    /// Whether the cache holds commit `commit` as checked against the remote.
    fn kept(&self, commit: &str) -> bool {
        Command::new("git")
            .arg("--git-dir")
            .arg(self.bare())
            .args([
                "show-ref",
                "--verify",
                "--quiet",
                &format!("refs/rusterm/{commit}"),
            ])
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
}

fn write_rusterm_version(rusterm: &Path, version: &str) {
    fs::write(
        rusterm.join("Cargo.toml"),
        format!("[package]\nname = \"rusterm\"\nversion = \"{version}\"\n"),
    )
    .expect("write Rusterm Cargo.toml");
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn assert_ok(output: &Output) {
    assert!(
        output.status.success(),
        "script failed:\n{}",
        text(&output.stderr)
    );
}

/// The folder that the script printed, which is the last line of stdout.
fn printed_folder(output: &Output) -> PathBuf {
    let out = text(&output.stdout);
    PathBuf::from(out.lines().last().expect("a folder line"))
}

// ---- The pair file --------------------------------------------------------

fn read_pair(path: &Path) -> (String, String) {
    let text = fs::read_to_string(path).expect("read rush.pair");
    let mut tag = None;
    let mut commit = None;
    for line in text.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let (key, value) = line.split_once('=').expect("key=value line");
        match key {
            "tag" => tag = Some(value.to_string()),
            "commit" => commit = Some(value.to_string()),
            other => panic!("unknown key in rush.pair: {other}"),
        }
    }
    (tag.expect("tag line"), commit.expect("commit line"))
}

fn parse_version(text: &str) -> (u32, u32, u32) {
    let mut parts = text.split('.').map(|p| p.parse::<u32>().expect("number"));
    (
        parts.next().expect("major"),
        parts.next().expect("minor"),
        parts.next().expect("patch"),
    )
}

#[test]
fn the_pair_file_names_a_tag_and_a_full_commit() {
    let (tag, commit) = read_pair(&repo_root().join("rush.pair"));
    assert!(tag.starts_with('v'), "tag {tag} has no v");
    parse_version(&tag[1..]);
    assert_eq!(commit.len(), 40, "commit {commit} is not a full id");
    assert!(commit
        .bytes()
        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
}

/// From 0.7.0 on the rush tag is v plus the version of the app.
#[test]
fn from_0_7_0_the_pair_tag_is_the_rusterm_version() {
    let manifest = fs::read_to_string(repo_root().join("Cargo.toml")).expect("Cargo.toml");
    let version = manifest
        .lines()
        .find_map(|l| l.strip_prefix("version = \""))
        .and_then(|v| v.strip_suffix('"'))
        .expect("Rusterm version");
    let (tag, _) = read_pair(&repo_root().join("rush.pair"));
    if parse_version(version) >= (0, 7, 0) {
        assert_eq!(
            tag,
            format!("v{version}"),
            "rush.pair must match the Rusterm version"
        );
    }
}

// ---- Fetching the paired commit -------------------------------------------

#[test]
fn the_paired_commit_is_fetched_into_a_folder_of_its_own() {
    let env = Env::new("fetch");
    env.write_pair("v0.3.3", &env.commits[0]);
    let output = env.prepare(&[]);
    assert_ok(&output);

    let folder = printed_folder(&output);
    assert_eq!(folder, env.work_folder());
    assert_eq!(git(&folder, &["rev-parse", "HEAD"]), env.commits[0]);
    assert_eq!(git(&folder, &["status", "--porcelain"]), "");
    assert!(
        !env.home.join("faberline").exists(),
        "a checkout was touched"
    );
}

#[test]
fn an_annotated_tag_and_a_lightweight_tag_both_match() {
    for (tag, index) in [("v0.3.1", 0), ("v0.3.2", 1)] {
        let env = Env::new(&format!("tag-{index}"));
        env.write_pair(tag, &env.commits[index]);
        assert_ok(&env.prepare(&[]));
    }
}

#[test]
fn a_commit_that_the_remote_does_not_have_is_refused() {
    let env = Env::new("wrong-commit");
    let absent = "1234567890abcdef1234567890abcdef12345678";
    env.write_pair("v0.3.3", absent);
    let output = env.prepare(&[]);
    assert!(!output.status.success());
    assert!(
        text(&output.stderr).contains("cannot fetch"),
        "{}",
        text(&output.stderr)
    );
    assert!(!env.kept(absent), "a commit was kept");
}

#[test]
fn a_moved_tag_is_refused_and_nothing_is_kept() {
    let env = Env::new("moved");
    // v0.3.2 points to the second commit. The pair names the first.
    env.write_pair("v0.3.2", &env.commits[0]);
    let output = env.prepare(&[]);
    assert!(!output.status.success());
    let err = text(&output.stderr);
    assert!(err.contains("v0.3.2") && err.contains("points to"), "{err}");
    assert!(!env.kept(&env.commits[0]), "a commit was kept");
}

#[test]
fn a_changed_build_folder_is_replaced_by_a_fresh_one() {
    let env = Env::new("changed");
    env.write_pair("v0.3.3", &env.commits[0]);
    let folder = printed_folder(&env.prepare(&[]));
    fs::write(folder.join("main.rs"), "// edited\n").expect("edit");
    let output = env.prepare(&[]);
    assert_ok(&output);
    assert_eq!(
        fs::read_to_string(folder.join("main.rs")).unwrap(),
        "// commit 0\n"
    );
    assert_eq!(git(&folder, &["status", "--porcelain"]), "");
}

#[test]
fn a_checked_copy_works_without_the_network() {
    let env = Env::new("offline");
    env.write_pair("v0.3.3", &env.commits[0]);
    assert_ok(&env.prepare(&[]));

    let unreachable = env.scratch.0.join("no-such-remote");
    let output = env.prepare(&[("RUSH_REMOTE", unreachable.to_str().unwrap())]);
    assert_ok(&output);
    assert_eq!(printed_folder(&output), env.work_folder());
}

#[test]
fn without_the_network_and_without_a_copy_the_install_stops() {
    let env = Env::new("no-copy");
    env.write_pair("v0.3.3", &env.commits[0]);
    let unreachable = env.scratch.0.join("no-such-remote");
    let output = env.prepare(&[("RUSH_REMOTE", unreachable.to_str().unwrap())]);
    assert!(!output.status.success());
    assert!(
        text(&output.stderr).contains("cannot fetch"),
        "{}",
        text(&output.stderr)
    );
    assert!(!env.kept(&env.commits[0]));
}

#[test]
fn from_0_7_0_a_pair_with_another_tag_is_refused() {
    let env = Env::new("rule");
    write_rusterm_version(&env.rusterm, "0.7.0");
    env.write_pair("v0.3.3", &env.commits[0]);
    let output = env.prepare(&[]);
    assert!(!output.status.success());
    let err = text(&output.stderr);
    assert!(err.contains("v0.7.0"), "{err}");
    assert!(!env.kept(&env.commits[0]));
}

#[test]
fn from_0_7_0_the_tag_of_the_same_number_is_used() {
    let env = Env::new("rule-ok");
    git(&env.rush, &["tag", "v0.7.0", &env.commits[0]]);
    write_rusterm_version(&env.rusterm, "0.7.0");
    env.write_pair("v0.7.0", &env.commits[0]);
    assert_ok(&env.prepare(&[]));
}

// ---- Overrides for development --------------------------------------------

#[test]
fn rush_dir_is_used_and_the_pair_is_said_to_be_overridden() {
    let env = Env::new("rush-dir");
    env.write_pair("v0.3.3", &env.commits[0]);
    let output = env.prepare(&[("RUSH_DIR", env.rush.to_str().unwrap())]);
    assert_ok(&output);
    assert_eq!(printed_folder(&output), env.rush);
    assert!(
        text(&output.stderr).contains("overridden"),
        "{}",
        text(&output.stderr)
    );
    assert!(!env.cache.exists(), "the cache was used");
}

#[test]
fn rush_sha_fetches_that_commit_and_says_the_pair_is_overridden() {
    let env = Env::new("rush-sha");
    env.write_pair("v0.3.3", &env.commits[0]);
    let output = env.prepare(&[("RUSH_SHA", &env.commits[1])]);
    assert_ok(&output);
    assert_eq!(printed_folder(&output), env.work_folder());
    assert!(
        text(&output.stderr).contains("overridden"),
        "{}",
        text(&output.stderr)
    );
}

// ---- The build that is installed ------------------------------------------

/// Runs the full script up to the point where it would install. The stubbed
/// cargo builds a fake rush with the given values. Returns the output.
fn build_with_rush(env: &Env, version: &str, sha: &str, dirty: &str) -> Output {
    env.install_stubs();
    fs::create_dir_all(env.scratch.0.join("target-rusterm")).unwrap();
    fs::create_dir_all(env.scratch.0.join("target-rush")).unwrap();
    for dir in ["target-rusterm", "target-rush"] {
        fs::set_permissions(env.scratch.0.join(dir), fs::Permissions::from_mode(0o755)).unwrap();
    }
    env.run(
        &[],
        &[
            ("STUB_RUSH_VERSION", version),
            ("STUB_RUSH_SHA", sha),
            ("STUB_RUSH_DIRTY", dirty),
        ],
    )
}

#[test]
fn a_matching_rush_build_passes_the_checks() {
    let env = Env::new("valid");
    env.write_pair("v0.3.3", &env.commits[0]);
    let output = build_with_rush(&env, "0.3.3", &env.commits[0], "false");
    // The stub builds no Rusterm, so the run stops at the Rusterm binary, before anything is installed.
    let err = text(&output.stderr);
    assert!(err.contains("built rusterm binary missing"), "{err}");
    assert!(!env.home.join(".local/bin/rush").exists());
}

#[test]
fn a_rush_build_with_another_version_is_refused() {
    let env = Env::new("version");
    env.write_pair("v0.3.3", &env.commits[0]);
    let output = build_with_rush(&env, "0.3.9", &env.commits[0], "false");
    assert!(!output.status.success());
    let err = text(&output.stderr);
    assert!(err.contains("Rush version mismatch"), "{err}");
    assert!(!err.contains("built rusterm"), "{err}");
    assert!(!env.home.join(".local/bin/rush").exists());
}

#[test]
fn a_rush_build_of_another_commit_is_refused() {
    let env = Env::new("sha");
    env.write_pair("v0.3.3", &env.commits[0]);
    let output = build_with_rush(&env, "0.3.3", &env.commits[1], "false");
    assert!(!output.status.success());
    assert!(
        text(&output.stderr).contains("Rush revision mismatch"),
        "{}",
        text(&output.stderr)
    );
    assert!(!env.home.join(".local/bin/rush").exists());
}

#[test]
fn a_dirty_rush_build_is_refused() {
    let env = Env::new("dirty");
    env.write_pair("v0.3.3", &env.commits[0]);
    let output = build_with_rush(&env, "0.3.3", &env.commits[0], "true");
    assert!(!output.status.success());
    assert!(
        text(&output.stderr).contains("Rush build is dirty"),
        "{}",
        text(&output.stderr)
    );
    assert!(!env.home.join(".local/bin/rush").exists());
}

// ---- Cases from the review: the build folder must be the recorded commit ---

/// A first install, after which the test changes the folder and runs again.
fn installed_then(env: &Env, change: impl FnOnce(&Path)) -> Output {
    env.write_pair("v0.3.3", &env.commits[0]);
    let folder = printed_folder(&env.prepare(&[]));
    change(&folder);
    env.prepare(&[])
}

#[test]
fn a_work_folder_that_rusterm_did_not_make_is_refused() {
    let env = Env::new("foreign");
    env.write_pair("v0.3.3", &env.commits[0]);
    fs::create_dir_all(env.work_folder()).unwrap();
    let output = env.prepare(&[]);
    assert!(!output.status.success());
    assert!(
        text(&output.stderr).contains("not made by rusterm"),
        "{}",
        text(&output.stderr)
    );
}

#[test]
fn a_corrupt_index_is_not_taken_for_a_clean_copy() {
    let env = Env::new("index");
    let garbage = b"garbage index";
    let output = installed_then(&env, |folder| {
        fs::write(folder.join(".git/index"), garbage).unwrap();
    });
    assert_ok(&output);
    let folder = printed_folder(&output);
    assert_ne!(fs::read(folder.join(".git/index")).unwrap(), garbage);
    assert_eq!(git(&folder, &["rev-parse", "HEAD"]), env.commits[0]);
    assert_eq!(git(&folder, &["status", "--porcelain"]), "");
}

#[test]
fn an_assume_unchanged_edit_does_not_reach_the_build() {
    let env = Env::new("assume");
    let output = installed_then(&env, |folder| {
        git(folder, &["update-index", "--assume-unchanged", "main.rs"]);
        fs::write(folder.join("main.rs"), "// edited\n").unwrap();
    });
    assert_ok(&output);
    assert_eq!(
        fs::read_to_string(printed_folder(&output).join("main.rs")).unwrap(),
        "// commit 0\n"
    );
}

#[test]
fn an_ignored_file_does_not_reach_the_build() {
    let env = Env::new("ignored");
    let output = installed_then(&env, |folder| {
        fs::create_dir_all(folder.join(".git/info")).unwrap();
        fs::write(folder.join(".git/info/exclude"), ".cargo/\n").unwrap();
        fs::create_dir_all(folder.join(".cargo")).unwrap();
        fs::write(folder.join(".cargo/config.toml"), "[build]\n").unwrap();
    });
    assert_ok(&output);
    assert!(!printed_folder(&output).join(".cargo/config.toml").exists());
}

#[test]
fn no_hook_or_fsmonitor_of_a_previous_folder_runs() {
    let env = Env::new("fsmonitor");
    let marker = env.scratch.0.join("ran");
    let script = env.scratch.0.join("monitor.sh");
    fs::write(
        &script,
        format!("#!/bin/sh\ntouch '{}'\nexit 0\n", marker.display()),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let output = installed_then(&env, |folder| {
        let mut config = fs::read_to_string(folder.join(".git/config")).unwrap();
        config.push_str(&format!("[core]\n\tfsmonitor = {}\n", script.display()));
        fs::write(folder.join(".git/config"), config).unwrap();
    });
    assert_ok(&output);
    assert!(!marker.exists(), "a program from the folder's config ran");
}

#[test]
fn the_cache_config_runs_no_program() {
    let env = Env::new("cache-config");
    assert_ok(&installed_then(&env, |_| {}));
    let marker = env.scratch.0.join("ran");
    let script = env.scratch.0.join("monitor.sh");
    fs::write(
        &script,
        format!("#!/bin/sh\ntouch '{}'\nexit 0\n", marker.display()),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let mut config = fs::read_to_string(env.bare().join("config")).unwrap();
    config.push_str(&format!("[core]\n\tfsmonitor = {}\n", script.display()));
    fs::write(env.bare().join("config"), config).unwrap();
    assert_ok(&env.prepare(&[]));
    assert!(!marker.exists(), "a program from the cache config ran");
}

#[test]
fn a_cargo_config_above_the_build_folder_is_refused() {
    let env = Env::new("cargo-config");
    env.write_pair("v0.3.3", &env.commits[0]);
    fs::create_dir_all(env.cache.join(".cargo")).unwrap();
    fs::write(
        env.cache.join(".cargo/config.toml"),
        "[build]\nrustflags = []\n",
    )
    .unwrap();
    let output = env.prepare(&[]);
    assert!(!output.status.success());
    assert!(
        text(&output.stderr).contains(".cargo"),
        "{}",
        text(&output.stderr)
    );
}

#[test]
fn a_rush_dir_with_a_broken_index_is_refused() {
    let env = Env::new("broken-rush-dir");
    env.write_pair("v0.3.3", &env.commits[0]);
    fs::write(env.rush.join(".git/index"), b"garbage").unwrap();
    let output = env.prepare(&[("RUSH_DIR", env.rush.to_str().unwrap())]);
    assert!(!output.status.success());
    assert!(
        text(&output.stderr).contains("git status failed"),
        "{}",
        text(&output.stderr)
    );
}

#[test]
fn rush_is_built_with_locked() {
    let env = Env::new("locked");
    env.write_pair("v0.3.3", &env.commits[0]);
    let _ = build_with_rush(&env, "0.3.3", &env.commits[0], "false");
    let log = fs::read_to_string(env.home.join("cargo.log")).unwrap();
    assert!(
        log.lines()
            .any(|line| line.contains("work/rush") && line.contains("--locked")),
        "{log}"
    );
}

// ---- Round 2 of the review: links, the lock's liveness check, and the git environment ----

/// The real `git` on the test's own PATH, for the stubs that call it.
fn real_git() -> PathBuf {
    std::env::var_os("PATH")
        .and_then(|paths| {
            std::env::split_paths(&paths)
                .map(|dir| dir.join("git"))
                .find(|candidate| candidate.is_file())
        })
        .expect("git on PATH")
}

#[test]
fn a_link_in_place_of_the_work_folder_is_refused_and_nothing_is_removed() {
    let env = Env::new("work-link");
    env.write_pair("v0.3.3", &env.commits[0]);
    let elsewhere = env.scratch.0.join("elsewhere");
    fs::create_dir_all(elsewhere.join("rush/.git")).unwrap();
    fs::write(elsewhere.join(".made-by-rusterm"), "").unwrap();
    fs::write(elsewhere.join("rush/keep.txt"), "keep").unwrap();
    fs::create_dir_all(&env.cache).unwrap();
    std::os::unix::fs::symlink(&elsewhere, env.cache.join("work")).unwrap();
    let output = env.prepare(&[]);
    assert!(!output.status.success(), "{}", text(&output.stdout));
    assert_eq!(
        fs::read_to_string(elsewhere.join("rush/keep.txt")).unwrap(),
        "keep",
        "a folder outside the cache was removed"
    );
}

#[test]
fn a_link_in_place_of_the_build_folder_is_refused_and_nothing_is_removed() {
    let env = Env::new("folder-link");
    env.write_pair("v0.3.3", &env.commits[0]);
    let elsewhere = env.scratch.0.join("elsewhere/rush");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(elsewhere.join("keep.txt"), "keep").unwrap();
    fs::create_dir_all(env.cache.join("work")).unwrap();
    fs::write(env.cache.join("work/.made-by-rusterm"), "").unwrap();
    std::os::unix::fs::symlink(&elsewhere, env.work_folder()).unwrap();
    let output = env.prepare(&[]);
    assert!(!output.status.success());
    assert_eq!(
        fs::read_to_string(elsewhere.join("keep.txt")).unwrap(),
        "keep"
    );
}

#[test]
fn the_build_folder_has_no_changed_or_ignored_files_after_install() {
    let env = Env::new("clean-after");
    let output = installed_then(&env, |_| {});
    assert_ok(&output);
    let folder = printed_folder(&output);
    assert_eq!(git(&folder, &["status", "--porcelain", "--ignored"]), "");
}

#[test]
fn git_gets_the_proxy_and_certificate_variables_and_no_others() {
    let env = Env::new("git-env");
    env.write_pair("v0.3.3", &env.commits[0]);
    let log = env.scratch.0.join("ls-remote-env.txt");
    // A git that records its environment for ls-remote and fails it, so the install stops
    // there. Other calls go to the real git.
    write_executable(
        &env.stub_bin().join("git"),
        &format!(
            "#!/bin/sh\ncase \" $* \" in\n  *\" ls-remote \"*) env > '{}'; exit 128 ;;\nesac\nexec '{}' \"$@\"\n",
            log.display(),
            real_git().display()
        ),
    );
    let output = env.run(
        &["--prepare-rush"],
        &[
            ("http_proxy", "http://proxy.invalid:3128"),
            ("HTTPS_PROXY", "http://proxy.invalid:3129"),
            ("all_proxy", "socks5://proxy.invalid:1080"),
            ("no_proxy", "localhost"),
            ("SSL_CERT_FILE", "/example/ca.pem"),
            ("SSL_CERT_DIR", "/example/certs"),
            ("GIT_SSL_CAINFO", "/example/git-ca.pem"),
            ("SSH_AUTH_SOCK", "/example/ssh-agent.sock"),
            ("GIT_FOO", "not-for-git"),
        ],
    );
    assert!(!output.status.success());
    let seen = fs::read_to_string(&log).expect("git was asked for ls-remote");
    for wanted in [
        "http_proxy=http://proxy.invalid:3128",
        "HTTPS_PROXY=http://proxy.invalid:3129",
        "all_proxy=socks5://proxy.invalid:1080",
        "no_proxy=localhost",
        "SSL_CERT_FILE=/example/ca.pem",
        "SSL_CERT_DIR=/example/certs",
        "GIT_SSL_CAINFO=/example/git-ca.pem",
    ] {
        assert!(
            seen.lines().any(|line| line == wanted),
            "missing {wanted}\n{seen}"
        );
    }
    for unwanted in ["SSH_AUTH_SOCK=", "GIT_FOO=", "HOME="] {
        assert!(
            !seen.lines().any(|line| line.starts_with(unwanted)),
            "{unwanted} reached git\n{seen}"
        );
    }
}

// ---- Round 3: the lock is a file that the OS holds, and the build folder is made beside its final name ---

/// Waits until `lock` is held by another process, and returns once it is.
fn wait_until_held(lock: &Path) {
    for _ in 0..200 {
        let status = Command::new("/usr/bin/lockf")
            .args(["-k", "-s", "-t", "0"])
            .arg(lock)
            .arg("true")
            .status()
            .expect("run lockf");
        if !status.success() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("the lock {} was never held", lock.display());
}

/// Another install's lock: a process that holds the Rush cache lock until it is released.
struct Holder {
    child: Child,
}

impl Holder {
    fn hold(lock: &Path) -> Self {
        let child = Command::new("/usr/bin/lockf")
            .arg("-k")
            .arg(lock)
            .args(["sleep", "60"])
            .spawn()
            .expect("start lockf");
        wait_until_held(lock);
        Holder { child }
    }

    /// Kills the holder (SIGKILL) and the sleep it started. Only these two processes are stopped.
    fn release(&mut self) {
        let pid = self.child.id();
        let sleeps = Command::new("pgrep")
            .args(["-P", &pid.to_string()])
            .output()
            .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
            .unwrap_or_default();
        for sleep_pid in sleeps.split_whitespace() {
            let _ = Command::new("kill").args(["-9", sleep_pid]).status();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        self.release();
    }
}

#[test]
fn six_installs_at_once_all_succeed_and_leave_nothing_behind() {
    let env = Env::new("parallel");
    env.write_pair("v0.3.3", &env.commits[0]);
    let rounds: usize = std::env::var("RUSTERM_RACE_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(5);
    for round in 0..rounds {
        let children: Vec<Child> = (0..6)
            .map(|_| {
                let mut cmd =
                    env.command(&["--prepare-rush"], &[("RUSTERM_RUSH_LOCK_WAIT", "120")]);
                cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
                cmd.spawn().expect("start install")
            })
            .collect();
        for child in children {
            let output = child.wait_with_output().expect("wait for install");
            assert_ok(&output);
            let folder = printed_folder(&output);
            assert_eq!(
                git(&folder, &["rev-parse", "HEAD"]),
                env.commits[0],
                "round {round}"
            );
            assert_eq!(
                git(&folder, &["status", "--porcelain", "--ignored"]),
                "",
                "round {round}"
            );
        }
        let mut entries: Vec<String> = fs::read_dir(env.cache.join("work"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        entries.sort();
        assert_eq!(entries, vec!["rush".to_string()], "round {round}");
    }
}

#[test]
fn a_killed_lock_holder_does_not_block_the_next_install() {
    let env = Env::new("killed");
    env.write_pair("v0.3.3", &env.commits[0]);
    fs::create_dir_all(&env.cache).unwrap();
    let mut holder = Holder::hold(&env.cache.join(".lock"));
    holder.release();
    let started = Instant::now();
    let output = env.prepare(&[("RUSTERM_RUSH_LOCK_WAIT", "30")]);
    assert_ok(&output);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(20),
        "the install waited for a dead holder"
    );
}

#[test]
fn a_held_lock_times_out_with_a_clear_message_and_touches_nothing() {
    let env = Env::new("timeout");
    env.write_pair("v0.3.3", &env.commits[0]);
    assert_ok(&env.prepare(&[]));
    let folder = env.work_folder();
    let head = git(&folder, &["rev-parse", "HEAD"]);
    let lock = env.cache.join(".lock");
    let mut holder = Holder::hold(&lock);
    let output = env.prepare(&[("RUSTERM_RUSH_LOCK_WAIT", "1")]);
    holder.release();
    assert!(!output.status.success());
    assert!(
        text(&output.stderr).contains("another install is using the Rush cache"),
        "{}",
        text(&output.stderr)
    );
    assert_eq!(git(&folder, &["rev-parse", "HEAD"]), head);
    assert!(folder.join(".git/rusterm-made").exists());
    assert!(env.kept(&env.commits[0]));
    assert!(lock.exists(), "the lock file was removed");
}

#[test]
fn a_lock_file_left_by_a_crashed_install_does_not_block_the_next_one() {
    let env = Env::new("leftover-lock");
    env.write_pair("v0.3.3", &env.commits[0]);
    fs::create_dir_all(&env.cache).unwrap();
    fs::write(env.cache.join(".lock"), "").unwrap();
    assert_ok(&env.prepare(&[("RUSTERM_RUSH_LOCK_WAIT", "0")]));
}

#[test]
fn a_lock_that_is_a_folder_is_refused() {
    let env = Env::new("lock-folder");
    env.write_pair("v0.3.3", &env.commits[0]);
    fs::create_dir_all(env.cache.join(".lock")).unwrap();
    let output = env.prepare(&[("RUSTERM_RUSH_LOCK_WAIT", "0")]);
    assert!(!output.status.success());
    assert!(
        text(&output.stderr).contains("is not a file"),
        "{}",
        text(&output.stderr)
    );
}

#[test]
fn a_lock_that_is_a_link_is_refused_and_its_target_is_untouched() {
    let env = Env::new("lock-link");
    env.write_pair("v0.3.3", &env.commits[0]);
    let elsewhere = env.scratch.0.join("elsewhere");
    fs::create_dir_all(&env.cache).unwrap();
    fs::write(&elsewhere, "keep").unwrap();
    std::os::unix::fs::symlink(&elsewhere, env.cache.join(".lock")).unwrap();
    let output = env.prepare(&[]);
    assert!(!output.status.success());
    assert!(
        text(&output.stderr).contains("is not a file"),
        "{}",
        text(&output.stderr)
    );
    assert_eq!(fs::read_to_string(&elsewhere).unwrap(), "keep");
}

#[test]
fn the_lock_file_stays_after_an_install() {
    let env = Env::new("lock-stays");
    env.write_pair("v0.3.3", &env.commits[0]);
    assert_ok(&env.prepare(&[]));
    let names: Vec<String> = fs::read_dir(&env.cache)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".lock"))
        .collect();
    assert_eq!(names, vec![".lock".to_string()]);
    assert!(env.cache.join(".lock").is_file());
}

#[test]
fn a_leftover_new_folder_is_removed_by_the_next_install() {
    let env = Env::new("leftover-new");
    env.write_pair("v0.3.3", &env.commits[0]);
    fs::create_dir_all(env.cache.join("work/.new.abc/rush/.git")).unwrap();
    assert_ok(&env.prepare(&[]));
    assert!(!env.cache.join("work/.new.abc").exists());
}

#[test]
fn a_link_named_like_a_leftover_is_not_followed() {
    let env = Env::new("leftover-link");
    env.write_pair("v0.3.3", &env.commits[0]);
    let elsewhere = env.scratch.0.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(elsewhere.join("keep.txt"), "keep").unwrap();
    fs::create_dir_all(env.cache.join("work")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, env.cache.join("work/.new.link")).unwrap();
    assert_ok(&env.prepare(&[]));
    assert_eq!(
        fs::read_to_string(elsewhere.join("keep.txt")).unwrap(),
        "keep"
    );
}

#[test]
fn an_interrupted_clone_does_not_block_the_next_install() {
    let env = Env::new("clone-cut");
    env.write_pair("v0.3.3", &env.commits[0]);
    let flag = env.scratch.0.join("fail-clone-once");
    fs::write(&flag, "").unwrap();
    // The first clone is cut off halfway: it leaves a partial folder and fails.
    write_executable(
        &env.stub_bin().join("git"),
        &format!(
            "#!/bin/sh\nfor a in \"$@\"; do last=\"$a\"; done\ncase \" $* \" in\n  *\" clone \"*)\n    if [ -e '{}' ]; then rm -f '{}'; mkdir -p \"$last/.git\"; exit 1; fi ;;\nesac\nexec '{}' \"$@\"\n",
            flag.display(),
            flag.display(),
            real_git().display()
        ),
    );
    assert!(!env.prepare(&[]).status.success());
    let output = env.prepare(&[]);
    assert_ok(&output);
    assert_eq!(
        git(&printed_folder(&output), &["rev-parse", "HEAD"]),
        env.commits[0]
    );
}

/// Makes the `git` stub that logs each call made while descriptor 9 is the
/// lock file, then runs the real git. Another file on descriptor 9 is not the lock.
/// The lock path is written into the stub: the Rush git calls run under `env -i`,
/// which drops the variables of the script.
fn write_git_probe(env: &Env, log: &Path) {
    write_executable(
        &env.stub_bin().join("git"),
        &format!(
            "#!/bin/sh\nlock_ino=\"$(stat -f %i '{}' 2>/dev/null)\"\nfd_ino=\"$(stat -L -f %i /dev/fd/9 2>/dev/null)\"\nif [ -n \"$lock_ino\" ] && [ \"$lock_ino\" = \"$fd_ino\" ]; then echo \"open: $*\" >> '{}'; fi\nexec '{}' \"$@\"\n",
            env.cache.join(".lock").display(),
            log.display(),
            real_git().display()
        ),
    );
}

/// Runs `cmd` by a shell that opens `file` as descriptor 9 first, so the
/// program starts with that descriptor, as a process of the caller might.
fn with_open_descriptor_9(cmd: Command, file: &Path) -> Command {
    let mut wrapped = Command::new("/bin/sh");
    wrapped
        .arg("-c")
        .arg("exec 9>\"$1\"; shift; exec \"$@\"")
        .arg("sh")
        .arg(file)
        .arg(cmd.get_program())
        .args(cmd.get_args());
    for (key, value) in cmd.get_envs() {
        match value {
            Some(value) => wrapped.env(key, value),
            None => wrapped.env_remove(key),
        };
    }
    wrapped
}

#[test]
fn git_does_not_inherit_the_lock() {
    let env = Env::new("git-fd");
    env.write_pair("v0.3.3", &env.commits[0]);
    let log = env.scratch.0.join("git-fd.log");
    write_git_probe(&env, &log);
    assert_ok(&env.prepare(&[]));
    let seen = fs::read_to_string(&log).unwrap_or_default();
    assert!(!seen.contains("open:"), "git inherited the lock:\n{seen}");
}

#[test]
fn the_script_started_with_an_unrelated_descriptor_9_is_not_taken_for_the_lock() {
    let env = Env::new("fd9-unrelated");
    env.write_pair("v0.3.3", &env.commits[0]);
    let log = env.scratch.0.join("fd9-unrelated.log");
    write_git_probe(&env, &log);
    let unrelated = env.scratch.0.join("unrelated");
    fs::write(&unrelated, "not the lock\n").expect("write unrelated file");
    let output = with_open_descriptor_9(env.command(&["--prepare-rush"], &[]), &unrelated)
        .output()
        .expect("run bundle-app.sh");
    assert_ok(&output);
    let seen = fs::read_to_string(&log).unwrap_or_default();
    assert!(!seen.contains("open:"), "git inherited the lock:\n{seen}");
}

#[test]
fn cargo_does_not_inherit_the_lock() {
    let env = Env::new("cargo-fd");
    env.write_pair("v0.3.3", &env.commits[0]);
    let _ = build_with_rush(&env, "0.3.3", &env.commits[0], "false");
    let log = fs::read_to_string(env.home.join("cargo.log")).unwrap();
    assert!(!log.contains("cargo fd9 open"), "{log}");
}
