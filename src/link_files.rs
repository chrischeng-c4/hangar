//! Whether a file under the pointer exists, while ⌘ is held (#117). The disk is
//! asked on a thread of its own: the thread that draws never waits for it. The
//! rules are in `docs/terminal-input-and-rendering.md`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

type Exists = Box<dyn Fn(&Path) -> bool + Send + Sync>;
type Wake = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct State {
    /// The question of the window. An answer to another one is dropped.
    wanted: Option<Vec<PathBuf>>,
    /// What the thread takes next. A newer question replaces an older one.
    next: Option<Vec<PathBuf>>,
    /// The answer to `wanted`, the last one when it was put again.
    found: Option<usize>,
    /// The thread is there, and looks at `next` before it ends.
    running: bool,
    wake: Option<Wake>,
}

struct Shared {
    state: Mutex<State>,
    exists: Exists,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn run(&self) {
        loop {
            let paths = {
                let mut state = self.state();
                let Some(paths) = state.next.take() else {
                    state.running = false;
                    return;
                };
                paths
            };
            let found = paths.iter().position(|path| (self.exists)(path));
            let wake = {
                let mut state = self.state();
                if state.wanted.as_ref() != Some(&paths) || state.found == found {
                    continue;
                }
                state.found = found;
                state.wake.clone()
            };
            if let Some(wake) = wake {
                wake();
            }
        }
    }
}

/// Answers one question at a time, for one tab.
pub(crate) struct FileCheck(Arc<Shared>);

impl FileCheck {
    pub fn new() -> Self {
        Self::asking(Path::exists)
    }

    /// `exists` stands in for the disk.
    pub fn asking(exists: impl Fn(&Path) -> bool + Send + Sync + 'static) -> Self {
        Self(Arc::new(Shared {
            state: Mutex::default(),
            exists: Box::new(exists),
        }))
    }

    /// Sets what draws the window again when an answer has come.
    pub fn set_waker(&self, wake: impl Fn() + Send + Sync + 'static) {
        self.0.state().wake = Some(Arc::new(wake));
    }

    /// Asks the disk now, on the thread of the caller.
    pub fn is_there(&self, path: &Path) -> bool {
        (self.0.exists)(path)
    }

    /// The first of `paths` that exists, as far as is known now. A question
    /// that is new, or put `again`, is answered later, and the window is woken
    /// when the answer is another one.
    pub fn first(&self, paths: &[PathBuf], again: bool) -> Option<usize> {
        let mut state = self.0.state();
        let new = state.wanted.as_deref() != Some(paths);
        if new {
            state.wanted = Some(paths.to_vec());
            state.found = None;
        }
        if new || again {
            state.next = Some(paths.to_vec());
            if !state.running {
                let shared = Arc::clone(&self.0);
                // Without a thread nothing is underlined.
                state.running = std::thread::Builder::new()
                    .name("rusterm-link-file".to_owned())
                    .spawn(move || shared.run())
                    .is_ok();
            }
        }
        state.found
    }

    /// No file is under the pointer. The next question is a new one.
    pub fn forget(&self) {
        let mut state = self.0.state();
        state.wanted = None;
        state.next = None;
        state.found = None;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc, Mutex};
    use std::thread::ThreadId;
    use std::time::{Duration, Instant};

    use super::*;

    const PATIENCE: Duration = Duration::from_secs(20);
    /// Long enough for an answer that must not come.
    const A_WHILE: Duration = Duration::from_millis(200);

    /// A disk that answers when the test lets it.
    struct Disk {
        check: FileCheck,
        /// What it was asked for, and by which thread.
        asked: mpsc::Receiver<(PathBuf, ThreadId)>,
        go: mpsc::Sender<()>,
        there: Arc<AtomicBool>,
        woken: mpsc::Receiver<()>,
    }

