//! What the window knows of the tabs of `rustermd`, and the threads that keep
//! it current. The thread that draws reads it and never waits. See
//! `docs/window-and-rustermd.md`.

use std::collections::BTreeMap;
use std::io;
use std::ops::Bound::{Excluded, Unbounded};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::daemon::{ProgramStatusReply, SessionInfo};
use crate::daemon_client::{line_in, DaemonClient, DaemonSessionTransport};
use crate::live::SessionId;
use crate::tab_input::{self, Change};
use crate::terminal::{
    ExitStatus, LogicalLine, Position, ProgramStatus, Prompt, SearchMatch, Snapshot,
};
use crate::transport::{ClearDone, CopyDone, FollowDone, SearchDone, SessionTransport};

/// Two, so that the tab the user goes to is read while the answer for the one
/// before is late.
const SCREEN_READERS: usize = 2;
/// The pause before a question that failed is asked again.
const AGAIN: Duration = Duration::from_millis(250);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether an error means that `rustermd` is gone, and not one answer of it.
pub(crate) fn daemon_gone(error: &io::Error) -> bool {
    use io::ErrorKind::{
        BrokenPipe, ConnectionAborted, ConnectionRefused, ConnectionReset, NotConnected, NotFound,
        UnexpectedEof,
    };
    matches!(
        error.kind(),
        BrokenPipe
            | ConnectionAborted
            | ConnectionRefused
            | ConnectionReset
            | NotConnected
            | NotFound
            | UnexpectedEof
    )
}

