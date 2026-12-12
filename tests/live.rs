//! The window with a running program: `/bin/sh` with fixed commands, driven
//! through the Surface runtime as the native host drives it.

use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use hangar::terminal::SpawnOptions;
use hangar::Hangar;
use surface::{CellGrid, TextMeasurer};
use surface_app::{Event, Key, KeyPress, Modifiers, Runtime, ScrollInput};
use surface_platform::Clipboard;
use weave_desktop::WeaveApp;

const PATIENCE: Duration = Duration::from_secs(20);

/// Cells of 8 by 16 pixels.
struct Metrics;

impl TextMeasurer for Metrics {
    fn measure(&mut self, text: &str, _: f32, _: Option<f32>) -> (f32, f32) {
        (text.chars().count() as f32 * 8., 16.)
    }
}

struct Window {
    runtime: Runtime<WeaveApp>,
    wakes: Receiver<()>,
    clipboard: Clipboard,
    size: (f32, f32),
}

impl Window {
    fn open(shell: Result<SpawnOptions, String>) -> Self {
        let (sender, wakes) = mpsc::channel();
        let clipboard = Clipboard::memory();
        let app = hangar::app_with_shell(
            move || {
                let _ = sender.send(());
            },
            Hangar::default(),
            shell,
            clipboard.clone(),
        );
        let mut window = Self {
            runtime: Runtime::new(app).expect("the view is valid"),
            wakes,
            clipboard,
            size: (1000., 600.),
        };
        // The first layout fits the grid; the second shows the new size.
        window.draw();
        window.draw();
        window
    }

    fn sh(script: &str) -> Self {
        let mut options = SpawnOptions::new("/bin/sh", "/")
            .args(["-c", script])
            .env("PATH", "/usr/bin:/bin")
            .env("PS1", "$ ");
        options.inherit_env = false;
        Self::open(Ok(options))
    }

    fn draw(&mut self) {
        let (width, height) = self.size;
        self.runtime
            .render(width, height, &mut Metrics)
            .expect("the view is valid");
    }

    fn grid(&self) -> CellGrid {
        let dom = self.runtime.dom();
        let id = dom.by_id("terminal-grid-0").expect("a terminal is shown");
        dom.get(id)
            .unwrap()
            .cell_grid_value()
            .expect("the node has a grid")
            .clone()
    }

    fn until(&mut self, what: &str, done: impl Fn(&CellGrid) -> bool) -> CellGrid {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let grid = self.grid();
            if done(&grid) {
                return grid;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(
                self.wakes.recv_timeout(left).is_ok(),
                "no {what}; screen:\n{}",
                grid.text()
            );
            self.runtime.wake().expect("the view is valid");
            self.draw();
        }
    }

    fn see(&mut self, text: &str) -> CellGrid {
        self.until(text, |grid| grid.text().contains(text))
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) -> bool {
        self.runtime
            .key(&KeyPress::new(key, modifiers))
            .expect("the key is handled")
    }

    fn type_text(&mut self, text: &str) {
        self.runtime
            .dispatch(Event::Text(text.into()))
            .expect("the text is taken");
    }

    fn enter(&mut self) {
        assert!(self.key(Key::Enter, Modifiers::default()));
    }

    fn command(&mut self, letter: &str) {
        let meta = Modifiers {
            meta: true,
            ..Modifiers::default()
        };
        assert!(self.key(Key::Character(letter.into()), meta));
    }

    /// The top left of the grid in window pixels.
    fn origin(&self) -> (f32, f32) {
        let id = self.runtime.dom().by_id("terminal-grid-0").unwrap();
        let bounds = self.runtime.computed().expect("a layout").nodes[id.index()].bounds;
        (bounds.x, bounds.y)
    }

    fn pointer(&mut self, event: fn(f32, f32) -> Event, column: f32, row: f32) {
        self.draw();
        let (x, y) = self.origin();
        self.runtime
            .dispatch(event(x + column * 8. + 1., y + row * 16. + 1.))
            .expect("the pointer is taken");
    }
}

fn down(x: f32, y: f32) -> Event {
    Event::PointerDown { x, y }
}

fn moved(x: f32, y: f32) -> Event {
    Event::PointerMove { x, y }
}

fn up(x: f32, y: f32) -> Event {
    Event::PointerUp { x, y }
}

#[test]
fn the_terminal_has_the_keyboard_from_the_start() {
    let mut window = Window::sh("read line; echo \"got:$line\"");
    assert_eq!(window.runtime.focused(), Some("terminal-input-0"));
    window.type_text("你好 hangar");
    window.enter();
    let grid = window.see("got:你好 hangar");
    assert!(
        grid.text().contains("你好"),
        "a wide character is one character of text"
    );
    // The input stays empty, so the next text is not sent twice.
    assert_eq!(
        window.runtime.editor("terminal-input-0").unwrap().value(),
        ""
    );
}

#[test]
fn keys_reach_the_program() {
    let mut window = Window::sh("stty -echo -icanon; echo ready; exec cat -v");
    window.see("ready");
    let control = Modifiers {
        control: true,
        ..Modifiers::default()
    };
    assert!(window.key(Key::ArrowUp, Modifiers::default()));
    assert!(window.key(Key::Tab, Modifiers::default()));
    assert!(window.key(Key::Character("a".into()), control));
    window.type_text("z");
    window.see("^[[A");
    window.see("^Az");
    assert_eq!(window.runtime.focused(), Some("terminal-input-0"));
}

