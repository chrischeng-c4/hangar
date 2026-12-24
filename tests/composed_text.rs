//! Text that an input method composes, drawn in the cells of the terminal
//! (issue 225). The events go through the Surface runtime as the native host
//! sends them. The rules are in `docs/terminal-input-and-rendering.md`, "Text
//! being composed", and the letters a to e are the rows of the artboard.

mod support;

use std::time::Duration;

use serde_json::json;
use support::slow_app::{self, App};
use support::*;
use surface::{Cell, CellCursorShape, CellFlags, CellGrid, Color, Rect};
use surface_app::{Event, GesturePhase, ImeEvent, MagnifyInput, Modifiers, ScrollInput};

/// The colors of the theme (`src/look.rs`, which is private).
const FOREGROUND: Color = Color::rgb(0xe1, 0xe8, 0xec);
const BACKGROUND: Color = Color::rgb(0x09, 0x11, 0x15);
const SELECTION: Color = Color::rgb(0x26, 0x4f, 0x78);
const CURSOR: Color = Color::rgb(0x38, 0xbd, 0xf8);

/// A cell of the grid in the harness, in pixels.
const CELL: (f32, f32) = (8., 17.);

/// Composes `text`, with the part that the input method names, in bytes.
fn compose(window: &mut Window, text: &str, marked: Option<(usize, usize)>) {
    window.ime(ImeEvent::Preedit {
        text: text.to_owned(),
        selection: marked,
    });
}

/// Confirms as the native host does: an empty preedit, then the text.
fn confirm(window: &mut Window, text: &str) {
    window.preedit("");
    window.ime(ImeEvent::Commit(text.to_owned()));
}

fn cursor(window: &Window) -> (u32, u32) {
    let cursor = window.grid().cursor_state().expect("a cursor");
    (cursor.column, cursor.row)
}

/// The column of each character of `text` in a row, from `from` on.
fn columns_of(grid: &CellGrid, row: u32, from: u32, text: &str) -> Vec<u32> {
    let cells = grid.row(row);
    let mut at = from as usize;
    text.chars()
        .map(|character| {
            let found = cells[at..]
                .iter()
                .position(|cell| cell.character == character)
                .unwrap_or_else(|| panic!("no {character} in {:?}", grid.text()));
            at += found + 1;
            (at - 1) as u32
        })
        .collect()
}

/// The columns of a row whose cells are as `is` wants them.
fn columns_where(grid: &CellGrid, row: u32, is: impl Fn(&Cell) -> bool) -> Vec<u32> {
    let cells = grid.row(row).iter().enumerate();
    cells
        .filter(|(_, cell)| is(cell))
        .map(|(column, _)| column as u32)
        .collect()
}

fn underlined(grid: &CellGrid, row: u32) -> Vec<u32> {
    columns_where(grid, row, |cell| cell.flags.contains(CellFlags::UNDERLINE))
}

fn marked(grid: &CellGrid, row: u32) -> Vec<u32> {
    columns_where(grid, row, |cell| cell.background == SELECTION)
}

/// The thick underlines, relative to the top left of the grid.
fn thick(window: &Window) -> Vec<Rect> {
    let dom = window.runtime().dom();
    let layout = window.runtime().computed().expect("a layout");
    let (x, y) = window.origin_of(0);
    (0..)
        .map_while(|line| dom.by_id(&format!("terminal-composed-0-{line}")))
        .map(|id| {
            assert_eq!(dom.get(id).unwrap().style().background, CURSOR);
            let bounds = layout.nodes[id.index()].bounds;
            Rect::new(bounds.x - x, bounds.y - y, bounds.width, bounds.height)
        })
        .collect()
}

/// Where the candidate window opens, as a column and a row of the grid.
fn candidates(window: &Window) -> (f32, f32) {
    let (x, y) = window.origin_of(0);
    let caret = window.caret();
    assert!(caret.height > 0., "{caret:?}");
    ((caret.x - x) / CELL.0, (caret.y - y) / CELL.1)
}

/// A window with a prompt in its first row, whose program reads a line.
fn prompt() -> Window {
    let mut window = Window::sh("printf '> '; read line; read x");
    window.see(">");
    window
}