fn timed_out(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

/// The state of a tab as last read.
struct State {
    exit: Option<ExitStatus>,
    status: Option<ProgramStatus>,
    pid: Option<u32>,
    /// The number of the question that this answers. Two readers can ask for
    /// one tab, and an older answer must not replace a newer one.
    asked: u64,
}

/// The writes of the user, as `rustermd` counts them. Own ones count before
/// they are sent.
#[derive(Default)]
struct Typed {
    count: u64,
    /// Own writes without an answer.
    open: usize,
    /// Changes with each start and end of an own write.
    turn: u64,
}

/// What the window knows of one tab.
struct Mirror {
    screen: Mutex<Arc<Snapshot>>,
    state: Mutex<State>,
    folder: Arc<Mutex<PathBuf>>,
    branch: Arc<Mutex<Option<String>>>,
    /// The screen is from before the tab was hidden, and it changed since.
    old: AtomicBool,
    typed: Mutex<Typed>,
}

impl Mirror {
    fn input_starts(&self, writes: u64) {
        let mut typed = lock(&self.typed);
        typed.count += writes;
        typed.open += 1;
        typed.turn += 1;
    }

    /// `counts` for a write that is known to count only now.
    fn input_ends(&self, counts: bool) {
        let mut typed = lock(&self.typed);
        typed.count += u64::from(counts);
        typed.open -= 1;
        typed.turn += 1;
    }

    /// The turn of the writes, for [`Self::take_state`]. `None` during one.
    fn quiet_turn(&self) -> Option<u64> {
        let typed = lock(&self.typed);
        (typed.open == 0).then_some(typed.turn)
    }

    /// `turn` is from before the question.
    fn take_state(&self, asked: u64, turn: Option<u64>, reply: ProgramStatusReply) {
        let mut state = lock(&self.state);
        if asked < state.asked {
            return;
        }
        {
            // With no own write in between, the answer is the truth, also when
            // it is lower: an own write may never have arrived.
            let mut typed = lock(&self.typed);
            typed.count = if turn == Some(typed.turn) {
                reply.user_input_seq
            } else {
                typed.count.max(reply.user_input_seq)
            };
        }
        *lock(&self.folder) = reply.folder;
        *lock(&self.branch) = reply.branch;
        *state = State {
            exit: reply.exit,
            status: reply.status,
            pid: reply.pid.or(state.pid),
            asked,
        };
    }

    fn take_screen(&self, fresh: Snapshot) {
        let mut screen = lock(&self.screen);
        if **screen != fresh {
            *screen = Arc::new(fresh);
        }
    }
}

/// A tab that the readers look after.
struct Entry {
    mirror: Arc<Mirror>,
    shown: bool,
    /// It changed since the last question for its state, or for its screen.
    state_due: bool,
    screen_due: bool,
    /// A question for its state alone, or for its screen, is on its way.
    state_asked: bool,
    screen_asked: bool,
}

#[derive(Default)]
struct Work {
    tabs: BTreeMap<SessionId, Entry>,
    /// The last tab that the state reader took, so that each gets its turn.
    last: SessionId,
    stop: bool,
}

impl Work {
    /// The next tab to read, with the mark taken off.
    fn take(&mut self, screens: bool) -> Option<(SessionId, Arc<Mirror>)> {
        if screens {
            let (&id, tab) = self
                .tabs
                .iter_mut()
                .find(|(_, tab)| tab.shown && tab.screen_due && !tab.screen_asked)?;
            (tab.screen_due, tab.state_due, tab.screen_asked) = (false, false, true);
            return Some((id, Arc::clone(&tab.mirror)));
        }
        let due = |tab: &Entry| !tab.shown && tab.state_due && !tab.state_asked;
        let id = self
            .tabs
            .range((Excluded(self.last), Unbounded))
            .chain(self.tabs.range(..=self.last))
            .find_map(|(&id, tab)| due(tab).then_some(id))?;
        self.last = id;
        let tab = self.tabs.get_mut(&id)?;
        (tab.state_due, tab.state_asked) = (false, true);
        Some((id, Arc::clone(&tab.mirror)))
    }
}

struct Shared {
    work: Mutex<Work>,
    changed: Condvar,
    asked: AtomicU64,
    /// The last question failed because `rustermd` is gone.
    lost: AtomicBool,
    /// It said that it ends, or its messages ended. It does not come back.
    ended: AtomicBool,
}

impl Shared {
    fn mark(&self, id: SessionId) -> bool {
        let mut work = lock(&self.work);
        let Some(tab) = work.tabs.get_mut(&id) else {
            return false;
        };
        (tab.state_due, tab.screen_due) = (true, true);
        drop(work);
        self.changed.notify_all();
        true
    }
}

/// Has the tab counted and read as its queue goes on.
struct Input {
    id: SessionId,
    mirror: Arc<Mirror>,
    readers: Arc<Shared>,
}

impl tab_input::Heard for Input {
    fn starts(&self, writes: u64) {
        self.mirror.input_starts(writes);
    }

    fn ends(&self, typed: bool) {
        self.mirror.input_ends(typed);
        // rustermd sends no wake for what the window itself changes.
        self.readers.mark(self.id);
    }
}

/// Dropped with the thread that hears the messages of `rustermd`.
pub(crate) struct Heard(Arc<Shared>);

impl Heard {
    pub(crate) fn end(&self) {
        self.0.ended.store(true, Ordering::Release);
    }
}

impl Drop for Heard {
    fn drop(&mut self) {
        self.end();
    }
}

/// The threads that read the tabs of one window. They end with it, and are not
/// waited for: a question may be on its way.
pub(crate) struct Readers {
    shared: Arc<Shared>,
}

impl Drop for Readers {
    fn drop(&mut self) {
        lock(&self.shared.work).stop = true;
        self.shared.changed.notify_all();
    }
}

impl Readers {
    /// `wake` is called with the tab after each look at it.
    pub(crate) fn start(
        client: &Arc<DaemonClient>,
        wake: impl Fn(SessionId) + Send + Sync + 'static,
    ) -> io::Result<Arc<Self>> {
        let readers = Arc::new(Self {
            shared: Arc::new(Shared {
                work: Mutex::default(),
                changed: Condvar::new(),
                asked: AtomicU64::new(0),
                lost: AtomicBool::new(false),
                ended: AtomicBool::new(false),
            }),
        });
        let wake: Arc<dyn Fn(SessionId) + Send + Sync> = Arc::new(wake);
        for number in 0..=SCREEN_READERS {
            let screens = number > 0;
            let (shared, client) = (Arc::clone(&readers.shared), Arc::clone(client));
            let wake = Arc::clone(&wake);
            thread::Builder::new()
                .name(if screens { "tab-screens" } else { "tab-states" }.into())
                .spawn(move || read(&shared, &client, screens, &*wake))?;
        }
        Ok(readers)
    }

    /// The tab changed. `false` for a tab that is not one of these.
    pub(crate) fn mark(&self, id: SessionId) -> bool {
        self.shared.mark(id)
    }

    pub(crate) fn lost(&self) -> bool {
        self.shared.ended.load(Ordering::Acquire) || self.shared.lost.load(Ordering::Acquire)
    }

    pub(crate) fn heard(&self) -> Heard {
        Heard(Arc::clone(&self.shared))
    }

    fn show(&self, id: SessionId, shown: bool) {
        let mut work = lock(&self.shared.work);
        if let Some(tab) = work.tabs.get_mut(&id) {
            // What a hidden tab printed is still marked. The rest is current.
            if shown && !tab.shown && (tab.screen_due || tab.screen_asked) {
                tab.mirror.old.store(true, Ordering::Release);
            }
            tab.shown = shown;
        }
        drop(work);
        self.shared.changed.notify_all();
    }
}

fn read(shared: &Shared, client: &DaemonClient, screens: bool, wake: &dyn Fn(SessionId)) {
    loop {
        let (id, mirror) = {
            let mut work = lock(&shared.work);
            loop {
                if work.stop {
                    return;
                }
                if let Some(next) = work.take(screens) {
                    break next;
                }
                work = shared
                    .changed
                    .wait(work)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        let asked = shared.asked.fetch_add(1, Ordering::AcqRel) + 1;
        let turn = mirror.quiet_turn();
        let answer = client.program_status(id).and_then(|reply| {
            mirror.take_state(asked, turn, reply);
            if screens {
                mirror.take_screen(client.snapshot(id)?);
                mirror.old.store(false, Ordering::Release);
            }
            Ok(())
        });
        shared
            .lost
            .store(answer.as_ref().is_err_and(daemon_gone), Ordering::Release);
        // The last change is never skipped, however late the answer is.
        let again = answer.as_ref().is_err_and(timed_out);
        if again {
            thread::sleep(AGAIN);
        }
        let mut work = lock(&shared.work);
        if work.stop {
            return;
        }
        // Not there: the tab was closed in the meantime.
        if let Some(tab) = work.tabs.get_mut(&id) {
            if screens {
                tab.screen_asked = false;
            } else {
                tab.state_asked = false;
            }
            tab.state_due |= again;
            tab.screen_due |= again && screens;
        }
        drop(work);
        // Another reader may take what this one could not.
        shared.changed.notify_all();
        wake(id);
    }
}

/// A tab of `rustermd` in the window. What is read comes from the mirror.
pub(crate) struct WindowTransport {
    id: SessionId,
    client: Arc<DaemonClient>,
    direct: Arc<DaemonSessionTransport>,
    mirror: Arc<Mirror>,
    readers: Arc<Readers>,
    input: tab_input::Queue,
}

impl WindowTransport {
    /// The tab that `info` describes. Its screen arrives when it is shown.
    pub(crate) fn attach(
        client: &Arc<DaemonClient>,
        readers: &Arc<Readers>,
        info: &SessionInfo,
        folder: Arc<Mutex<PathBuf>>,
        branch: Arc<Mutex<Option<String>>>,
    ) -> Self {
        let direct = DaemonSessionTransport::unread(Arc::clone(client), info.id, info.pid);
        let mirror = Arc::new(Mirror {
            screen: Mutex::new(direct.last_screen()),
            state: Mutex::new(State {
                exit: info.exit,
                status: info.status.clone(),
                pid: info.pid,
                asked: 0,
            }),
            folder,
            branch,
            old: AtomicBool::new(false),
            typed: Mutex::new(Typed {
                count: info.user_input_seq,
                ..Typed::default()
            }),
        });
        lock(&readers.shared.work).tabs.insert(
            info.id,
            Entry {
                mirror: Arc::clone(&mirror),
                shown: false,
                state_due: true,
                screen_due: true,
                state_asked: false,
                screen_asked: false,
            },
        );
        readers.shared.changed.notify_all();
        let input = Input {
            id: info.id,
            mirror: Arc::clone(&mirror),
            readers: Arc::clone(&readers.shared),
        };
        Self {
            input: tab_input::Queue::new(client, info.id, Arc::new(input)),
            id: info.id,
            client: Arc::clone(client),
            direct: Arc::new(direct),
            mirror,
            readers: Arc::clone(readers),
        }
    }

    /// Whether the program can take input, as far as the window knows.
    fn takes_input(&self) -> io::Result<()> {
        if lock(&self.mirror.state).exit.is_some() {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        if self.readers.lost() {
            // Asked again, in case it answers now.
            self.readers.mark(self.id);
            return Err(io::ErrorKind::NotConnected.into());
        }
        Ok(())
    }

    /// Without a queue there is nobody left to tell.
    fn put(&self, change: Change) {
        let _ = self.input.put(change);
    }
}

impl Drop for WindowTransport {
    fn drop(&mut self) {
        let mut work = lock(&self.readers.shared.work);
        // The same tab can have been attached again.
        let same = |tab: &Entry| Arc::ptr_eq(&tab.mirror, &self.mirror);
        if work.tabs.get(&self.id).is_some_and(same) {
            work.tabs.remove(&self.id);
        }
    }
}

impl SessionTransport for WindowTransport {
    fn write_user(&self, bytes: &[u8]) -> io::Result<()> {
        self.takes_input()?;
        self.input.put(Change::Write(bytes.to_vec()))
    }

    fn write_later(&self, steps: Vec<(Duration, Vec<u8>)>) -> io::Result<()> {
        self.takes_input()?;
        self.input.put(Change::Steps(steps))
    }

    fn send_control_input(&self, text: &str, submit: bool) -> io::Result<()> {
        self.takes_input()?;
        self.input.put(Change::Control {
            text: text.to_owned(),
            submit,
        })
    }

    fn resize(&self, cols: u16, rows: u16, cell_w: u16, cell_h: u16) -> io::Result<()> {
        self.input.put(Change::Size(cols, rows, cell_w, cell_h))
    }

    fn scroll(&self, delta_lines: i32) {
        self.put(Change::Scroll(delta_lines));
    }

    fn scroll_to_bottom(&self) {
        self.put(Change::ToBottom);
    }

    fn snapshot(&self) -> Arc<Snapshot> {
        Arc::clone(&lock(&self.mirror.screen))
    }

    /// Asks `rustermd` and waits.
    fn tail_lines(&self, max_lines: usize) -> Vec<String> {
        self.direct.tail_lines(max_lines)
    }

    /// Asks `rustermd` and waits.
    fn text_between(&self, start: Position, end: Position) -> String {
        self.direct.text_between(start, end)
    }

    fn copy_between(&self, start: Position, end: Position, done: CopyDone) {
        let direct = Arc::clone(&self.direct);
        // Without a thread `done` is dropped, which its owner sees.
        let _ = thread::Builder::new()
            .name("tab-copy".into())
            .spawn(move || done(direct.text_between(start, end)));
    }

    fn program_status(&self) -> (Option<ExitStatus>, Option<ProgramStatus>) {
        let state = lock(&self.mirror.state);
        (state.exit, state.status.clone())
    }

    fn acknowledge_status(&self) {
        self.put(Change::Acknowledge);
    }

    /// Asks `rustermd` and waits.
    fn prompt(&self) -> Prompt {
        self.direct.prompt()
    }

    /// Asks `rustermd` and waits.
    fn type_at_prompt(&self, line: &str) -> io::Result<Prompt> {
        self.input.type_at_prompt(line)
    }

    fn pid(&self) -> Option<u32> {
        lock(&self.mirror.state).pid
    }

    fn terminate(&self) {
        self.input.close();
    }

    fn wait(&self) {
        // The daemon owns the program and ends it.
    }

    fn user_input_seq(&self) -> u64 {
        lock(&self.mirror.typed).count
    }

    fn search(&self, query: &str, done: SearchDone) {
        self.direct.search(query, done);
    }

    /// Asks `rustermd` and waits.
    fn scroll_to_match(&self, query: &str, found: SearchMatch) -> Option<SearchMatch> {
        let now = self.direct.scroll_to_match(query, found);
        self.readers.mark(self.id);
        now
    }

    /// Asks `rustermd` and waits.
    fn clear_scrollback(&self) -> bool {
        let cleared = self.direct.clear_scrollback();
        self.readers.mark(self.id);
        cleared
    }

    fn follow_match(&self, query: &str, found: SearchMatch, done: FollowDone) {
        let query = query.to_owned();
        self.put(Change::ToMatch { query, found, done });
    }

    fn clear_later(&self, done: ClearDone) {
        self.put(Change::Clear(done));
    }

    fn flush(&self, end: Instant) {
        self.input.flush(end);
    }

    fn logical_line(&self, line: usize) -> Option<LogicalLine> {
        line_in(&self.snapshot(), line)
    }

    fn set_shown(&self, shown: bool) {
        self.readers.show(self.id, shown);
    }

    fn sync_state(&self) -> io::Result<()> {
        let asked = self.readers.shared.asked.fetch_add(1, Ordering::AcqRel) + 1;
        let turn = self.mirror.quiet_turn();
        let reply = self.client.program_status(self.id)?;
        self.mirror.take_state(asked, turn, reply);
        Ok(())
    }

    fn is_current(&self) -> bool {
        !self.mirror.old.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::{DaemonServer, SpawnSessionRequest};
    use crate::terminal::SpawnOptions;

    fn until(what: &str, done: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !done() {
            assert!(Instant::now() < end, "timeout: {what}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn attached(
        name: &str,
    ) -> (
        DaemonServer,
        Arc<DaemonClient>,
        Arc<Readers>,
        WindowTransport,
    ) {
        let path = PathBuf::from(format!("/tmp/rt-wt-{}-{name}.sock", std::process::id()));
        let server = DaemonServer::start(&path).unwrap();
        let client = Arc::new(DaemonClient::connect(&path).unwrap());
        let options = SpawnOptions::new("/bin/cat", "/");
        let request = SpawnSessionRequest::from_options("w".into(), options, false);
        let info = client.spawn_session(request).unwrap();
        let readers = Readers::start(&client, |_| {}).unwrap();
        let tab = WindowTransport::attach(&client, &readers, &info, Arc::default(), Arc::default());
        (server, client, readers, tab)
    }

    /// The Claude id check types only when this number did not change.
    #[test]
    fn the_input_count_has_own_keys_at_once_and_those_of_others_later() {
        let (server, client, readers, tab) = attached("count");
        let start = tab.user_input_seq();
        tab.write_user(b"a").unwrap();
        assert_eq!(tab.user_input_seq(), start + 1);
        readers.mark(tab.id);
        until("a read", || lock(&tab.mirror.state).asked > 1);
        assert_eq!(tab.user_input_seq(), start + 1, "counted twice");
        client.write_user(tab.id, b"b").unwrap();
        readers.mark(tab.id);
        until("the key of another", || tab.user_input_seq() == start + 2);
        server.shutdown();
    }

    /// No reader hears of the key of the other client here.
    #[test]
    fn the_guard_before_a_resume_sees_a_key_that_no_read_has_seen() {
        let (server, client, _readers, tab) = attached("guard");
        until("the first read", || lock(&tab.mirror.state).asked > 0);
        let seq = tab.user_input_seq();
        assert!(crate::resume_once::untouched(&tab, seq));
        client.write_user(tab.id, b"b").unwrap();
        assert_eq!(tab.user_input_seq(), seq, "read already");
        assert!(!crate::resume_once::untouched(&tab, seq));
        server.shutdown();
    }

    #[test]
    fn the_guard_before_a_resume_refuses_without_an_answer() {
        let (server, _client, _readers, tab) = attached("no-answer");
        let seq = tab.user_input_seq();
        server.shutdown();
        assert!(!crate::resume_once::untouched(&tab, seq));
    }

    /// No tab changes here, so no reader asks and finds out.
    #[test]
    fn the_end_of_rustermd_is_known_without_a_question() {
        let (server, client, readers, tab) = attached("end");
        until("the first read", || lock(&tab.mirror.state).asked > 0);
        let heard = readers.heard();
        let subscription = client.subscribe(move |_| {
            let _ = &heard;
        });
        assert!(!readers.lost());
        server.shutdown();
        until("the end", || readers.lost());
        drop(subscription);
    }

    #[test]
    fn a_write_that_failed_does_not_hide_a_later_one_of_another() {
        let (server, client, readers, tab) = attached("failed");
        let start = tab.user_input_seq();
        // As a write that never arrived.
        tab.mirror.input_starts(1);
        tab.mirror.input_ends(false);
        assert_eq!(tab.user_input_seq(), start + 1);
        readers.mark(tab.id);
        until("the true number", || tab.user_input_seq() == start);
        client.write_user(tab.id, b"b").unwrap();
        readers.mark(tab.id);
        until("the key of another", || tab.user_input_seq() == start + 1);
        server.shutdown();
    }
}
