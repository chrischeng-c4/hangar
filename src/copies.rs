//! The copies of all tabs of a window. The text of ⌘C can come later from
//! `rustermd`, and a ⌘V until then, in any tab, means that text.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use surface_platform::Clipboard;

use crate::names::CLI;

/// How often a wait looks whether it is still wanted.
const LOOK: Duration = Duration::from_millis(100);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Default)]
pub(crate) struct Copies(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    started: u64,
    /// The newest copy whose text is in the clipboard.
    written: u64,
    last: Option<Arc<Copied>>,
}

/// The text of one copy, when it is there.
#[derive(Default)]
pub(crate) struct Copied {
    text: Mutex<Text>,
    changed: Condvar,
}

#[derive(Default)]
enum Text {
    #[default]
    Late,
    /// `None` when there was nothing to copy, or nobody brought it.
    There(Option<String>),
}

/// A copy whose text is on its way. Dropped without one, it brings none.
pub(crate) struct Copying {
    number: u64,
    copies: Copies,
    copied: Arc<Copied>,
}

impl Copies {
    pub(crate) fn start(&self) -> Copying {
        let mut state = lock(&self.0);
        state.started += 1;
        let copied = Arc::<Copied>::default();
        state.last = Some(Arc::clone(&copied));
        Copying {
            number: state.started,
            copies: self.clone(),
            copied,
        }
    }

    /// A copy whose text is here.
    pub(crate) fn put(&self, clipboard: &Clipboard, text: &str) -> Result<(), String> {
        clipboard.set_text(text).map_err(|error| error.to_string())
    }

    /// The last copy, while its text is late.
    pub(crate) fn late(&self) -> Option<Arc<Copied>> {
        let last = lock(&self.0).last.clone()?;
        let late = matches!(*lock(&last.text), Text::Late);
        late.then_some(last)
    }
}

impl Copying {
    /// Puts the text into the clipboard, unless a newer copy is there.
    pub(crate) fn finish(self, clipboard: &Clipboard, text: String) {
        if text.is_empty() {
            return;
        }
        {
            let mut state = lock(&self.copies.0);
            if self.number > state.written {
                state.written = self.number;
                if let Err(error) = clipboard.set_text(&text) {
                    eprintln!("{CLI}: {error}");
                }
            }
        }
        self.copied.set(Some(text));
    }
}

impl Drop for Copying {
    fn drop(&mut self) {
        self.copied.set(None);
    }
}

impl Copied {
    /// The first answer stays.
    fn set(&self, text: Option<String>) {
        let mut now = lock(&self.text);
        if matches!(*now, Text::Late) {
            *now = Text::There(text);
        }
        drop(now);
        self.changed.notify_all();
    }

    /// Waits for the text, or until `stop`.
    pub(crate) fn wait(&self, stop: &dyn Fn() -> bool) {
        let mut text = lock(&self.text);
        while matches!(*text, Text::Late) && !stop() {
            let wait = self.changed.wait_timeout(text, LOOK);
            text = wait.unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    pub(crate) fn text(&self) -> Option<String> {
        match &*lock(&self.text) {
            Text::Late => None,
            Text::There(text) => text.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_copy_that_comes_later_does_not_win() {
        let (copies, clipboard) = (Copies::default(), Clipboard::memory());
        let (old, new) = (copies.start(), copies.start());
        new.finish(&clipboard, "new".into());
        assert!(copies.late().is_none());
        old.finish(&clipboard, "old".into());
        assert_eq!(clipboard.get_text(), Ok(Some("new".into())));
    }

    #[test]
    fn a_copy_that_is_late_does_not_win_over_a_button() {
        let (copies, clipboard) = (Copies::default(), Clipboard::memory());
        let late = copies.start();
        copies.put(&clipboard, "button").unwrap();
        assert!(copies.late().is_none());
        late.finish(&clipboard, "late".into());
        assert_eq!(clipboard.get_text(), Ok(Some("button".into())));
    }

    #[test]
    fn a_copy_that_brings_nothing_ends_the_wait() {
        let copies = Copies::default();
        let copying = copies.start();
        let late = copies.late().expect("late");
        drop(copying);
        late.wait(&|| false);
        assert_eq!(late.text(), None);
        assert!(copies.late().is_none());
    }
}
