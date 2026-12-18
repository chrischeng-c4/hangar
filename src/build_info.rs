//! Versions shared by App settings and the local CLI. Rush is a separate executable.
use std::fmt;
use std::io::Read;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::{rush_bridge, terminal};

#[derive(Clone, Copy, serde::Serialize)]
pub(crate) struct Version<'a> {
    pub version: Option<&'a str>,
    pub git_sha: Option<&'a str>,
}

impl fmt::Display for Version<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.version.unwrap_or("unavailable"))?;
        if let Some(sha) = self.git_sha {
            write!(
                f,
                " ({sha:.8}{})",
                if sha.ends_with("-dirty") { "*" } else { "" }
            )?;
        }
        Ok(())
    }
}

pub(crate) const HANGAR: Version<'static> = Version {
    version: Some(env!("CARGO_PKG_VERSION")),
    git_sha: Some(env!("HANGAR_GIT_SHA")),
};

pub(crate) fn components(rush: Option<&str>) -> [(&'static str, Version<'_>); 3] {
    [
        (
            "Rush",
            Version {
                version: rush.map(|v| v.split('@').next().unwrap_or(v)),
                git_sha: rush.and_then(|v| v.split_once('@').map(|(_, sha)| sha)),
            },
        ),
        (
            "Weave",
            Version {
                version: Some(env!("HANGAR_WEAVE_VERSION")),
                git_sha: option_env!("HANGAR_WEAVE_GIT_SHA"),
            },
        ),
        (
            "Surface",
            Version {
                version: Some(env!("HANGAR_SURFACE_VERSION")),
                git_sha: option_env!("HANGAR_SURFACE_GIT_SHA"),
            },
        ),
    ]
}

/// Use the same shell resolution as new tabs. Never run a login fallback,
/// another shell or the rush-agent shim (its argument would be a command).
pub(crate) fn rush_version() -> Option<String> {
    let shell = terminal::default_shell().ok()?;
    if shell.fallback
        || !shell.program.is_absolute()
        || !rush_bridge::is_rush_program(&shell.program)
        || shell.program.ends_with("rush-agent")
    {
        return None;
    }

    probe(&shell.program)
}
pub(crate) fn probe(path: &std::path::Path) -> Option<String> {
    let line = read_version(path, true).or_else(|| read_version(path, false))?;
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) {
        let version = validate(v["version"].as_str()?)?;
        let sha = v["git_sha"].as_str()?;
        if sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(format!(
                "{version}@{sha}{}",
                if v["dirty"].as_bool() == Some(false) {
                    ""
                } else {
                    "-dirty"
                }
            ));
        }
        return Some(version);
    }
    validate(
        line.strip_suffix('\n')
            .unwrap_or(&line)
            .strip_prefix("rush ")?,
    )
}
fn read_version(path: &std::path::Path, json: bool) -> Option<String> {
    // A wrapper may hang, flood stdout or leave it open in a descendant.
    // A version fits in the socket buffer. Read only after exit, without blocking.
    let (reader, writer) = UnixStream::pair().ok()?;
    reader.set_nonblocking(true).ok()?;
    let mut child = Command::new(path)
        .arg("--version")
        .args(json.then_some("--json"))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(OwnedFd::from(writer))
        .spawn()
        .ok()?;
    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                status.success().then_some(())?;
                break;
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(2)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut line = String::new();
    reader.take(1024).read_to_string(&mut line).ok()?;
    Some(line)
}
fn validate(version: &str) -> Option<String> {
    // Only display a short version, never arbitrary output or control sequences.
    let core = version.split(['-', '+']).next()?;
    let mut fields = core.split('.');
    if version.len() > 24
        || fields.clone().count() != 3
        || !fields.all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        || !version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
    {
        return None;
    }
    Some(version.to_owned())
}
