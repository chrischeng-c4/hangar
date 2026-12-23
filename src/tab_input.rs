//! What changes a tab of `rustermd`: keys, pastes, sizes, scrolling. The
//! window puts it in a queue for each tab, and a worker sends one after the
//! other. See `docs/window-and-rustermd.md`.

use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::daemon::{DaemonRequest, DaemonResponse};
use crate::daemon_client::{DaemonClient, CLIENT_IO_TIMEOUT};
use crate::live::SessionId;
use crate::names::CLI;
use crate::terminal::{Prompt, SearchMatch, INPUT_LIMIT};
use crate::transport::{ClearDone, FollowDone, Hold, MakeSteps, Now, SentDone, Steps};

/// How long a worker stays without work, so that not every key starts one.
const LINGER: Duration = Duration::from_secs(2);
/// After this long the log says that input waits.
const WAITS_LONG: Duration = Duration::from_secs(5);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One change, in the order in which the window took it.
pub(crate) enum Change {
    /// Bytes of the user. Each stays a write of its own: a program tells a
    /// paste from an Enter by that.
    Write(Vec<u8>),
    Control {
        text: String,
        submit: bool,
    },
    Size(u16, u16, u16, u16),
    Scroll(i32),
    ToBottom,
    ToMatch {
        query: String,
        found: SearchMatch,
        done: FollowDone,
    },
    Clear(ClearDone),
    Acknowledge,
    AtPrompt(PromptLine),
    /// Typed as the tab is when it is this one's turn. `bytes` is about how
    /// many that will be.
    Checked {
        bytes: usize,
        make: MakeSteps,
        done: SentDone,
    },
    Hold(Hold),
}

/// A line that is typed only at an empty prompt, for a caller that waits.
pub(crate) struct PromptLine {
    line: String,
    reply: SyncSender<io::Result<Prompt>>,
    /// The caller went away before it was sent.
    dropped: Arc<AtomicBool>,
}

impl Change {
    fn bytes(&self) -> usize {
        match self {
            Self::Write(bytes) => bytes.len(),
            Self::Control { text, .. } => text.len(),
            Self::Checked { bytes, .. } => *bytes,
            _ => 0,
        }
    }

    /// Whether it changes the screen without output of the program, which is
    /// what `rustermd` tells.
    fn moves(&self) -> bool {
        !matches!(
            self,
            Self::Write(_) | Self::Control { .. } | Self::Acknowledge | Self::Hold(_)
        )
    }

    /// How many writes of the user `rustermd` counts for it.
    fn writes(&self) -> u64 {
        match self {
            Self::Write(bytes) => u64::from(!bytes.is_empty()),
            // Not known yet, and the tab may not count as untouched.
            Self::Checked { .. } => 1,
            _ => 0,
        }
    }

    /// Makes this change part of the one before it, where only the result of
    /// both counts.
    fn joins(&self, last: Option<&mut Self>) -> bool {
        match (last, self) {
            (Some(Self::Size(a, b, c, d)), &Self::Size(cols, rows, width, height)) => {
                (*a, *b, *c, *d) = (cols, rows, width, height);
                true
            }
            (Some(Self::Scroll(before)), &Self::Scroll(more))
                if before.signum() == more.signum() =>
            {
                *before = before.saturating_add(more);
                true
            }
            (Some(Self::Acknowledge), Self::Acknowledge)
            | (Some(Self::ToBottom), Self::ToBottom) => true,
            _ => false,
        }
    }
}

/// What the owner of a queue hears of it.
pub(crate) trait Heard: Send + Sync {
    /// Own writes were taken, before any is sent.
    fn starts(&self, writes: u64);
    /// A change is done or given up. `typed` for a prompt line that counts,
    /// `look` when the tab is another one now and `rustermd` does not say so.
    fn ends(&self, typed: bool, look: bool);
    /// Input will not be typed: about how many bytes, and why.
    fn lost(&self, bytes: usize, why: &str);
}

#[derive(Default)]
struct Waiting {
    changes: VecDeque<Change>,
    bytes: usize,
    running: bool,
    /// The worker has taken a change that is not done.
    busy: bool,
    closed: bool,
}

struct Shared {
    client: Arc<DaemonClient>,
    id: SessionId,
    waiting: Mutex<Waiting>,
    changed: Condvar,
    /// As `closed`, for a request that waits for its answer.
    stop: AtomicBool,
    heard: Arc<dyn Heard>,
}

pub(crate) struct Queue(Arc<Shared>);

