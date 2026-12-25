//! The text that an input method composes, drawn in the cells of the terminal
//! (issue 225). It covers what the program drew there. Nothing of it is sent
//! or kept: it is gone when the composition ends. The rules are in
//! `docs/terminal-input-and-rendering.md`, "Text being composed".

use std::ops::Range;

use surface::{
    Cell, CellCursor, CellCursorShape, CellFlags, CellGrid, CellMetrics, Color, Insets, Length,
    Node, Role, Style,
};
use surface_app::{Composition, View};
use unicode_width::UnicodeWidthChar;

use crate::look;

/// The field that takes the text is exactly as wide as the room that Surface
/// keeps free for its caret. So the field is always scrolled to the caret, and
/// the candidate window opens at the left edge of the field, whatever the
/// width of the text is in its own font.
const FIELD_WIDTH: f32 = 2.;

/// The thick underline in a row of the default height of 17.
const THICK_TOP: f32 = 14. / 17.;
const THICK_HEIGHT: f32 = 2. / 17.;

/// A column and a row.
type Place = (u32, u32);

/// Composed text over a screen.
pub(crate) struct Composed {
    /// The screen of the program with the text on it.
    pub grid: CellGrid,
    /// Where the candidate window opens.
    pub candidates: Place,
    /// The rows of the part that the input method names, from a column to the
    /// one behind the part.
    named: Vec<(u32, u32, u32)>,
    /// All cells of the text and its cursor, in the same form.
    drawn: Vec<(u32, u32, u32)>,
}

/// One character of the text, with its place in the lines of the text.
struct Letter {
    cell: Cell,
    at: Place,
    /// In the part that the input method names.
    named: bool,
}

/// The text in lines, as the terminal wraps it.
struct Lines {
    letters: Vec<Letter>,
    cursor: Place,
    /// The cell behind the last letter.
    end: Place,
}

fn blank() -> Cell {
    Cell::new(' ', look::TERMINAL_FOREGROUND, look::TERMINAL_BACKGROUND)
}

/// Wraps `text` from the column `start` on. `named` is in bytes, and the
/// cursor is at its start.
fn lines(text: &str, start: u32, columns: u32, named: Range<usize>) -> Lines {
    let mut letters: Vec<Letter> = Vec::new();
    let (mut column, mut line) = (start, 0);
    let mut cursor = None;
    for (byte, character) in text.char_indices() {
        // A line break or another control character has no cell. A screen has
        // at least two columns, so each character fits in a row.
        let Some(width) = character.width() else {
            continue;
        };
        let width = width.min(2) as u32;
        if let Some(letter) = letters.last_mut().filter(|_| width == 0) {
            // A mark belongs to the letter before it, as in the terminal.
            let mut marks = letter.cell.extra().unwrap_or_default().to_owned();
            marks.push(character);
            letter.cell = letter.cell.clone().with_extra(marks);
            continue;
        }
        if column + width > columns {
            if column < columns {
                // A wide character does not fit in the last cell.
                letters.push(Letter {
                    cell: blank(),
                    at: (column, line),
                    named: false,
                });
            }
            (column, line) = (0, line + 1);
        }
        if byte >= named.start {
            cursor.get_or_insert((column, line));
        }
        let mut cell = blank();
        let named = named.contains(&byte);
        if named {
            cell.background = look::SELECTION;
        } else {
            cell.flags |= CellFlags::UNDERLINE;
        }
        match width {
            // Nothing is before the mark, so it gets a cell of its own.
            0 => cell = cell.with_extra(character.to_string()),
            1 => cell.character = character,
            _ => {
                cell.character = character;
                cell.flags |= CellFlags::WIDE;
            }
        }
        letters.push(Letter {
            cell,
            at: (column, line),
            named,
        });
        column += width.max(1);
    }
    if column >= columns {
        (column, line) = (0, line + 1);
    }
    let end = (column, line);
    Lines {
        letters,
        cursor: cursor.unwrap_or(end),
        end,
    }
}

/// Puts a cell on the screen, from the left to the right. A wide character of
/// the program that loses one half is not drawn any more.
fn put(row: &mut [Cell], column: usize, cell: Cell) {
    let clear = |cell: &mut Cell| {
        let (foreground, background) = cell.drawn_colors();
        *cell = Cell::new(' ', foreground, background);
    };
    if column > 0 && cell.character != '\0' && row[column - 1].flags.contains(CellFlags::WIDE) {
        clear(&mut row[column - 1]);
    }
    if row[column].flags.contains(CellFlags::WIDE) {
        if let Some(half) = row.get_mut(column + 1) {
            clear(half);
        }
    }
    row[column] = cell;
}

