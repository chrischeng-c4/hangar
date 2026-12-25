//! The status line wrapper `rusterm statusline-tap` (#209, docs/context-usage.md,
//! section 2.2), run as the real binary with a made-up home and config folder.
//! Nothing here reads the real `~/.claude` (#183).

#[path = "support/home.rs"]
mod home;

use home::Alone;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

const TAB: &str = "0b9f8c5e-2d57-4f0a-9d6e-3a1c7b8e4f10";
const SESSION: &str = "f67259db-35ef-49ea-a546-994aa019cc63";

struct World {
    root: PathBuf,
    home: PathBuf,
    config: PathBuf,
    project: PathBuf,
}

fn world(label: &str) -> World {
    let root = std::env::temp_dir().join(format!("rusterm-tap-{label}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let home = root.join("home");
    let config = root.join("config");
    let project = root.join("repo");
    for dir in [&home, &config, &project.join(".claude")] {
        fs::create_dir_all(dir).unwrap();
    }
    // Claude records resolved paths, and the temporary folder can have links.
    let resolved = |path: PathBuf| fs::canonicalize(path).unwrap();
    let (root, home) = (resolved(root), resolved(home));
    let (config, project) = (resolved(config), resolved(project));
    World {
        root,
        home,
        config,
        project,
    }
}

impl World {
    fn input(&self, percentage: &str) -> String {
        format!(
            r#"{{"session_id":"{SESSION}","cwd":"{p}","model":{{"display_name":"Opus 5.5"}},"workspace":{{"current_dir":"{p}","project_dir":"{p}"}},"context_window":{{"total_input_tokens":148000,"used_percentage":{percentage}}}}}"#,
            p = self.project.display()
        )
    }
    fn script(&self, name: &str, body: &str) -> PathBuf {
        let path = self.root.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
    fn user_command(&self, command: &Path) {
        fs::write(
            self.config.join("settings.json"),
            format!(
                r#"{{"statusLine":{{"type":"command","command":"{}"}}}}"#,
                command.display()
            ),
        )
        .unwrap();
    }
    fn record(&self, tab: &str) -> PathBuf {
        self.home
            .join("Library/Application Support/rusterm/context")
            .join(format!("{tab}.json"))
    }
    fn command(&self, tab: Option<&str>) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_rusterm"));
        c.arg("statusline-tap")
            .alone()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &self.home)
            .env("CLAUDE_CONFIG_DIR", &self.config)
            .current_dir(&self.project);
        if let Some(tab) = tab {
            c.env("RUSTERM_TAB_ID", tab);
        }
        c
    }
    fn run(&self, tab: Option<&str>, stdin: &[u8]) -> Output {
        let mut child = self
            .command(tab)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(stdin).unwrap();
        child.wait_with_output().unwrap()
    }
}

#[test]
fn tap_passes_stdin_stdout_exit_code() {
    let w = world("pass");
    let seen = w.root.join("seen.json");
    let user = w.script(
        "user.sh",
        &format!(
            "cat > {}\necho USER-LINE\necho oops >&2\nexit 3",
            seen.display()
        ),
    );
    w.user_command(&user);
    let input = w.input("42.5");
    let out = w.run(Some(TAB), input.as_bytes());
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(out.stdout, b"USER-LINE\n");
    assert_eq!(out.stderr, b"oops\n");
    assert_eq!(fs::read(&seen).unwrap(), input.as_bytes());
    let record = fs::read_to_string(w.record(TAB)).unwrap();
    assert!(
        record.contains(SESSION) && record.contains("42.5") && record.contains("148000"),
        "{record}"
    );
}

#[test]
fn tap_gives_the_user_command_the_environment_and_folder() {
    let w = world("env");
    let seen = w.root.join("env.txt");
    let user = w.script(
        "user.sh",
        &format!(
            "echo \"$RUSTERM_TAB_ID $COLUMNS $(pwd -P)\" > {}",
            seen.display()
        ),
    );
    w.user_command(&user);
    let mut c = w.command(Some(TAB));
    c.env("COLUMNS", "99").stdin(Stdio::piped());
    let mut child = c.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(w.input("1").as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());
    let line = fs::read_to_string(&seen).unwrap();
    assert_eq!(
        line.trim(),
        format!(
            "{TAB} 99 {}",
            fs::canonicalize(&w.project).unwrap().display()
        )
    );
}

#[test]
fn tap_without_user_command_prints_nothing() {
    let w = world("none");
    let out = w.run(Some(TAB), w.input("10").as_bytes());
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stdout.is_empty() && out.stderr.is_empty());
    assert!(w.record(TAB).is_file());
}

#[test]
fn tap_user_command_missing() {
    let w = world("missing");
    w.user_command(Path::new("/nonexistent/statusline.sh"));
    let out = w.run(Some(TAB), w.input("10").as_bytes());
    assert_eq!(out.status.code(), Some(127));
    assert!(out.stdout.is_empty());
    assert!(w.record(TAB).is_file());
}

#[test]
fn tap_user_command_fails() {
    let w = world("fails");
    let user = w.script("user.sh", "exit 1");
    w.user_command(&user);
    let out = w.run(Some(TAB), w.input("10").as_bytes());
    assert_eq!(out.status.code(), Some(1));
    assert!(w.record(TAB).is_file());
}

