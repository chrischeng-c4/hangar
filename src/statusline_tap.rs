//! `rusterm statusline-tap`: the status line command that Rusterm gives a
//! Claude Code session with `--settings` (docs/context-usage.md, 2.2).
//!
//! It reads the JSON of the status line, writes the record of the tab, and
//! then ends with `exec` of the status line command that Claude Code would
//! have run without it. It prints nothing of its own and never fails the
//! status line because of the record.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

use crate::context_usage::{chain_command, euid, record_dir, write_record, ChainEnv, Record};

/// The most of the input that is read at all; a larger one is cut.
const READ_LIMIT: u64 = 16 << 20;

/// The managed settings files of macOS and Linux.
const MANAGED: [&str; 2] = [
    "/Library/Application Support/ClaudeCode/managed-settings.json",
    "/etc/claude-code/managed-settings.json",
];

fn var(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// The input, the record that it makes, and the command to run: the part that
/// a test can reach without a process.
fn prepare(input: &[u8]) -> Option<String> {
    let home = var("HOME");
    let (config_dir, state_file) = match var("CLAUDE_CONFIG_DIR") {
        Some(dir) => (dir.clone(), dir.join(".claude.json")),
        None => {
            let home = home.clone()?;
            (home.join(".claude"), home.join(".claude.json"))
        }
    };
    let json: Option<Value> = serde_json::from_slice(input).ok();
    let folder = |name: &str| -> Option<PathBuf> {
        json.as_ref()?
            .get("workspace")?
            .get(name)?
            .as_str()
            .filter(|dir| Path::new(dir).is_absolute())
            .map(PathBuf::from)
    };
    // First the record, before anything that could take time.
    if let (Some(home), Ok(tab)) = (&home, std::env::var(crate::names::var!("TAB_ID"))) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        if let Some(record) = Record::from_status(input, now) {
            let data = home
                .join("Library/Application Support")
                .join(crate::instance_name());
            let _ = write_record(&data, &tab, &record);
        }
    }
    let project = folder("project_dir")
        .or_else(|| folder("current_dir"))
        .or_else(|| std::env::current_dir().ok())?;
    let env = ChainEnv {
        config_dir,
        state_file,
        managed: MANAGED.iter().map(PathBuf::from).collect(),
        home,
        user: euid(),
    };
    chain_command(&env, &project)
}

/// The input as a file that is already unlinked: a pipe would block for an
/// input larger than its buffer, and `exec` leaves no process to feed it.
fn input_file(input: &[u8]) -> Option<File> {
    let mut folders = vec![std::env::temp_dir()];
    if let Some(home) = var("HOME") {
        folders.insert(
            0,
            record_dir(
                &home
                    .join("Library/Application Support")
                    .join(crate::instance_name()),
            ),
        );
    }
    folders.into_iter().find_map(|folder| {
        let path = folder.join(format!(".tap-{}.in", std::process::id()));
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)
            .ok()?;
        let _ = fs::remove_file(&path);
        file.write_all(input).ok()?;
        file.rewind().ok()?;
        Some(file)
    })
}

/// Runs the wrapper. Returns an exit code only when the command could not
/// replace this process.
pub fn run() -> i32 {
    let mut input = Vec::new();
    let _ = std::io::stdin()
        .lock()
        .take(READ_LIMIT)
        .read_to_end(&mut input);
    let Some(command) = prepare(&input) else {
        return 0;
    };
    let mut shell = Command::new("sh");
    shell.arg("-c").arg(&command);
    match input_file(&input) {
        Some(file) => {
            let error = shell.stdin(Stdio::from(file)).exec();
            eprintln!("{} statusline-tap: {error}", crate::names::CLI);
            127
        }
        None => {
            // No place for a file: feed a pipe from a thread, and wait.
            let Ok(mut child) = shell.stdin(Stdio::piped()).spawn() else {
                return 127;
            };
            let mut stdin = child.stdin.take();
            let feeder = std::thread::spawn(move || {
                if let Some(stdin) = stdin.as_mut() {
                    let _ = stdin.write_all(&input);
                }
            });
            let status = child.wait();
            let _ = feeder.join();
            status.ok().and_then(|s| s.code()).unwrap_or(1)
        }
    }
}
