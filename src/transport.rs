//! UI-independent session transport boundary.
//!
//! [`SessionTransport`] decouples [`crate::live::Live`] and control-plane
//! callers from whether a session's PTY lives in-process ([`InProcessTransport`])
//! or in a background `rustermd` daemon process.

use std::ffi::OsStr;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::input;
use crate::terminal::{
    ExitStatus, LogicalLine, Position, ProgramStatus, Prompt, SearchMatch, Snapshot, Terminal,
};

/// Delay between pasting control-plane input and sending the trailing `\r`
/// submit byte, so Ink / Claude Code / Codex TUIs finish ingesting multi-line
/// bracketed pastes before treating `\r` as submit.
pub const CONTROL_SUBMIT_DELAY: Duration = Duration::from_millis(35);

/// Resolves the Control Plane UDS socket path using an explicit `RUSTERM_SOCKET`
/// override when non-empty, falling back to `/tmp/rusterm-ctl-<euid>.sock`.
pub fn resolve_control_socket_path(override_env: Option<&OsStr>) -> PathBuf {
    if let Some(path) = override_env.filter(|v| !v.is_empty()) {
        return PathBuf::from(path);
    }
    crate::control::default_socket_path()
}

/// Returns the Control Plane UDS socket path for this user (honoring
/// `RUSTERM_SOCKET` when set and non-empty).
pub fn default_control_socket_path() -> PathBuf {
    let path =
        resolve_control_socket_path(std::env::var_os(crate::names::var!("SOCKET")).as_deref());
    crate::instance_socket(path, "ctl")
}

/// Takes the answer of a search. It is dropped without a call when a newer
/// search of the same transport replaces it before it starts.
pub type SearchDone = Box<dyn FnOnce(Option<Vec<SearchMatch>>) + Send>;

/// Takes the text of [`SessionTransport::copy_between`].
pub type CopyDone = Box<dyn FnOnce(String) + Send>;

/// Takes the answer of [`SessionTransport::follow_match`].
pub type FollowDone = Box<dyn FnOnce(Option<SearchMatch>) + Send>;

/// Takes the answer of [`SessionTransport::clear_later`].
pub type ClearDone = Box<dyn FnOnce(bool) + Send>;

/// Abstract transport to a single running terminal session.
///
/// Implementations must be `Send + Sync` and strictly free of GUI types so
/// both the in-process GUI and headless background daemon / control-plane
/// services can share one boundary.
///
/// No method has a default: an empty one made Find and Clear do nothing in
/// the tabs of `rustermd`.
pub trait SessionTransport: Send + Sync {
    /// Sends bytes originating from human keyboard/clipboard input.
    ///
    /// Increments [`Self::user_input_seq`] monotonically on success for
    /// non-empty writes.
    fn write_user(&self, bytes: &[u8]) -> io::Result<()>;

    /// Sends programmatic input (e.g. from the Control Plane or auto-nudge).
    ///
    /// Checks live bracketed-paste mode, encodes `text` with
    /// [`crate::input::paste`], NEVER calls [`Self::acknowledge_status`], and
    /// NEVER increments [`Self::user_input_seq`]. When `submit` is `true`,
    /// writes a trailing `\r` after [`CONTROL_SUBMIT_DELAY`] (35 ms) so TUI
    /// apps reliably submit multi-line bracketed pastes.
    fn send_control_input(&self, text: &str, submit: bool) -> io::Result<()>;

    /// Resizes the terminal grid to `cols` × `rows` with optional cell pixel
    /// dimensions `(cell_w, cell_h)`.
    fn resize(&self, cols: u16, rows: u16, cell_w: u16, cell_h: u16) -> io::Result<()>;

    /// Scrolls the viewport into scrollback history. Positive `delta_lines`
    /// scrolls up.
    fn scroll(&self, delta_lines: i32);

    /// Returns the viewport to the live bottom of the terminal.
    fn scroll_to_bottom(&self);

    /// Returns the latest immutable screen snapshot.
    fn snapshot(&self) -> Arc<Snapshot>;

    /// Returns up to `max_lines` logical bottom lines across scrollback
    /// history and visible screen rows, with trailing whitespace trimmed.
    fn tail_lines(&self, max_lines: usize) -> Vec<String>;

