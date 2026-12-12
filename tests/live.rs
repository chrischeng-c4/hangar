//! The window with a running program: `/bin/sh` with fixed commands, driven
//! through the Surface runtime as the native host drives it.

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use hangar::terminal::SpawnOptions;
use hangar::Launch;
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
        Self::launching(move || {
            shell.clone().map(|options| Launch {
                options,
                fallback: false,
            })
        })
    }

    /// A window whose tabs run these scripts, in the order they are opened.
    /// The last one serves all further tabs.
    fn tabs(scripts: &[&str]) -> Self {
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

    fn launching(launch: impl Fn() -> Result<Launch, String> + 'static) -> Self {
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
        };
        // The first layout fits the grid; the second shows the new size.
        window.draw();
        window.draw();
        window
    }

    fn sh(script: &str) -> Self {
        Self::open(Ok(sh(script)))
    }

    fn has(&self, id: &str) -> bool {
        self.runtime.dom().by_id(id).is_some()
    }

    fn name(&self, id: &str) -> String {
        let dom = self.runtime.dom();
        let node = dom
            .by_id(id)
            .unwrap_or_else(|| panic!("no node {id} is shown"));
        dom.get(node).unwrap().name().to_owned()
    }

    /// Every text in the window, one on each line.
    fn texts(&self) -> String {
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

    /// Takes wakes until `done`.
    fn wait(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !done(self) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(
                self.wakes.recv_timeout(left).is_ok(),
                "no {what}:\n{}",
                self.texts()
            );
            self.runtime.wake().expect("the view is valid");
            self.draw();
        }
    }

    fn press(&mut self, id: &str) {
        self.runtime.activate(id).unwrap();
        self.draw();
        self.draw();
    }

    fn chord(&mut self, letter: &str) {
        let meta = Modifiers {
            meta: true,
            ..Modifiers::default()
        };
        let press = KeyPress::new(Key::Character(letter.into()), meta);
        assert!(!self.runtime.key(&press).unwrap(), "the terminal took it");
        assert!(self.runtime.shortcut(&press).unwrap());
        self.draw();
        self.draw();
    }

    fn draw(&mut self) {
        let (width, height) = self.size;
        self.runtime
            .render(width, height, &mut Metrics)
            .expect("the view is valid");
    }

    fn grid(&self) -> CellGrid {
        self.grid_of(0)
    }

    fn grid_of(&self, session: u64) -> CellGrid {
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

fn sh(script: &str) -> SpawnOptions {
    let mut options = SpawnOptions::new("/bin/sh", "/")
        .args(["-c", script])
        .env("PATH", "/usr/bin:/bin")
        .env("PS1", "$ ");
    options.inherit_env = false;
    options
}

/// Whether the process is there, as `kill -0` says.
fn alive(pid: &str) -> bool {
    std::process::Command::new("/bin/kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

/// The process id in a line `pid:<number>` of the screen.
fn pid_on(grid: &CellGrid) -> String {
    let text = grid.text();
    let after = text.split("pid:").nth(1).expect("a pid on the screen");
    after.chars().take_while(char::is_ascii_digit).collect()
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
    window.runtime.activate("new-session").unwrap();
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
    assert!(window.texts().contains("The shell did not start\n"));
    assert!(window.texts().contains("no rush on PATH\n"));
    assert!(window.texts().contains("Failed to start\n"));

    let missing = SpawnOptions::new("/no/such/shell", "/");
    let window = Window::open(Ok(missing));
    let dom = window.runtime.dom();
    assert!(dom.by_id("terminal").is_some());
    assert!(window.texts().contains("/no/such/shell"));
}

#[test]
fn new_tabs_run_their_own_shells_and_the_close_button_ends_one() {
    let mut window = Window::tabs(&[
        "echo pid:$$; exec sleep 100",
        "echo pid:$$; read line; echo got:$line; exec sleep 100",
    ]);
    window.wait("first pid", |w| w.grid_of(0).text().contains("pid:"));
    let first = pid_on(&window.grid_of(0));

    window.chord("t");
    assert_eq!(window.runtime.focused(), Some("terminal-input-1"));
    window.wait("second pid", |w| w.grid_of(1).text().contains("pid:"));
    let second = pid_on(&window.grid_of(1));
    window.type_text("two");
    window.enter();
    window.wait("echo", |w| w.grid_of(1).text().contains("got:two"));

    // Each tab keeps its own screen.
    window.press("session-0");
    assert_eq!(window.runtime.focused(), Some("terminal-input-0"));
    assert!(!window.grid_of(0).text().contains("got:two"));
    window.press("session-1");
    assert!(window.grid_of(1).text().contains("got:two"));

    // Only the selected tab has a close button.
    assert!(!window.has("close-0"));
    window.press("session-0");
    window.press("close-0");
    assert!(!window.has("session-1"), "one tab is left");
    assert!(window.grid_of(1).text().contains("got:two"));
    let deadline = Instant::now() + PATIENCE;
    while alive(&first) {
        assert!(Instant::now() < deadline, "process {first} still runs");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(alive(&second));
}

#[test]
fn closing_the_last_tab_opens_a_new_shell_and_does_not_wait() {
    // This program ignores the hang-up, so ending it takes a while.
    let mut window = Window::tabs(&["trap \"\" HUP; echo ready; sleep 100", "read line"]);
    window.see("ready");
    let start = Instant::now();
    window.chord("w");
    assert!(
        start.elapsed() < Duration::from_millis(300),
        "closing took {:?}",
        start.elapsed()
    );
    assert!(window.has("terminal-grid-1"));
    assert!(window.has("session-0") && !window.has("session-1"));
    assert_eq!(window.runtime.focused(), Some("terminal-input-1"));
}

#[test]
fn a_click_on_the_close_button_closes_the_tab() {
    let mut window = Window::tabs(&["read line"]);
    window.chord("t");
    window.press("session-0");
    let id = window.runtime.dom().by_id("close-0").unwrap();
    let bounds = window.runtime.computed().expect("a layout").nodes[id.index()].bounds;
    let (x, y) = (bounds.x + bounds.width / 2., bounds.y + bounds.height / 2.);
    window.runtime.dispatch(down(x, y)).unwrap();
    window.runtime.dispatch(up(x, y)).unwrap();
    window.draw();
    assert!(!window.has("session-1"));
    assert!(window.has("terminal-grid-1"), "the other tab is shown");
}

#[test]
fn output_of_a_tab_in_the_background_wakes_nobody() {
    let mut window = Window::tabs(&[
        "i=0; while :; do echo line-$i; i=$((i+1)); done",
        "read line",
    ]);
    window.see("line-");
    window.chord("t");
    // What was on the way arrives.
    while window
        .wakes
        .recv_timeout(Duration::from_millis(200))
        .is_ok()
    {
        window.runtime.wake().unwrap();
        window.draw();
    }
    assert!(
        window
            .wakes
            .recv_timeout(Duration::from_millis(500))
            .is_err(),
        "a hidden tab woke the window"
    );

    // Its program went on, and its screen is current again.
    let last = |grid: CellGrid| -> u64 {
        let text = grid.text();
        let numbers = text.split("line-").skip(1).filter_map(|rest| {
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            digits.parse().ok()
        });
        numbers.max().expect("a numbered line")
    };
    window.press("session-0");
    let first = last(window.grid_of(0));
    window.wait("new output", |w| last(w.grid_of(0)) > first);
}

/// An empty folder of its own for one test, removed again at its end.
struct Scratch(PathBuf);

impl Scratch {
    fn new(test: &str) -> Self {
        let path = std::env::temp_dir().join(format!("hangar-{test}-{}", std::process::id()));
        std::fs::create_dir_all(&path).expect("a temporary folder");
        Self(std::fs::canonicalize(path).expect("it is there"))
    }

    fn folder(&self, name: &str) -> PathBuf {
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

#[test]
fn the_tab_is_named_after_the_folder_its_shell_is_in() {
    let scratch = Scratch::new("cd");
    let folder = scratch.folder("api 專案");
    let home = std::fs::canonicalize(std::env::var_os("HOME").expect("a home")).unwrap();
    let mut options = sh("read x; cd \"$TO\"; echo moved; read y; cd \"$BACK\"; echo home; read z");
    options.env.push(("TO".into(), folder.clone().into()));
    options.env.push(("BACK".into(), home.into()));
    let mut window = Window::open(Ok(options));
    // The shell started in "/".
    assert_eq!(window.name("session-0"), "/");

    window.enter();
    window.wait("new name", |w| w.name("session-0") == "api 專案");
    let path = folder.to_str().unwrap();
    assert!(window.texts().lines().any(|line| line == path), "{path}");

    window.enter();
    window.wait("home", |w| w.name("session-0") == "~");
    assert!(window.texts().lines().any(|line| line == "~"));
}

#[test]
fn a_folder_that_was_deleted_keeps_its_name() {
    let scratch = Scratch::new("deleted");
    let folder = scratch.folder("gone soon");
    let mut options = sh("cd \"$TO\"; echo in; read x; rmdir \"$TO\"; echo removed; read y");
    options.env.push(("TO".into(), folder.into()));
    let mut window = Window::open(Ok(options));
    window.wait("new name", |w| w.name("session-0") == "gone soon");
    window.enter();
    window.see("removed");
    // A later read, if there is one, has its time.
    while window
        .wakes
        .recv_timeout(Duration::from_millis(300))
        .is_ok()
    {
        window.runtime.wake().unwrap();
        window.draw();
    }
    assert_eq!(window.name("session-0"), "gone soon");
}

#[test]
fn a_tab_in_the_background_takes_its_new_name_once() {
    let scratch = Scratch::new("background");
    let folder = scratch.folder("behind");
    let gate = scratch.0.join("go");
    let flood = "while [ ! -e \"$GATE\" ]; do sleep 0.02; done; cd \"$TO\"; \
                 while :; do echo flood; done";
    let mut first = sh(flood);
    first.env.push(("GATE".into(), gate.clone().into()));
    first.env.push(("TO".into(), folder.into()));
    let second = sh("read line");
    let next = Cell::new(0);
    let mut window = Window::launching(move || {
        next.set(next.get() + 1);
        Ok(Launch {
            options: if next.get() == 1 { &first } else { &second }.clone(),
            fallback: false,
        })
    });
    window.chord("t");
    std::fs::write(&gate, "").unwrap();
    window.wait("new name", |w| w.name("session-0") == "behind");
    // The output goes on, but the name stays, so nothing wakes the window.
    assert!(
        window
            .wakes
            .recv_timeout(Duration::from_millis(500))
            .is_err(),
        "a hidden tab woke the window"
    );
}

#[test]
fn an_exit_is_reported_and_start_again_runs_a_new_shell() {
    let mut window = Window::tabs(&["read line; exit 0", "read line; echo again; read x"]);
    window.enter();
    window.wait("exit notice", |w| w.has("shell-exit"));
    assert_eq!(window.name("shell-exit"), "The shell ended.");
    assert!(window.texts().contains("Exited\n"));
    assert!(window.texts().contains("1 done"));
    window.type_text("nothing happens");
    window.enter();

    window.press("start-again");
    assert!(!window.has("shell-exit"));
    assert!(window.texts().contains("1 running"));
    assert_eq!(window.runtime.focused(), Some("terminal-input-1"));
    window.enter();
    window.wait("new shell", |w| w.grid_of(1).text().contains("again"));
}

#[test]
fn a_code_or_a_signal_is_named() {
    for (script, message) in [
        ("exit 3", "The shell ended with code 3."),
        ("kill -TERM $$", "The shell ended by signal 15."),
    ] {
        let mut window = Window::sh(script);
        window.wait("exit notice", |w| w.has("shell-exit"));
        assert_eq!(window.name("shell-exit"), message);
        assert!(window.texts().contains("Exited "));
    }
}

#[test]
fn a_hidden_tab_still_reports_its_exit() {
    let mut window = Window::tabs(&["echo hi; sleep 0.5; exit 0", "read line"]);
    window.see("hi");
    window.chord("t");
    window.wait("done", |w| w.texts().contains("1 done"));
    window.press("session-0");
    assert!(window.has("shell-exit"));
}

#[test]
fn a_fallback_shell_is_announced_in_its_tab() {
    let window = Window::launching(|| {
        Ok(Launch {
            options: sh("read line"),
            fallback: true,
        })
    });
    assert_eq!(
        window.name("shell-fallback"),
        "rush was not found at ~/.local/bin/rush or on PATH. This tab uses /bin/sh."
    );
}

#[test]
fn a_tab_takes_the_size_of_the_window_when_it_is_shown_again() {
    let mut window = Window::tabs(&["read line"]);
    let before = window.grid_of(0).columns();
    window.chord("t");
    assert_eq!(window.grid_of(1).columns(), before);
    window.size = (800., 600.);
    window.draw();
    window.draw();
    let narrow = window.grid_of(1).columns();
    assert!(narrow < before);
    window.press("session-0");
    assert_eq!(window.grid_of(0).columns(), narrow);
}

#[test]
fn a_dismissed_notice_stays_away_from_its_tab_only() {
    let mut window = Window::launching(|| {
        Ok(Launch {
            options: sh("exit 0"),
            fallback: true,
        })
    });
    window.wait("exit notice", |w| w.has("shell-exit"));
    window.press("shell-exit-dismiss");
    assert!(!window.has("shell-exit"));
    window.press("shell-fallback-dismiss");
    assert!(!window.has("shell-fallback"));
    window.chord("t");
    assert!(window.has("shell-fallback"), "a new tab says it again");
}

#[test]
fn typing_after_a_notice_is_closed_reaches_the_program() {
    let mut window = Window::launching(|| {
        Ok(Launch {
            options: sh("read line; echo \"got:$line\"; read line"),
            fallback: true,
        })
    });
    window.press("shell-fallback-dismiss");
    assert_eq!(window.runtime.focused(), Some("terminal-input-0"));
    window.type_text("hangar");
    window.enter();
    window.see("got:hangar");
}

#[test]
fn closing_the_window_ends_stubborn_shells_together() {
    // Each shell ignores SIGHUP, so each takes the half second until SIGKILL.
    let mut window = Window::tabs(&["trap '' HUP; echo \"pid:$$.\"; while :; do sleep 1; done"]);
    let mut pids = Vec::new();
    for tab in 0..4 {
        if tab > 0 {
            window.chord("t");
        }
        window.wait("pid", |w| w.grid_of(tab).text().contains("pid:"));
        pids.push(pid_on(&window.grid_of(tab)));
    }
    let start = Instant::now();
    drop(window);
    let took = start.elapsed();
    // One after the other would be two seconds.
    assert!(took < Duration::from_millis(1500), "it took {took:?}");
    for pid in pids {
        assert!(!alive(&pid), "shell {pid} is still there");
    }
}

#[test]
fn the_failed_screen_can_try_again_and_close_the_tab() {
    let tries = Cell::new(0);
    let mut window = Window::launching(move || {
        tries.set(tries.get() + 1);
        match tries.get() {
            1 => Err("not yet".to_owned()),
            _ => Ok(Launch {
                options: sh("echo up; read line"),
                fallback: false,
            }),
        }
    });
    window.press("try-again");
    assert!(!window.has("try-again"));
    window.wait("shell", |w| w.has("terminal-grid-1"));
    window.wait("output", |w| w.grid_of(1).text().contains("up"));

    let mut window = Window::open(Err("never".to_owned()));
    window.press("failed-close");
    assert!(window.has("session-0") && !window.has("session-1"));
    assert!(window.has("try-again"), "the last tab is replaced");
}
