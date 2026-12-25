//! ⌘+Click on text that an input method composes (issue 225).
//!
//! One test only: it sets `RUSTERM_OPEN_PROGRAM` for the whole process, to a
//! script that stands in for `/usr/bin/open`. No browser is opened.

mod support;

use std::os::unix::fs::PermissionsExt;
use std::time::Instant;

use support::held::{cursor, keys, lines as underlined, over, COMMAND, NONE};
use support::{Scratch, Window, PATIENCE};
use surface_app::{CursorStyle, ImeEvent, Modifiers, PointerButton, PointerPhase};

/// Where a link of the program goes, while ⌘ is held over it (#116).
const DESTINATION: &str = "link-destination-0";

fn cmd_click(window: &mut Window, column: f32) {
    let meta = Modifiers {
        meta: true,
        ..Modifiers::default()
    };
    for (phase, clicks) in [(PointerPhase::Down, 1), (PointerPhase::Up, 0)] {
        let button = Some(PointerButton::Primary);
        window.pointer_raw(phase, button, column, 0., meta, clicks);
    }
    window.draw();
}

/// The press ends the composition, so the link is there again when the button
/// goes up. Only what was shown at the press counts.
#[test]
fn a_link_under_composed_text_is_not_opened() {
    let scratch = Scratch::new("composed-link");
    let (opened, program) = (scratch.0.join("opened"), scratch.0.join("open"));
    let script = format!("#!/bin/sh\necho \"$1\" >> '{}'\n", opened.display());
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var("RUSTERM_OPEN_PROGRAM", &program);

    // The cursor is on the first link, the second one is not covered.
    let links = "https://example.com/under https://example.com/beside";
    // Then a link whose text is not its address, also under the cursor.
    let named = "\\033]8;;https://example.com/named\\033\\\\the report is there\\033]8;;\\033\\\\";
    let mut window = Window::sh(&format!(
        "printf '{links}\\033[1;1H'; read x; \
         printf '\\033[2J\\033[H{named}\\033[1;1H'; read x"
    ));
    window.until("the links", |grid| {
        grid.text().contains("beside") && grid.cursor_state().is_some_and(|c| c.column == 0)
    });

    // 看 is on the columns 0 and 1, and its cursor on the column 2.
    for column in [0., 1., 2.] {
        window.preedit("看");
        cmd_click(&mut window, column);
        assert!(!window.composing(), "the press ends the composition");
        assert!(window.grid().text().starts_with(links));
        assert_eq!(window.runtime().focused(), Some("terminal-input-0"));
    }
    // What is beside the text can be seen, so it opens.
    window.preedit("看");
    cmd_click(&mut window, 30.);
    let deadline = Instant::now() + PATIENCE;
    let lines = || std::fs::read_to_string(&opened).unwrap_or_default();
    while !lines().contains("beside") {
        assert!(Instant::now() < deadline, "not opened: {:?}", lines());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(lines(), "https://example.com/beside\n");

    cmd_click(&mut window, 0.);
    while !lines().contains("under") {
        assert!(Instant::now() < deadline, "not opened: {:?}", lines());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    keys(&mut window, NONE);
    window.enter();
    window.until("the named link", |grid| {
        grid.text().starts_with("the report") && grid.cursor_state().is_some_and(|c| c.column == 0)
    });
    let before = lines();
    a_covered_link_is_not_shown(&mut window);
    window.preedit("看");
    cmd_click(&mut window, 1.);
    assert!(!window.composing(), "the press ends the composition");
    window.settle(std::time::Duration::from_millis(400));
    assert_eq!(lines(), before, "opened");
}

/// The text of the link is on the columns 0 to 18. A ⌘+Click on the composed
/// text opens nothing, so ⌘ shows no link there either.
fn a_covered_link_is_not_shown(window: &mut Window) {
    fn shows(window: &Window, column: u32) -> (Vec<String>, bool, CursorStyle) {
        let destination = window.has(DESTINATION);
        (underlined(window), destination, cursor(window, column, 0))
    }
    let whole = |text: &str| (vec![text.to_owned()], true, CursorStyle::Pointer);
    // Composed text has an underline of its own.
    let nothing = (vec!["看".to_owned()], false, CursorStyle::Text);

    over(window, 1, 0, COMMAND);
    assert_eq!(shows(window, 1), whole("the report is there"));
    // The pointer is still.
    window.preedit("看");
    assert_eq!(shows(window, 1), nothing, "the text comes over the link");
    for column in [0, 2, 1] {
        over(window, column, 0, COMMAND);
        assert_eq!(shows(window, column), nothing, "column {column}");
    }
    keys(window, NONE);
    keys(window, COMMAND);
    assert_eq!(shows(window, 1), nothing, "⌘ comes after the text");
    // Beside the text the link can be seen.
    over(window, 8, 0, COMMAND);
    assert_eq!(shows(window, 8), whole("看 report is there"));
    over(window, 1, 0, COMMAND);
    assert_eq!(shows(window, 1), nothing);
    window.ime(ImeEvent::Cancel);
    assert_eq!(shows(window, 1), whole("the report is there"));
}
