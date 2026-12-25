//! From a terminal snapshot to the character grid that Surface draws, and
//! the selection on it.

use std::sync::Arc;

use surface::{CellCursor, CellCursorShape, CellFlags, CellGrid, CellMetrics, Color, FontFamily};

use crate::links::LinkCells;
use crate::look;
use crate::terminal::{self, CursorShape, Position, SearchMatch, Snapshot};

/// Subtle warm amber tint for non-current search matches.
pub(crate) const SEARCH_MATCH: Color = Color::rgb(0x4a, 0x3b, 0x18);
/// Bright gold highlight for the active search match.
pub(crate) const SEARCH_CURRENT: Color = Color::rgb(0xe8, 0xa8, 0x28);

/// Search match highlights to overlay on the cell grid.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SearchHighlight<'a> {
    pub matches: &'a [SearchMatch],
    pub current: Option<usize>,
    /// What was searched for. A match whose cells no longer spell it is not
    /// highlighted: its line has moved. Empty checks nothing.
    pub query: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MatchKind {
    Other,
    Current,
}

/// Proportional integer line height for `font_size` (17px at default 13px).
pub(crate) fn line_height(font_size: f32) -> f32 {
    (font_size * look::LINE_HEIGHT / look::FONT_SIZE)
        .round()
        .max(11.0)
}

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

