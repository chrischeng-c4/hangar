//! Passes on the wakes of a terminal, at most one in each frame time.
//!
//! Surface holds our wakes too (`wake_on_redraw`): at most one run before
//! each frame. While the display has no room for a frame they wait with the
//! redraw, 100 ms at most; after that, while the GPU is late and while the
//! window cannot draw, about 60 run in a second. That bounds the work of the
//! app, but not the events that a program which writes without a pause puts
//! into the event loop, so this limit stays. This limit does not hold the
//! first wake after a quiet time, so it does not delay the echo of a key.
//!
//! All [`Limiter`] instances share a single background timer thread
//! ([`SharedWaker`]) so opening hundreds of tabs uses one timer thread total
//! rather than three per tab.

use std::cmp::Ordering as CmpOrdering;
use std::collections::BinaryHeap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant};

/// The time between two wakes: about 60 in a second.
pub(crate) const INTERVAL: Duration = Duration::from_micros(16_667);

static TIMER_THREADS_SPAWNED: AtomicUsize = AtomicUsize::new(0);

/// Number of shared background timer threads spawned by this module.
#[cfg(test)]
pub(crate) fn timer_threads_spawned() -> usize {
    TIMER_THREADS_SPAWNED.load(Ordering::SeqCst)
}

#[derive(Default)]
struct State {
    /// When the last wake was sent.
    last: Option<Instant>,
    /// A wake waits for its time, and covers all requests until then.
    scheduled: bool,
}

struct Shared {
    state: Mutex<State>,
    send: Box<dyn Fn() + Send + Sync>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct Scheduled {
    at: Instant,
    seq: u64,
    target: Weak<Shared>,
}

impl PartialEq for Scheduled {
    fn eq(&self, other: &Self) -> bool {
        self.at == other.at && self.seq == other.seq
    }
}

impl Eq for Scheduled {}

impl PartialOrd for Scheduled {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

impl Ord for Scheduled {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        // Min-heap order: earliest `at`, then lowest `seq`, pops first.
        other
            .at
            .cmp(&self.at)
            .then_with(|| other.seq.cmp(&self.seq))
    }
}

#[derive(Default)]
struct QueueState {
    heap: BinaryHeap<Scheduled>,
    next_seq: u64,
}

struct SharedWaker {
    queue: Mutex<QueueState>,
    wake: Condvar,
}

impl SharedWaker {
    fn global() -> std::io::Result<Arc<Self>> {
        static WAKER: OnceLock<Arc<SharedWaker>> = OnceLock::new();
        static INIT: Mutex<()> = Mutex::new(());
        if let Some(waker) = WAKER.get() {
            return Ok(Arc::clone(waker));
        }
        let _guard = INIT.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(waker) = WAKER.get() {
            return Ok(Arc::clone(waker));
        }
        let waker = Arc::new(Self {
            queue: Mutex::new(QueueState::default()),
            wake: Condvar::new(),
        });
        let runner = Arc::clone(&waker);
        thread::Builder::new()
            .name("terminal wake".to_owned())
            .spawn(move || runner.run())?;
        TIMER_THREADS_SPAWNED.fetch_add(1, Ordering::SeqCst);
        let _ = WAKER.set(Arc::clone(&waker));
        Ok(waker)
    }

    fn schedule(&self, at: Instant, target: Weak<Shared>) {
        let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        let seq = queue.next_seq;
        queue.next_seq = queue.next_seq.wrapping_add(1);
        let earlier = queue.heap.peek().is_none_or(|top| at < top.at);
        queue.heap.push(Scheduled { at, seq, target });
        if earlier {
            self.wake.notify_one();
        }
    }

