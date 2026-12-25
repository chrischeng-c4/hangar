//! The window as `main` opens it, with no window on the screen: a
//! [`StartWindow`] with its wakes. Weave's harness takes only a `WeaveApp`.

#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use rusterm::move_view::Arrival;
use rusterm::terminal::SpawnOptions;
use rusterm::{Launch, StartWindow};
use surface::{ExtendedDisplayList, TextMeasurer};
use surface_app::{Event, Key, KeyPress, Modifiers, Runtime};
use surface_platform::Clipboard;

/// The longest any wait takes before its test fails.
const PATIENCE: Duration = Duration::from_secs(20);

pub const SIZE: (f32, f32) = (1000., 600.);

pub struct Cells;

impl TextMeasurer for Cells {
    fn measure(&mut self, text: &str, _: f32, _: Option<f32>) -> (f32, f32) {
        (text.chars().count() as f32 * 8., 16.)
    }
}

/// `T` measures the text from the first frame on: a layout is kept, so another
/// measure later would come too late.
pub struct Host<T = Cells> {
    pub text: T,
    pub runtime: Runtime<StartWindow>,
    wakes: mpsc::Receiver<()>,
    /// How many shells the window wanted to start.
    pub launched: Arc<AtomicUsize>,
    /// When the window was asked for, and how long its first picture took.
    pub start: Instant,
    pub first: Duration,
}

impl Host {
    pub fn open(socket: PathBuf, shell: SpawnOptions, arrival: Option<Box<Arrival>>) -> Self {
        Self::measured(Cells, socket, shell, arrival)
    }
}

impl<T: TextMeasurer> Host<T> {
    pub fn measured(
        text: T,
        socket: PathBuf,
        shell: SpawnOptions,
        arrival: Option<Box<Arrival>>,
    ) -> Self {
        let control = socket.with_extension("ctl");
        let launched = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&launched);
        let (wake, wakes) = mpsc::channel();
        let start = Instant::now();
        let app = rusterm::open_window_with_control(
            move || {
                let _ = wake.send(());
            },
            move || {
                count.fetch_add(1, Ordering::SeqCst);
                Ok(Launch {
                    options: shell.clone(),
                    fallback: false,
                })
            },
            Clipboard::memory(),
            None,
            Arc::new(rusterm::notify::NoopNotifier),
            socket,
            arrival,
            Some(control),
        );
        let mut host = Self {
            text,
            runtime: Runtime::new(app).expect("the first view"),
            wakes,
            launched,
            start,
            first: Duration::ZERO,
        };
        host.draw();
        host.first = start.elapsed();
        host
    }

    pub fn draw(&mut self) {
        let _ = self.frame();
    }

    /// Draws until nothing asks for a frame, as the host of the app does.
    pub fn frame(&mut self) -> ExtendedDisplayList {
        let mut left = 8;
        loop {
            let frame = self.runtime.render_extended(SIZE.0, SIZE.1, &mut self.text);
            let frame = frame.expect("a frame");
            left -= 1;
            if left == 0 || !self.runtime.needs_frame() {
                return frame;
            }
        }
    }

    /// Takes the next wake, if one comes in this time.
    pub fn serve(&mut self, limit: Duration) -> bool {
        if self.wakes.recv_timeout(limit).is_err() {
            return false;
        }
        while self.wakes.try_recv().is_ok() {}
        self.runtime.wake().expect("the view after a wake");
        self.draw();
        true
    }

    pub fn serve_for(&mut self, span: Duration) {
        let end = Instant::now() + span;
        while Instant::now() < end {
            self.serve(Duration::from_millis(10));
        }
    }

    #[track_caller]
    pub fn wait(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let end = Instant::now() + PATIENCE;
        while !done(self) {
            assert!(Instant::now() < end, "no {what}:\n{}", self.texts());
            self.serve(Duration::from_millis(20));
        }
    }

    pub fn has(&self, id: &str) -> bool {
        self.runtime.dom().by_id(id).is_some()
    }

    /// Everything that the window says, without its own name.
    pub fn texts(&self) -> String {
        let dom = self.runtime.dom();
        let window = dom.by_id("window").expect("window node");
        let mut stack: Vec<_> = dom.children(window).collect();
        let mut shown = String::new();
        while let Some(node) = stack.pop() {
            let name = dom.get(node).unwrap().name();
            if !name.is_empty() {
                shown.push_str(name);
                shown.push('\n');
            }
            stack.extend(dom.children(node));
        }
        shown
    }

    pub fn grid(&self, id: u64) -> String {
        let dom = self.runtime.dom();
        dom.by_id(&format!("terminal-grid-{id}"))
            .and_then(|id| dom.get(id).ok()?.cell_grid_value())
            .map(|grid| grid.text())
            .unwrap_or_default()
    }

    /// A key as the host gives it: first to the view, then to the shortcuts.
    pub fn key(&mut self, key: Key, modifiers: Modifiers) {
        let press = KeyPress::new(key, modifiers);
        if !self.runtime.key(&press).expect("key") {
            let _ = self.runtime.shortcut(&press).expect("shortcut");
        }
        self.draw();
    }

    pub fn command(&mut self, letter: &str) {
        let modifiers = Modifiers {
            meta: true,
            ..Modifiers::default()
        };
        self.key(Key::Character(letter.to_owned()), modifiers);
    }

    pub fn type_line(&mut self, text: &str) {
        let typed = Event::Text(text.to_owned());
        self.runtime.dispatch(typed).expect("text");
        self.key(Key::Enter, Modifiers::default());
    }

    pub fn press(&mut self, id: &str) {
        self.runtime.activate(id).expect("a press");
        self.draw();
    }
}
