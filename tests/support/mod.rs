//! The window with a running program, for the tests: `/bin/sh` with fixed
//! commands, driven through the Surface runtime as the native host drives it.
//! No window is opened.

// Each test binary uses its own part of this.
#![allow(dead_code)]

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use hangar::terminal::SpawnOptions;
use hangar::Launch;
use surface::{CellGrid, DisplayList, Rect, TextMeasurer};
use surface_app::{Event, ImeEvent, Key, KeyPress, Modifiers, Runtime};
use surface_platform::Clipboard;
use weave_desktop::WeaveApp;

/// The longest any wait takes before its test fails.
pub const PATIENCE: Duration = Duration::from_secs(20);

/// Cells of 8 by 16 pixels.
pub struct Metrics;

impl TextMeasurer for Metrics {
    fn measure(&mut self, text: &str, _: f32, _: Option<f32>) -> (f32, f32) {
        (text.chars().count() as f32 * 8., 16.)
    }
}

/// Who took a key press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Routed {
    /// The field composes, so the input method owns the key.
    Composing,
    /// The handler of the focused node.
    Handler,
    /// A shortcut of the app.
    Shortcut,
    /// None of them: the key is for the field.
    Field,
}

pub struct Window {
    pub runtime: Runtime<WeaveApp>,
    pub wakes: Receiver<()>,
    pub clipboard: Clipboard,
    pub size: (f32, f32),
    /// The last frame.
    pub frame: DisplayList,
}

impl Window {
    pub fn open(shell: Result<SpawnOptions, String>) -> Self {
        Self::launching(move || {
            shell.clone().map(|options| Launch {
                options,
                fallback: false,
            })
        })
    }

    /// A window whose tabs run these scripts, in the order they are opened.
    /// The last one serves all further tabs.
    pub fn tabs(scripts: &[&str]) -> Self {
        let options: Vec<SpawnOptions> = scripts.iter().map(|script| sh(script)).collect();
        let next = Cell::new(0);
        Self::launching(move || {
            let index = next.get().min(options.len() - 1);
            next.set(index + 1);
            Ok(Launch {
                options: options[index].clone(),
                fallback: false,
            })
        })
    }

    pub fn launching(launch: impl Fn() -> Result<Launch, String> + 'static) -> Self {
        let (sender, wakes) = mpsc::channel();
        let clipboard = Clipboard::memory();
        let app = hangar::live_app(
            move || {
                let _ = sender.send(());
            },
            launch,
            clipboard.clone(),
        );
        let mut window = Self {
            runtime: Runtime::new(app).expect("the view is valid"),
            wakes,
            clipboard,
            size: (1000., 600.),
            frame: DisplayList {
                viewport: Rect::new(0., 0., 0., 0.),
                ops: Vec::new(),
            },
        };
        // The first layout fits the grid; the second shows the new size.
        window.draw();
        window.draw();
        window
    }

    pub fn sh(script: &str) -> Self {
        Self::open(Ok(sh(script)))
    }

    pub fn has(&self, id: &str) -> bool {
        self.runtime.dom().by_id(id).is_some()
    }

    pub fn name(&self, id: &str) -> String {
        let dom = self.runtime.dom();
        let node = dom
            .by_id(id)
            .unwrap_or_else(|| panic!("no node {id} is shown"));
        dom.get(node).unwrap().name().to_owned()
    }

    /// Every text in the window, one on each line.
    pub fn texts(&self) -> String {
        let dom = self.runtime.dom();
        let mut left = vec![dom.by_id("window").unwrap()];
        let mut texts = String::new();
        while let Some(node) = left.pop() {
            texts.push_str(dom.get(node).unwrap().name());
            texts.push('\n');
            left.extend(dom.children(node));
        }
        texts
    }

    /// Handles one wake, as the host does. False when `deadline` passes first.
    fn take_wake(&mut self, deadline: Instant) -> bool {
        let left = deadline.saturating_duration_since(Instant::now());
        if self.wakes.recv_timeout(left).is_err() {
            return false;
        }
        self.runtime.wake().expect("the view is valid");
        self.draw();
        true
    }

    /// Takes wakes until `done`.
    pub fn wait(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !done(self) {
            assert!(self.take_wake(deadline), "no {what}:\n{}", self.texts());
        }
    }

    /// Takes wakes until none has come for `quiet`.
    pub fn settle(&mut self, quiet: Duration) {
        let deadline = Instant::now() + PATIENCE;
        while self.take_wake(Instant::now() + quiet) {
            assert!(Instant::now() < deadline, "the wakes do not stop");
        }
    }

    /// No wake comes for `span`.
    pub fn assert_quiet(&mut self, span: Duration, why: &str) {
        assert!(self.wakes.recv_timeout(span).is_err(), "{why}");
    }

    pub fn press(&mut self, id: &str) {
        self.runtime.activate(id).unwrap();
        self.draw();
        self.draw();
    }

    pub fn chord(&mut self, letter: &str) {
        let meta = Modifiers {
            meta: true,
            ..Modifiers::default()
        };
        assert_eq!(
            self.key(Key::Character(letter.into()), meta),
            Routed::Shortcut
        );
        self.draw();
        self.draw();
    }

    pub fn draw(&mut self) {
        let (width, height) = self.size;
        self.frame = self
            .runtime
            .render(width, height, &mut Metrics)
            .expect("the view is valid");
    }

    pub fn grid(&self) -> CellGrid {
        self.grid_of(0)
    }

    pub fn grid_of(&self, session: u64) -> CellGrid {
        let dom = self.runtime.dom();
        let id = dom
            .by_id(&format!("terminal-grid-{session}"))
            .expect("a terminal is shown");
        dom.get(id)
            .unwrap()
            .cell_grid_value()
            .expect("the node has a grid")
            .clone()
    }

