//! From a terminal snapshot to the character grid that Surface draws, and
//! the selection on it.

use surface::{CellCursor, CellCursorShape, CellFlags, CellGrid, CellMetrics, Color, FontFamily};

use crate::look;
use crate::terminal::{self, CursorShape, Position, Snapshot};

/// The cells from `anchor`, where the drag started, to `head`, both
/// included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Selection {
    pub anchor: Position,
    pub head: Position,
}

impl Selection {
    /// The first and the last selected cell.
    pub fn ordered(self) -> (Position, Position) {
        (self.anchor.min(self.head), self.anchor.max(self.head))
    }

    fn contains(self, at: Position) -> bool {
        let (start, end) = self.ordered();
        start <= at && at <= end
    }
}

/// The position of a visible row and column.
pub(crate) fn position(snapshot: &Snapshot, row: u16, column: u16) -> Position {
    Position {
        line: snapshot.history - snapshot.scroll_offset + usize::from(row),
        column,
    }
}

/// The row and column under a point, which is relative to the top left of
/// the grid. A point outside gives the nearest cell.
pub(crate) fn cell_at(snapshot: &Snapshot, cell: CellMetrics, x: f32, y: f32) -> (u16, u16) {
    let index = |at: f32, extent: f32, count: u16| {
        // A cast saturates, so a point left of or above the grid gives 0.
        ((at / extent) as u16).min(count.saturating_sub(1))
    };
    (
        index(y, cell.height, snapshot.size.rows),
        index(x, cell.width, snapshot.size.columns),
    )
}

/// The color of the 256 color palette.
fn indexed(index: u8) -> Color {
    match index {
        0..=15 => look::ANSI[usize::from(index)],
        16..=231 => {
            let level = |step: u8| if step == 0 { 0 } else { 55 + 40 * step };
            let cube = index - 16;
            Color::rgb(level(cube / 36), level(cube / 6 % 6), level(cube % 6))
        }
        232.. => {
            let gray = 8 + 10 * (index - 232);
            Color::rgb(gray, gray, gray)
        }
    }
}

fn resolve(color: terminal::Color, default: Color) -> Color {
    match color {
        terminal::Color::Default => default,
        terminal::Color::Indexed(index) => indexed(index),
        terminal::Color::Rgb(r, g, b) => Color::rgb(r, g, b),
    }
}

/// Two parts of `color` and one part of `toward`.
fn dim(color: Color, toward: Color) -> Color {
    let mix = |a: u8, b: u8| ((2 * u16::from(a) + u16::from(b)) / 3) as u8;
    Color::rgb(
        mix(color.0, toward.0),
        mix(color.1, toward.1),
        mix(color.2, toward.2),
    )
}

fn convert(cell: &terminal::Cell, selected: bool) -> surface::Cell {
    let mut foreground = resolve(cell.foreground, look::TERMINAL_FOREGROUND);
    let mut background = resolve(cell.background, look::TERMINAL_BACKGROUND);
    if cell.flags.contains(terminal::CellFlags::DIM) {
        foreground = dim(foreground, background);
    }
    // Surface has no italic.
    let mut flags = CellFlags::NONE;
    for (from, to) in [
        (terminal::CellFlags::BOLD, CellFlags::BOLD),
        (terminal::CellFlags::UNDERLINE, CellFlags::UNDERLINE),
        (terminal::CellFlags::INVERSE, CellFlags::INVERSE),
        (terminal::CellFlags::WIDE, CellFlags::WIDE),
        (terminal::CellFlags::STRIKETHROUGH, CellFlags::STRIKETHROUGH),
    ] {
        if cell.flags.contains(from) {
            flags |= to;
        }
    }
    if selected {
        // Surface swaps the two colors of an inverse cell, so the selection
        // goes on the side that is drawn behind the text.
        if flags.contains(CellFlags::INVERSE) {
            foreground = look::SELECTION;
        } else {
            background = look::SELECTION;
        }
    }
    surface::Cell::new(cell.character, foreground, background).flags(flags)
}