/// A window whose cursor is `back` cells before the end of a row, and `up`
/// rows above the last one. The row holds `text` at its left edge.
fn near_the_end(back: u16, up: u16, text: &str) -> Window {
    // The size is asked for after Enter: the window has given it by then.
    let mut window = Window::sh(&format!(
        "stty -echo; echo ready; read go; stty echo; set -- $(stty size); printf '\\033[2J'; \
         printf \"\\033[$(($1 - {up}));1H{text}\\033[$(($1 - {up}));$(($2 - {back} + 1))H\"; \
         read line; read x"
    ));
    window.see("ready");
    window.enter();
    window.until("the cursor", |grid| {
        grid.cursor_state()
            .is_some_and(|c| c.column + u32::from(back) == grid.columns())
    });
    window
}

#[test]
fn the_cursor_goes_behind_each_step_of_a_zhuyin_syllable() {
    let mut window = prompt();
    assert_eq!(cursor(&window), (2, 0));
    // A symbol takes two cells, a tone mark one, a chosen character two.
    for (text, column) in [
        ("ㄓ", 4),
        ("ㄓㄨ", 6),
        ("ㄓㄨㄥ", 8),
        ("ㄓㄨㄥˋ", 9),
        ("重", 4),
        ("重ㄕ", 6),
        ("重試", 6),
        ("重", 4),
    ] {
        window.preedit(text);
        assert_eq!(cursor(&window), (column, 0), "behind {text}");
        let grid = window.grid();
        assert_eq!(grid.text().trim_end(), format!("> {text}"));
        assert_eq!(underlined(&grid, 0), (2..column).collect::<Vec<_>>());
        // a: the candidate window is at the start of the text.
        assert_eq!(candidates(&window), (2., 0.), "{text}");
    }
}

#[test]
fn each_tone_mark_takes_one_cell() {
    let mut window = prompt();
    for mark in ["ˊ", "ˇ", "ˋ", "˙"] {
        window.preedit(mark);
        assert_eq!(cursor(&window), (3, 0), "{mark}");
        assert!(!window.grid().row(0)[2].flags.contains(CellFlags::WIDE));
    }
}

#[test]
fn chinese_takes_two_cells_and_latin_one() {
    let mut window = prompt();
    window.preedit("看一下 PR 今");
    let grid = window.grid();
    assert_eq!(
        columns_of(&grid, 0, 2, "看一下 PR 今"),
        [2, 4, 6, 8, 9, 10, 11, 12]
    );
    for column in [2, 4, 6, 12] {
        let cells = grid.row(0);
        assert!(cells[column].flags.contains(CellFlags::WIDE));
        assert_eq!(cells[column + 1].character, '\0');
    }
    for column in [8, 9, 10, 11] {
        assert!(!grid.row(0)[column].flags.contains(CellFlags::WIDE));
    }
    assert_eq!(cursor(&window), (14, 0));
}

#[test]
fn composed_cells_have_the_colors_of_the_terminal_and_a_thin_underline() {
    let mut window = prompt();
    window.preedit("看 PR");
    let grid = window.grid();
    for cell in &grid.row(0)[2..7] {
        assert_eq!((cell.foreground, cell.background), (FOREGROUND, BACKGROUND));
        assert!(!cell.flags.contains(CellFlags::INVERSE));
    }
    assert_eq!(underlined(&grid, 0), [2, 3, 4, 5, 6]);
    assert!(thick(&window).is_empty());
}