    /// Takes wakes until the screen of the first tab is as `done` wants it.
    pub fn until(&mut self, what: &str, done: impl Fn(&CellGrid) -> bool) -> CellGrid {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let grid = self.grid();
            if done(&grid) {
                return grid;
            }
            assert!(
                self.take_wake(deadline),
                "no {what}; screen:\n{}",
                grid.text()
            );
        }
    }

    pub fn see(&mut self, text: &str) -> CellGrid {
        self.until(text, |grid| grid.text().contains(text))
    }

    /// Routes a key press in the order of the macOS host (`native_key` in
    /// `surface-platform`, which is private). The composition check is a
    /// copy of the host rule, not a proof of the host. The last step, the
    /// field, is not done here.
    pub fn key(&mut self, key: Key, modifiers: Modifiers) -> Routed {
        if self.composing() {
            return Routed::Composing;
        }
        let press = KeyPress::new(key, modifiers);
        if self.runtime.key(&press).expect("the key is handled") {
            Routed::Handler
        } else if self.runtime.shortcut(&press).expect("a shortcut runs") {
            Routed::Shortcut
        } else {
            Routed::Field
        }
    }

    pub fn type_text(&mut self, text: &str) {
        self.runtime
            .dispatch(Event::Text(text.into()))
            .expect("the text is taken");
    }

    pub fn enter(&mut self) {
        assert_eq!(self.key(Key::Enter, Modifiers::default()), Routed::Handler);
    }

    pub fn command(&mut self, letter: &str) {
        let meta = Modifiers {
            meta: true,
            ..Modifiers::default()
        };
        assert_eq!(
            self.key(Key::Character(letter.into()), meta),
            Routed::Handler
        );
    }

    /// The top left of the grid of a tab in window pixels.
    pub fn origin_of(&self, session: u64) -> (f32, f32) {
        let id = self
            .runtime
            .dom()
            .by_id(&format!("terminal-grid-{session}"))
            .expect("a terminal is shown");
        let bounds = self.runtime.computed().expect("a layout").nodes[id.index()].bounds;
        (bounds.x, bounds.y)
    }

    pub fn pointer(&mut self, event: fn(f32, f32) -> Event, column: f32, row: f32) {
        self.draw();
        let (x, y) = self.origin_of(0);
        self.runtime
            .dispatch(event(x + column * 8. + 1., y + row * 16. + 1.))
            .expect("the pointer is taken");
    }

    /// Sends an input method event as the native host does, to the field
    /// that has the focus, and draws. False when the runtime ignored it.
    pub fn ime(&mut self, event: ImeEvent) -> bool {
        let id = self.runtime.focused().expect("a focused field").to_owned();
        self.ime_for(&id, event)
    }

    /// The same for the field `id`, which may have lost the focus.
    pub fn ime_for(&mut self, id: &str, event: ImeEvent) -> bool {
        let taken = self
            .runtime
            .dispatch(Event::ImeFor {
                id: id.to_owned(),
                event,
            })
            .expect("the event is taken");
        self.draw();
        taken
    }

    /// The text an input method composes, with its cursor at its end.
    pub fn preedit(&mut self, text: &str) {
        self.ime(ImeEvent::Preedit {
            text: text.to_owned(),
            selection: Some((text.len(), text.len())),
        });
    }

    /// Whether the focused field composes, as the host asks before a key.
    pub fn composing(&self) -> bool {
        self.runtime.input_snapshot().is_some_and(|i| i.composing)
    }

    /// Where the host is told to open the candidate window.
    pub fn caret(&self) -> Rect {
        self.runtime
            .input_snapshot()
            .expect("a focused field")
            .caret
            .expect("a caret area")
    }

    /// Whether the last frame draws `text` as part of one run of text.
    pub fn draws(&self, text: &str) -> bool {
        self.frame.ops.iter().any(|op| match op {
            surface::PaintOp::Text { text: run, .. }
            | surface::PaintOp::StyledText { text: run, .. }
            | surface::PaintOp::EditableText { text: run, .. } => run.contains(text),
            _ => false,
        })
    }
}

pub fn sh(script: &str) -> SpawnOptions {
    let mut options = SpawnOptions::new("/bin/sh", "/")
        .args(["-c", script])
        .env("PATH", "/usr/bin:/bin")
        .env("PS1", "$ ");
    options.inherit_env = false;
    options
}

/// Whether the process is there, as `kill -0` says.
pub fn alive(pid: &str) -> bool {
    std::process::Command::new("/bin/kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

/// Waits until the process is gone. It is not a child of the test, so there
/// is nothing to block on.
pub fn wait_until_gone(pid: &str) {
    let deadline = Instant::now() + PATIENCE;
    while alive(pid) {
        assert!(Instant::now() < deadline, "process {pid} still runs");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The process id in a line `pid:<number>` of the screen.
pub fn pid_on(grid: &CellGrid) -> String {
    let text = grid.text();
    let after = text.split("pid:").nth(1).expect("a pid on the screen");
    after.chars().take_while(char::is_ascii_digit).collect()
}

pub fn down(x: f32, y: f32) -> Event {
    Event::PointerDown { x, y }
}

pub fn moved(x: f32, y: f32) -> Event {
    Event::PointerMove { x, y }
}

pub fn up(x: f32, y: f32) -> Event {
    Event::PointerUp { x, y }
}

/// An empty folder of its own for one test, removed again at its end.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(test: &str) -> Self {
        let path = std::env::temp_dir().join(format!("hangar-{test}-{}", std::process::id()));
        std::fs::create_dir_all(&path).expect("a temporary folder");
        Self(std::fs::canonicalize(path).expect("it is there"))
    }

    pub fn folder(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::create_dir(&path).expect("a folder");
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
