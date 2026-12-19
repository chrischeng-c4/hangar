//! Start Claude and resume a recent session in the window (#75). The shell is
//! a script that acts as rush does at its prompt and logs what it reads. No
//! `claude` is started.

mod support;

use std::path::PathBuf;
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use support::{Routed, Window, PATIENCE};
use surface_app::{EditKey, Event, Key, Modifiers};

const BUTTON: &str = "inspector-start-claude";
const FIELD: &str = "inspector-session-name";
const PREVIEW: &str = "inspector-start-command";

/// One home for all windows of these tests, so that no test reads the real
/// sessions of the user. `/` is the folder of the test shells.
fn home() -> &'static PathBuf {
    static HOME: OnceLock<PathBuf> = OnceLock::new();
    HOME.get_or_init(|| {
        let home = std::env::temp_dir().join(format!("hangar-start-ui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let project = home.join(".claude/projects/-");
        std::fs::create_dir_all(&project).unwrap();
        let lines = concat!(
            "{\"type\":\"user\",\"cwd\":\"/\"}\n",
            "{\"type\":\"custom-title\",\"customTitle\":\"fix/cart-total\"}\n",
        );
        std::fs::write(project.join("abc-123.jsonl"), lines).unwrap();
        std::env::set_var("HOME", &home);
        home
    })
}

fn select_all(window: &mut Window) {
    let edit = Event::Edit {
        key: EditKey::SelectAll,
        extend: false,
        by_word: false,
    };
    window
        .runtime_mut()
        .dispatch(edit)
        .expect("the field takes it");
}

struct Shell {
    window: Window,
    log: PathBuf,
}

/// A window with the Inspector open on a shell at its prompt, or not when
/// `marks` is off.
fn open(test: &str, marks: bool) -> Shell {
    let log = home().join(format!("{test}.log"));
    let mark = if marks { "\\033]133;B\\007" } else { "" };
    let script = format!(
        r#"stty raw -echo
prompt() {{ printf '\r\n$ {mark}\033[?2004h'; }}
prompt
while :; do
    b=$(dd bs=1 count=1 2>/dev/null | od -An -tx1 | tr -d ' \n')
    printf '%s ' "$b" >>'{log}'
    case $b in
        0d) printf '\033[?2004l\033]133;C\007\r\nran'; prompt ;;
    esac
done"#,
        log = log.display()
    );
    let mut window = Window::sh(&script);
    window.see("$ ");
    window.inspect();
    Shell { window, log }
}

fn hex(text: &str) -> String {
    text.bytes().map(|b| format!("{b:02x} ")).collect()
}

impl Shell {
    fn read(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    fn ready(&mut self) {
        self.window
            .wait("an enabled button", |w| w.name(BUTTON) == "Start Claude");
    }

    fn disabled(&mut self, reason: &str) {
        let wanted = format!("Start Claude unavailable: {reason}");
        self.window.wait(&wanted, |w| w.name(BUTTON) == wanted);
    }

    /// What the shell read, when it has read a whole line.
    fn line(&self) -> String {
        let deadline = Instant::now() + PATIENCE;
        while !self.read().contains("0d ") {
            assert!(Instant::now() < deadline, "no line: {:?}", self.read());
            thread::sleep(Duration::from_millis(10));
        }
        thread::sleep(Duration::from_millis(300));
        self.read()
    }

    fn command(&self) -> String {
        self.window.name(PREVIEW)
    }
}

#[test]
fn the_shell_content_has_a_name_and_types_it_once() {
    let mut shell = open("start", true);
    shell.ready();
    let command = shell.command();
    assert!(command.starts_with("claude --name='"), "{command}");
    assert!(command.ends_with(":console'"), "{command}");
    // The field does not take focus by itself.
    assert_ne!(shell.window.runtime().focused(), Some(FIELD));
    shell.window.press(BUTTON);
    assert_eq!(shell.line(), hex(&format!("{command}\r")));
    // Focus is in the terminal.
    let focused = shell.window.runtime().focused().map(str::to_owned);
    assert!(
        focused
            .as_deref()
            .is_some_and(|id| id.starts_with("terminal")),
        "{focused:?}"
    );
}

#[test]
fn typed_text_disables_the_button_and_says_why() {
    let mut shell = open("typed", true);
    shell.ready();
    shell.window.type_text("ls");
    shell.disabled("something is typed at the prompt; press Enter or Ctrl+C");
    assert_eq!(shell.read(), hex("ls"));
}

#[test]
fn a_shell_without_marks_keeps_the_button_off() {
    let mut shell = open("nomarks", false);
    shell.disabled("this shell does not mark the end of its prompt");
    thread::sleep(Duration::from_millis(500));
    assert_eq!(shell.read(), "");
}

#[test]
fn an_edited_name_is_used_and_control_characters_are_dropped() {
    let mut shell = open("edit", true);
    shell.ready();
    shell.window.press(FIELD);
    select_all(&mut shell.window);
    shell.window.type_text("it's\nmine\u{2028}!");
    shell.window.draw();
    assert_eq!(shell.command(), r"claude --name='it'\''smine!'");
    assert_eq!(shell.window.name(PREVIEW), shell.command());
    // Typing in the field does not reach the shell.
    assert_eq!(shell.read(), "");
    shell.window.press(BUTTON);
    assert_eq!(shell.line(), hex("claude --name='it'\\''smine!'\r"));
}

#[test]
fn an_empty_name_types_plain_claude() {
    let mut shell = open("empty", true);
    shell.ready();
    shell.window.press(FIELD);
    select_all(&mut shell.window);
    let backspace = shell.window.runtime_mut().dispatch(Event::Backspace);
    backspace.expect("the field takes it");
    shell.window.draw();
    assert_eq!(shell.command(), "claude");
    shell.window.press(BUTTON);
    assert_eq!(shell.line(), hex("claude\r"));
}

#[test]
fn a_paste_into_the_name_field_does_not_reach_the_shell() {
    let mut shell = open("paste", true);
    shell.ready();
    shell.window.press(FIELD);
    shell.window.clipboard.set_text("x\rrm y\r").unwrap();
    let meta = Modifiers {
        meta: true,
        ..Modifiers::default()
    };
    // Not the shortcut of the terminal: the field gets the chord.
    let routed = shell.window.key(Key::Character("v".into()), meta);
    assert_eq!(routed, Routed::Field);
    shell.window.draw();
    thread::sleep(Duration::from_millis(500));
    assert_eq!(shell.read(), "");
}

#[test]
fn a_recent_session_is_listed_and_resumed() {
    let mut shell = open("resume", true);
    shell.ready();
    shell
        .window
        .wait("a recent session", |w| w.has("inspector-resume-0"));
    let texts = shell.window.texts();
    assert!(texts.contains("RECENT SESSION"), "{texts}");
    assert!(texts.contains("fix/cart-total · "), "{texts}");
    assert_eq!(
        shell.window.name("inspector-resume-0"),
        "Resume fix/cart-total"
    );
    shell.window.press("inspector-resume-0");
    assert_eq!(shell.line(), hex("claude --resume abc-123\r"));
}