/// b: the part that is changed has another background and a thick underline.
#[test]
fn the_named_part_is_marked_and_the_cursor_is_at_its_start() {
    let mut window = prompt();
    let text = "看一下 PR 今天的紀錄";
    let from = text.find('今').unwrap();
    compose(&mut window, text, Some((from, from + "今天".len())));
    let grid = window.grid();
    assert_eq!(marked(&grid, 0), [12, 13, 14, 15]);
    let thin: Vec<u32> = (2..12).chain(16..22).collect();
    assert_eq!(underlined(&grid, 0), thin);
    let cells = grid.row(0);
    assert!(cells[12..16].iter().all(|c| c.foreground == FOREGROUND));
    let lines = thick(&window);
    assert_eq!(lines.len(), 1);
    assert_eq!((lines[0].x, lines[0].width), (12. * 8., 4. * 8.));
    assert!(lines[0].height >= 2. && lines[0].y + lines[0].height <= CELL.1);
    assert_eq!(cursor(&window), (12, 0));
    assert_eq!(candidates(&window), (12., 0.));

    // The next part, and then none: a cursor in the middle.
    let from = text.find('紀').unwrap();
    compose(&mut window, text, Some((from, text.len())));
    assert_eq!(marked(&window.grid(), 0), [18, 19, 20, 21]);
    assert_eq!((cursor(&window), candidates(&window)), ((18, 0), (18., 0.)));
    compose(&mut window, text, Some((from, from)));
    let grid = window.grid();
    assert!(marked(&grid, 0).is_empty() && thick(&window).is_empty());
    assert_eq!(underlined(&grid, 0), (2..22).collect::<Vec<_>>());
    assert_eq!(cursor(&window), (18, 0));
}

#[test]
fn no_cursor_is_drawn_when_the_input_method_hides_it() {
    let mut window = prompt();
    compose(&mut window, "看", None);
    assert!(window.grid().cursor_state().is_none());
    assert_eq!(underlined(&window.grid(), 0), [2, 3]);
    window.ime(ImeEvent::Cancel);
    assert_eq!(cursor(&window), (2, 0));
}

#[test]
fn the_cursor_keeps_the_shape_that_the_program_set() {
    for (code, shape) in [
        (2, CellCursorShape::Block),
        (4, CellCursorShape::Underline),
        (6, CellCursorShape::Bar),
    ] {
        let mut window = Window::sh(&format!("printf '\\033[{code} q> '; read x"));
        window.see(">");
        window.preedit("看");
        let cursor = window.grid().cursor_state().expect("a cursor");
        assert_eq!((cursor.shape, cursor.column), (shape, 4));
        assert_eq!(cursor.color, CURSOR);
    }
}

/// Agent interfaces hide the cursor and draw their own, as an inverse cell.
#[test]
fn a_program_that_hides_its_cursor_gets_one_while_text_is_composed() {
    let mut window = Window::sh("printf '> \\033[7mT\\033[27mry this\\033[3G\\033[?25l'; read x");
    window.see("Try this");
    window.draw();
    assert!(window.grid().cursor_state().is_none());
    window.preedit("看");
    let state = window.grid().cursor_state().expect("a cursor");
    assert_eq!((state.column, state.shape), (4, CellCursorShape::Block));
    let grid = window.grid();
    assert!(grid.row(0)[..8]
        .iter()
        .all(|cell| !cell.flags.contains(CellFlags::INVERSE)));
    window.ime(ImeEvent::Cancel);
    assert!(window.grid().cursor_state().is_none());
}

/// c: the composed cells and the cursor cover the program's text, the rest
/// stays where it is.
#[test]
fn text_behind_the_cursor_is_covered_and_comes_back() {
    let mut window = Window::sh("printf '> Try \"how do I\"\\033[3G'; read x");
    let before = window.see("how do I");
    window.preedit("修一");
    let grid = window.grid();
    // Four cells of text, one of the cursor.
    assert_eq!(grid.text().trim_end(), "> 修一 how do I\"");
    assert_eq!(cursor(&window), (6, 0));
    assert_eq!(grid.row(0)[7..], before.row(0)[7..]);
    // A cursor inside the text covers nothing more.
    compose(&mut window, "修一", Some((0, 0)));
    assert_eq!(window.grid().text().trim_end(), "> 修一\"how do I\"");
    window.ime(ImeEvent::Cancel);
    assert_eq!(window.grid(), before);
}

