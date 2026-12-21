//! Which shell a new session runs. The default is rush.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// Names the shell to run, as a path or as a name on `PATH`.
pub const SHELL_VARIABLE: &str = crate::names::var!("SHELL");
const DEFAULT_SHELL: &str = "rush";
/// Where rush is installed, under the home folder.
const INSTALLED: &str = ".local/bin/rush";

/// The shell to run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shell {
    pub program: PathBuf,
    /// rush was not found, and this is the user's `$SHELL`.
    pub fallback: bool,
}

/// No shell to run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellError {
    /// `RUSTERM_SHELL` does not name an executable file. Nothing else is
    /// tried then.
    NotExecutable(OsString),
    /// There is no rush, and `$SHELL` is not an executable file.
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
                "no {DEFAULT_SHELL} in ~/{INSTALLED} or on PATH, and $SHELL is not an \
                 executable file; set {SHELL_VARIABLE} to the path of the shell"
            ),
        }
    }
}

impl std::error::Error for ShellError {}

/// The shell for a new session, from rusterm's own environment.
pub fn default_shell() -> Result<Shell, ShellError> {
    let value = |name| std::env::var_os(name);
    resolve_shell(
        value(SHELL_VARIABLE).as_deref(),
        value("HOME").as_deref(),
        value("PATH").as_deref(),
        value("SHELL").as_deref(),
    )
}

/// The same with the values of `RUSTERM_SHELL`, `HOME`, `PATH` and `SHELL`
/// given. The order is: `RUSTERM_SHELL`, `~/.local/bin/rush`, `rush` on
/// `PATH`, `SHELL`.
pub fn resolve_shell(
    chosen: Option<&OsStr>,
    home: Option<&OsStr>,
    path: Option<&OsStr>,
    login: Option<&OsStr>,
) -> Result<Shell, ShellError> {
    let found = |program| Shell {
        program,
        fallback: false,
    };
    if let Some(value) = chosen.filter(|value| !value.is_empty()) {
        let program = if value.as_bytes().contains(&b'/') {
            Some(PathBuf::from(value)).filter(|p| is_executable(p))
        } else {
            search(value, path)
        };
        return program
            .map(found)
            .ok_or_else(|| ShellError::NotExecutable(value.to_owned()));
    }
    home.map(|home| Path::new(home).join(INSTALLED))
        .filter(|p| p.is_absolute() && is_executable(p))
        .or_else(|| search(OsStr::new(DEFAULT_SHELL), path))
        .map(found)
        .or_else(|| {
            login
                .map(PathBuf::from)
                .filter(|p| p.is_absolute() && is_executable(p))
                .map(|program| Shell {
                    program,
                    fallback: true,
                })
        })
        .ok_or(ShellError::NotFound)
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

    fn resolve(
        chosen: Option<&str>,
        home: &str,
        path: &str,
        login: &str,
    ) -> Result<Shell, ShellError> {
        resolve_shell(
            chosen.map(OsStr::new),
            Some(OsStr::new(home)),
            Some(OsStr::new(path)),
            Some(OsStr::new(login)),
        )
    }

    fn shell(program: impl Into<PathBuf>, fallback: bool) -> Result<Shell, ShellError> {
        Ok(Shell {
            program: program.into(),
            fallback,
        })
    }

    /// A new folder with an executable file at `name` in it.
    fn with_program(folder: &str, name: &str) -> (PathBuf, PathBuf) {
        let folder =
            std::env::temp_dir().join(format!("rusterm-shell-{}-{folder}", std::process::id()));
        let program = folder.join(name);
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::write(&program, "").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        (folder, program)
    }

    #[test]
    fn a_path_or_a_name_in_the_variable_wins() {
        let (home, _) = with_program("chosen", INSTALLED);
        let at = home.to_str().unwrap();
        assert_eq!(
            resolve(Some("/bin/sh"), at, "", ""),
            shell("/bin/sh", false)
        );
        assert_eq!(resolve(Some("sh"), at, "/bin", ""), shell("/bin/sh", false));
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_wrong_value_is_an_error_and_not_replaced() {
        for value in ["/no/such/rush", "/bin", "/etc/hosts", "no-such-name"] {
            assert_eq!(
                resolve(Some(value), "/", "/bin", "/bin/sh"),
                Err(ShellError::NotExecutable(value.into()))
            );
        }
    }

    #[test]
    fn then_the_installed_rush_then_rush_on_path_then_the_login_shell() {
        let (home, installed) = with_program("home", INSTALLED);
        let (bin, on_path) = with_program("path", "rush");
        let path = format!("relative:/no/such:{}:/bin", bin.display());
        let at = home.to_str().unwrap();

        assert_eq!(resolve(None, at, &path, "/bin/sh"), shell(installed, false));
        assert_eq!(
            resolve(Some(""), "/no/such", &path, "/bin/sh"),
            shell(on_path, false)
        );
        assert_eq!(
            resolve(None, "/no/such", "/bin", "/bin/sh"),
            shell("/bin/sh", true)
        );
        for login in ["", "sh", "/no/such", "/etc/hosts"] {
            assert_eq!(
                resolve(None, "/no/such", "/bin", login),
                Err(ShellError::NotFound)
            );
        }
        assert_eq!(
            resolve_shell(None, None, None, None),
            Err(ShellError::NotFound)
        );
        std::fs::remove_dir_all(home).unwrap();
        std::fs::remove_dir_all(bin).unwrap();
    }

    #[test]
    fn shell_error_display_and_default_shell_resolution() {
        let not_exec = ShellError::NotExecutable("/no/such/shell".into()).to_string();
        assert!(not_exec.contains(SHELL_VARIABLE));
        assert!(not_exec.contains("/no/such/shell"));

        let not_found = ShellError::NotFound.to_string();
        assert!(not_found.contains(DEFAULT_SHELL));
        assert!(not_found.contains(SHELL_VARIABLE));

        // `default_shell()` reads the current environment and returns either a valid shell or ShellError.
        let _ = default_shell();
    }
}