#[test]
fn the_grid_follows_the_window() {
    let mut window = Window::sh("while read line; do stty size; done");
    let before = window.grid();
    window.enter();
    window.see(&format!("{} {}", before.rows(), before.columns()));
    window.size = (700., 400.);
    window.draw();
    window.draw();
    let after = window.grid();
    assert!(
        after.columns() < before.columns() && after.rows() < before.rows(),
        "{}x{} {}x{}",
        before.columns(),
        before.rows(),
        after.columns(),
        after.rows()
    );
    window.enter();
    window.see(&format!("{} {}", after.rows(), after.columns()));
}

#[test]
fn a_drag_selects_text_that_command_c_copies() {
    let mut window = Window::sh("echo 'hello world'; read line");
    window.see("hello world");
    window.pointer(down, 0., 0.);
    window.pointer(moved, 4., 0.);
    window.pointer(up, 4., 0.);
    window.command("c");
    assert_eq!(window.clipboard.get_text(), Ok(Some("hello".into())));
    assert_eq!(window.runtime.focused(), Some("terminal-input-0"));

    // A tap clears the selection, and nothing replaces the clipboard.
    window.clipboard.set_text("kept").unwrap();
    window.pointer(down, 2., 0.);
    window.pointer(up, 2., 0.);
    window.command("c");
    assert_eq!(window.clipboard.get_text(), Ok(Some("kept".into())));
}

#[test]
fn output_during_a_drag_does_not_move_where_it_started() {
    let go = std::env::temp_dir().join(format!("hangar-drag-{}", std::process::id()));
    let _ = std::fs::remove_file(&go);
    let mut window = Window::sh(&format!(
        "echo 'hello world'; while [ ! -e '{}' ]; do sleep 0.02; done; \
         i=0; while [ $i -lt 100 ]; do echo line-$i; i=$((i+1)); done; read x",
        go.display()
    ));
    window.see("hello world");
    window.pointer(down, 0., 0.);
    window.pointer(moved, 4., 0.);
    std::fs::write(&go, "").unwrap();
    // The first line scrolls out of the view while the button is down.
    window.see("line-99");
    let _ = std::fs::remove_file(&go);
    window.pointer(moved, 6., 0.);
    window.pointer(up, 6., 0.);
    window.command("c");
    let copied = window.clipboard.get_text().unwrap().unwrap();
    assert!(copied.starts_with("hello world\nline-0\n"), "{copied:?}");
}

#[test]
fn a_paste_the_terminal_cannot_take_is_left_out() {
    let mut window = Window::sh("stty -echo -icanon; echo ready; exec cat -v");
    window.see("ready");
    let huge = "x".repeat(hangar::terminal::INPUT_LIMIT + 1);
    window.clipboard.set_text(&huge).unwrap();
    window.command("v");
    window.type_text("after");
    let grid = window.see("after");
    assert!(!grid.text().contains('x'), "{}", grid.text());
}

#[test]
fn command_v_pastes_and_marks_it_when_the_program_asked() {
    let mut window =
        Window::sh("stty -echo -icanon; printf '\\033[?2004h'; echo ready; exec cat -v");
    window.see("ready");
    window.clipboard.set_text("one\ntwo").unwrap();
    window.command("v");
    window.see("^[[200~one");
    window.see("two^[[201~");
}

#[test]
fn the_wheel_scrolls_back_and_typing_returns() {
    let mut window =
        Window::sh("i=0; while [ $i -lt 200 ]; do echo line-$i; i=$((i+1)); done; read x");
    window.see("line-199");
    window.draw();
    let (x, y) = window.origin();
    let wheel = |delta| ScrollInput {
        position: (x + 40., y + 40.),
        delta: (0., delta),
        modifiers: Modifiers::default(),
    };
    window.runtime.dispatch_scroll_input(wheel(-4000.)).unwrap();
    let grid = window.see("line-0");
    assert!(
        grid.cursor_state().is_none(),
        "the cursor is below the view"
    );
    window.type_text("y");
    window.see("line-199");
}

#[test]
fn leaving_and_returning_keeps_the_program_and_its_keyboard() {
    let mut window = Window::sh("read line; echo \"got:$line\"; read x");
    window.runtime.activate("session-1").unwrap();
    window.draw();
    assert!(window.runtime.dom().by_id("terminal-grid-0").is_none());
    window.runtime.activate("session-0").unwrap();
    window.draw();
    window.draw();
    assert_eq!(window.runtime.focused(), Some("terminal-input-0"));
    window.type_text("back");
    window.enter();
    window.see("got:back");
}

#[test]
fn a_shell_that_cannot_start_is_reported_in_its_tab() {
    let window = Window::open(Err("no rush on PATH".to_owned()));
    let dom = window.runtime.dom();
    assert!(dom.by_id("terminal-grid-0").is_none());
    let terminal = dom.by_id("terminal").unwrap();
    let texts: Vec<&str> = dom
        .children(terminal)
        .map(|child| dom.get(child).unwrap().name())
        .collect();
    assert_eq!(texts, ["shell in ~", "no rush on PATH"]);

    let missing = SpawnOptions::new("/no/such/shell", "/");
    let window = Window::open(Ok(missing));
    let dom = window.runtime.dom();
    let terminal = dom.by_id("terminal").unwrap();
    assert!(dom.children(terminal).any(|child| dom
        .get(child)
        .unwrap()
        .name()
        .contains("/no/such/shell")));
}
