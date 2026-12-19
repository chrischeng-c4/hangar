//! Run and ⌘+Click send only what the user can see in a `! <cmd>` block.
//!
//! The programs here print the blocks. Nothing that is read back is executed.

mod support;

use std::time::Duration;

use support::*;
use surface_app::{Modifiers, PointerButton, PointerPhase};

/// A screen with one command block on its first row. The program then reports
/// the first line it receives.
fn block(print: &str) -> Window {
    let script = format!(
        "stty -echo; {print}; printf '\\n\\nREADY\\n'; \
         IFS= read -r cmd; printf 'input=<%s>\\n' \"$cmd\"; read end"
    );
    let mut window = Window::tabs_with_undo_grace(&[&script], Duration::ZERO);
    window.see("READY");
    window
}

fn assert_no_run(window: &Window, what: &str) {
    for id in ["bang-run-0-0", "bang-tty-0-0"] {
        assert!(!window.has(id), "{what}: {id} is offered");
    }
}

fn cmd_click(window: &mut Window, column: f32, row: f32) {
    let meta = Modifiers {
        meta: true,
        ..Modifiers::default()
    };
    for (phase, count) in [(PointerPhase::Down, 1), (PointerPhase::Up, 0)] {
        window.pointer_raw(
            phase,
            Some(PointerButton::Primary),
            column,
            row,
            meta,
            count,
        );
    }
}

/// What the program got when the user typed `marker` and Enter.
fn received_after_marker(window: &mut Window) -> String {
    window.type_text("marker");
    window.enter();
    window.see("input=<").text()
}

/// Octal UTF-8 for `printf`, so the script itself stays readable.
fn octal(character: char) -> String {
    let mut bytes = [0; 4];
    character
        .encode_utf8(&mut bytes)
        .bytes()
        .map(|byte| format!("\\{byte:03o}"))
        .collect()
}

const UNSEEN: &[(&str, char)] = &[
    ("right-to-left override", '\u{202e}'),
    ("first strong isolate", '\u{2068}'),
    ("zero width space", '\u{200b}'),
    ("zero width joiner", '\u{200d}'),
    ("word joiner", '\u{2060}'),
    ("tag character", '\u{e0041}'),
    ("braille blank", '\u{2800}'),
    ("hangul filler", '\u{3164}'),
    ("no-break space", '\u{a0}'),
];

#[test]
fn a_command_with_ordinary_text_can_be_run() {
    let window = block("printf '  ! echo 中文 \"é ✔️\" | cat\\n'");
    assert!(window.has("bang-run-0-0"));
    assert!(window.has("bang-tty-0-0"));
}

#[test]
fn a_command_with_a_character_that_does_not_show_has_no_run_button() {
    let mut offered = Vec::new();
    for (name, character) in UNSEEN {
        let window = block(&format!("printf '  ! echo a{}b\\n'", octal(*character)));
        if window.has("bang-run-0-0") || window.has("bang-tty-0-0") {
            offered.push(*name);
        }
    }
    assert!(offered.is_empty(), "Run is offered with: {offered:?}");
}

#[test]
fn text_in_the_color_of_the_background_has_no_run_button() {
    let window = block("printf '  ! echo a\\033[38;2;1;2;3;48;2;1;2;3m; echo unseen\\033[0m\\n'");
    assert_no_run(&window, "foreground equals background");
}

#[test]
fn the_buttons_do_not_cover_the_command_they_run() {
    let mut window = block(
        "cols=$(stty size | cut -d' ' -f2); \
         printf '  ! echo a%*s; echo tail\\n' $((cols - 22)) ''",
    );
    if !window.has("bang-run-0-0") {
        return;
    }
    let grid = window.grid();
    let (width, row_height) = (grid.columns(), grid.row_height());
    // The command is on the first row and ends one column before the edge.
    let (left, top) = window.origin_of(0);
    let runtime = window.runtime();
    let dom = runtime.dom();
    let layout = runtime.computed().unwrap();
    let overlay = layout.nodes[dom.by_id("bang-overlay-0-0").unwrap().index()].bounds;
    let text_end = left + (width - 1) as f32 * 8.;
    assert!(
        overlay.x >= text_end || overlay.y >= top + row_height,
        "the buttons {overlay:?} lie on the command, which ends at {text_end}"
    );
}

#[test]
fn cmd_click_does_not_type_a_character_that_does_not_show() {
    let mut window = block(&format!("printf '  ! echo a{}b\\n'", octal('\u{202e}')));
    cmd_click(&mut window, 6., 0.);
    let text = received_after_marker(&mut window);
    assert!(text.contains("input=<marker>"), "{text}");
}

#[test]
fn cmd_click_does_not_type_a_command_that_starts_above_the_screen() {
    let script = "stty -echo; rows=$(stty size | cut -d' ' -f1); \
        printf '  ! echo unseen &&\\n    echo shown\\n\\n'; \
        i=0; while [ $i -lt $((rows - 4)) ]; do echo filler; i=$((i + 1)); done; \
        echo READY; IFS= read -r cmd; printf 'input=<%s>\\n' \"$cmd\"; read end";
    let mut window = Window::tabs_with_undo_grace(&[script], Duration::ZERO);
    let grid = window.see("READY");
    assert!(grid.text().starts_with("    echo shown"), "{}", grid.text());
    cmd_click(&mut window, 6., 0.);
    let text = received_after_marker(&mut window);
    assert!(text.contains("input=<marker>"), "{text}");
}
