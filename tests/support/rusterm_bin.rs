//! Starts the built `rusterm` for a test, apart from a Rusterm that is running.
//!
//! A tab of the app hands its `RUSTERM_*` variables down to the programs it
//! runs, so a test started from such a tab inherits them. A stale
//! `RUSTERM_TAB_SOCKET` makes the test fail, and without `RUSTERM_SOCKET` the
//! CLI would reach the socket of the running app. Removing the variables is
//! not enough, so both sockets also point at paths that nobody creates.

use std::ffi::{OsStr, OsString};
use std::process::Command;

/// A `Command` for `program` that does not inherit the `RUSTERM_*` variables of
/// the environment the test runs in.
///
/// Callers may add `.env(...)` after it, which wins. They must not call
/// `env_clear()` after it: that would drop the sockets set here.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    let mut c = Command::new(program);
    apart(&mut c, std::env::vars_os().map(|(name, _)| name));
    c
}

/// Takes every `RUSTERM_*` of `inherited` out of `command`, then points both
/// sockets at paths in a folder that is never made.
pub fn apart(command: &mut Command, inherited: impl IntoIterator<Item = OsString>) {
    for name in inherited {
        if name.to_string_lossy().starts_with("RUSTERM_") {
            command.env_remove(name);
        }
    }
    let dir = format!("/tmp/rusterm-no-app-{}", std::process::id());
    command
        .env("RUSTERM_SOCKET", format!("{dir}/control.sock"))
        .env("RUSTERM_PTY_SOCKET", format!("{dir}/pty.sock"));
}
