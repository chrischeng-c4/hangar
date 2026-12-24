//! ⌘+Click on text that an input method composes (issue 225).
//!
//! One test only: it sets `RUSTERM_OPEN_PROGRAM` for the whole process, to a
//! script that stands in for `/usr/bin/open`. No browser is opened.

mod support;

use std::os::unix::fs::PermissionsExt;
use std::time::Instant;

use support::{Scratch, Window, PATIENCE};
use surface_app::{Modifiers, PointerButton, PointerPhase};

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
    let mut window = Window::sh(&format!("printf '{links}\\033[1;1H'; read x"));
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
}
