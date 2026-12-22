//! The context usage of Claude Code (#209, docs/context-usage.md).
//!
//! Pure parts only: the record that the status line wrapper writes, the choice
//! of the user's own status line command, the fallback from the conversation
//! file, and what the Inspector and the tab list show.

use std::io;
use std::path::{Path, PathBuf};

/// From this percentage a tab counts as nearly full (docs/context-usage.md, 6).
pub(crate) const NEARLY_FULL: u8 = 80;
/// The most that a record file may hold.
pub(crate) const RECORD_LIMIT: u64 = 4096;
/// The most that the wrapper reads from the standard input, and from a settings file.
pub(crate) const INPUT_LIMIT: u64 = 1 << 20;
/// The tail of a conversation file that the fallback reads.
pub(crate) const TAIL_LIMIT: u64 = 256 * 1024;

/// What the status line gave, and nothing of the conversation.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Record {
    pub session_id: String,
    pub used_percentage: Option<f64>,
    pub tokens: Option<u64>,
    pub model: Option<String>,
    pub written_at: u64,
}

impl Record {
    /// The record of the JSON that Claude Code gives the status line command.
    pub(crate) fn from_status(_input: &[u8], _now: u64) -> Option<Record> {
        unimplemented!()
    }

    pub(crate) fn to_json(&self) -> String {
        unimplemented!()
    }

    /// A record file's content.
    pub(crate) fn parse(_bytes: &[u8]) -> Option<Record> {
        unimplemented!()
    }
}

/// The folder of the records below the data folder of the channel.
pub(crate) fn record_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("context")
}

/// Writes the record of a tab. Only below `data_dir`, and for a tab id of the
/// form of a UUID.
pub(crate) fn write_record(_data_dir: &Path, _tab_id: &str, _record: &Record) -> io::Result<()> {
    unimplemented!()
}

/// The record of a tab. A link, a large file or a broken one gives `None`.
pub(crate) fn read_record(_data_dir: &Path, _tab_id: &str) -> Option<Record> {
    unimplemented!()
}

/// Where the wrapper looks.
pub(crate) struct ChainEnv {
    /// `$CLAUDE_CONFIG_DIR`, else `~/.claude`.
    pub config_dir: PathBuf,
    /// The state file of Claude (`.claude.json`) that records trusted folders.
    pub state_file: PathBuf,
    /// The files of managed settings.
    pub managed: Vec<PathBuf>,
}

/// The status line command that Claude Code itself would have run without the
/// wrapper, or `None` when nothing may run.
pub(crate) fn chain_command(_env: &ChainEnv, _project_dir: &Path) -> Option<String> {
    unimplemented!()
}

/// The tokens of the last answer of the main conversation in the tail of a
/// conversation file, subagents left out.
pub(crate) fn transcript_tokens(_path: &Path) -> Option<u64> {
    unimplemented!()
}

/// What the Inspector shows for the context of a tab.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Shown {
    Percent { percent: u8, model: Option<String> },
    Tokens { tokens: u64, model: Option<String> },
    None,
}

/// What is shown. `session_id` is the conversation that Rusterm found for the
/// tab, `running` whether Claude runs in it, `connected` whether the switch was
/// on for the tab, `fallback` the tokens of the conversation file.
pub(crate) fn shown(
    _record: Option<&Record>,
    _session_id: Option<&str>,
    _running: bool,
    _connected: bool,
    _fallback: Option<u64>,
) -> Shown {
    unimplemented!()
}

impl Shown {
    /// The tab list marks only a real percentage at or above the limit.
    pub(crate) fn nearly_full(&self) -> bool {
        unimplemented!()
    }
}

/// `148k tokens`, `950 tokens`, `1.2M tokens`.
pub(crate) fn tokens_words(_tokens: u64) -> String {
    unimplemented!()
}