/// Half of a wide character cannot be drawn, so the other half gets blank.
#[test]
fn a_wide_character_that_is_covered_by_half_is_not_drawn() {
    let mut window = Window::sh("printf '中文字\\r'; read x");
    window.until("the cursor", |grid| {
        grid.text().contains("中文字") && grid.cursor_state().is_some_and(|c| c.column == 0)
    });
    // Over 中 and the first half of 文. No cursor covers the other half.
    compose(&mut window, "abc", None);
    let grid = window.grid();
    let cells = grid.row(0);
    assert_eq!(grid.text().trim_end(), "abc 字");
    assert_eq!((cells[3].character, cells[4].character), (' ', '字'));
    assert!(!cells[3].flags.contains(CellFlags::WIDE));
}

/// d: a wide character that does not fit leaves the last cell blank.
#[test]
fn the_text_goes_on_in_the_next_row_from_the_left_edge() {
    let mut window = near_the_end(5, 3, "$");
    let columns = window.grid().columns();
    let (start, row) = cursor(&window);
    window.preedit("並加上重試");
    let grid = window.grid();
    assert_eq!(columns_of(&grid, row, start, "並加"), [start, start + 2]);
    let last = &grid.row(row)[columns as usize - 1];
    assert_eq!((last.character, last.background), (' ', BACKGROUND));
    assert!(!last.flags.contains(CellFlags::UNDERLINE));
    assert_eq!(columns_of(&grid, row + 1, 0, "上重試"), [0, 2, 4]);
    assert_eq!(cursor(&window), (6, row + 1));
    // The start of the text in the row of the cursor.
    assert_eq!(candidates(&window), (0., (row + 1) as f32));
}

#[test]
fn a_named_part_over_two_rows_has_a_thick_underline_in_each() {
    let mut window = near_the_end(4, 3, "$");
    let (start, row) = cursor(&window);
    let text = "一二三四";
    compose(&mut window, text, Some((3, 9)));
    let grid = window.grid();
    assert_eq!(marked(&grid, row), [start + 2, start + 3]);
    assert_eq!(marked(&grid, row + 1), [0, 1]);
    let lines = thick(&window);
    let places: Vec<_> = lines.iter().map(|l| (l.x / 8., l.width / 8.)).collect();
    assert_eq!(places, [((start + 2) as f32, 2.), (0., 2.)]);
    assert!((lines[1].y - lines[0].y - CELL.1).abs() < 0.01);
    assert_eq!(cursor(&window), (start + 2, row));
    assert_eq!(candidates(&window), ((start + 2) as f32, row as f32));
}

/// The cursor behind a full row is at the start of the next one.
#[test]
fn a_cursor_behind_a_full_row_is_in_the_next_one() {
    let mut window = near_the_end(4, 3, "$");
    let (_, row) = cursor(&window);
    window.preedit("一二");
    assert_eq!(cursor(&window), (0, row + 1));
}

/// d: at the bottom the whole text is drawn higher, and nothing is moved.
#[test]
fn text_that_passes_the_last_row_is_drawn_higher() {
    let mut window = near_the_end(4, 0, "last");
    let before = window.grid();
    let (start, row) = cursor(&window);
    assert_eq!(row + 1, before.rows());
    window.preedit("一");
    assert_eq!(cursor(&window), (start + 2, row), "it still fits");
    window.preedit("一二三");
    let grid = window.grid();
    assert_eq!(
        columns_of(&grid, row - 1, start, "一二"),
        [start, start + 2]
    );
    assert_eq!(columns_of(&grid, row, 0, "三"), [0]);
    assert_eq!(cursor(&window), (2, row));
    // The rest of the last row is the program's.
    assert!(grid.row(row)[3..start as usize] == before.row(row)[3..start as usize]);
    window.ime(ImeEvent::Cancel);
    assert_eq!(window.grid(), before);
}

/// A full last row needs no other one when no cursor is behind it.
#[test]
fn text_that_fills_the_last_row_stays_in_it() {
    let mut window = near_the_end(4, 0, "$");
    let (start, row) = cursor(&window);
    for marked in [Some((3, 6)), Some((3, 3)), None] {
        compose(&mut window, "一二", marked);
        assert_eq!(
            columns_of(&window.grid(), row, start, "一二"),
            [start, start + 2],
            "{marked:?}"
        );
    }
    // With the cursor behind it, the row goes up.
    window.preedit("一二");
    assert_eq!(cursor(&window), (0, row));
    assert_eq!(columns_of(&window.grid(), row - 1, start, "一二")[0], start);
}