    /// Extracts text between two scrollback/screen positions (inclusive).
    fn text_between(&self, start: Position, end: Position) -> String;

    /// [`Self::text_between`] for the thread that draws: `done` gets the text
    /// before this returns, or later from another thread.
    fn copy_between(&self, start: Position, end: Position, done: CopyDone);

    /// Returns `(exit_status, program_status)` for this session.
    fn program_status(&self) -> (Option<ExitStatus>, Option<ProgramStatus>);

    /// Marks terminal `Done` / `Error` OSC 7501 results as seen by the user.
    fn acknowledge_status(&self);

    /// Whether the shell shows an empty prompt.
    fn prompt(&self) -> Prompt;

    /// Types `line` and one Enter when the prompt is empty
    /// ([`Terminal::type_at_prompt`]). An error says that it is not known
    /// whether the line was typed: it must not be sent again.
    fn type_at_prompt(&self, line: &str) -> io::Result<Prompt>;

    /// Returns the OS PID of the root shell/program, if known.
    fn pid(&self) -> Option<u32>;

    /// Requests termination of the session without blocking.
    fn terminate(&self);

    /// Waits until a terminated session has finished exiting. Returns at once
    /// for a remote transport, which does not own the child process.
    fn wait(&self);

    /// Monotonic counter incremented ONLY on [`Self::write_user`], never on
    /// [`Self::send_control_input`].
    fn user_input_seq(&self) -> u64;

    /// Searches scrollback and visible screen for `query` and hands the
    /// matches to `done`: before this returns, or later from another thread.
    fn search(&self, query: &str, done: SearchDone);

    /// Scrolls the viewport so `pos` is visible.
    fn scroll_to_match(&self, query: &str, found: SearchMatch) -> Option<SearchMatch>;

    /// Clears scrollback history. False when it was not cleared.
    fn clear_scrollback(&self) -> bool;

    /// [`Self::scroll_to_match`] for the thread that draws: `done` gets the
    /// answer before this returns, or later from another thread. It is
    /// dropped when the session closes first.
    fn follow_match(&self, query: &str, found: SearchMatch, done: FollowDone);

    /// [`Self::clear_scrollback`] in the same way.
    fn clear_later(&self, done: ClearDone);

    /// Writes each part after its pause, without waiting here. After a part
    /// that fails the rest is not written.
    fn write_later(&self, steps: Vec<(Duration, Vec<u8>)>) -> io::Result<()>;

    /// Waits until what was written is on its way, but not after `end`.
    fn flush(&self, end: Instant);

    /// Returns the unwrapped logical line containing `line`, if available.
    fn logical_line(&self, line: usize) -> Option<LogicalLine>;

    /// Says whether the window shows this session: only then is its screen
    /// kept current where that costs something.
    fn set_shown(&self, shown: bool);

    /// Makes [`Self::user_input_seq`] and [`Self::program_status`] those of
    /// this moment. It may wait, so the thread that draws does not call it.
    fn sync_state(&self) -> io::Result<()>;

    /// False while the screen is one from before the session was hidden, and
    /// changed since. A click must not act on it.
    fn is_current(&self) -> bool;
}

/// In-process [`SessionTransport`] backed directly by a local [`Terminal`].
pub struct InProcessTransport {
    terminal: Arc<Terminal>,
    user_input_seq: Arc<AtomicU64>,
}

impl InProcessTransport {
    pub fn new(terminal: Terminal) -> Self {
        Self::from_arc(Arc::new(terminal))
    }

    pub fn from_arc(terminal: Arc<Terminal>) -> Self {
        Self {
            terminal,
            user_input_seq: Arc::default(),
        }
    }

    pub fn terminal(&self) -> &Arc<Terminal> {
        &self.terminal
    }
}

impl InProcessTransport {
    /// Ends the program for a stop of all tabs, see
    /// [`Terminal::terminate_within`].
    pub(crate) fn terminate_within(&self, grace: std::time::Duration) {
        self.terminal.terminate_within(grace);
    }
}

impl SessionTransport for InProcessTransport {
    fn write_user(&self, bytes: &[u8]) -> io::Result<()> {
        self.terminal.write(bytes)?;
        if !bytes.is_empty() {
            self.user_input_seq.fetch_add(1, Ordering::AcqRel);
        }
        Ok(())
    }

