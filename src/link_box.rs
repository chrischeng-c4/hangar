//! Where the destination of an OSC 8 link is shown while ⌘ is held (#116). The
//! rules are in `docs/terminal-input-and-rendering.md`.

use surface::CellMetrics;
use unicode_width::UnicodeWidthChar;

/// The box: its place from the top left of the grid, and the lines of its text.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Place {
    pub top: f32,
    pub width: f32,
    pub height: f32,
    pub lines: Vec<String>,
}

/// The widest it is while its text fits that way.
const WIDTH: f32 = 520.;
/// The size of its text, and the height of a line of it.
pub(crate) const FONT_SIZE: f32 = 12.;
pub(crate) const LINE_HEIGHT: f32 = 16.;
/// Beside the text, and above and below it.
pub(crate) const PADDING: (f32, f32) = (10., 6.);
/// The layout has whole pixels. A line that gets less than it needs is painted
/// as two, and the second one is outside the box.
const SPARE: f32 = 1.;
/// Between the box and the row of the link.
const GAP: f32 = 10.;

/// The box for `text` below the rows `first..=last`, or above them. `None` when
/// it does not fit with all of its text.
pub(crate) fn place(
    text: &str,
    cell: CellMetrics,
    (columns, rows): (u16, u16),
    (first, last): (u16, u16),
) -> Option<Place> {
    let terminal = (
        f32::from(columns) * cell.width,
        f32::from(rows) * cell.height,
    );
    // The same font as the terminal. A character is never wider than this when
    // the terminal has a larger size, so no line is too long.
    let character = cell.width.max(FONT_SIZE * 0.6);
    let fits = |width: f32| {
        let room = (width - 2. * PADDING.0 - SPARE) / character;
        // A cast saturates. A wide character needs two.
        let lines = wrap(text, (room as usize).max(2));
        let longest = lines
            .iter()
            .map(|line| line.chars().map(columns_of).sum::<usize>());
        let longest = longest.max()?;
        let width = (longest as f32 * character + 2. * PADDING.0).ceil() + SPARE;
        let height = lines.len() as f32 * LINE_HEIGHT + 2. * PADDING.1;
        let below = (f32::from(last) + 1.) * cell.height + GAP;
        let above = f32::from(first) * cell.height - GAP - height;
        let top = if below + height <= terminal.1 {
            below
        } else {
            above
        };
        (top >= 0. && width <= terminal.0).then_some(Place {
            top,
            width,
            height,
            lines,
        })
    };
    fits(WIDTH.min(terminal.0)).or_else(|| fits(terminal.0))
}

/// The room for a character. One that is not ASCII can come from another font,
/// where a symbol of one column is wider than that.
fn columns_of(c: char) -> usize {
    match c.width() {
        None | Some(0) => 0,
        Some(_) if c.is_ascii() => 1,
        Some(_) => 2,
    }
}

/// `text` in lines of at most `columns`, broken at any character. The lines
/// together are `text`.
fn wrap(text: &str, columns: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    let mut used = 0;
    for c in text.chars() {
        let width = columns_of(c);
        if used + width > columns {
            lines.push(String::new());
            used = 0;
        }
        used += width;
        lines.last_mut().expect("a line").push(c);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL: CellMetrics = CellMetrics {
        width: 8.,
        height: 20.,
    };

    #[test]
    fn it_lies_below_the_link_and_is_as_wide_as_its_text() {
        let place = place("https://a.example/x", CELL, (100, 30), (1, 2)).unwrap();
        assert_eq!(place.lines, ["https://a.example/x"]);
        // 10 px below the end of the third row.
        assert_eq!((place.top, place.height), (70., 28.));
        // One pixel more than it needs, for the layout in whole pixels.
        assert_eq!(place.width, 19. * 8. + 20. + 1.);
    }

    #[test]
    fn a_long_text_is_wrapped_at_520_px_with_nothing_lost() {
        let text = format!("https://a.example/{}", "0123456789".repeat(20));
        let place = place(&text, CELL, (100, 30), (0, 0)).unwrap();
        // 500 px for the text are 62 characters.
        assert!(place.lines[..place.lines.len() - 1]
            .iter()
            .all(|line| line.len() == 62));
        assert_eq!(place.lines.concat(), text);
        assert!(place.width <= 520.);
        assert_eq!(place.height, 12. + 16. * place.lines.len() as f32);
    }

    #[test]
    fn it_lies_above_the_link_when_there_is_no_room_below() {
        let text = "https://a.example/x";
        // Ten rows are 200 px. Under the eighth is 40 px: 10 and 28 fit.
        assert_eq!(place(text, CELL, (100, 10), (7, 7)).unwrap().top, 170.);
        // 10 px above the first row of the link.
        assert_eq!(place(text, CELL, (100, 10), (8, 8)).unwrap().top, 122.);
        assert_eq!(place(text, CELL, (100, 10), (5, 9)).unwrap().top, 62.);
    }

    #[test]
    fn it_is_as_wide_as_the_terminal_when_it_does_not_fit_otherwise() {
        let text = "x".repeat(620);
        // Ten lines of 62 are 172 px. Seven of 97 are 124.
        let wide = place(&text, CELL, (100, 9), (0, 0)).unwrap();
        assert_eq!(wide.lines.concat(), text);
        assert!(wide.lines.len() == 7 && wide.width <= 800., "{wide:?}");
        // One row more of the link, and there is no room at all.
        assert_eq!(place(&text, CELL, (100, 7), (0, 0)), None);
        assert_eq!(place("https://a.example", CELL, (100, 2), (0, 1)), None);
        assert_eq!(place("https://a.example", CELL, (3, 30), (0, 0)), None);
    }

    #[test]
    fn its_width_is_whole_and_more_than_its_text_needs() {
        for size in [9., 10., 11., 12., 13., 24.] {
            let cell = CellMetrics {
                width: size * 0.6,
                height: size * 1.4,
            };
            for length in 1..200 {
                let text = "x".repeat(length);
                let place = place(&text, cell, (90, 40), (0, 0)).expect("room");
                let longest = place.lines.iter().map(String::len).max().unwrap() as f32;
                let needs = longest * FONT_SIZE * 0.6 + 2. * PADDING.0;
                assert_eq!(place.width, place.width.trunc(), "{size} {length}");
                assert!(place.width >= needs + 1., "{size} {length}: {place:?}");
                assert!(
                    place.width <= 90. * cell.width,
                    "{size} {length}: {place:?}"
                );
            }
        }
    }

    #[test]
    fn a_wide_character_counts_two_and_a_mark_stays_with_its_letter() {
        // 62 columns: 31 wide characters.
        let wide = place(&"中".repeat(40), CELL, (100, 30), (0, 0)).unwrap();
        assert_eq!(wide.lines[0].chars().count(), 31);
        let text = format!("{}e\u{301}x", "a".repeat(61));
        let marked = place(&text, CELL, (100, 30), (0, 0)).unwrap();
        assert_eq!(
            marked.lines,
            [format!("{}e\u{301}", "a".repeat(61)), "x".into()]
        );
    }
}