    impl Disk {
        fn new() -> Self {
            let (ask, asked) = mpsc::channel();
            let (go, wait) = mpsc::channel();
            let there = Arc::new(AtomicBool::new(true));
            let exists = Arc::clone(&there);
            let wait = Mutex::new(wait);
            let check = FileCheck::asking(move |path| {
                let _ = ask.send((path.to_owned(), std::thread::current().id()));
                let _ = wait.lock().unwrap().recv_timeout(PATIENCE);
                exists.load(Ordering::SeqCst) && !path.ends_with("gone")
            });
            let (wake, woken) = mpsc::channel();
            check.set_waker(move || {
                let _ = wake.send(());
            });
            Self {
                check,
                asked,
                go,
                there,
                woken,
            }
        }

        /// Waits for the next question.
        #[track_caller]
        fn next(&self) -> PathBuf {
            let (path, thread) = self.asked.recv_timeout(PATIENCE).expect("a question");
            assert_ne!(thread, std::thread::current().id());
            path
        }

        fn answer(&self) {
            self.go.send(()).unwrap();
        }

        #[track_caller]
        fn wakes(&self) {
            self.woken.recv_timeout(PATIENCE).expect("a wake");
        }

        fn quiet(&self) {
            assert!(self.asked.recv_timeout(A_WHILE).is_err(), "asked again");
            assert!(self.woken.try_recv().is_err(), "woken for nothing");
        }
    }

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn the_window_does_not_wait_and_is_woken_for_the_answer() {
        let disk = Disk::new();
        let file = paths(&["/a/gone", "/a/file"]);
        let start = Instant::now();
        for _ in 0..100 {
            assert_eq!(disk.check.first(&file, false), None);
        }
        assert!(start.elapsed() < Duration::from_secs(1));
        assert_eq!(disk.next(), file[0]);
        disk.answer();
        assert_eq!(disk.next(), file[1]);
        assert_eq!(disk.check.first(&file, false), None);
        disk.answer();
        disk.wakes();
        // The same question is not asked again.
        for _ in 0..100 {
            assert_eq!(disk.check.first(&file, false), Some(1));
        }
        disk.quiet();
    }

    #[test]
    fn a_file_that_is_not_there_wakes_nobody() {
        let disk = Disk::new();
        let file = paths(&["/a/gone"]);
        disk.check.first(&file, false);
        disk.next();
        disk.answer();
        disk.quiet();
        assert_eq!(disk.check.first(&file, false), None);
    }

    #[test]
    fn a_question_that_is_put_again_keeps_the_last_answer_until_the_new_one() {
        let disk = Disk::new();
        let file = paths(&["/a/file"]);
        disk.check.first(&file, false);
        disk.next();
        disk.answer();
        disk.wakes();
        // The same answer: the window sleeps on.
        assert_eq!(disk.check.first(&file, true), Some(0));
        disk.next();
        disk.answer();
        disk.quiet();
        disk.there.store(false, Ordering::SeqCst);
        assert_eq!(disk.check.first(&file, true), Some(0));
        disk.next();
        disk.answer();
        disk.wakes();
        assert_eq!(disk.check.first(&file, false), None);
    }

    #[test]
    fn while_the_disk_is_slow_only_the_newest_question_waits() {
        let disk = Disk::new();
        disk.check.first(&paths(&["/slow"]), false);
        assert_eq!(disk.next(), Path::new("/slow"));
        for n in 0..50 {
            disk.check.first(&paths(&[&format!("/{n}")]), false);
        }
        // The answer for a path that the pointer has left is dropped.
        disk.answer();
        assert_eq!(disk.next(), Path::new("/49"));
        assert!(disk.woken.try_recv().is_err());
        disk.answer();
        disk.wakes();
        assert_eq!(disk.check.first(&paths(&["/49"]), false), Some(0));
        disk.quiet();
    }

    #[test]
    fn a_forgotten_answer_is_asked_for_again() {
        let disk = Disk::new();
        let file = paths(&["/a/file"]);
        disk.check.first(&file, false);
        disk.next();
        disk.answer();
        disk.wakes();
        disk.check.forget();
        assert_eq!(disk.check.first(&file, false), None);
        disk.next();
        disk.answer();
        disk.wakes();
        assert_eq!(disk.check.first(&file, false), Some(0));
    }
}