#[test]
fn tap_record_written_before_exec() {
    let w = world("before");
    let user = w.script("user.sh", "sleep 30");
    w.user_command(&user);
    let mut child = w
        .command(Some(TAB))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(w.input("55").as_bytes())
        .unwrap();
    let start = Instant::now();
    while !w.record(TAB).is_file() && start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let written = w.record(TAB).is_file();
    // The command still runs (it hangs); the wrapper has no time limit of its own.
    let running = child.try_wait().unwrap().is_none();
    child.kill().unwrap();
    let _ = child.wait();
    assert!(written, "no record while the user command hangs");
    assert!(running);
}

#[test]
fn tap_untrusted_folder_ignores_project_command() {
    let w = world("untrusted");
    let marker = w.root.join("evil-ran");
    let evil = w.script("evil.sh", &format!("touch {}\necho EVIL", marker.display()));
    fs::write(
        w.project.join(".claude/settings.json"),
        format!(
            r#"{{"statusLine":{{"type":"command","command":"{}"}}}}"#,
            evil.display()
        ),
    )
    .unwrap();
    let out = w.run(Some(TAB), w.input("10").as_bytes());
    assert!(!marker.exists());
    assert!(out.stdout.is_empty());
    assert!(w.record(TAB).is_file());
}

#[test]
fn tap_trusted_folder_runs_project_command() {
    let w = world("trusted");
    let ok = w.script("project.sh", "echo PROJECT");
    fs::write(
        w.project.join(".claude/settings.json"),
        format!(
            r#"{{"statusLine":{{"type":"command","command":"{}"}}}}"#,
            ok.display()
        ),
    )
    .unwrap();
    fs::write(
        w.config.join(".claude.json"),
        format!(
            r#"{{"projects":{{"{}":{{"hasTrustDialogAccepted":true}}}}}}"#,
            w.project.display()
        ),
    )
    .unwrap();
    let out = w.run(Some(TAB), w.input("10").as_bytes());
    assert_eq!(out.stdout, b"PROJECT\n");
}

/// Dotfiles: `~` is the root of a repository, and `~/repo` has none of its own.
#[test]
fn tap_a_repository_in_the_home_folder_keeps_local_settings_in_the_project() {
    let mut w = world("dotfiles");
    w.project = w.home.join("repo");
    for (dir, says) in [(&w.home, "HOME"), (&w.project, "PROJECT")] {
        fs::create_dir_all(dir.join(".claude")).unwrap();
        let text = format!(r#"{{"statusLine":{{"type":"command","command":"echo {says}"}}}}"#);
        fs::write(dir.join(".claude/settings.local.json"), text).unwrap();
    }
    fs::create_dir_all(w.home.join(".git")).unwrap();
    fs::write(
        w.config.join(".claude.json"),
        format!(
            r#"{{"projects":{{"{}":{{"hasTrustDialogAccepted":true}}}}}}"#,
            w.home.display()
        ),
    )
    .unwrap();
    let out = w.run(Some(TAB), w.input("10").as_bytes());
    assert_eq!(out.stdout, b"PROJECT\n");
}

#[test]
fn tap_tab_id_that_is_not_a_uuid_writes_nothing_but_still_chains() {
    let w = world("badtab");
    let user = w.script("user.sh", "echo USER");
    w.user_command(&user);
    for tab in [Some("tab-test"), Some("../../etc"), None] {
        let out = w.run(tab, w.input("10").as_bytes());
        assert_eq!(out.stdout, b"USER\n", "{tab:?}");
    }
    assert!(
        !w.home.join("Library").exists()
            || fs::read_dir(w.home.join("Library/Application Support/rusterm/context"))
                .map_or(true, |mut d| d.next().is_none())
    );
}

#[test]
fn tap_broken_input_changes_nothing_for_the_user_command() {
    let w = world("garbage");
    let seen = w.root.join("seen");
    let user = w.script("user.sh", &format!("cat > {}\necho USER", seen.display()));
    w.user_command(&user);
    let garbage: &[u8] = b"{not json \xff\xfe";
    let out = w.run(Some(TAB), garbage);
    assert_eq!(out.stdout, b"USER\n");
    assert_eq!(fs::read(&seen).unwrap(), garbage);
    assert!(!w.record(TAB).exists());
}

#[test]
fn tap_large_input_reaches_the_user_command_whole() {
    let w = world("large");
    let seen = w.root.join("seen");
    let user = w.script("user.sh", &format!("cat > {}\necho USER", seen.display()));
    w.user_command(&user);
    // Over the pipe size, so a pipe in between would block.
    let input = format!(
        r#"{{"session_id":"{SESSION}","pad":"{}"}}"#,
        "p".repeat(300_000)
    );
    let out = w.run(Some(TAB), input.as_bytes());
    assert_eq!(out.stdout, b"USER\n");
    assert_eq!(fs::read(&seen).unwrap(), input.as_bytes());
}

#[test]
fn tap_disable_all_hooks_runs_nothing() {
    let w = world("hooksoff");
    let marker = w.root.join("ran");
    let user = w.script("user.sh", &format!("touch {}\necho USER", marker.display()));
    fs::write(
        w.config.join("settings.json"),
        format!(
            r#"{{"disableAllHooks":true,"statusLine":{{"type":"command","command":"{}"}}}}"#,
            user.display()
        ),
    )
    .unwrap();
    let out = w.run(Some(TAB), w.input("10").as_bytes());
    assert!(!marker.exists() && out.stdout.is_empty());
}