    fn send_control_input(&self, text: &str, submit: bool) -> io::Result<()> {
        if text.is_empty() {
            if submit {
                self.terminal.write(b"\r")?;
            }
            return Ok(());
        }
        let bracketed = self.terminal.bracketed_paste_enabled();
        let bytes = input::paste(text, bracketed);
        self.terminal.write(&bytes)?;
        if submit {
            let weak = Arc::downgrade(&self.terminal);
            let _ = std::thread::Builder::new()
                .name("rusterm-control-submit".into())
                .spawn(move || {
                    std::thread::sleep(CONTROL_SUBMIT_DELAY);
                    if let Some(terminal) = weak.upgrade() {
                        let _ = terminal.write(b"\r");
                    }
                });
        }
        Ok(())
    }

    fn resize(&self, cols: u16, rows: u16, _cell_w: u16, _cell_h: u16) -> io::Result<()> {
        self.terminal.resize(cols, rows)
    }

    fn scroll(&self, delta_lines: i32) {
        self.terminal.scroll(delta_lines);
    }

    fn scroll_to_bottom(&self) {
        self.terminal.scroll_to_bottom();
    }

    fn snapshot(&self) -> Arc<Snapshot> {
        self.terminal.snapshot()
    }

    fn tail_lines(&self, max_lines: usize) -> Vec<String> {
        self.terminal.tail_lines(max_lines)
    }

    fn text_between(&self, start: Position, end: Position) -> String {
        self.terminal.text_between(start, end)
    }

    fn copy_between(&self, start: Position, end: Position, done: CopyDone) {
        done(self.terminal.text_between(start, end));
    }

    fn program_status(&self) -> (Option<ExitStatus>, Option<ProgramStatus>) {
        (self.terminal.exit_status(), self.terminal.program_status())
    }

    fn acknowledge_status(&self) {
        self.terminal.acknowledge_status();
    }

    fn prompt(&self) -> Prompt {
        self.terminal.prompt()
    }

    fn type_at_prompt(&self, line: &str) -> io::Result<Prompt> {
        let typed = self.terminal.type_at_prompt(line);
        if typed == Prompt::Ready {
            self.user_input_seq.fetch_add(1, Ordering::AcqRel);
        }
        Ok(typed)
    }

    fn pid(&self) -> Option<u32> {
        Some(self.terminal.pid())
    }

    fn terminate(&self) {
        self.terminal.terminate();
    }

    fn wait(&self) {
        self.terminal.wait();
    }

    fn user_input_seq(&self) -> u64 {
        self.user_input_seq.load(Ordering::Acquire)
    }

    fn search(&self, query: &str, done: SearchDone) {
        done(Some(self.terminal.search(query)));
    }

    fn scroll_to_match(&self, query: &str, found: SearchMatch) -> Option<SearchMatch> {
        self.terminal.scroll_to_match(query, found)
    }

    fn clear_scrollback(&self) -> bool {
        self.terminal.clear_scrollback();
        true
    }

    fn follow_match(&self, query: &str, found: SearchMatch, done: FollowDone) {
        done(self.scroll_to_match(query, found));
    }

    fn clear_later(&self, done: ClearDone) {
        done(self.clear_scrollback());
    }

    fn write_later(&self, steps: Vec<(Duration, Vec<u8>)>) -> io::Result<()> {
        let terminal = Arc::downgrade(&self.terminal);
        let typed = Arc::clone(&self.user_input_seq);
        std::thread::Builder::new()
            .name("rusterm-write-later".into())
            .spawn(move || {
                for (pause, bytes) in steps {
                    std::thread::sleep(pause);
                    let Some(terminal) = terminal.upgrade() else {
                        return;
                    };
                    if terminal.write(&bytes).is_err() {
                        return;
                    }
                    typed.fetch_add(u64::from(!bytes.is_empty()), Ordering::AcqRel);
                }
            })?;
        Ok(())
    }

    fn flush(&self, _end: Instant) {}

    fn logical_line(&self, line: usize) -> Option<LogicalLine> {
        self.terminal.logical_line(line)
    }

    fn set_shown(&self, _shown: bool) {}

    fn sync_state(&self) -> io::Result<()> {
        Ok(())
    }

    fn is_current(&self) -> bool {
        true
    }
}