/// The row above can have a wide character where the text starts now.
#[test]
fn text_that_is_drawn_higher_covers_a_wide_character_by_half() {
    let mut window = near_the_end(4, 0, "\\033[A\\033[$(($2 - 4))G字");
    let (start, row) = cursor(&window);
    let before = window.grid();
    let first = start as usize - 1;
    assert_eq!(before.row(row - 1)[first].character, '字');
    window.preedit("一二三");
    let grid = window.grid();
    let cells = grid.row(row - 1);
    assert_eq!(
        (cells[first].character, cells[first + 1].character),
        (' ', '一')
    );
    assert!(!cells[first].flags.contains(CellFlags::WIDE));
    window.ime(ImeEvent::Cancel);
    assert_eq!(window.grid(), before);
}

/// More text than the screen has cells: the row of the cursor stays in view.
#[test]
fn text_that_is_longer_than_the_screen_keeps_its_cursor_in_view() {
    let mut window = prompt();
    let (columns, rows) = (window.grid().columns(), window.grid().rows());
    let text = "字".repeat((columns * (rows + 2) / 2) as usize);
    window.preedit(&text);
    assert_eq!(cursor(&window).1, rows - 1);
    compose(&mut window, &text, Some((0, 0)));
    assert_eq!(cursor(&window), (2, 0));
    assert_eq!(window.grid().row(rows - 1)[0].character, '字');
    window.ime(ImeEvent::Cancel);
    assert_eq!(window.grid().text().trim_end(), ">");
}

/// Marks without a width of their own stay with their letter, as in the
/// terminal. A line break is not a cell.
#[test]
fn marks_without_a_width_stay_with_their_letter() {
    let mut window = prompt();
    window.preedit("e\u{301}\nx");
    let grid = window.grid();
    let cells = grid.row(0);
    assert_eq!(
        (cells[2].character, cells[2].extra()),
        ('e', Some("\u{301}"))
    );
    assert_eq!(cells[3].character, 'x');
    assert_eq!(cursor(&window), (4, 0));
    window.preedit("\u{301}");
    assert_eq!(window.grid().row(0)[2].extra(), Some("\u{301}"));
    assert_eq!(cursor(&window), (3, 0));
}

/// e: each character stays where it was when the program echoes it.
#[test]
fn the_characters_stay_in_their_cells_after_enter() {
    let mut window = Window::sh("printf '> '; read line; read x");
    window.see(">");
    let text = "請看一下 PR 今天的紀錄";
    window.preedit(text);
    let composed = window.grid();
    let end = cursor(&window);
    confirm(&mut window, text);
    let grid = window.see(text);
    assert_eq!(
        columns_of(&grid, 0, 2, text),
        columns_of(&composed, 0, 2, text)
    );
    assert!(underlined(&grid, 0).is_empty() && marked(&grid, 0).is_empty());
    assert_eq!(cursor(&window), end);
}

#[test]
fn the_characters_stay_in_their_cells_over_the_end_of_a_row() {
    let mut window = near_the_end(5, 3, "$");
    let (start, row) = cursor(&window);
    let text = "並加上重試";
    window.preedit(text);
    let composed = window.grid();
    confirm(&mut window, text);
    let grid = window.see("上重試");
    for (row, from, part) in [(row, start, "並加"), (row + 1, 0, "上重試")] {
        assert_eq!(
            columns_of(&grid, row, from, part),
            columns_of(&composed, row, from, part)
        );
    }
}

/// At the bottom the text is drawn higher, and the terminal scrolls by as many
/// rows when it gets the text.
#[test]
fn the_characters_stay_in_their_cells_when_the_terminal_scrolls() {
    let mut window = near_the_end(5, 0, "$");
    let (start, row) = cursor(&window);
    let text = "並加上重試";
    window.preedit(text);
    let composed = window.grid();
    confirm(&mut window, text);
    let grid = window.see("上重試");
    for (row, from, part) in [(row - 1, start, "並加"), (row, 0, "上重試")] {
        assert_eq!(
            columns_of(&grid, row, from, part),
            columns_of(&composed, row, from, part)
        );
    }
    assert_eq!(cursor(&window), (6, row));
}

