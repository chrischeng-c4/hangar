//! Whether the shell of a terminal shows an empty prompt, and typing one
//! line there (#75, `docs/inspector.md` 4.3).

use serde::{Deserialize, Serialize};

use super::Terminal;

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

impl Terminal {
    /// Whether the shell shows an empty prompt.
    pub fn prompt(&self) -> Prompt {
        Prompt::Unsupported
    }

    /// Types `line` and one Enter when the prompt is empty. [`Prompt::Ready`]
    /// says that it was typed; any other value that nothing was.
    pub fn type_at_prompt(&self, _line: &str) -> Prompt {
        Prompt::Unsupported
    }
}