impl Composed {
    /// Draws `composition` over `screen`, from the cell `start` on. A program
    /// that has `ended` takes no keys and gets no cursor.
    pub fn over(
        screen: &CellGrid,
        composition: &Composition,
        start: (u16, u16),
        ended: bool,
    ) -> Self {
        let (columns, rows) = (screen.columns(), screen.rows());
        let column = u32::from(start.0).min(columns - 1);
        let first = u32::from(start.1).min(rows - 1);
        let text = &composition.text;
        let (from, to) = composition.selection.unwrap_or((text.len(), text.len()));
        let text = lines(text, column, columns, from..to);
        // The text goes up by the rows that are missing below it, but its
        // cursor stays in view. A cursor behind a full row needs one more.
        let last = text.letters.last().map_or(0, |letter| letter.at.1);
        let last = match composition.selection {
            Some(_) => last.max(text.cursor.1),
            None => last,
        };
        let missing = (first + last).saturating_sub(rows - 1);
        let up = missing.min(first + text.cursor.1);
        // `None` for a line that is out of view.
        let shown = |(column, line): Place| {
            let row = (first + line).checked_sub(up)?;
            (row < rows).then_some((column, row))
        };

        let mut cells = screen.cells().to_vec();
        let mut covered: Vec<(u32, u32, u32)> = Vec::new();
        let mut draw = |(column, row): Place, cell: Cell| {
            match covered.last_mut().filter(|part| part.0 == row) {
                Some(part) => part.2 = column + 1,
                None => covered.push((row, column, column + 1)),
            }
            let from = (row * columns) as usize;
            put(
                &mut cells[from..][..columns as usize],
                column as usize,
                cell,
            );
        };
        let mut named: Vec<(u32, u32, u32)> = Vec::new();
        for Letter {
            cell,
            at,
            named: is,
        } in &text.letters
        {
            let Some((column, row)) = shown(*at) else {
                continue;
            };
            let mut next = column + 1;
            draw((column, row), cell.clone());
            if cell.flags.contains(CellFlags::WIDE) {
                let mut half = blank();
                half.character = '\0';
                half.background = cell.background;
                if !is {
                    half.flags = CellFlags::UNDERLINE;
                }
                draw((next, row), half);
                next += 1;
            }
            if *is {
                match named.last_mut().filter(|part| part.0 == row) {
                    Some(part) => part.2 = next,
                    None => named.push((row, column, next)),
                }
            }
        }

        // Only the one behind a full last row can be out of view, and then no
        // cursor is drawn.
        let cursor = shown(text.cursor).unwrap_or((columns - 1, rows - 1));
        // Without a place from the input method there is no cursor.
        let drawn = composition.selection.filter(|_| !ended).map(|_| {
            if text.cursor == text.end {
                draw(cursor, blank());
            }
            CellCursor {
                column: cursor.0,
                row: cursor.1,
                // A program that hides its cursor mostly draws a block.
                shape: screen
                    .cursor_state()
                    .map_or(CellCursorShape::Block, |cursor| cursor.shape),
                color: look::CURSOR,
                text_color: look::TERMINAL_BACKGROUND,
            }
        });
        let candidates = match named.first() {
            Some(&(row, column, _)) => (column, row),
            // The start of the text in the row of the cursor.
            None => (text.letters.iter())
                .filter_map(|letter| shown(letter.at))
                .find(|at| at.1 == cursor.1)
                .unwrap_or(cursor),
        };
        let grid = CellGrid::new(columns, rows, cells)
            .expect("as many cells as before")
            .font_family(screen.family().clone())
            .font_size(screen.size())
            .line_height(screen.row_height())
            .ligatures(screen.ligatures_enabled())
            .cursor(drawn);
        Self {
            grid,
            candidates,
            named,
            drawn: covered,
        }
    }

    /// Whether the text or its cursor is on one of these cells.
    pub fn covers(&self, row: u32, columns: Range<u32>) -> bool {
        (self.drawn.iter())
            .any(|&(on, from, to)| on == row && from < columns.end && columns.start < to)
    }

    /// The thick underlines, for the space of the grid. The underline of a
    /// cell is thin and has the color of its text.
    pub fn underlines<M: 'static>(&self, session: u64, cell: CellMetrics) -> Vec<View<M>> {
        let line = |(index, &(row, from, to)): (usize, &(u32, u32, u32))| {
            let style = Style::default()
                .absolute(Insets {
                    left: Length::Px(from as f32 * cell.width),
                    top: Length::Px((row as f32 + THICK_TOP) * cell.height),
                    right: Length::Auto,
                    bottom: Length::Auto,
                })
                .width(Length::Px((to - from) as f32 * cell.width))
                .height(Length::Px(THICK_HEIGHT * cell.height))
                .background(look::CURSOR);
            let id = format!("terminal-composed-{session}-{index}");
            View::new(Node::new(Role::Group, "").id(id).styled(style))
        };
        self.named.iter().enumerate().map(line).collect()
    }

    /// The field while it composes: it is where the candidate window opens,
    /// and draws nothing that can be seen.
    pub fn field(&self, style: Style, cell: CellMetrics) -> Style {
        let (column, row) = self.candidates;
        style
            .absolute(Insets {
                left: Length::Px(column as f32 * cell.width),
                top: Length::Px(row as f32 * cell.height),
                right: Length::Auto,
                bottom: Length::Auto,
            })
            .width(Length::Px(FIELD_WIDTH))
            .foreground(Color(0, 0, 0, 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "看一下" behind a prompt, with a part that an input method should not
    /// name so.
    fn named(from: usize, to: usize) -> Composed {
        let screen = CellGrid::new(10, 2, vec![blank(); 20]).unwrap();
        let composition = Composition {
            text: "看一下".to_owned(),
            selection: Some((from, to)),
            replacement: 0..0,
        };
        Composed::over(&screen, &composition, (2, 0), false)
    }

    /// Nothing is marked that is not in the part, and the cursor is where the
    /// part starts, or behind the text.
    #[test]
    fn a_named_part_that_is_wrong_marks_no_other_text() {
        for (from, to, part, cursor) in [
            // The wrong way round.
            (6, 3, None, 6),
            // Past the end of the text, partly and as a whole.
            (6, 99, Some((0, 6, 8)), 6),
            (50, 99, None, 8),
            // Not at the start of a character.
            (4, 9, Some((0, 6, 8)), 6),
        ] {
            let composed = named(from, to);
            let grid = &composed.grid;
            assert_eq!(grid.text().trim_end(), "  看一下", "{from}..{to}");
            assert_eq!(composed.named, Vec::from_iter(part), "{from}..{to}");
            let drawn = grid.cursor_state().unwrap();
            assert_eq!((drawn.column, drawn.row), (cursor, 0), "{from}..{to}");
        }
    }
}
