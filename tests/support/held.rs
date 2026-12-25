//! The pointer over the terminal with ⌘ held, for the tests of links. A script
//! stands in for `/usr/bin/open`.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use surface::{CellFlags, CellGrid, Rect};
use surface_app::{CursorStyle, Modifiers, PointerButton, PointerInput, PointerPhase, Runtime};
use weave_desktop::WeaveApp;

use super::slow_app::empty_home;
use super::Window;

pub const NONE: Modifiers = Modifiers {
    shift: false,
    control: false,
    alt: false,
    meta: false,
};
pub const COMMAND: Modifiers = Modifiers { meta: true, ..NONE };
/// Long enough for an answer that must not come.
pub const A_WHILE: Duration = Duration::from_millis(400);

/// An empty home folder, and a program that notes what it is told to open: one
/// file for each test binary.
pub fn opened() -> &'static PathBuf {
    static LOG: OnceLock<PathBuf> = OnceLock::new();
    empty_home();
    LOG.get_or_init(|| {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(env!("CARGO_CRATE_NAME"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (log, program) = (dir.join("opened"), dir.join("open"));
        let script = format!("#!/bin/sh\necho \"$*\" >> '{}'\n", log.display());
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(&log, "").unwrap();
        std::env::set_var("RUSTERM_OPEN_PROGRAM", &program);
        log
    })
}

pub fn was_opened(what: &str) -> bool {
    let log = std::fs::read_to_string(opened()).unwrap();
    log.lines().any(|line| line.ends_with(what))
}

pub fn window(script: &str) -> Window {
    opened();
    let mut window = Window::sh(script);
    window.see("READY");
    // The program gets the size of the window a moment later.
    window.settle(Duration::from_millis(300));
    window.draw();
    window
}

/// The middle of a cell of the shown terminal, in the window.
pub fn place(runtime: &Runtime<WeaveApp>, tab: u64, column: u32, row: u32) -> (f32, f32) {
    let dom = runtime.dom();
    let node = dom.by_id(&format!("terminal-grid-{tab}")).expect("a grid");
    let bounds = runtime.computed().expect("a layout").nodes[node.index()].bounds;
    let grid = dom.get(node).unwrap().cell_grid_value().unwrap();
    let height = bounds.height / grid.rows() as f32;
    (
        bounds.x + (column as f32 + 0.5) * 8.,
        bounds.y + (row as f32 + 0.5) * height.floor(),
    )
}

pub fn event(
    runtime: &mut Runtime<WeaveApp>,
    phase: PointerPhase,
    position: (f32, f32),
    modifiers: Modifiers,
) {
    let pressed = matches!(phase, PointerPhase::Down | PointerPhase::Up);
    runtime
        .dispatch_pointer_input(PointerInput {
            phase,
            button: pressed.then_some(PointerButton::Primary),
            position,
            bounds: Rect::default(),
            modifiers,
            click_count: u32::from(phase == PointerPhase::Down) as _,
        })
        .expect("the pointer is taken");
}

/// Moves the pointer to a cell of the first tab. As in the app, a change of
/// the keys is told before the move that carries them.
pub fn over(window: &mut Window, column: u32, row: u32, modifiers: Modifiers) {
    keys(window, modifiers);
    let at = place(window.runtime(), 0, column, row);
    event(window.runtime_mut(), PointerPhase::Move, at, modifiers);
    window.draw();
}

/// The keys change, and the pointer does not move.
pub fn keys(window: &mut Window, modifiers: Modifiers) {
    window.runtime_mut().dispatch_modifiers(modifiers).unwrap();
    window.draw();
}

pub fn cursor(window: &Window, column: u32, row: u32) -> CursorStyle {
    let (x, y) = place(window.runtime(), 0, column, row);
    window.runtime().cursor_at(x, y)
}

/// The underlined text of each row that has any.
pub fn underlined(grid: &CellGrid) -> Vec<String> {
    (0..grid.rows())
        .map(|row| {
            let line = grid.row(row).iter();
            line.filter(|cell| cell.flags.contains(CellFlags::UNDERLINE))
                .map(|cell| cell.character)
                .filter(|&c| c != '\0')
                .collect::<String>()
        })
        .filter(|text| !text.is_empty())
        .collect()
}

pub fn lines(window: &Window) -> Vec<String> {
    underlined(&window.grid())
}

/// Where `text` begins on the screen. Every character before it is narrow.
pub fn find(window: &Window, text: &str) -> (u32, u32) {
    let screen = window.grid().text();
    let mut rows = screen.lines().enumerate();
    let found = rows.find_map(|(row, line)| Some((line.find(text)? as u32, row as u32)));
    found.unwrap_or_else(|| panic!("no {text:?}:\n{screen}"))
}

pub const NOTHING: [&str; 0] = [];
