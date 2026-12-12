//! Which shell a new session runs. The default is rush.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// Names the shell to run, as a path or as a name on `PATH`.
pub const SHELL_VARIABLE: &str = "HANGAR_SHELL";
const DEFAULT_SHELL: &str = "rush";

/// The shell was not found. hangar does not fall back to `$SHELL`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellError {
    /// `HANGAR_SHELL` does not name an executable file.
    NotExecutable(OsString),
    /// `HANGAR_SHELL` is not set and there is no `rush` on `PATH`.
    NotFound,
}

impl fmt::Display for ShellError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ShellError::NotExecutable(value) => write!(
                f,
                "{SHELL_VARIABLE} is {}, which is not an executable file",
                Path::new(value).display()
            ),
            ShellError::NotFound => write!(
                f,
                "no {DEFAULT_SHELL} on PATH; set {SHELL_VARIABLE} to the path of the shell"
            ),
        }
    }
}

impl std::error::Error for ShellError {}

/// The shell for a new session, from hangar's own environment.
pub fn default_shell() -> Result<PathBuf, ShellError> {
    resolve_shell(
        std::env::var_os(SHELL_VARIABLE).as_deref(),
        std::env::var_os("PATH").as_deref(),
    )
}

/// The same with the values of `HANGAR_SHELL` and `PATH` given.
pub fn resolve_shell(chosen: Option<&OsStr>, path: Option<&OsStr>) -> Result<PathBuf, ShellError> {
    match chosen.filter(|value| !value.is_empty()) {
        Some(value) => {
            let found = if value.as_bytes().contains(&b'/') {
                Some(PathBuf::from(value)).filter(|p| is_executable(p))
            } else {
                search(value, path)
            };
            found.ok_or_else(|| ShellError::NotExecutable(value.to_owned()))
        }
        None => search(OsStr::new(DEFAULT_SHELL), path).ok_or(ShellError::NotFound),
    }
}

fn search(name: &OsStr, path: Option<&OsStr>) -> Option<PathBuf> {
    std::env::split_paths(path?)
        // A relative entry would depend on the folder of the session.
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(name))
        .find(|candidate| is_executable(candidate))
}

fn is_executable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(chosen: Option<&str>, path: &str) -> Result<PathBuf, ShellError> {
        resolve_shell(chosen.map(OsStr::new), Some(OsStr::new(path)))
    }

    #[test]
    fn a_path_in_the_variable_wins() {
        assert_eq!(resolve(Some("/bin/sh"), ""), Ok(PathBuf::from("/bin/sh")));
        assert_eq!(resolve(Some("sh"), "/bin"), Ok(PathBuf::from("/bin/sh")));
    }

    #[test]
    fn a_wrong_value_is_an_error_and_not_replaced() {
        let wrong = |value: &str| Err(ShellError::NotExecutable(value.into()));
        assert_eq!(
            resolve(Some("/no/such/rush"), "/bin"),
            wrong("/no/such/rush")
        );
        assert_eq!(resolve(Some("/bin"), "/bin"), wrong("/bin"));
        assert_eq!(resolve(Some("/etc/hosts"), "/bin"), wrong("/etc/hosts"));
    }

    #[test]
    fn without_the_variable_only_rush_is_used() {
        let folder = std::env::temp_dir().join(format!("hangar-shell-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let rush = folder.join("rush");
        std::fs::write(&rush, "").unwrap();
        std::fs::set_permissions(&rush, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("relative:/no/such:{}:/bin", folder.display());

        assert_eq!(resolve(None, &path), Ok(rush));
        assert_eq!(resolve(Some(""), "/bin"), Err(ShellError::NotFound));
        assert_eq!(resolve_shell(None, None), Err(ShellError::NotFound));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
