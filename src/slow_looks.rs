//! Sees whether a thread waits while one of its turns takes long. Why and how:
//! `docs/slow-record.md`.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::Arc;
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

/// How often a turn is looked at, and how old it is at the first look.
const EVERY: Duration = Duration::from_millis(20);
/// After so many times without a turn there is nothing to look at.
const QUIET: u32 = 50;

/// Whether this thread of macOS waits. `None` when that is not known.
pub(crate) type Waits = fn(u32) -> Option<bool>;

/// What was seen of one turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Seen {
    pub(crate) waited: Duration,
    pub(crate) looks: u32,
}

impl Seen {
    /// In one number with the end of the number of its turn, so that no lock is
    /// needed: 16 bits of the turn, 16 of the looks, 32 of microseconds.
    fn pack(self, turn: u64) -> u64 {
        let looks = u64::from(self.looks.min(0xffff));
        let waited = u32::try_from(self.waited.as_micros()).unwrap_or(u32::MAX);
        (turn << 48) | (looks << 32) | u64::from(waited)
    }

    /// `None` when it is of another turn, or there was no look.
    fn unpack(packed: u64, turn: u64) -> Option<Self> {
        let looks = (packed >> 32) & 0xffff;
        (packed >> 48 == turn & 0xffff && looks > 0).then(|| Self {
            waited: Duration::from_micros(packed & 0xffff_ffff),
            looks: u32::try_from(looks).unwrap_or_default(),
        })
    }
}

/// What both threads know. There is no lock in it: the one that is looked at
/// must never wait for the one that looks.
struct Shared {
    /// The turn that goes on, or 0.
    turn: AtomicU64,
    /// When it began, in nanoseconds since `start`.
    began: AtomicU64,
    start: Instant,
    /// The packed [`Seen`].
    seen: AtomicU64,
    /// A turn began since this was looked at last.
    any: AtomicBool,
    /// The one that looks waits until it is woken.
    asleep: AtomicBool,
    over: AtomicBool,
}

/// Looks at the thread that made it, until this is dropped.
pub(crate) struct Looks {
    shared: Arc<Shared>,
    looker: Thread,
    /// The number of the last turn.
    last: Cell<u64>,
}

impl Looks {
    pub(crate) fn start(waits: Waits) -> Option<Self> {
        let shared = Arc::new(Shared {
            turn: AtomicU64::new(0),
            began: AtomicU64::new(0),
            start: Instant::now(),
            seen: AtomicU64::new(0),
            any: AtomicBool::new(false),
            asleep: AtomicBool::new(true),
            over: AtomicBool::new(false),
        });
        let (port, looks) = (macos::Port::of_this_thread(), Arc::clone(&shared));
        let started = thread::Builder::new()
            .name("slow-looks".into())
            .spawn(move || {
                macos::is_urgent();
                looks.run(&port, waits);
            });
        // Without it the lines say less, and nothing else is lost.
        let looker = started.ok()?.thread().clone();
        Some(Self {
            shared,
            looker,
            last: Cell::new(0),
        })
    }

    /// Never waits.
    pub(crate) fn turn_begins(&self, now: Instant) {
        let shared = &self.shared;
        let turn = self.last.get() + 1;
        self.last.set(turn);
        // The number comes last: with it, the others are those of this turn.
        shared.turn.store(0, SeqCst);
        shared.seen.store(0, SeqCst);
        let since = now.saturating_duration_since(shared.start);
        let began = u64::try_from(since.as_nanos()).unwrap_or(u64::MAX);
        shared.began.store(began, SeqCst);
        shared.turn.store(turn, SeqCst);
        shared.any.store(true, SeqCst);
        if shared.asleep.swap(false, SeqCst) {
            self.looker.unpark();
        }
    }

    /// What was seen of the turn that ends now, or `None` without a look.
    pub(crate) fn turn_ends(&self) -> Option<Seen> {
        match self.shared.turn.swap(0, SeqCst) {
            0 => None,
            turn => Seen::unpack(self.shared.seen.load(SeqCst), turn),
        }
    }
}

impl Drop for Looks {
    fn drop(&mut self) {
        self.shared.over.store(true, SeqCst);
        self.looker.unpark();
    }
}

