//! The window's part of the restart (#125). `restart.rs` holds the decisions;
//! this file holds what touches the system: the start stamp of a process, the
//! `open` that starts the new window, the token, and the channel folder.
//! Nothing here runs on the UI thread except a quick file write and a spawn.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::restart::{self, OldProcess};

/// How long the new window waits for the old one to close before it gives up.
pub(crate) const WAIT_FOR_OLD: Duration = Duration::from_secs(30);

/// The folder of this channel: `workspaces.json` and `restart.json` live there.
pub(crate) fn channel_dir(home: Option<&OsStr>) -> Option<PathBuf> {
    let home = home.filter(|home| !home.is_empty())?;
    Some(
        PathBuf::from(home)
            .join("Library/Application Support")
            .join(crate::instance_name()),
    )
}

/// The installed bundle this process runs from, if it runs from one.
pub(crate) fn current_bundle() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()?
        .ancestors()
        .find(|path| path.extension().is_some_and(|e| e == "app"))
        .map(Path::to_path_buf)
}

/// The build as the plist names it: `<version>+<short sha>`.
pub(crate) fn current_build() -> String {
    let sha = crate::build_info::HANGAR.git_sha.unwrap_or("");
    let short = match sha.get(..7) {
        Some(short) if sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()) => short,
        _ => "unknown",
    };
    format!("{}+{short}", env!("CARGO_PKG_VERSION"))
}

/// A token for one restart: unique per process and per moment.
pub(crate) fn new_token() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("{nanos:x}-{:x}", std::process::id())
}

/// The start stamp of `pid`, or `None` when no such process answers.
pub(crate) fn start_time_of(pid: u32) -> Option<u64> {
    let out = Command::new("/bin/ps")
        .args(["-o", "lstart=", "-p", &pid.to_string()])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!text.is_empty()).then(|| restart::stamp(&text))
}

/// This process, as the marker names the old window.
pub(crate) fn this_process() -> OldProcess {
    let pid = std::process::id();
    OldProcess {
        pid,
        started: start_time_of(pid).unwrap_or(0),
    }
}

/// Starts the new window from `bundle` with `open`, and returns at once.
pub(crate) fn open_with(program: &Path, bundle: &Path, token: &str) -> Result<(), String> {
    Command::new(program)
        .arg("-n")
        .arg(bundle)
        .args(["--args", "--restart", token])
        .spawn()
        .map(drop)
        .map_err(|err| format!("could not open Hangar: {err}"))
}

/// The real `open`, for the installed bundle.
pub(crate) fn open_bundle(bundle: &Path, token: &str) -> Result<(), String> {
    open_with(Path::new("/usr/bin/open"), bundle, token)
}

/// The new window's start: it says it has started, then waits until the old
/// process is gone. Nothing reads the files or starts the control socket
/// before this returns.
pub(crate) fn arrive(dir: &Path, token: &str) -> Result<(), String> {
    restart::new_window_starts(dir, token)?;
    restart::wait_for_old_window(dir, token, start_time_of, WAIT_FOR_OLD)
}

/// The tab ids of a saved state, for the check after the new window attaches.
pub(crate) fn tab_ids(saved: &crate::store::Saved) -> BTreeSet<String> {
    let desks = std::iter::once(&saved.active).chain(saved.inactive.iter());
    desks
        .flat_map(|desk| &desk.workspaces)
        .flat_map(|workspace| &workspace.tabs)
        .filter_map(|tab| tab.tab_id.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "hangar-rw-test-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_channel_folder_is_under_application_support_of_this_channel() {
        let dir = channel_dir(Some(OsStr::new("/Users/someone"))).unwrap();
        assert!(dir.ends_with(format!("Library/Application Support/{}", crate::instance_name())));
        assert_eq!(channel_dir(Some(OsStr::new(""))), None);
        assert_eq!(channel_dir(None), None);
    }

    #[test]
    fn the_build_has_the_plist_form() {
        let build = current_build();
        let (version, short) = build.split_once('+').unwrap();
        assert_eq!(version, env!("CARGO_PKG_VERSION"));
        assert!(short == "unknown" || short.len() == 7, "{build}");
    }

    #[test]
    fn tokens_differ() {
        assert_ne!(new_token(), new_token());
    }

    #[test]
    fn this_process_has_a_start_stamp_and_a_missing_pid_has_none() {
        assert_ne!(this_process().started, 0);
        assert_eq!(start_time_of(this_process().pid), Some(this_process().started));
        assert_eq!(start_time_of(4_000_000_000), None);
    }

    #[test]
    fn open_gets_the_bundle_and_the_token_and_returns_at_once() {
        let dir = scratch("open");
        let log = dir.join("args.txt");
        let stub = dir.join("open");
        std::fs::write(
            &stub,
            format!("#!/bin/sh\necho \"$@\" > {}\n", log.display()),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        open_with(&stub, Path::new("/Applications/Test.app"), "tok-9").unwrap();
        for _ in 0..100 {
            if log.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let args = std::fs::read_to_string(&log).unwrap();
        assert_eq!(args.trim(), "-n /Applications/Test.app --args --restart tok-9");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_program_that_is_missing_is_an_error_not_a_panic() {
        assert!(open_with(Path::new("/nonexistent/open"), Path::new("/x.app"), "t").is_err());
    }
}