/// Nothing is sent before Enter, and then only the confirmed text.
#[test]
fn only_the_confirmed_text_is_sent() {
    let mut window =
        Window::sh("stty -echo -icanon; echo ready; head -c 7 | od -An -tx1; echo end; read x");
    window.see("ready");
    for step in ["ㄋ", "ㄋㄧ", "ㄋㄧˇ", "你", "你ㄏ", "你好"] {
        window.preedit(step);
    }
    compose(&mut window, "你好", Some((0, 3)));
    confirm(&mut window, "你好");
    window.type_text(".");
    window.wait("the dump", |w| w.grid().text().contains("end"));
    let screen = window.grid().text();
    let dump = screen.split("ready").nth(1).unwrap();
    let bytes: Vec<&str> = dump
        .split("end")
        .next()
        .unwrap()
        .split_whitespace()
        .collect();
    assert_eq!(bytes, ["e4", "bd", "a0", "e5", "a5", "bd", "2e"]);
}

#[test]
fn a_cancel_leaves_nothing() {
    let mut window = prompt();
    let before = window.grid();
    for cancel in [
        ImeEvent::Cancel,
        ImeEvent::Preedit {
            text: String::new(),
            selection: None,
        },
    ] {
        compose(&mut window, "看一下", Some((0, 3)));
        assert_ne!(window.grid(), before);
        window.ime(cancel);
        assert_eq!(window.grid(), before);
        assert!(thick(&window).is_empty());
        assert_eq!(candidates(&window), (2., 0.));
    }
}

#[test]
fn a_change_of_the_tab_leaves_nothing_in_either() {
    let script = "printf '> '; read line; read x";
    let mut window = Window::tabs(&[script, script]);
    window.see(">");
    window.chord("t");
    window.wait("second tab", |w| w.grid_of(1).text().contains('>'));
    let second = window.grid_of(1);
    window.press("session-0");
    let first = window.grid();
    compose(&mut window, "看一下", Some((0, 3)));
    assert_ne!(window.grid(), first);

    window.press("session-1");
    assert_eq!(window.grid_of(1), second);
    window.press("session-0");
    assert_eq!(window.grid(), first);
    assert!(thick(&window).is_empty());
}

/// Output of the program goes on under the text, which follows its cursor.
#[test]
fn output_while_text_is_composed_keeps_it_at_the_cursor() {
    let scratch = Scratch::new("composed-output");
    let gate = scratch.0.join("go");
    let mut options = sh(
        "printf 'one> '; while [ ! -e \"$GATE\" ]; do sleep 0.02; done; \
         printf '\\nsecond> '; read x",
    );
    options.env.push(("GATE".into(), gate.clone().into()));
    let mut window = Window::open(Ok(options));
    window.see("one>");
    window.preedit("看");
    assert_eq!(window.grid().text().trim_end(), "one> 看");
    std::fs::write(&gate, "").unwrap();
    window.see("second>");
    window.until("the text at the new place", |grid| {
        grid.text().trim_end() == "one>\nsecond> 看"
    });
    assert_eq!(cursor(&window), (10, 1));
}

/// The field draws nothing of its own: the letters would be there twice, at
/// other places.
#[test]
fn the_hidden_field_paints_nothing_that_can_be_seen() {
    let mut window = prompt();
    compose(&mut window, "看一下", Some((3, 6)));
    let id = window.runtime().dom().by_id("terminal-input-0").unwrap();
    let node = window.runtime().dom().get(id).unwrap();
    assert_eq!(node.style().foreground.3, 0);
    // Room for the caret only: the mark of the field is outside of it.
    let layout = window.runtime().computed().unwrap();
    assert!(layout.nodes[id.index()].bounds.width <= 2.);
}

