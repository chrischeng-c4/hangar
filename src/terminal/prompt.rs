//! Whether the shell of a terminal shows an empty prompt, and typing one
//! line there (#75, `docs/inspector.md` 4.3).

use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::screen::Screen;
use super::{Input, Terminal};

/// How long the prompt must have stood. Input that waited for the shell has
/// started by then, and the shell has said so.
const SETTLE: Duration = Duration::from_millis(200);

/// What a terminal says about its prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Prompt {
    /// The shell shows its prompt and nothing is typed.
    Ready,
    /// The shell never marked the end of a prompt (OSC 133 B).
    NoMark,
    /// A program runs, or the shell is not at its prompt.
    Busy,
    /// Something was typed since the prompt was drawn.
    Typed,
    /// It cannot be told now.
    Unsure,
    /// The shell has ended.
    Ended,
    /// The process that holds the terminal does not answer this.
    Unsupported,
    /// The line holds a character that must not be typed.
    Refused,
}

/// The end of a prompt, as the screen had it.
pub(super) struct Mark {
    /// The count of writes to the terminal then.
    seq: u64,
    /// The cursor line up to the cursor. A resize keeps it.
    anchor: String,
    at: Instant,
}

/// What the screen knows of the prompt.
#[derive(Default)]
pub(super) struct Marks {
    /// The shell has marked the end of a prompt before.
    seen: bool,
    now: Option<Mark>,
}

impl Marks {
    /// OSC 133 B. The mark counts when the last input ended a line.
    pub(super) fn prompt_ended(&mut self, anchor: String, seq: u64, ends_line: bool) {
        self.seen = true;
        self.now = ends_line.then(|| Mark {
            seq,
            anchor,
            at: Instant::now(),
        });
    }

    /// Another mark: the prompt is not on the screen any more.
    pub(super) fn clear(&mut self) {
        self.now = None;
    }
}

/// Whether `input` as the last write leaves no line started: it is Enter, or
/// ends with it (not Alt+Enter, which adds a line), or is Ctrl+C.
pub(super) fn ends_line(input: &[u8]) -> bool {
    input == b"\x03" || (input.ends_with(b"\r") && !input.ends_with(b"\x1b\r"))
}

/// Whether a line may be typed: no character that could end it or act by
/// itself.
fn typeable(line: &str) -> bool {
    !line
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

impl Terminal {
    /// Whether the shell shows an empty prompt.
    pub fn prompt(&self) -> Prompt {
        let screen = self.shared.screen.lock();
        let input = self.shared.input();
        self.judge(&screen, &input)
    }

    /// Types `line` and one Enter when the prompt is empty. [`Prompt::Ready`]
    /// says that it was typed; any other value that nothing was. The check
    /// and the write are one step: no other input comes between them.
    pub fn type_at_prompt(&self, line: &str) -> Prompt {
        if !typeable(line) {
            return Prompt::Refused;
        }
        let screen = self.shared.screen.lock();
        let mut input = self.shared.input();
        let state = self.judge(&screen, &input);
        if state != Prompt::Ready {
            return state;
        }
        input.take(format!("{line}\r").as_bytes());
        drop(input);
        drop(screen);
        self.shared.queue.wake();
        Prompt::Ready
    }

    fn judge(&self, screen: &Screen, input: &Input) -> Prompt {
        if screen.exit().is_some() || input.closed {
            return Prompt::Ended;
        }
        let marks = screen.marks();
        if !marks.seen {
            return Prompt::NoMark;
        }
        let master = self.shared.master.as_raw_fd();
        // SAFETY: a plain call on an open fd.
        if unsafe { libc::tcgetpgrp(master) } != self.pid as libc::pid_t {
            return Prompt::Busy;
        }
        let Some(mark) = marks.now.as_ref().filter(|mark| mark.seq == input.seq) else {
            return if input.ends_line {
                Prompt::Busy
            } else {
                Prompt::Typed
            };
        };
        if !input.bytes.is_empty() {
            return Prompt::Unsure;
        }
        // A line editor reads byte by byte and draws the text itself.
        // SAFETY: the struct is plain data that the call fills.
        let mut tty: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(master, &mut tty) } != 0 {
            return Prompt::Unsure;
        }
        if tty.c_lflag & (libc::ICANON | libc::ECHO) != 0 || screen.alternate() {
            return Prompt::Busy;
        }
        let (before, blank_after) = screen.cursor_line();
        if !screen.bracketed_paste_enabled()
            || !blank_after
            || before != mark.anchor
            || mark.at.elapsed() < SETTLE
        {
            return Prompt::Unsure;
        }
        Prompt::Ready
    }
}