    fn run(&self) {
        let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            let Some(next_at) = queue.heap.peek().map(|entry| entry.at) else {
                queue = self
                    .wake
                    .wait(queue)
                    .unwrap_or_else(PoisonError::into_inner);
                continue;
            };
            let now = Instant::now();
            if next_at > now {
                let wait = next_at.saturating_duration_since(now);
                let (next_queue, _) = self
                    .wake
                    .wait_timeout(queue, wait)
                    .unwrap_or_else(PoisonError::into_inner);
                queue = next_queue;
                continue;
            }
            let Some(entry) = queue.heap.pop() else {
                continue;
            };
            // Never hold the scheduler lock while acquiring per-limiter state
            // or invoking user callbacks.
            drop(queue);
            if let Some(shared) = entry.target.upgrade() {
                let mut state = shared.state();
                state.scheduled = false;
                state.last = Some(Instant::now());
                drop(state);
                (shared.send)();
            }
            queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        }
    }
}

pub(crate) struct Limiter {
    interval: Duration,
    shared: Arc<Shared>,
    waker: Arc<SharedWaker>,
}

impl Limiter {
    pub fn new(
        interval: Duration,
        send: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        let waker = SharedWaker::global()?;
        let shared = Arc::new(Shared {
            state: Mutex::default(),
            send: Box::new(send),
        });
        Ok(Self {
            interval,
            shared,
            waker,
        })
    }

    /// Asks for a wake. It never blocks: a wake that has to wait is left to
    /// the shared timer thread. A wake is sent after each request, but requests
    /// that come close together share one.
    pub fn request(&self) {
        let now = Instant::now();
        let mut state = self.shared.state();
        if state.scheduled {
            return;
        }
        match state.last.map(|last| last + self.interval) {
            Some(at) if at > now => {
                state.scheduled = true;
                drop(state);
                self.waker.schedule(at, Arc::downgrade(&self.shared));
            }
            _ => {
                state.last = Some(now);
                drop(state);
                (self.shared.send)();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn counted(interval: Duration) -> (Limiter, Arc<AtomicUsize>) {
        let count = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&count);
        let limiter = Limiter::new(interval, move || {
            seen.fetch_add(1, Ordering::SeqCst);
        })
        .expect("a thread starts");
        (limiter, count)
    }

    fn reaches(count: &AtomicUsize, wanted: usize) -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
        while count.load(Ordering::SeqCst) < wanted {
            if Instant::now() > deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(1));
        }
        true
    }

    #[test]
    fn the_first_wake_is_not_held() {
        let (limiter, count) = counted(Duration::from_secs(60));
        limiter.request();
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_wake_that_comes_too_soon_is_sent_later() {
        let interval = Duration::from_millis(50);
        let (limiter, count) = counted(interval);
        let start = Instant::now();
        limiter.request();
        limiter.request();
        limiter.request();
        assert_eq!(count.load(Ordering::SeqCst), 1);
        assert!(reaches(&count, 2), "the last wake is not lost");
        assert!(start.elapsed() >= interval);
    }

    #[test]
    fn a_flood_of_output_wakes_at_the_rate_of_the_interval() {
        let interval = Duration::from_millis(20);
        let (limiter, count) = counted(interval);
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(400) {
            limiter.request();
        }
        let sent = count.load(Ordering::SeqCst);
        let most = (start.elapsed().as_millis() / interval.as_millis()) as usize + 2;
        assert!(sent >= 2 && sent <= most, "{sent} wakes, at most {most}");
    }

    #[test]
    fn many_limiters_share_one_timer_thread() {
        let mut limiters = Vec::new();
        let mut counts = Vec::new();
        for _ in 0..100 {
            let (limiter, count) = counted(Duration::from_millis(20));
            limiter.request();
            limiter.request();
            limiters.push(limiter);
            counts.push(count);
        }
        for count in &counts {
            assert!(reaches(count, 2), "each limiter receives its delayed wake");
        }
        assert_eq!(
            timer_threads_spawned(),
            1,
            "100 limiters must share a single background timer thread"
        );
    }

    #[test]
    fn dropped_limiter_does_not_fire_pending_wake() {
        let (limiter, count) = counted(Duration::from_millis(40));
        limiter.request();
        limiter.request();
        assert_eq!(count.load(Ordering::SeqCst), 1);
        drop(limiter);
        thread::sleep(Duration::from_millis(80));
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }
}