impl Shared {
    fn run(&self, port: &macos::Port, waits: Waits) {
        let mut quiet = 0;
        // The turn that is looked at, when it was last, and what was seen.
        let (mut of, mut last) = (0, Duration::ZERO);
        let mut seen = Seen {
            waited: Duration::ZERO,
            looks: 0,
        };
        while !self.over.load(SeqCst) {
            if self.asleep.load(SeqCst) {
                thread::park();
                continue;
            }
            thread::park_timeout(EVERY);
            let turn = self.turn.load(SeqCst);
            if turn == 0 {
                quiet = if self.any.swap(false, SeqCst) {
                    0
                } else {
                    quiet + 1
                };
                if quiet >= QUIET {
                    quiet = 0;
                    self.sleeps();
                }
                continue;
            }
            quiet = 0;
            let began = Duration::from_nanos(self.began.load(SeqCst));
            if self.start.elapsed().saturating_sub(began) < EVERY {
                continue;
            }
            if turn != of {
                (of, last) = (turn, began);
                (seen.waited, seen.looks) = (Duration::ZERO, 0);
            }
            let found = waits(port.0);
            let now = self.start.elapsed();
            let since = now.saturating_sub(std::mem::replace(&mut last, now));
            let Some(waited) = found else {
                continue;
            };
            seen.looks += 1;
            if waited {
                seen.waited += since;
            }
            // When the turn is over by now, the number of it does not fit.
            self.seen.store(seen.pack(turn), SeqCst);
        }
    }

    fn sleeps(&self) {
        self.asleep.store(true, SeqCst);
        // One that began in between may not have seen that.
        if self.any.load(SeqCst) {
            self.asleep.store(false, SeqCst);
        }
    }
}

/// Whether the thread with this port waits, also for the disk.
pub(crate) fn waits(thread: u32) -> Option<bool> {
    match macos::state(thread)? {
        libc::TH_STATE_WAITING | libc::TH_STATE_UNINTERRUPTIBLE => Some(true),
        // Also when it could run and does not.
        libc::TH_STATE_RUNNING => Some(false),
        _ => None,
    }
}

mod macos {
    // `libc` has them as well, but only as deprecated.
    extern "C" {
        static mach_task_self_: u32;
        fn mach_thread_self() -> u32;
        fn mach_port_deallocate(task: u32, name: u32) -> i32;
    }

    /// The name of a thread for the kernel. While this is there, no other
    /// thread gets the same name.
    pub(super) struct Port(pub(super) u32);

    impl Port {
        pub(super) fn of_this_thread() -> Self {
            // SAFETY: it only gives a right to the port, which `drop` gives back.
            Self(unsafe { mach_thread_self() })
        }
    }

    impl Drop for Port {
        fn drop(&mut self) {
            // SAFETY: the right is this one's own and is given back once.
            unsafe { mach_port_deallocate(mach_task_self_, self.0) };
        }
    }

    /// What the thread does (`TH_STATE_…`). Does not stop it.
    pub(super) fn state(thread: u32) -> Option<i32> {
        // SAFETY: all-zero numbers are valid, the pointers are to locals, and
        // `count` is the size of `info`.
        unsafe {
            let mut info: libc::thread_basic_info = std::mem::zeroed();
            let mut count = libc::THREAD_BASIC_INFO_COUNT;
            let found = libc::thread_info(
                thread,
                libc::THREAD_BASIC_INFO as u32,
                (&raw mut info).cast(),
                &mut count,
            );
            (found == libc::KERN_SUCCESS).then_some(info.run_state)
        }
    }

    /// Has macOS run this thread before the work of other programs.
    pub(super) fn is_urgent() {
        // SAFETY: it only changes the class of this thread.
        unsafe {
            libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;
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
        let asleep = || looks.shared.asleep.load(Ordering::SeqCst);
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
            Arc::downgrade(&looks.shared)
        });
        let shared = shared.join().expect("a look");
        until("the end", || shared.upgrade().is_none());
    }

    #[test]
    fn a_thread_that_is_not_there_is_not_known() {
        assert_eq!(waits(0), None);
    }
}