/// The view is in the history, so the cursor is not in it: the text is at the
/// top left, where the field always was then.
#[test]
fn text_composed_in_the_history_is_at_the_top_left() {
    let mut window = Window::sh("seq 1 200; printf 'end> '; read x");
    window.see("end>");
    window.draw();
    let (x, y) = window.origin_of(0);
    window
        .runtime_mut()
        .dispatch_scroll_input(ScrollInput {
            position: (x + 20., y + 20.),
            delta: (0., -400.),
            modifiers: Modifiers::default(),
        })
        .unwrap();
    window.draw();
    assert!(!window.grid().text().contains("end>"));
    let before = window.grid();
    window.preedit("看");
    assert_eq!(columns_of(&window.grid(), 0, 0, "看"), [0]);
    assert_eq!(cursor(&window), (2, 0));
    window.ime(ImeEvent::Cancel);
    assert_eq!(window.grid(), before);
}

/// The row of the buttons of the first command, counted from the top.
fn buttons(window: &Window) -> u32 {
    let runtime = window.runtime();
    let id = runtime.dom().by_id("bang-overlay-0-0").expect("buttons");
    let bounds = runtime.computed().unwrap().nodes[id.index()].bounds;
    ((bounds.y - window.origin_of(0).1) / CELL.1).floor() as u32
}

/// The buttons of a command look for another free row, as they do when the
/// program writes at the end of the row of the command. A composed space is
/// text too.
#[test]
fn the_buttons_of_a_command_do_not_cover_the_text() {
    let mut window = near_the_end(4, 0, "\\033[A  ! echo demo");
    let (_, row) = cursor(&window);
    assert_eq!(buttons(&window), row - 1);
    // It is drawn one row higher, at the end of the row of the command.
    for text in ["一二三", "    a"] {
        window.preedit(text);
        assert_eq!(buttons(&window), row, "{text:?}");
        window.ime(ImeEvent::Cancel);
        assert_eq!(buttons(&window), row - 1);
    }
}

/// The command fills its row, so its buttons are in the free row under it.
#[test]
fn the_buttons_of_a_command_do_not_cover_the_cursor_behind_the_text() {
    let command = format!("\\033[A  ! echo {}", "a".repeat(68));
    let mut window = near_the_end(14, 0, &command);
    let (start, row) = cursor(&window);
    assert_eq!(buttons(&window), row);
    // Only the cursor is where the buttons are.
    window.preedit("看");
    assert_eq!(cursor(&window), (start + 2, row));
    assert_eq!(buttons(&window), row - 2);
    window.ime(ImeEvent::Cancel);
    assert_eq!(buttons(&window), row);
}

#[test]
fn a_window_that_loses_the_focus_ends_the_text_and_sends_nothing() {
    let mut window =
        Window::sh("stty -echo -icanon; echo ready; head -c 1 | od -An -tx1; echo end; read x");
    window.see("ready");
    let before = window.grid();
    compose(&mut window, "看一下", Some((0, 3)));
    window.runtime_mut().window_deactivated().unwrap();
    window.draw();
    assert_eq!(window.grid(), before);
    assert!(thick(&window).is_empty());

    window.runtime_mut().window_activated().unwrap();
    window.draw();
    assert_eq!(window.grid(), before);
    // The first byte that the program gets is the next key.
    window.type_text("z");
    let screen = window.see("end").text();
    assert!(screen.contains("7a"), "{screen}");
}

/// A program with a screen of its own starts or ends meanwhile.
#[test]
fn the_other_screen_of_the_terminal_keeps_the_text_at_the_cursor() {
    let scratch = Scratch::new("composed-screens");
    let gates = ["in", "out"].map(|name| scratch.0.join(name));
    let mut options = sh(
        "wait_for() { while [ ! -e \"$1\" ]; do sleep 0.02; done; }; \
         printf 'one> '; wait_for \"$IN\"; printf '\\033[?1049h\\033[2;1Hfull> '; \
         wait_for \"$OUT\"; printf '\\033[?1049l'; read x",
    );
    options.env.push(("IN".into(), gates[0].clone().into()));
    options.env.push(("OUT".into(), gates[1].clone().into()));
    let mut window = Window::open(Ok(options));
    window.see("one>");
    window.preedit("看");
    for (gate, screen, at) in [
        (None, "one> 看", (7, 0)),
        (Some(&gates[0]), "\nfull> 看", (8, 1)),
        (Some(&gates[1]), "one> 看", (7, 0)),
    ] {
        if let Some(gate) = gate {
            std::fs::write(gate, "").unwrap();
        }
        window.until(screen, |grid| grid.text().trim_end() == screen);
        assert_eq!(cursor(&window), at);
    }
    window.ime(ImeEvent::Cancel);
    assert_eq!(window.grid().text().trim_end(), "one>");
}

