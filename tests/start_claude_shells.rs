//! The line of Start Claude in real shells (#75): the name arrives as one
//! argument and nothing else runs. The `claude` here is a stub.

#[path = "support/home.rs"]
mod home;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use home::Alone;
use rusterm::start_claude::start_line;
use rusterm::terminal::{Prompt, SpawnOptions, Terminal};

const NAMES: &[&str] = &[
    "rusterm:issue-74",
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
    let dir = std::env::temp_dir().join(format!("rusterm-claude-{label}-{}", std::process::id()));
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
        .alone()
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

/// The rush of the user, which runs with the home of the test.
fn installed_rush() -> Option<PathBuf> {
    Some(home::of_the_user().join(".local/bin/rush")).filter(|rush| rush.is_file())
}

#[test]
fn rush_takes_each_name_as_one_argument() {
    let Some(rush) = installed_rush() else {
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
        .alone()
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&out.stderr).contains("claude"));
    assert_eq!(out.stdout, b"still here\n");
}

/// An interactive shell in a terminal, with an empty home and the stub.
fn interactive(program: &Path, args: &[&str], dir: &Path) -> Terminal {
    let path = format!("{}:/usr/bin:/bin", dir.display());
    let mut options = SpawnOptions::new(program, dir)
        .args(args.iter().copied())
        .env("HOME", dir.as_os_str())
        .env("ZDOTDIR", dir.as_os_str())
        .env("PATH", path)
        .env("TERM", "xterm-256color")
        .size(200, 50);
    options.alone();
    Terminal::spawn(options, || {}).expect("a shell")
}

#[track_caller]
fn wait(terminal: &Terminal, what: &str, done: impl Fn(&Terminal) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done(terminal) {
        assert!(
            Instant::now() < deadline,
            "no {what}: {:?}\n{}",
            terminal.prompt(),
            terminal.tail_lines(20).join("\n")
        );
        thread::sleep(Duration::from_millis(20));
    }
}

#[track_caller]
fn becomes(terminal: &Terminal, wanted: Prompt) {
    wait(terminal, &format!("{wanted:?}"), |t| t.prompt() == wanted);
}

fn has_line(terminal: &Terminal, wanted: &str) -> bool {
    terminal.tail_lines(20).iter().any(|line| line == wanted)
}

/// The whole path with the line editor of the installed rush.
#[test]
fn the_installed_rush_is_ready_only_at_an_empty_prompt() {
    let Some(rush) = installed_rush() else {
        eprintln!("rush is not installed: not checked");
        return;
    };
    let dir = stub("live");
    let terminal = interactive(&rush, &[], &dir);
    let send = |bytes: &[u8]| terminal.write(bytes).unwrap();
    becomes(&terminal, Prompt::Ready);

    // Typed text, and text that was deleted again.
    send(b"ls");
    becomes(&terminal, Prompt::Typed);
    send(b"\x03");
    becomes(&terminal, Prompt::Ready);

    // A line from the history.
    send(b"true\r");
    becomes(&terminal, Prompt::Ready);
    send(b"\x1b[A");
    becomes(&terminal, Prompt::Typed);
    send(b"\x03");
    becomes(&terminal, Prompt::Ready);

    // A program in the foreground, and a continuation line.
    send(b"/bin/sleep 2\r");
    becomes(&terminal, Prompt::Busy);
    becomes(&terminal, Prompt::Ready);
    send(b"echo 'open\r");
    // `Busy` holds from the write on: wait for the prompt of the next line.
    wait(&terminal, "the continuation prompt", |t| {
        has_line(t, ">") && t.bracketed_paste_enabled()
    });
    thread::sleep(Duration::from_millis(600));
    assert_ne!(terminal.prompt(), Prompt::Ready);
    send(b"\x03");
    becomes(&terminal, Prompt::Ready);

    // Typed while a program ran.
    // It runs until `go` is there, so the text is typed while it runs.
    send(b"/bin/sh -c ': >started; while [ ! -e go ]; do /bin/sleep 0.01; done; echo done'\r");
    wait(&terminal, "the program", |_| dir.join("started").exists());
    assert_eq!(terminal.prompt(), Prompt::Busy);
    send(b"ec");
    wait(&terminal, "the echo", |t| has_line(t, "ec"));
    std::fs::write(dir.join("go"), "").unwrap();
    wait(&terminal, "the next prompt", |t| {
        t.tail_lines(20).iter().any(|line| line.ends_with("done")) && t.bracketed_paste_enabled()
    });
    // Longer than a prompt must stand to count.
    thread::sleep(Duration::from_millis(400));
    assert_eq!(terminal.prompt(), Prompt::Typed);
    send(b"\x03");
    becomes(&terminal, Prompt::Ready);

    // Each name arrives as one argument of claude.
    for name in NAMES {
        becomes(&terminal, Prompt::Ready);
        let line = start_line(name).unwrap();
        assert_eq!(terminal.type_at_prompt(&line), Prompt::Ready, "{name}");
        let wanted = format!("[--name={name}]");
        wait(&terminal, &wanted, |t| has_line(t, &wanted));
    }
    assert!(!dir.join("PWNED").exists());
    drop(terminal);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn zsh_and_bash_without_shell_integration_are_never_ready() {
    for (shell, args) in [
        ("/bin/zsh", &["-f", "-i"]),
        ("/bin/bash", &["--norc", "-i"]),
    ] {
        let dir = stub("nomarks");
        let terminal = interactive(Path::new(shell), args, &dir);
        // `NoMark` holds before any output too: wait for the shell's prompt.
        wait(&terminal, "a prompt", |t| {
            t.tail_lines(20)
                .iter()
                .any(|line| line.len() > 1 && line.ends_with(['%', '$']))
        });
        becomes(&terminal, Prompt::NoMark);
        thread::sleep(Duration::from_millis(800));
        assert_eq!(terminal.prompt(), Prompt::NoMark, "{shell}");
        assert_eq!(terminal.type_at_prompt("claude"), Prompt::NoMark);
        drop(terminal);
        let _ = std::fs::remove_dir_all(dir);
    }
}