/// Whether the cells of `found` that are in view still read as `needle`.
fn spells(snapshot: &Snapshot, found: SearchMatch, needle: &[char], case_sensitive: bool) -> bool {
    let first = position(snapshot, 0, 0);
    let last = position(snapshot, snapshot.size.rows - 1, snapshot.size.columns - 1);
    let (from, to) = (found.start.max(first), found.end.min(last));
    let mut text = Vec::new();
    // How many characters the first and the last cell with any give.
    let (mut head, mut tail) = (0, 0);
    for line in from.line..=to.line {
        let row = (line - first.line) as u16;
        if line < to.line && !snapshot.row_wrapped(row) {
            return false;
        }
        for (column, cell) in snapshot.row(row).iter().enumerate() {
            let at = Position {
                line,
                column: column as u16,
            };
            if at < from || at > to || cell.character == '\0' {
                continue;
            }
            let before = text.len();
            terminal::fold(cell.character, case_sensitive, &mut text);
            for character in cell.extra.iter().flat_map(|extra| extra.chars()) {
                terminal::fold(character, case_sensitive, &mut text);
            }
            tail = text.len() - before;
            if before == 0 {
                head = tail;
            }
        }
    }
    let starts = found.start >= first;
    let ends = found.end <= last;
    // A match can begin or end inside a cell that has combining marks.
    let slack = |seen: bool, count: usize| if seen { count.max(1) } else { 1 };
    (0..slack(starts, head)).any(|skip| {
        (0..slack(ends, tail)).any(|trim| {
            let Some(part) = text.get(skip..text.len().saturating_sub(trim)) else {
                return false;
            };
            match (starts, ends) {
                (true, true) => part == needle,
                (true, false) => needle.starts_with(part),
                (false, true) => needle.ends_with(part),
                (false, false) => needle.windows(part.len().max(1)).any(|w| w == part),
            }
        })
    })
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

fn convert(cell: &terminal::Cell, selected: bool, search: Option<MatchKind>) -> surface::Cell {
    let mut foreground = resolve(cell.foreground, look::TERMINAL_FOREGROUND);
    let mut background = resolve(cell.background, look::TERMINAL_BACKGROUND);
    if cell.flags.contains(terminal::CellFlags::DIM) {
        foreground = dim(foreground, background);
    }
    let mut flags = CellFlags::NONE;
    for (from, to) in [
        (terminal::CellFlags::BOLD, CellFlags::BOLD),
        (terminal::CellFlags::ITALIC, CellFlags::ITALIC),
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
        // goes on the side that is drawn behind the text. Selection always wins
        // over search highlights on overlap.
        if flags.contains(CellFlags::INVERSE) {
            foreground = look::SELECTION;
        } else {
            background = look::SELECTION;
        }
    } else if let Some(kind) = search {
        match kind {
            MatchKind::Current => {
                if flags.contains(CellFlags::INVERSE) {
                    foreground = SEARCH_CURRENT;
                    background = look::TERMINAL_BACKGROUND;
                } else {
                    background = SEARCH_CURRENT;
                    foreground = look::TERMINAL_BACKGROUND;
                }
            }
            MatchKind::Other => {
                if flags.contains(CellFlags::INVERSE) {
                    foreground = SEARCH_MATCH;
                } else {
                    background = SEARCH_MATCH;
                }
            }
        }
    }
    let mut out = surface::Cell::new(cell.character, foreground, background).flags(flags);
    // An empty `extra` marks concealed text and draws nothing.
    if let Some(extra) = cell.extra.as_ref().filter(|extra| !extra.is_empty()) {
        out = out.with_extra(Arc::clone(extra));
    }
    out
}

/// Whether the user can read what `cell` holds: it is not concealed, and its
/// text, or the mark on its blank, can be told from the background. Command
/// blocks and links of a program's own both go by this.
pub(crate) fn readable(cell: &terminal::Cell) -> bool {
    // Concealed text is read as a blank with an empty `extra`.
    if cell.extra.as_deref() == Some("") {
        return false;
    }
    if matches!(cell.character, ' ' | '\0') && cell.extra.is_none() {
        return true;
    }
    let drawn = convert(cell, false, None);
    let light = |color: Color| {
        let linear = |part: u8| {
            let value = f32::from(part) / 255.;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(color.0) + 0.7152 * linear(color.1) + 0.0722 * linear(color.2) + 0.05
    };
    let (a, b) = (light(drawn.foreground), light(drawn.background));
    a.max(b) / a.min(b) >= 1.5
}

/// The grid for one screen using default font size and no search highlight.
/// `None` for a screen without cells.
#[allow(dead_code)]
pub(crate) fn grid(snapshot: &Snapshot, selection: Option<Selection>) -> Option<CellGrid> {
    grid_with_options(
        snapshot,
        selection,
        SearchHighlight::default(),
        &[],
        look::FONT_SIZE,
    )
}

/// The grid for one screen with dynamic font size and optional search match
/// highlights. The cells of `link` are underlined. `None` for a screen without
/// cells.
pub(crate) fn grid_with_options(
    snapshot: &Snapshot,
    selection: Option<Selection>,
    search: SearchHighlight<'_>,
    link: &[LinkCells],
    font_size: f32,
) -> Option<CellGrid> {
    let columns = snapshot.size.columns;
    let rows = snapshot.size.rows;
    let needle = terminal::search_needle(search.query);
    let spelled = |m: SearchMatch| match &needle {
        Some((needle, case_sensitive)) => spells(snapshot, m, needle, *case_sensitive),
        None => true,
    };
    let visible_matches: Vec<(usize, SearchMatch)> =
        if rows > 0 && columns > 0 && !search.matches.is_empty() {
            let first = position(snapshot, 0, 0);
            let last = position(snapshot, rows - 1, columns - 1);
            let start_idx = search.matches.partition_point(|m| m.end < first);
            search.matches[start_idx..]
                .iter()
                .enumerate()
                .take_while(|(_, m)| m.start <= last)
                .map(|(offset, &m)| (start_idx + offset, m))
                .filter(|&(_, m)| spelled(m))
                .collect()
        } else {
            Vec::new()
        };
    let match_at = |at: Position| -> Option<MatchKind> {
        let mut found = None;
        for &(idx, m) in &visible_matches {
            if m.start <= at && at <= m.end {
                if search.current == Some(idx) {
                    return Some(MatchKind::Current);
                }
                found = Some(MatchKind::Other);
            }
        }
        found
    };

    let mut cells = Vec::with_capacity(snapshot.cells.len());
    for row in 0..rows {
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
            let search_hit = if selected || visible_matches.is_empty() {
                None
            } else {
                let mut hit = match_at(position(snapshot, row, column));
                if hit != Some(MatchKind::Current) && cell.flags.contains(terminal::CellFlags::WIDE)
                {
                    if let Some(next) = match_at(position(snapshot, row, column + 1)) {
                        if hit.is_none() || next == MatchKind::Current {
                            hit = Some(next);
                        }
                    }
                }
                if hit != Some(MatchKind::Current) && cell.character == '\0' && column > 0 {
                    if let Some(prev) = match_at(position(snapshot, row, column - 1)) {
                        if hit.is_none() || prev == MatchKind::Current {
                            hit = Some(prev);
                        }
                    }
                }
                hit
            };
            cells.push(convert(cell, selected, search_hit));
        }
    }
    for part in link {
        let row = usize::from(part.row) * usize::from(columns);
        let part = row + usize::from(part.start)..=row + usize::from(part.end);
        for cell in cells.get_mut(part).into_iter().flatten() {
            cell.flags |= CellFlags::UNDERLINE;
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
    let grid = CellGrid::new(u32::from(columns), u32::from(rows), cells)?;
    Some(
        grid.font_family(FontFamily::Named(look::FONT_FAMILY.to_owned()))
            .font_size(font_size)
            .line_height(line_height(font_size))
            .ligatures(false)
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
            extra: None,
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
            mouse_mode: terminal::MouseMode::None,
            sgr_mouse: false,
            alternate_scroll: true,
            keyboard_flags: terminal::KeyboardFlags::NONE,
            history: 10,
            scroll_offset: 3,
            exit: None,
            links: Vec::new(),
            above: Default::default(),
            above_cut: false,
            below: Default::default(),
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
        let drawn = convert(&inverse, false, None).drawn_colors();
        assert_eq!(
            drawn,
            (look::TERMINAL_BACKGROUND, look::TERMINAL_FOREGROUND)
        );
        assert_eq!(convert(&cell(' '), false, None).background.3, 255);
        assert_eq!(
            convert(&inverse, true, None).drawn_colors().1,
            look::SELECTION
        );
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
        assert_eq!(
            convert(&faint, false, None).foreground,
            Color::rgb(60, 60, 60)
        );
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

    #[test]
    fn search_highlights_distinguish_current_and_let_selection_win() {
        let screen = snapshot();
        // Top row is line 7: `a中\0b`, second row is line 8: `cd  `.
        let matches = [
            SearchMatch {
                start: Position { line: 7, column: 0 },
                end: Position { line: 7, column: 0 },
            },
            SearchMatch {
                start: Position { line: 7, column: 1 },
                end: Position { line: 7, column: 2 },
            },
            SearchMatch {
                start: Position { line: 8, column: 0 },
                end: Position { line: 8, column: 1 },
            },
        ];
        let search = SearchHighlight {
            matches: &matches,
            current: Some(1),
            query: "",
        };
        // Overlap selection on line 7 col 1..=2 (`中`) and line 8 col 0 (`c`).
        let sel = Some(selection((7, 1), (7, 1)));
        let grid = grid_with_options(&screen, sel, search, &[], 16.0).unwrap();
        // Line 7 col 0: non-current search match -> subtle amber tint.
        assert_eq!(grid.row(0)[0].background, SEARCH_MATCH);
        // Line 7 col 1..=2: selection overlaps active match -> selection wins!
        assert_eq!(grid.row(0)[1].background, look::SELECTION);
        assert_eq!(grid.row(0)[2].background, look::SELECTION);
        // Line 8 col 0..=1: non-current search match.
        assert_eq!(grid.row(1)[0].background, SEARCH_MATCH);
        assert_eq!(grid.row(1)[1].background, SEARCH_MATCH);

        // Without selection, current match (wide char `中`) gets bright gold on both halves.
        let grid_no_sel = grid_with_options(&screen, None, search, &[], 16.0).unwrap();
        assert_eq!(grid_no_sel.row(0)[1].background, SEARCH_CURRENT);
        assert_eq!(grid_no_sel.row(0)[1].foreground, look::TERMINAL_BACKGROUND);
        assert_eq!(grid_no_sel.row(0)[2].background, SEARCH_CURRENT);
        assert_eq!(grid_no_sel.row(0)[2].foreground, look::TERMINAL_BACKGROUND);
    }

    #[test]
    fn line_height_scales_proportionally_with_font_size() {
        assert_eq!(line_height(13.0), 17.0);
        assert_eq!(line_height(9.0), 12.0);
        assert_eq!(line_height(26.0), 34.0);
        assert_eq!(line_height(4.0), 11.0);
        let grid =
            grid_with_options(&snapshot(), None, SearchHighlight::default(), &[], 20.0).unwrap();
        assert_eq!(grid.size(), 20.0);
        assert_eq!(grid.row_height(), 26.0);
    }

    #[test]
    fn italic_flag_maps_and_ligatures_are_disabled() {
        let mut screen = snapshot();
        let mut cells = screen.cells.to_vec();
        cells[0].flags = terminal::CellFlags::ITALIC | terminal::CellFlags::BOLD;
        screen.cells = cells.into();

        let grid = grid(&screen, None).unwrap();
        assert!(grid.row(0)[0].flags.contains(CellFlags::ITALIC));
        assert!(grid.row(0)[0].flags.contains(CellFlags::BOLD));
        assert!(!grid.row(0)[1].flags.contains(CellFlags::ITALIC));
        assert!(!grid.ligatures_enabled());
    }
}
