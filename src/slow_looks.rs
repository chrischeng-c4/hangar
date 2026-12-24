//! Sees whether a thread waits while one of its turns takes long. Why and how:
//! `docs/slow-record.md`.

use std::sync::Arc;
use std::time::{Duration, Instant};

/// How often a turn is looked at, and how old it is at the first look.
const EVERY: Duration = Duration::from_millis(20);

/// Whether this thread of macOS waits. `None` when that is not known.
pub(crate) type Waits = fn(u32) -> Option<bool>;

/// What was seen of one turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Seen {
    pub(crate) waited: Duration,
    pub(crate) looks: u32,
}

struct Shared {
    #[cfg(test)]
    asleep: std::sync::atomic::AtomicBool,
}

/// Looks at the thread that made it, until this is dropped.
pub(crate) struct Looks(#[allow(dead_code)] Arc<Shared>);

impl Looks {
    pub(crate) fn start(_waits: Waits) -> Option<Self> {
        Some(Self(Arc::new(Shared {
            #[cfg(test)]
            asleep: std::sync::atomic::AtomicBool::new(false),
        })))
    }

    pub(crate) fn turn_begins(&self, _now: Instant) {}

    /// What was seen of the turn that ends now, or `None` without a look.
    pub(crate) fn turn_ends(&self) -> Option<Seen> {
        None
    }
}

pub(crate) fn waits(_thread: u32) -> Option<bool> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread::sleep;

    fn until(what: &str, mut is: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !is() {
            assert!(Instant::now() < end, "timeout: {what}");
            sleep(Duration::from_millis(5));
        }
    }

    fn turn(looks: &Looks, time: Duration) -> Option<Seen> {
        looks.turn_begins(Instant::now());
        sleep(time);
        looks.turn_ends()
    }

    #[test]
    fn a_quick_turn_is_not_looked_at() {
        static ASKED: AtomicU64 = AtomicU64::new(0);
        let looks = Looks::start(|_| {
            ASKED.fetch_add(1, Ordering::SeqCst);
            Some(true)
        })
        .unwrap();
        // On a busy Mac a turn can take longer than it should.
        until("quick turns only", || {
            let before = ASKED.load(Ordering::SeqCst);
            let quick = (0..20).all(|_| {
                let start = Instant::now();
                turn(&looks, Duration::from_millis(2));
                start.elapsed() < EVERY
            });
            if quick {
                assert_eq!(ASKED.load(Ordering::SeqCst), before);
            }
            quick
        });
        assert!(turn(&looks, EVERY * 10).is_some(), "a long one is");
    }

    #[test]
    fn nobody_wakes_up_without_turns() {
        let looks = Looks::start(|_| Some(true)).unwrap();
        let asleep = || looks.0.asleep.load(Ordering::SeqCst);
        turn(&looks, Duration::ZERO);
        until("sleep", asleep);
        let seen = turn(&looks, EVERY * 10).expect("it is awake again");
        assert!(seen.looks >= 1 && seen.waited > Duration::ZERO, "{seen:?}");
        until("sleep again", asleep);
    }

    #[test]
    fn the_looks_end_with_the_thread() {
        let shared = std::thread::spawn(|| {
            let looks = Looks::start(waits).unwrap();
            assert!(turn(&looks, EVERY * 10).is_some());
            Arc::downgrade(&looks.0)
        });
        let shared = shared.join().expect("a look");
        until("the end", || shared.upgrade().is_none());
    }

    #[test]
    fn a_thread_that_is_not_there_is_not_known() {
        assert_eq!(waits(0), None);
    }
}
