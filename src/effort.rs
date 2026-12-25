//! The effort levels of Claude Code (#383, #384): the one list of them.

/// What `claude --effort` takes.
pub(crate) const LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// `word` when it is one of [`LEVELS`]. Only such a word reaches a command line.
pub(crate) fn level(word: &str) -> Option<&'static str> {
    LEVELS.into_iter().find(|level| *level == word)
}
