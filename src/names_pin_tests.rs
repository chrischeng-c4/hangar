//! Pins every present name value literally, so that moving the values into one
//! module cannot change one of them.
use crate::home::Alone;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::profiles::{AuthSource, Binding};
use crate::terminal::SpawnOptions;

const PROFILE: &str = "0123456789abcdef0123456789abcdef";

fn uid() -> u32 {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() }
}

fn value<'a>(options: &'a SpawnOptions, name: &str) -> Option<&'a OsStr> {
    options
        .env
        .iter()
        .rev()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_os_str())
}

#[test]
fn sockets_of_the_stable_channel() {
    let uid = uid();
    assert_eq!(
        crate::control::default_socket_path(),
        PathBuf::from(format!("/tmp/rusterm-ctl-{uid}.sock"))
    );
    assert_eq!(
        crate::daemon::resolve_pty_socket_path(None),
        PathBuf::from(format!("/tmp/rusterm-pty-{uid}.sock"))
    );
    // The socket of the other channel is not taken over.
    for kind in ["ctl", "pty"] {
        assert_eq!(
            crate::instance_socket(
                format!("/tmp/rusterm-preview-{kind}-{uid}.sock").into(),
                kind
            ),
            PathBuf::from(format!("/tmp/rusterm-{kind}-{uid}.sock"))
        );
    }
}

#[test]
fn channels() {
    assert_eq!(crate::instance_name(), "rusterm");
    assert_eq!(crate::channel("rusterm", false), "rusterm");
    assert_eq!(crate::channel("other", false), "rusterm");
    assert_eq!(crate::channel("rusterm", true), "rusterm-hive");
    assert_eq!(crate::channel("rusterm-preview", true), "rusterm-preview");
    assert_eq!(crate::restart_window::bundle_id(), "com.faberline.rusterm");
}

#[test]
fn variables() {
    assert_eq!(crate::tab_id::VARIABLE, "RUSTERM_TAB_ID");
    assert_eq!(crate::terminal::SHELL_VARIABLE, "RUSTERM_SHELL");
    assert_eq!(
        crate::build_info::SKIP_RUSH_ENV,
        "RUSTERM_VERSION_SKIP_RUSH"
    );
    let mut env = vec![(
        OsString::from("RUSTERM_SOCKET"),
        OsString::from("/tmp/hg-pin.sock"),
    )];
    crate::record_tab_owner(&mut env);
    assert_eq!(env[1].0, "RUSTERM_TAB_SOCKET");
    let profile = Binding {
        profile_id: PROFILE.into(),
        auth_source: AuthSource::OAuth,
    };
    assert_eq!(profile.auth_source.claude_command(), "\"$RUSTERM_CLAUDE\"");
}

#[test]
fn folders() {
    let home = Path::new("/Users/a");
    let profile = Binding {
        profile_id: PROFILE.into(),
        auth_source: AuthSource::OAuth,
    };
    assert_eq!(
        profile.config(home),
        home.join(format!(".rusterm/profiles/{PROFILE}/claude"))
    );
    for name in ["rusterm", "rusterm-preview"] {
        assert_eq!(
            crate::rush_bridge::RushDirs::for_channel(home, name).daemon,
            home.join(format!("Library/Application Support/{name}/rush"))
        );
    }
    let long = PathBuf::from(format!("/Users/{}", "a".repeat(60)));
    assert_eq!(
        crate::rush_bridge::RushDirs::for_channel(&long, "rusterm").daemon,
        long.join(".rusterm/rush")
    );
}

/// Runs the test `child` in a copy of this test program that is named
/// `program`, with its own `HOME`, so that it runs as that channel.
fn as_program(program: &str, child: &str) {
    let dir = std::env::temp_dir().join(format!("hg-pin-{program}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join(program);
    std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
    let out = Command::new(&exe)
        .args(["--exact", "--include-ignored", child])
        .alone()
        .env("HOME", &dir)
        .env("PATH", "/usr/bin:/bin")
        .env("RUSTERM_HIVE", "1")
        .env("RUSTERM_OPEN_PROGRAM", "/usr/bin/true")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(out.status.success(), "{said}");
    assert!(said.contains("1 passed"), "{said}");
}

#[test]
fn the_preview_program_has_the_preview_names() {
    as_program("rusterm-preview", "names_pin_tests::preview_child");
}

#[test]
#[ignore = "runs only in a copy of the test program named rusterm-preview"]
fn preview_child() {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let uid = uid();
    assert_eq!(crate::instance_name(), "rusterm-preview");
    assert_eq!(
        crate::restart_window::bundle_id(),
        "com.faberline.rusterm.preview"
    );
    assert_eq!(
        crate::control::default_socket_path(),
        PathBuf::from(format!("/tmp/rusterm-preview-ctl-{uid}.sock"))
    );
    assert_eq!(
        crate::daemon::resolve_pty_socket_path(None),
        PathBuf::from(format!("/tmp/rusterm-preview-pty-{uid}.sock"))
    );
    assert_eq!(
        crate::instance_socket(format!("/tmp/rusterm-ctl-{uid}.sock").into(), "ctl"),
        PathBuf::from(format!("/tmp/rusterm-preview-ctl-{uid}.sock"))
    );
    assert!(crate::hive::enabled());
    assert_eq!(crate::links::open_program(), Path::new("/usr/bin/true"));

    let mut shell = SpawnOptions::new("/bin/zsh", "/");
    Binding::default().prepare_shell(&mut shell).unwrap();
    let bin = home.join(".rusterm/preview-bin");
    assert!(value(&shell, "PATH")
        .unwrap()
        .to_string_lossy()
        .starts_with(&*bin.to_string_lossy()));
    assert!(bin.join("rusterm").is_symlink() && bin.join("rusterm-preview").is_symlink());
    assert!(value(&shell, "RUSTERM_PROFILE_ID").is_some());
    assert_eq!(value(&shell, "RUSTERM_AUTH_SOURCE").unwrap(), "native");

    let profile = Binding {
        profile_id: PROFILE.into(),
        auth_source: AuthSource::OAuth,
    };
    let mut tab = SpawnOptions::new("/bin/zsh", "/");
    profile.prepare_shell(&mut tab).unwrap();
    let bin = home.join(format!(".rusterm/profiles/{PROFILE}/bin"));
    assert_eq!(value(&tab, "RUSTERM_CLAUDE").unwrap(), bin.join("claude"));
    assert_eq!(value(&tab, "RUSTERM_PROFILE_ID").unwrap(), PROFILE);
    assert_eq!(value(&tab, "RUSTERM_AUTH_SOURCE").unwrap(), "oauth");
    assert!(bin.join("rusterm").is_symlink());
}