impl Queue {
    pub(crate) fn new(client: &Arc<DaemonClient>, id: SessionId, heard: Arc<dyn Heard>) -> Self {
        Self(Arc::new(Shared {
            client: Arc::clone(client),
            id,
            waiting: Mutex::default(),
            changed: Condvar::new(),
            stop: AtomicBool::new(false),
            heard,
        }))
    }

    /// Takes a change and returns at once. The errors are those of a terminal
    /// that takes no input.
    pub(crate) fn put(&self, change: Change) -> io::Result<()> {
        let shared = &self.0;
        let mut waiting = lock(&shared.waiting);
        if waiting.closed {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        if waiting.bytes + change.bytes() > INPUT_LIMIT {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        if change.joins(waiting.changes.back_mut()) {
            return Ok(());
        }
        if !waiting.running {
            let worker = Arc::clone(shared);
            thread::Builder::new()
                .name("tab-input".into())
                .spawn(move || worker.run())?;
            waiting.running = true;
        }
        waiting.bytes += change.bytes();
        shared.heard.starts(change.writes());
        waiting.changes.push_back(change);
        drop(waiting);
        shared.changed.notify_all();
        Ok(())
    }

    /// Types `line` at an empty prompt, behind what waits already. Waits for
    /// the answer, so the thread that draws does not call it.
    pub(crate) fn type_at_prompt(&self, line: &str) -> io::Result<Prompt> {
        let (reply, answer) = sync_channel(1);
        let dropped = Arc::new(AtomicBool::new(false));
        self.put(Change::AtPrompt(PromptLine {
            line: line.to_owned(),
            reply,
            dropped: Arc::clone(&dropped),
        }))?;
        answer.recv_timeout(CLIENT_IO_TIMEOUT).unwrap_or_else(|_| {
            dropped.store(true, Ordering::Release);
            Err(io::ErrorKind::TimedOut.into())
        })
    }

    /// Drops the input that is not sent yet.
    pub(crate) fn drop_input(&self) {}

    /// Drops what waits, and ends the tab in `rustermd`.
    pub(crate) fn close(&self) {
        let shared = &self.0;
        let mut waiting = lock(&shared.waiting);
        if waiting.closed {
            return;
        }
        waiting.closed = true;
        shared.stop.store(true, Ordering::Release);
        let dropped = shared.drop_all(&mut waiting);
        let start = !waiting.running;
        waiting.running = true;
        drop(waiting);
        drop(dropped);
        if start {
            let worker = Arc::clone(shared);
            // Without a thread the tab stays in rustermd, as with one gone.
            let _ = thread::Builder::new()
                .name("tab-input".into())
                .spawn(move || worker.run());
        }
        shared.changed.notify_all();
    }

    /// Waits until everything is sent, but not after `end`.
    pub(crate) fn flush(&self, end: Instant) {
        let mut waiting = lock(&self.0.waiting);
        while waiting.busy || !waiting.changes.is_empty() {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            waiting = self
                .0
                .changed
                .wait_timeout(waiting, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

impl Drop for Queue {
    /// The worker sends the rest and ends.
    fn drop(&mut self) {
        lock(&self.0.waiting).closed = true;
        self.0.changed.notify_all();
    }
}

impl Shared {
    fn drop_all(&self, waiting: &mut Waiting) -> VecDeque<Change> {
        waiting.bytes = 0;
        let dropped = std::mem::take(&mut waiting.changes);
        for _ in &dropped {
            self.heard.ends(false, true);
        }
        dropped
    }

    fn run(&self) {
        // The writes that rustermd has counted, as far as it is known.
        let mut counted = None;
        loop {
            let change = {
                let mut waiting = lock(&self.waiting);
                waiting.busy = false;
                self.changed.notify_all();
                loop {
                    if let Some(change) = waiting.changes.pop_front() {
                        waiting.busy = true;
                        break change;
                    }
                    if waiting.closed {
                        drop(waiting);
                        if self.stop.load(Ordering::Acquire) {
                            let _ = self.client.close_session(self.id);
                        }
                        return;
                    }
                    let (now, wait) = self
                        .changed
                        .wait_timeout(waiting, LINGER)
                        .unwrap_or_else(PoisonError::into_inner);
                    waiting = now;
                    if wait.timed_out() && waiting.changes.is_empty() && !waiting.closed {
                        waiting.running = false;
                        return;
                    }
                }
            };
            let bytes = change.bytes();
            let moves = change.moves();
            let (sent, typed) = self.carry_out(change, &mut counted);
            let dropped = {
                let mut waiting = lock(&self.waiting);
                waiting.bytes = waiting.bytes.saturating_sub(bytes);
                // What was typed for a rustermd that is gone is not kept for
                // another one.
                let gone = sent
                    .as_ref()
                    .is_err_and(crate::window_transport::daemon_gone);
                gone.then(|| self.drop_all(&mut waiting))
            };
            drop(dropped);
            self.heard.ends(typed, moves || sent.is_err());
        }
    }

    fn carry_out(&self, change: Change, counted: &mut Option<u64>) -> (io::Result<()>, bool) {
        let id = self.id;
        let sent = match change {
            Change::Write(bytes) => self.write(&bytes, counted),
            Change::Checked { make, done, .. } => {
                let typed = self.write_checked(make, counted);
                done(matches!(typed, Ok(true)));
                typed.map(|_| ())
            }
            Change::Hold(until) => {
                until(&|| self.stop.load(Ordering::Acquire));
                Ok(())
            }
            Change::Control { text, submit } => {
                // It is not among the writes of the user.
                self.ask(&DaemonRequest::SendControlInput { id, text, submit })
            }
            Change::Size(cols, rows, cell_w, cell_h) => {
                let size = DaemonRequest::Resize {
                    id,
                    cols,
                    rows,
                    cell_w,
                    cell_h,
                };
                let sent = self.ask_again(&size);
                if let Err(error) = &sent {
                    eprintln!("{CLI}: cannot resize the terminal: {error}");
                }
                sent
            }
            Change::Scroll(delta_lines) => self.ask(&DaemonRequest::Scroll { id, delta_lines }),
            Change::ToBottom => self.ask_again(&DaemonRequest::ScrollToBottom { id }),
            Change::Acknowledge => self.ask_again(&DaemonRequest::AcknowledgeStatus { id }),
            Change::ToMatch { query, found, done } => {
                let now = self.client.scroll_to_match(id, &query, found);
                let sent = now.as_ref().map(|_| ()).map_err(|e| e.kind().into());
                done(now.ok().flatten());
                sent
            }
            Change::Clear(done) => {
                let cleared = self.client.clear_scrollback(id);
                let sent = cleared.as_ref().map(|_| ()).map_err(|e| e.kind().into());
                done(cleared.unwrap_or(false));
                sent
            }
            Change::AtPrompt(asked) => {
                if asked.dropped.load(Ordering::Acquire) {
                    return (Ok(()), false);
                }
                let typed = self.client.type_at_prompt(id, &asked.line);
                // An answer that was lost may mean that it was typed.
                let refused = matches!(typed, Ok(prompt) if prompt != Prompt::Ready);
                *counted = None;
                let _ = asked.reply.send(typed);
                return (Ok(()), !refused);
            }
        };
        (sent, false)
    }

    fn write_all(&self, steps: Steps, counted: &mut Option<u64>) -> io::Result<()> {
        steps.into_iter().try_for_each(|(pause, bytes)| {
            self.pause(pause)?;
            self.write(&bytes, counted)
        })
    }

    /// Looks at the tab, and types what `make` says of it at once. The count
    /// of the writes is asked last, so little can come in between.
    fn write_checked(&self, make: MakeSteps, counted: &mut Option<u64>) -> io::Result<bool> {
        let odd = || io::Error::from(io::ErrorKind::InvalidData);
        let id = self.id;
        let DaemonResponse::Snapshot { snapshot } = self.answer(&DaemonRequest::Snapshot { id })?
        else {
            return Err(odd());
        };
        let DaemonResponse::ProgramStatus(state) =
            self.answer(&DaemonRequest::ProgramStatus { id })?
        else {
            return Err(odd());
        };
        *counted = Some(state.user_input_seq);
        let scrolled = snapshot.scroll_offset > 0;
        let steps = make(&Now {
            screen: Arc::new(snapshot),
            exit: state.exit,
            status: state.status,
            typed: state.user_input_seq,
        });
        if steps.is_empty() {
            return Ok(false);
        }
        self.write_all(steps, counted)?;
        if scrolled {
            let _ = self.ask_again(&DaemonRequest::ScrollToBottom { id });
        }
        Ok(true)
    }

    /// Sleeps, but not in a tab that closes.
    fn pause(&self, pause: Duration) -> io::Result<()> {
        let end = Instant::now() + pause;
        let mut waiting = lock(&self.waiting);
        loop {
            if self.stop.load(Ordering::Acquire) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            waiting = self
                .changed
                .wait_timeout(waiting, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Asks once, however long the answer takes.
    fn ask(&self, request: &DaemonRequest) -> io::Result<()> {
        self.answer(request).map(|_| ())
    }

    fn answer(&self, request: &DaemonRequest) -> io::Result<DaemonResponse> {
        let start = Instant::now();
        let mut said = false;
        self.client.ask_patiently(request, &mut || {
            if !said && start.elapsed() > WAITS_LONG {
                said = true;
                eprintln!(
                    "{CLI}: input of the tab {} waits for {}",
                    self.id,
                    crate::names::daemon!()
                );
            }
            self.stop.load(Ordering::Acquire)
        })
    }

    /// [`Self::ask`] for a request that does no harm twice.
    fn ask_again(&self, request: &DaemonRequest) -> io::Result<()> {
        match self.ask(request) {
            Err(error) if crate::window_transport::daemon_gone(&error) => self.ask(request),
            sent => sent,
        }
    }

    /// Sends one write of the user, once.
    fn write(&self, bytes: &[u8], counted: &mut Option<u64>) -> io::Result<()> {
        let request = DaemonClient::write_request(self.id, bytes);
        let count = || {
            self.client
                .program_status(self.id)
                .map(|s| s.user_input_seq)
        };
        if counted.is_none() {
            *counted = count().ok();
        }
        let mut sent = self.ask(&request);
        if let (Err(error), Some(before)) = (&sent, *counted) {
            // The connection broke. It has ended at the other side too, so
            // what rustermd got of it is carried out by now.
            if crate::window_transport::daemon_gone(error) {
                match count() {
                    Ok(now) if now == before => sent = self.ask(&request),
                    Ok(now) if now == before + 1 => sent = Ok(()),
                    // Another client typed too: nobody knows, and a key that
                    // is missing is better than a command that runs twice.
                    Ok(_) => sent = Err(io::ErrorKind::Other.into()),
                    Err(_) => {}
                }
            }
        }
        *counted = match (&sent, *counted) {
            (Ok(()), Some(before)) => Some(before + u64::from(!bytes.is_empty())),
            _ => None,
        };
        sent
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{channel, Sender};

    use super::*;
    use crate::daemon::{DaemonServer, SpawnSessionRequest};
    use crate::terminal::SpawnOptions;

    #[derive(Default)]
    struct Told(Mutex<Vec<usize>>);

    impl Heard for Told {
        fn starts(&self, _writes: u64) {}
        fn ends(&self, _typed: bool, _look: bool) {}
        fn lost(&self, bytes: usize, _why: &str) {
            lock(&self.0).push(bytes);
        }
    }

    /// A queue whose worker waits until the sender is used or gone.
    fn held(
        name: &str,
    ) -> (
        DaemonServer,
        Arc<DaemonClient>,
        Arc<Told>,
        Queue,
        Sender<()>,
    ) {
        let path =
            std::path::PathBuf::from(format!("/tmp/rt-in-{}-{name}.sock", std::process::id()));
        let server = DaemonServer::start(&path).unwrap();
        let client = Arc::new(DaemonClient::connect(&path).unwrap());
        let options = SpawnOptions::new("/bin/cat", "/");
        let request = SpawnSessionRequest::from_options("w".into(), options, false);
        let id = client.spawn_session(request).unwrap().id;
        let told = Arc::<Told>::default();
        let queue = Queue::new(&client, id, Arc::clone(&told) as Arc<dyn Heard>);
        let (go, wait) = channel::<()>();
        let hold: Hold = Box::new(move |stop| {
            while !stop()
                && wait.recv_timeout(Duration::from_millis(5))
                    == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            {}
        });
        queue.put(Change::Hold(hold)).unwrap();
        (server, client, told, queue, go)
    }

    fn end() -> Instant {
        Instant::now() + Duration::from_secs(20)
    }

    #[test]
    fn input_that_fails_is_told_once_with_its_size() {
        let (server, _client, told, queue, go) = held("fails");
        for bytes in [b"abc".as_slice(), b"de"] {
            queue.put(Change::Write(bytes.to_vec())).unwrap();
        }
        server.shutdown();
        drop(go);
        queue.flush(end());
        assert_eq!(*lock(&told.0), [5]);
    }

    #[test]
    fn dropped_input_is_told_and_later_input_goes_on() {
        let (server, client, told, queue, _go) = held("drops");
        queue.put(Change::Write(b"abc".to_vec())).unwrap();
        queue.put(Change::Size(90, 30, 8, 16)).unwrap();
        queue.drop_input();
        assert_eq!(*lock(&told.0), [3]);
        queue.put(Change::Write(b"later".to_vec())).unwrap();
        queue.flush(end());
        let size = client.snapshot(0).unwrap().size;
        assert_eq!(size.columns, 90, "only input is dropped");
        assert_eq!(client.program_status(0).unwrap().user_input_seq, 1);
        server.shutdown();
    }
}
