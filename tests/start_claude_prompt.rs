//! When the shell of a terminal is at an empty prompt (#75). The scripts act
//! as rush does: a raw tty, `A`, the prompt, `B`, bracketed paste.

#[path = "support/home.rs"]
mod home;

use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use rusterm::terminal::{Prompt, SpawnOptions, Terminal};

const PATIENCE: Duration = Duration::from_secs(20);

/// A line editor that writes each byte it reads to `$1`.
const EDITOR: &str = r#"
stty raw -echo
prompt() { printf '\r\n\033]133;A\007~/x $ \033]133;B\007\033[?2004h'; }
prompt
while :; do
    b=$(dd bs=1 count=1 2>/dev/null | od -An -tx1 | tr -d ' \n')
    printf '%s ' "$b" >>"$1"
    case $b in
        0d) printf '\033[?2004l\033]133;C\007\r\nran'; prompt ;;
        03) printf '^C'; prompt ;;
    esac
done
"#;

struct Shell {
    terminal: Terminal,
    log: PathBuf,
}

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.log);
        let _ = std::fs::remove_file(self.gate());
    }
}

fn start(test: &str, script: &str) -> Shell {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let log = std::env::temp_dir().join(format!(
        "rusterm-prompt-{test}-{next}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&log);
    let options = SpawnOptions::new("/bin/sh", "/")
        .args(["-c", script, "sh"])
        .args([log.to_str().unwrap()])
        .env("PATH", "/usr/bin:/bin")
        .size(80, 24);
    let terminal = Terminal::spawn(options, || {}).expect("a shell");
    Shell { terminal, log }
}

fn editor(test: &str) -> Shell {
    start(test, EDITOR)
}

impl Shell {
    #[track_caller]
    fn becomes(&self, wanted: Prompt) {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let now = self.terminal.prompt();
            if now == wanted {
                return;
            }
            assert!(Instant::now() < deadline, "{now:?}, not {wanted:?}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// The state stays away from `Ready` for longer than it takes to settle.
    #[track_caller]
    fn never_ready(&self) {
        let deadline = Instant::now() + Duration::from_millis(800);
        while Instant::now() < deadline {
            assert_ne!(self.terminal.prompt(), Prompt::Ready);
            thread::sleep(Duration::from_millis(10));
        }
        // Also when this thread did not run for the whole time.
        assert_ne!(self.terminal.prompt(), Prompt::Ready);
    }

    /// Waits for what only the script's own output can show.
    #[track_caller]
    fn shows(&self, what: &str, done: impl Fn(&Terminal) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !done(&self.terminal) {
            assert!(
                Instant::now() < deadline,
                "no {what}: {:?}",
                self.terminal.tail_lines(24)
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// A script can wait for this file, `$1.go`, before it goes on.
    fn gate(&self) -> PathBuf {
        PathBuf::from(format!("{}.go", self.log.display()))
    }

    fn open_gate(&self) {
        std::fs::write(self.gate(), "").expect("the gate opens");
    }

    fn send(&self, bytes: &[u8]) {
        self.terminal.write(bytes).expect("input is taken");
    }

    fn read(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x} ")).collect()
}

fn wait_for(path: &Path, text: &str) {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let seen = std::fs::read_to_string(path).unwrap_or_default();
        if seen.contains(text) {
            return;
        }
        assert!(Instant::now() < deadline, "no {text:?} in {seen:?}");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_prompt_with_nothing_typed_is_ready() {
    editor("ready").becomes(Prompt::Ready);
}

#[test]
fn a_prompt_of_several_lines_is_ready() {
    let script = EDITOR.replace("~/x $ ", "top line\\r\\n~/x $ ");
    start("multi", &script).becomes(Prompt::Ready);
}

#[test]
fn a_shell_without_the_end_mark_is_never_ready() {
    for script in [
        "stty raw -echo; printf '$ \\033[?2004h'; exec cat >/dev/null",
        "stty raw -echo; printf '\\033]133;A\\007$ \\033[?2004h'; exec cat >/dev/null",
    ] {
        let shell = start("nomark", script);
        // `NoMark` holds before any output too: wait for the last of it.
        shell.shows("bracketed paste", |t| t.bracketed_paste_enabled());
        shell.becomes(Prompt::NoMark);
        shell.never_ready();
    }
}

#[test]
fn typed_text_an_arrow_a_paste_and_alt_enter_count_as_typed() {
    for input in [
        &b"a"[..],
        b"\x1b[A",
        b"\x1b[200~ls\r\x1b[201~",
        b"\x1b\r",
        b"a\x7f",
    ] {
        let shell = editor("typed");
        shell.becomes(Prompt::Ready);
        shell.send(input);
        shell.becomes(Prompt::Typed);
        // `Typed` holds from the write on: wait until the editor has read it.
        wait_for(&shell.log, &hex(input));
        if input.contains(&b'\r') {
            shell.shows("the next prompt", |t| {
                t.tail_lines(24).iter().any(|line| line == "ran") && t.bracketed_paste_enabled()
            });
        }
        shell.never_ready();
    }
}

#[test]
fn enter_or_control_c_clears_what_was_typed() {
    for end in [&b"\r"[..], b"\x03"] {
        let shell = editor("cleared");
        shell.becomes(Prompt::Ready);
        shell.send(b"ab");
        shell.becomes(Prompt::Typed);
        shell.send(end);
        shell.becomes(Prompt::Ready);
    }
}

#[test]
fn text_typed_before_the_prompt_is_drawn_is_typed() {
    // The prompt is not drawn before the text is sent.
    let script = format!("stty raw -echo; while [ ! -e \"$1.go\" ]; do sleep 0.01; done\n{EDITOR}");
    let shell = start("ahead", &script);
    shell.send(b"ls");
    shell.never_ready();
    shell.open_gate();
    shell.becomes(Prompt::Typed);
    shell.never_ready();
}

#[test]
fn a_program_in_the_foreground_is_busy_even_with_a_mark() {
    let script = "set -m\nstty raw -echo\n\
         printf '\\033]133;A\\007$ \\033]133;B\\007\\033[?2004h'\nsleep 30; :";
    let shell = start("job", script);
    shell.becomes(Prompt::Busy);
    shell.never_ready();
}

#[test]
fn a_forged_mark_in_output_of_a_line_reading_program_is_not_ready() {
    // The tty still reads whole lines: no line editor runs.
    let shell = start(
        "forged",
        "sleep 2; printf '\\033]133;B\\007\\033[?2004h'; read line; sleep 30",
    );
    // The mark comes late, and `Busy` only after it.
    shell.becomes(Prompt::Busy);
    shell.never_ready();
    assert_eq!(shell.terminal.prompt(), Prompt::Busy);
}

#[test]
fn output_after_the_prompt_makes_it_unsure() {
    let script = "stty raw -echo\n\
         printf '\\033]133;A\\007$ \\033]133;B\\007\\033[?2004h'; sleep 1; printf 'noise'\n\
         exec cat >/dev/null";
    let shell = start("noise", script);
    // The prompt is `Unsure` before it settles too: wait for the late output.
    shell.shows("noise", |t| {
        t.tail_lines(24).iter().any(|line| line.contains("noise"))
    });
    shell.becomes(Prompt::Unsure);
    shell.never_ready();
}

#[test]
fn a_command_mark_takes_the_prompt_back() {
    let script = "stty raw -echo\n\
         printf '\\033]133;A\\007$ \\033]133;B\\007\\033[?2004h\\033]133;C\\007'\n\
         exec cat >/dev/null";
    let shell = start("started", script);
    shell.becomes(Prompt::Busy);
    shell.never_ready();
}

#[test]
fn a_resize_keeps_the_prompt_ready() {
    let shell = editor("resize");
    shell.becomes(Prompt::Ready);
    shell.terminal.resize(40, 10).unwrap();
    shell.becomes(Prompt::Ready);
    shell.terminal.resize(120, 30).unwrap();
    shell.becomes(Prompt::Ready);
}

#[test]
fn an_ended_shell_says_so() {
    let shell = start("ended", "printf '\\033]133;B\\007'");
    shell.becomes(Prompt::Ended);
}

#[test]
fn a_line_is_typed_once_with_one_enter() {
    // The editor does not draw the next prompt before the gate opens.
    let script = EDITOR.replace(
        "0d) ",
        "0d) while [ ! -e \"$1.go\" ]; do sleep 0.01; done; ",
    );
    let shell = start("type", &script);
    shell.becomes(Prompt::Ready);
    let line = "claude --name='a b'";
    assert_eq!(shell.terminal.type_at_prompt(line), Prompt::Ready);
    // A second click right away does nothing.
    assert_ne!(shell.terminal.type_at_prompt(line), Prompt::Ready);
    // Nor does one that comes late, when the line has been read.
    wait_for(&shell.log, "0d ");
    thread::sleep(Duration::from_millis(400));
    assert_ne!(shell.terminal.type_at_prompt(line), Prompt::Ready);
    shell.open_gate();
    // The pause is for a write that comes late. The `z` after it shows that
    // the editor has logged all that came before.
    thread::sleep(Duration::from_millis(300));
    shell.send(b"z");
    wait_for(&shell.log, "7a ");
    assert_eq!(shell.read(), hex(b"claude --name='a b'\rz"));
}

#[test]
fn nothing_is_typed_at_a_prompt_that_is_not_empty() {
    // The editor logs each byte late.
    let script = EDITOR.replace("printf '%s ' ", "sleep 1; printf '%s ' ");
    let shell = start("not-empty", &script);
    shell.becomes(Prompt::Ready);
    shell.send(b"x");
    assert_eq!(shell.terminal.type_at_prompt("claude"), Prompt::Typed);
    // The pause is for a write that comes late. The `z` after it shows that
    // the editor has logged all that came before.
    thread::sleep(Duration::from_millis(300));
    shell.send(b"z");
    wait_for(&shell.log, "7a ");
    assert_eq!(shell.read(), hex(b"xz"));
}

#[test]
fn a_line_with_a_control_character_is_never_typed() {
    let shell = editor("control");
    shell.becomes(Prompt::Ready);
    for line in [
        "a\rb",
        "a\nb",
        "a\tb",
        "a\x1b[A",
        "a\x03",
        "a\x7f",
        "a\u{9b}b",
        "a\u{85}b",
        "a\u{2028}b",
        "a\u{2029}b",
    ] {
        assert_eq!(
            shell.terminal.type_at_prompt(line),
            Prompt::Refused,
            "{line:?}"
        );
    }
    thread::sleep(Duration::from_millis(300));
    assert_eq!(shell.read(), "");
    assert_eq!(shell.terminal.prompt(), Prompt::Ready);
}
