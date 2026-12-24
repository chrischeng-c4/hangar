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

/// The text for a paste, empty when the clipboard has none, as with a picture.
/// `None` when it could not be read.
pub(crate) fn text_of(clipboard: &Clipboard) -> Option<String> {
    let text = clipboard.get_text();
    let text = text.inspect_err(|error| eprintln!("{CLI}: {error}"));
    text.ok().map(Option::unwrap_or_default)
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
    There(String),
    /// There was nothing to copy, and the clipboard stays as it is.
    Nothing,
    /// It could not be read. The clipboard has an older text.
    Failed,
}

/// A copy whose text is on its way. Dropped without one, it has failed.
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

    /// A copy whose text is here. One that is late does not replace it.
    pub(crate) fn put(&self, clipboard: &Clipboard, text: &str) -> Result<(), String> {
        let copying = self.start();
        let written = copying.write(clipboard, text);
        copying.copied.set(Text::There(text.to_owned()));
        written
    }

    /// The last copy, while its text is late.
    pub(crate) fn late(&self) -> Option<Arc<Copied>> {
        let last = lock(&self.0).last.clone()?;
        let late = matches!(*lock(&last.text), Text::Late);
        late.then_some(last)
    }
}

impl Copying {
    fn write(&self, clipboard: &Clipboard, text: &str) -> Result<(), String> {
        let mut state = lock(&self.copies.0);
        if self.number < state.written {
            return Ok(());
        }
        state.written = self.number;
        clipboard.set_text(text).map_err(|error| error.to_string())
    }

    /// Puts the text into the clipboard, unless a newer copy is there. `None`
    /// when it could not be read.
    pub(crate) fn finish(self, clipboard: &Clipboard, text: Option<String>) {
        let Some(text) = text else {
            eprintln!("{CLI}: the selected text could not be copied");
            return;
        };
        if text.is_empty() {
            self.copied.set(Text::Nothing);
            return;
        }
        // The clipboard first: a paste asks for a late copy before it reads.
        if let Err(error) = self.write(clipboard, &text) {
            eprintln!("{CLI}: {error}");
        }
        self.copied.set(Text::There(text));
    }
}

impl Drop for Copying {
    fn drop(&mut self) {
        self.copied.set(Text::Failed);
    }
}

impl Copied {
    /// The first answer stays.
    fn set(&self, text: Text) {
        let mut now = lock(&self.text);
        if matches!(*now, Text::Late) {
            *now = text;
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

    /// What a paste types that waited for it. `clipboard` is what [`text_of`]
    /// gave at the paste.
    pub(crate) fn or(&self, clipboard: Option<String>) -> Option<String> {
        match &*lock(&self.text) {
            Text::There(text) => Some(text.clone()),
            Text::Nothing => clipboard,
            Text::Late | Text::Failed => None,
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
        new.finish(&clipboard, Some("new".into()));
        assert!(copies.late().is_none());
        old.finish(&clipboard, Some("old".into()));
        assert_eq!(clipboard.get_text(), Ok(Some("new".into())));
    }

    #[test]
    fn a_copy_that_is_late_does_not_win_over_a_button() {
        let (copies, clipboard) = (Copies::default(), Clipboard::memory());
        let late = copies.start();
        copies.put(&clipboard, "button").unwrap();
        assert!(copies.late().is_none());
        late.finish(&clipboard, Some("late".into()));
        assert_eq!(clipboard.get_text(), Ok(Some("button".into())));
    }

    #[test]
    fn a_copy_that_brings_nothing_ends_the_wait() {
        let (copies, clipboard) = (Copies::default(), Clipboard::memory());
        for (text, pasted) in [(None, None), (Some(String::new()), Some("old".into()))] {
            let copying = copies.start();
            let late = copies.late().expect("late");
            copying.finish(&clipboard, text);
            late.wait(&|| false);
            assert_eq!(late.or(Some("old".into())), pasted);
            assert!(copies.late().is_none());
        }
    }
}
