//! Where the destination of an OSC 8 link is shown while ⌘ is held (#116). The
//! rules are in `docs/terminal-input-and-rendering.md`.

use surface::CellMetrics;

/// The box: its place from the top left of the grid, and the lines of its text.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Place {
    pub top: f32,
    pub width: f32,
    pub height: f32,
    pub lines: Vec<String>,
}

/// The box for `text` below the rows `first..=last`, or above them. `None` when
/// it does not fit with all of its text.
pub(crate) fn place(
    _text: &str,
    _cell: CellMetrics,
    (_columns, _rows): (u16, u16),
    (_first, _last): (u16, u16),
) -> Option<Place> {
    None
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
        assert_eq!(place.width, 19. * 8. + 20.);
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