/// The grid for one screen. `None` for a screen without cells.
pub(crate) fn grid(snapshot: &Snapshot, selection: Option<Selection>) -> Option<CellGrid> {
    let columns = snapshot.size.columns;
    let mut cells = Vec::with_capacity(snapshot.cells.len());
    for row in 0..snapshot.size.rows {
        let line = snapshot.row(row);
        for (column, cell) in line.iter().enumerate() {
            let column = column as u16;
            let selected = selection.is_some_and(|selection| {
                let at = |column| selection.contains(position(snapshot, row, column));
                // Both halves of a wide character are selected together.
                at(column)
                    || (cell.flags.contains(terminal::CellFlags::WIDE) && at(column + 1))
                    || (cell.character == '\0' && column > 0 && at(column - 1))
            });
            cells.push(convert(cell, selected));
        }
    }
    // A program that ended takes no keys, so there is no cursor to show.
    let cursor = snapshot.cursor.filter(|_| snapshot.exit.is_none());
    let cursor = cursor.map(|cursor| CellCursor {
        column: u32::from(cursor.column),
        row: u32::from(cursor.row),
        shape: match cursor.shape {
            CursorShape::Block => CellCursorShape::Block,
            CursorShape::HollowBlock => CellCursorShape::HollowBlock,
            CursorShape::Bar => CellCursorShape::Bar,
            CursorShape::Underline => CellCursorShape::Underline,
        },
        color: look::CURSOR,
        text_color: look::TERMINAL_BACKGROUND,
    });
    let grid = CellGrid::new(u32::from(columns), u32::from(snapshot.size.rows), cells)?;
    Some(
        grid.font_family(FontFamily::Named(look::FONT_FAMILY.to_owned()))
            .font_size(look::FONT_SIZE)
            .line_height(look::LINE_HEIGHT)
            .cursor(cursor),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::{Cursor, Size};

    fn cell(character: char) -> terminal::Cell {
        terminal::Cell {
            character,
            foreground: terminal::Color::Default,
            background: terminal::Color::Default,
            flags: terminal::CellFlags::NONE,
        }
    }

    /// Two rows of four columns: `a中b` and `cd`.
    fn snapshot() -> Snapshot {
        let mut cells: Vec<terminal::Cell> = "a中\0bcd  ".chars().map(cell).collect();
        cells[1].flags = terminal::CellFlags::WIDE;
        Snapshot {
            size: Size {
                columns: 4,
                rows: 2,
            },
            cells: cells.into(),
            cursor: Some(Cursor {
                column: 2,
                row: 1,
                shape: CursorShape::Bar,
                blinking: false,
            }),
            cursor_cell: Some((2, 1)),
            title: None,
            bells: 0,
            alternate_screen: false,
            bracketed_paste: false,
            application_cursor: false,
            keyboard_flags: terminal::KeyboardFlags::NONE,
            history: 10,
            scroll_offset: 3,
            exit: None,
        }
    }

    fn selection(anchor: (usize, u16), head: (usize, u16)) -> Selection {
        let at = |(line, column)| Position { line, column };
        Selection {
            anchor: at(anchor),
            head: at(head),
        }
    }

    fn selected(grid: &CellGrid) -> Vec<bool> {
        grid.cells()
            .iter()
            .map(|cell| cell.background == look::SELECTION)
            .collect()
    }

    #[test]
    fn a_screen_becomes_a_grid_with_the_terminal_font() {
        let grid = grid(&snapshot(), None).unwrap();
        assert_eq!((grid.columns(), grid.rows()), (4, 2));
        assert_eq!(grid.text(), "a中b\ncd");
        assert_eq!(grid.family(), &FontFamily::Named("JetBrains Mono".into()));
        assert!(grid.row(0)[1].flags.contains(CellFlags::WIDE));
        let cursor = grid.cursor_state().unwrap();
        assert_eq!(
            (cursor.column, cursor.row, cursor.shape),
            (2, 1, CellCursorShape::Bar)
        );
    }

    #[test]
    fn a_program_that_ended_has_no_cursor() {
        let mut ended = snapshot();
        ended.exit = Some(crate::terminal::ExitStatus::Code(0));
        assert!(grid(&ended, None).unwrap().cursor_state().is_none());
    }

    #[test]
    fn every_background_is_opaque_and_inverse_is_left_to_surface() {
        let mut inverse = cell('x');
        inverse.flags = terminal::CellFlags::INVERSE;
        let drawn = convert(&inverse, false).drawn_colors();
        assert_eq!(
            drawn,
            (look::TERMINAL_BACKGROUND, look::TERMINAL_FOREGROUND)
        );
        assert_eq!(convert(&cell(' '), false).background.3, 255);
        assert_eq!(convert(&inverse, true).drawn_colors().1, look::SELECTION);
    }

    #[test]
    fn palette_colors() {
        assert_eq!(indexed(1), look::ANSI[1]);
        assert_eq!(indexed(16), Color::rgb(0, 0, 0));
        assert_eq!(indexed(196), Color::rgb(255, 0, 0));
        assert_eq!(indexed(231), Color::rgb(255, 255, 255));
        assert_eq!(indexed(232), Color::rgb(8, 8, 8));
        assert_eq!(indexed(255), Color::rgb(238, 238, 238));
        let mut faint = cell('x');
        faint.flags = terminal::CellFlags::DIM;
        faint.foreground = terminal::Color::Rgb(90, 90, 90);
        faint.background = terminal::Color::Rgb(0, 0, 0);
        assert_eq!(convert(&faint, false).foreground, Color::rgb(60, 60, 60));
    }

    #[test]
    fn a_selection_is_in_lines_of_history_and_screen() {
        // The top row is history line 10 - 3 = 7.
        let screen = snapshot();
        assert_eq!(position(&screen, 1, 2), Position { line: 8, column: 2 });
        let grid = grid(&screen, Some(selection((8, 0), (7, 3)))).unwrap();
        assert_eq!(
            selected(&grid),
            [false, false, false, true, true, false, false, false]
        );
    }

    #[test]
    fn one_half_of_a_wide_character_selects_both() {
        for column in [1, 2] {
            let grid = grid(&snapshot(), Some(selection((7, column), (7, column)))).unwrap();
            assert_eq!(selected(&grid)[..4], [false, true, true, false]);
        }
    }

    #[test]
    fn a_point_outside_the_grid_gives_the_nearest_cell() {
        let screen = snapshot();
        let size = CellMetrics {
            width: 8.,
            height: 16.,
        };
        assert_eq!(cell_at(&screen, size, 17., 20.), (1, 2));
        assert_eq!(cell_at(&screen, size, -5., -5.), (0, 0));
        assert_eq!(cell_at(&screen, size, 900., 900.), (1, 3));
    }
}
