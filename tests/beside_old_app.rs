//! Rusterm beside an installation of the old app (docs/rename.md, section 7,
//! line 9): a tab gets no name of it, also when Rusterm was opened from one of
//! its tabs, and an install changes nothing of it.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use rusterm::daemon::SpawnSessionRequest;
use rusterm::daemon_client::DaemonClient;
use rusterm::terminal::SpawnOptions;

/// A folder with a short path, because a socket goes into it.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let path = PathBuf::from(format!("/private/tmp/rt-old-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn write(&self, name: &str, text: &str, mode: u32) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait_until(what: &str, done: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The real program, started with what a tab of the old app has.
#[test]
fn a_tab_has_no_name_of_the_old_app_when_rusterm_was_opened_from_an_old_tab() {
    let scratch = Scratch::new("tab");
    let home = &scratch.0;
    let socket = home.join("pty.sock");
    let old = home.join("Library/Application Support/hangar/rush");
    let path = format!("{}/shims:/usr/bin:/bin", old.display());
    let _daemon = Running(
        Command::new(env!("CARGO_BIN_EXE_rusterm"))
            .args(["daemon", "serve", "--socket"])
            .arg(&socket)
            .env_clear()
            .env("HOME", home)
            .env("TMPDIR", home)
            .env("PATH", path)
            .env("HANGAR_SESSION_ID", "7")
            .env("HANGAR_SOCKET", home.join("old-ctl.sock"))
            .env("HANGAR_WORKSPACE", "atlas")
            .env("HANGAR_AGENT_BRIEF", "old text")
            .env("HANGAR_ANYTHING_ELSE", "x")
            .env("RUSH_DAEMON_DIR", &old)
            .env("RUSH_SHIM_DIR", old.join("shims"))
            .env("CLAUDE_CODE_SHELL_PREFIX", old.join("shims/rush-agent"))
            .current_dir(home)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait_until("rustermd did not start", || {
        DaemonClient::connect(&socket).is_ok()
    });
    let client = DaemonClient::connect(&socket).unwrap();
    for fallback in [false, true] {
        let seen = home.join(format!("seen-{fallback}"));
        // Inherits what the program itself has, as the tabs of a user do.
        let options = SpawnOptions::new("/bin/sh", home).args([
            "-c".to_owned(),
            format!(
                "/usr/bin/env > '{0}.new'; mv '{0}.new' '{0}'; exec /bin/sleep 60",
                seen.display()
            ),
        ]);
        client
            .spawn_session(SpawnSessionRequest::from_options(
                "atlas".into(),
                options,
                fallback,
            ))
            .unwrap();
        wait_until("the tab did not start", || seen.exists());
        let seen = fs::read_to_string(&seen).unwrap();
        assert!(seen.contains("RUSTERM_"), "fallback {fallback}: {seen}");
        for line in seen.lines() {
            assert!(!line.starts_with("HANGAR_"), "fallback {fallback}: {line}");
            assert!(
                !line.contains("Support/hangar"),
                "fallback {fallback}: {line}"
            );
        }
    }
    client.shutdown().unwrap();
}

/// Each file, folder and link below `root`, with its content, mode and time.
fn everything(root: &Path) -> BTreeMap<PathBuf, String> {
    let mut found = BTreeMap::new();
    let mut open = vec![root.to_owned()];
    while let Some(path) = open.pop() {
        let meta = fs::symlink_metadata(&path).unwrap();
        let content = if meta.is_dir() {
            open.extend(fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
            "folder".to_owned()
        } else if meta.is_symlink() {
            format!("link to {}", fs::read_link(&path).unwrap().display())
        } else {
            format!("{:?} {:?}", fs::read(&path).unwrap(), meta.modified())
        };
        found.insert(path, format!("{:o} {content}", meta.permissions().mode()));
    }
    found
}

/// A home folder with the old app, both channels, as an install leaves them.
fn old_home(scratch: &Scratch, rush: &str) {
    for (app, cli) in [("Hangar", "hangar"), ("Hangar Preview", "hangar-preview")] {
        let program = format!("Applications/{app}.app/Contents/MacOS/{cli}");
        scratch.write(&program, "#!/bin/sh\n", 0o755);
        let plist = format!("Applications/{app}.app/Contents/Info.plist");
        scratch.write(&plist, "old", 0o644);
        let support = format!("Library/Application Support/{cli}");
        scratch.write(&format!("{support}/workspaces.json"), "{\"a\":1}", 0o600);
        scratch.write(&format!("{support}/rush/state/state.json"), "{}", 0o600);
        fs::create_dir_all(scratch.0.join(".local/bin")).unwrap();
        symlink(
            scratch.0.join(program),
            scratch.0.join(".local/bin").join(cli),
        )
        .unwrap();
    }
    scratch.write(".hangar/profiles/3f2a/bin/claude", "#!/bin/sh\n", 0o755);
    scratch.write(".zshrc", "alias h=hangar\n", 0o644);
    scratch.write(".claude/settings.json", "{\"hooks\":{}}", 0o600);
    scratch.write(".codex/config.toml", "[mcp_servers.hangar]\n", 0o600);
    let report = format!(
        "#!/bin/sh\necho '{{\"version\":\"{rush}\",\"git_sha\":\"{}\",\"dirty\":false,\"protocol_version\":2}}'\n",
        "a".repeat(40)
    );
    scratch.write(".local/bin/rush", &report, 0o755);
}

/// The output of `command`, which has to end within `limit`.
/// What it says goes into files of `folder`, so that no pipe can fill up.
fn within(mut command: Command, limit: Duration, folder: &Path) -> Output {
    let (out, err) = (folder.join("within.out"), folder.join("within.err"));
    let mut child = command
        // A group of its own: what it started ends with it.
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(fs::File::create(&out).unwrap())
        .stderr(fs::File::create(&err).unwrap())
        .spawn()
        .unwrap();
    let end = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return Output {
                status,
                stdout: fs::read(&out).unwrap(),
                stderr: fs::read(&err).unwrap(),
            };
        }
        if Instant::now() >= end {
            // SAFETY: the group is the one that was just made for this child.
            unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
            let _ = child.wait();
            panic!(
                "{command:?} did not end within {limit:?}: {}",
                String::from_utf8_lossy(&fs::read(&err).unwrap())
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
#[should_panic(expected = "did not end")]
fn a_program_that_does_not_end_fails_the_test() {
    let scratch = Scratch::new("limit");
    let mut command = Command::new("/bin/sleep");
    command.arg("5");
    within(command, Duration::from_millis(200), &scratch.0);
}

fn install(scratch: &Scratch, channel: &str) -> Output {
    // The program of this checkout, where a release build would be.
    let target = scratch.0.join("target");
    fs::create_dir_all(target.join("release")).unwrap();
    let program = target.join("release/rusterm");
    if !program.exists() {
        fs::copy(env!("CARGO_BIN_EXE_rusterm"), program).unwrap();
    }
    let mut command = Command::new("/bin/bash");
    command
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/bundle-app.sh"))
        .args([channel, "--skip-build"])
        .env("HOME", &scratch.0)
        .env("RUSTERM_TARGET_DIR", &target)
        .env("RUSH_TARGET_DIR", scratch.0.join("rush-target"))
        .env("RUSTERM_SIGN_IDENTITY", "no-such-identity-for-a-test")
        // The Mac must not learn of an app in a temporary folder.
        .env("RUSTERM_LSREGISTER", "/usr/bin/true")
        .env_remove("RUSH_SHA");
    within(command, Duration::from_secs(120), &target)
}

#[test]
fn an_install_beside_an_old_app_changes_nothing_of_it() {
    let scratch = Scratch::new("install");
    old_home(&scratch, "0.7.1");
    let before = everything(&scratch.0);
    for (channel, app, cli) in [
        ("--app-only", "Rusterm", "rusterm"),
        ("--preview", "Rusterm Preview", "rusterm-preview"),
    ] {
        let output = install(&scratch, channel);
        assert!(output.status.success(), "{output:?}");
        let program = format!("Applications/{app}.app/Contents/MacOS/{cli}");
        assert!(scratch.0.join(&program).is_file(), "{program}");
        assert_eq!(
            fs::read_link(scratch.0.join(".local/bin").join(cli)).unwrap(),
            scratch.0.join(program)
        );
        let after = everything(&scratch.0);
        for (path, was) in &before {
            assert_eq!(after.get(path), Some(was), "{channel}: {path:?}");
        }
        // And nothing new inside of the folders of the old app.
        let added: Vec<_> = after
            .keys()
            .filter(|path| !before.contains_key(*path))
            .filter(|path| path.to_string_lossy().to_lowercase().contains("hangar"))
            .collect();
        assert!(added.is_empty(), "{channel}: {added:?}");
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(!said.contains("rush 0.7.1 or later"), "{said}");
    }
}

/// An older rush does not know the new variables, and these channels leave it
/// as it is.
#[test]
fn an_install_that_leaves_an_old_rush_says_so() {
    for (channel, version) in [("--app-only", "0.3.3"), ("--preview", "unknown")] {
        let scratch = Scratch::new(&channel[2..]);
        old_home(&scratch, version);
        if version == "unknown" {
            // The first versions do not know `--json`.
            scratch.write(".local/bin/rush", "#!/bin/sh\nexit 2\n", 0o755);
        }
        let output = install(&scratch, channel);
        assert!(output.status.success(), "{output:?}");
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(
            said.contains(version) && said.contains("rush 0.7.1 or later"),
            "{channel}: {said}"
        );
    }
}