/// What another program sends into the tab goes there at once, and the text
/// that is not confirmed is no part of it.
#[test]
fn a_message_into_the_tab_does_not_take_the_text_with_it() {
    let mut app = App::open("composed-send");
    app.settle();
    let compose = |app: &mut App, event| {
        let id = "terminal-input-0".to_owned();
        let runtime = app.harness.runtime_mut();
        runtime.dispatch(Event::ImeFor { id, event }).unwrap();
        app.harness.draw();
    };
    let preedit = |text: &str| ImeEvent::Preedit {
        text: text.into(),
        selection: Some((text.len(), text.len())),
    };
    compose(&mut app, preedit("看"));
    assert_eq!(slow_app::grid(&app.harness, 0).trim_end(), "ready\n看");
    let line = json!({"session_id": 0, "text": "one", "enter": true});
    app.call("tab.send", line);
    slow_app::wait(&mut app.harness, "the message", |harness| {
        slow_app::grid(harness, 0).trim_end() == "ready\ngot-one\n看"
    });
    compose(&mut app, preedit(""));
    compose(&mut app, ImeEvent::Commit("好".into()));
    app.call(
        "tab.send",
        json!({"session_id": 0, "text": "", "enter": true}),
    );
    slow_app::wait(&mut app.harness, "the text", |harness| {
        slow_app::grid(harness, 0).trim_end() == "ready\ngot-one\ngot-好"
    });
}

#[test]
fn another_size_of_the_font_or_the_window_keeps_the_text_in_the_cells() {
    let mut window = prompt();
    compose(&mut window, "看一下", Some((3, 6)));
    // The shortcuts for it belong to the input method now, a pinch does not.
    let (x, y) = window.origin_of(0);
    let pinch = |window: &mut Window, delta| {
        for (phase, delta) in [(GesturePhase::Started, delta), (GesturePhase::Ended, 0.)] {
            let input = MagnifyInput {
                position: (x + 50., y + 50.),
                delta,
                phase,
            };
            window.runtime_mut().dispatch_magnify(input).unwrap();
        }
        window.draw();
        window.draw();
    };
    pinch(&mut window, 0.3);
    let grid = window.grid();
    assert!(grid.row_height() > CELL.1, "{}", grid.row_height());
    assert_eq!(grid.text().trim_end(), "> 看一下");
    let line = thick(&window)[0];
    assert_eq!((line.y / grid.row_height()).floor(), 0.);
    let width = line.width / 2.;
    assert!((line.x - 4. * width).abs() < 0.01, "{line:?}");
    let caret = window.caret().x - window.origin_of(0).0;
    assert!((caret - 4. * width).abs() < 0.01, "{caret}");

    pinch(&mut window, -0.3);
    window.resize(900., 500.);
    assert_eq!(window.grid().text().trim_end(), "> 看一下");
    assert_eq!(marked(&window.grid(), 0), [4, 5]);
    assert_eq!(candidates(&window), (4., 0.));
}

#[test]
fn a_tab_that_closes_while_text_is_composed_leaves_nothing() {
    let script = "printf '> '; read line; read x";
    let mut window = Window::tabs_with_undo_grace(&[script, script], Duration::ZERO);
    window.see(">");
    window.chord("t");
    window.wait("second tab", |w| w.grid_of(1).text().contains('>'));
    window.ime_for(
        "terminal-input-1",
        ImeEvent::Preedit {
            text: "看一下".into(),
            selection: Some((9, 9)),
        },
    );
    assert!(window.grid_of(1).text().contains("看一下"));
    window.press("close-1");
    window.wait("the first tab", |w| w.has("terminal-grid-0"));
    assert_eq!(window.grid().text().trim_end(), ">");
    assert!(!window.composing());
}
