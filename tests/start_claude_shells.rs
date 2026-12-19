//! The line of Start Claude in real shells (#75): the name arrives as one
//! argument and nothing else runs. The `claude` here is a stub.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use hangar::start_claude::start_line;

const NAMES: &[&str] = &[
    "hangar:issue-74",
    "it's $HOME",
    "a; touch PWNED",
    "`touch PWNED`",
    "$(touch PWNED)",
    "-n",
    "--help",
    "a && touch PWNED | b > PWNED",
    "bang! !! \\ \" * ? ~ # {a,b} 中",
    "'",
    "''; touch PWNED; '",
];

fn stub(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("hangar-claude-{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let claude = dir.join("claude");
    let script = "#!/bin/sh\nfor a in \"$@\"; do printf '[%s]\\n' \"$a\"; done\n";
    std::fs::write(&claude, script).unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

fn run(shell: &Path, flags: &[&str], dir: &Path, line: &str) -> std::process::Output {
    Command::new(shell)
        .args(flags)
        .arg("-c")
        .arg(line)
        .current_dir(dir)
        .env_clear()
        .env("HOME", dir)
        .env("PATH", format!("{}:/usr/bin:/bin", dir.display()))
        .output()
        .expect("the shell runs")
}

fn each_name_is_one_argument(shell: &Path, flags: &[&str], label: &str) {
    let dir = stub(label);
    for name in NAMES {
        let line = start_line(name).expect(name);
        let out = run(shell, flags, &dir, &line);
        let got = String::from_utf8_lossy(&out.stdout);
        assert_eq!(got, format!("[--name={name}]\n"), "{label}: {line}");
        assert!(!dir.join("PWNED").exists(), "{label}: {line}");
    }
    let out = run(shell, flags, &dir, &start_line("").unwrap());
    assert_eq!(out.stdout, b"", "{label}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn sh_zsh_and_bash_take_each_name_as_one_argument() {
    each_name_is_one_argument(Path::new("/bin/sh"), &[], "sh");
    each_name_is_one_argument(Path::new("/bin/zsh"), &["-f"], "zsh");
    each_name_is_one_argument(Path::new("/bin/bash"), &["--norc"], "bash");
}

#[test]
fn rush_takes_each_name_as_one_argument() {
    let rush = std::env::var_os("HOME").map(|home| Path::new(&home).join(".local/bin/rush"));
    let Some(rush) = rush.filter(|rush| rush.is_file()) else {
        eprintln!("rush is not installed: not checked");
        return;
    };
    each_name_is_one_argument(&rush, &[], "rush");
}

#[test]
fn without_claude_the_shell_says_so_and_goes_on() {
    let out = Command::new("/bin/sh")
        .arg("-c")
        .arg(format!("{}\necho still here", start_line("a b").unwrap()))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&out.stderr).contains("claude"));
    assert_eq!(out.stdout, b"still here\n");
}
