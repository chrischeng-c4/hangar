//! Passes on the wakes of a terminal, at most one in each frame time.
//!
//! Surface holds our wakes too (`wake_on_redraw`): at most one run before
//! each frame, or about 60 in a second while the window cannot draw. That
//! bounds the work of the app, but not the events that a program which
//! writes without a pause puts into the event loop, so this limit stays.
//! The first wake after a quiet time goes on at once: the echo of a key is
//! not held.

use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// The time between two wakes: about 60 in a second.
pub(crate) const INTERVAL: Duration = Duration::from_micros(16_667);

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

pub(crate) struct Limiter {
    interval: Duration,
    shared: Arc<Shared>,
    /// The thread that sends the wakes that have to wait.
    later: Sender<Instant>,
}

impl Limiter {
    pub fn new(
        interval: Duration,
        send: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::default(),
            send: Box::new(send),
        });
        let (later, due) = mpsc::channel::<Instant>();
        let held = Arc::clone(&shared);
        // It ends when the limiter is dropped.
        thread::Builder::new()
            .name("terminal wake".to_owned())
            .spawn(move || {
                for at in due {
                    thread::sleep(at.saturating_duration_since(Instant::now()));
                    let mut state = held.state();
                    state.scheduled = false;
                    state.last = Some(Instant::now());
                    drop(state);
                    (held.send)();
                }
            })?;
        Ok(Self {
            interval,
            shared,
            later,
        })
    }

    /// Asks for a wake. It never blocks: a wake that has to wait is left to
    /// another thread. A wake is sent after each request, but requests that
    /// come close together share one.
    pub fn request(&self) {
        let now = Instant::now();
        let mut state = self.shared.state();
        if state.scheduled {
            return;
        }
        match state.last.map(|last| last + self.interval) {
            Some(at) if at > now => {
                // Fails only when the thread is gone, as at the end.
                state.scheduled = self.later.send(at).is_ok();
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
}
