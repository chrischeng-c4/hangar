//! Run and ⌘+Click send only what the user can see in a `! <cmd>` block.
//!
//! The programs here print the blocks. Nothing that is read back is executed.

mod support;

use std::time::Duration;

use support::*;
use surface_app::{Modifiers, PointerButton, PointerInput, PointerPhase, ScrollInput};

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
    ("ideographic space", '\u{3000}'),
    ("variation selector", '\u{fe0f}'),
    ("object replacement character", '\u{fffc}'),
    ("a letter without a picture", '\u{16910}'),
];

#[test]
fn a_command_with_ordinary_text_can_be_run() {
    let window = block("printf '  ! echo 中文 \"é ✅\" | cat\\n'");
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
    let window = block(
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

/// The command of the first block in `colors`, an SGR parameter list.
fn colored(colors: &str) -> Window {
    block(&format!(
        "printf '  ! echo a\\033[{colors}m; echo b\\033[0m\\n'"
    ))
}

#[test]
fn text_that_can_hardly_be_seen_has_no_run_button() {
    for (name, colors) in [
        ("hidden", "8"),
        ("inverse of one color", "7;38;2;1;2;3;48;2;1;2;3"),
        ("very dark", "38;2;30;35;40"),
    ] {
        assert_no_run(&colored(colors), name);
    }
}

#[test]
fn gray_and_dim_text_can_be_run() {
    for (name, colors) in [
        ("gray", "38;2;110;110;110"),
        ("bright black", "90"),
        ("dim", "2"),
        ("inverse", "7"),
    ] {
        let window = colored(colors);
        assert!(window.has("bang-run-0-0"), "{name}");
    }
}

#[test]
fn every_row_of_a_command_is_looked_at() {
    let window = block(&format!(
        "printf '  ! echo a &&\\n    echo b{}\\n'",
        octal('\u{200b}')
    ));
    assert_no_run(&window, "the second row");
}

#[test]
fn a_command_that_goes_on_below_the_screen_has_no_run_button() {
    let script = "stty -echo; i=0; while [ $i -lt 100 ]; do echo filler; i=$((i + 1)); done; \
        printf '  ! echo shown &&\\n    echo below\\n\\nREADY\\n'; read x";
    let mut window = Window::tabs_with_undo_grace(&[script], Duration::ZERO);
    window.see("READY");
    let row_height = window.grid().row_height();
    let (x, y) = window.origin_of(0);
    window
        .runtime_mut()
        .dispatch_scroll_input(ScrollInput {
            position: (x + 40., y + 40.),
            // The cursor line, `READY`, the blank line and the second row.
            delta: (0., -4. * row_height),
            modifiers: Modifiers::default(),
        })
        .unwrap();
    window.until("the first row at the bottom", |grid| {
        grid.text().trim_end().ends_with("! echo shown &&")
    });
    assert_no_run(&window, "cut at the bottom");
}

#[test]
fn a_command_that_turns_unreadable_while_the_button_is_held_is_not_sent() {
    let script = "stty -echo; printf '  ! echo a; echo b\\n\\nREADY\\n'; read x; \
        printf '\\033[H\\033[K  ! echo a\\033[38;2;1;2;3;48;2;1;2;3m; echo b\\033[0m\\n\\nCHANGED\\n'; \
        IFS= read -r cmd; printf 'input=<%s>\\n' \"$cmd\"; read end";
    let mut window = Window::tabs_with_undo_grace(&[script], Duration::ZERO);
    window.see("READY");
    let (x, y) = {
        let dom = window.runtime().dom();
        let id = dom.by_id("bang-run-0-0").expect("a Run button");
        let bounds = window.runtime().computed().unwrap().nodes[id.index()].bounds;
        (
            bounds.x + bounds.width * 0.5,
            bounds.y + bounds.height * 0.5,
        )
    };
    let pointer = |window: &mut Window, phase| {
        window
            .runtime_mut()
            .dispatch_pointer_input(PointerInput {
                phase,
                button: Some(PointerButton::Primary),
                position: (x, y),
                bounds: surface::Rect::default(),
                modifiers: Modifiers::default(),
                click_count: u8::from(phase == PointerPhase::Down),
            })
            .unwrap();
        window.draw();
    };
    pointer(&mut window, PointerPhase::Down);
    window.enter();
    window.see("CHANGED");
    pointer(&mut window, PointerPhase::Up);
    let text = received_after_marker(&mut window);
    assert!(text.contains("input=<marker>"), "{text}");
}

fn copied(command: &str) -> String {
    let printed: String = command.chars().map(octal).collect();
    let mut window = block(&format!("printf '  ! {printed}\\n'"));
    window.press("bang-copy-0-0");
    window.clipboard.get_text().unwrap().unwrap()
}

#[test]
fn copy_writes_a_character_that_does_not_show_as_its_number() {
    assert_eq!(
        copied("echo a\u{202e}b\u{200b}c\u{e0041}d\u{200d}e"),
        "echo a<U+202E>b<U+200B>c<U+E0041>d<U+200D>e"
    );
}

#[test]
fn copy_keeps_emoji_and_chinese_text_as_it_is() {
    let command = "echo 👨\u{200d}👩 ✔\u{fe0f} 中\u{3000}文";
    assert_eq!(copied(command), command);
}

#[test]
fn an_emoji_with_one_selector_can_be_run() {
    let window = block("printf '  ! echo ✔\u{fe0f} ⚠\u{fe0f}\\n'");
    assert!(window.has("bang-run-0-0"));
}

#[test]
fn a_selector_that_is_alone_or_repeated_has_no_run_button() {
    for (name, command) in [
        ("after a Chinese character", "echo 中\u{fe0f}"),
        ("two after an emoji", "echo ✔\u{fe0f}\u{fe0f}"),
        ("another selector", "echo ✔\u{fe01}"),
    ] {
        let printed: String = command.chars().map(octal).collect();
        assert_no_run(&block(&format!("printf '  ! {printed}\\n'")), name);
    }
}

#[test]
fn copy_numbers_a_selector_that_is_alone_or_repeated() {
    assert_eq!(
        copied("echo 中\u{fe0f} ✔\u{fe0f}\u{fe0f}"),
        "echo 中<U+FE0F> ✔\u{fe0f}<U+FE0F>"
    );
}

#[test]
fn copy_gives_the_text_that_is_in_the_background_color() {
    let mut window = colored("38;2;1;2;3;48;2;1;2;3");
    window.press("bang-copy-0-0");
    assert_eq!(
        window.clipboard.get_text(),
        Ok(Some("echo a; echo b".into()))
    );
}

/// A command whose end lies where the buttons are, between the rows `above`
/// and `below`. Returns the row of the buttons.
fn buttons_row(above: &str, below: &str) -> Option<usize> {
    let script = format!(
        "stty -echo; cols=$(stty size | cut -d' ' -f2); \
         full() {{ printf 'x%*sx\\n' $((cols - 3)) ''; }}; \
         {above}; printf '  ! echo a%*s; echo tail\\n' $((cols - 22)) ''; {below}; \
         printf '\\nREADY\\n'; read end"
    );
    let mut window = Window::tabs_with_undo_grace(&[&script], Duration::ZERO);
    window.see("READY");
    if !window.has("bang-overlay-0-0") {
        return None;
    }
    let row_height = window.grid().row_height();
    let (_, top) = window.origin_of(0);
    let runtime = window.runtime();
    let id = runtime.dom().by_id("bang-overlay-0-0").unwrap();
    let bounds = runtime.computed().unwrap().nodes[id.index()].bounds;
    Some(((bounds.y - top) / row_height) as usize)
}

#[test]
fn the_buttons_move_below_then_above_then_go_away() {
    assert_eq!(buttons_row("echo", "echo"), Some(2), "below");
    assert_eq!(buttons_row("echo", "full"), Some(0), "above");
    assert_eq!(buttons_row("full", "full"), None, "nowhere");
}

#[test]
fn a_mark_on_a_blank_in_the_background_color_has_no_run_button() {
    let window = block("printf '  ! echo a\\033[38;2;1;2;3;48;2;1;2;3m \\314\\270\\033[0mz\\n'");
    assert_no_run(&window, "a combining mark on a blank");
}

#[test]
fn copy_numbers_every_space_but_the_ideographic_one() {
    let spaces = "\u{a0}\u{1680}\u{2003}\u{2028}\u{2029}\u{202f}\u{205f}";
    assert_eq!(
        copied(&format!("echo a{spaces}b\u{3000}c")),
        "echo a<U+00A0><U+1680><U+2003><U+2028><U+2029><U+202F><U+205F>b\u{3000}c"
    );
}

#[test]
fn copy_keeps_a_joiner_only_between_two_emoji() {
    assert_eq!(
        copied("echo 中\u{fe0f}\u{200d}😀 ❤\u{fe0f}\u{200d}🔥"),
        "echo 中<U+FE0F><U+200D>😀 ❤\u{fe0f}\u{200d}🔥"
    );
}

/// The buttons beside a command of two rows stay inside their one row.
#[test]
fn buttons_on_a_free_row_do_not_reach_into_the_next_row() {
    for (below, expected) in [("echo", 3), ("full", 0)] {
        let script = format!(
            "stty -echo; cols=$(stty size | cut -d' ' -f2); \
             full() {{ printf 'x%*sx\\n' $((cols - 3)) ''; }}; \
             echo; printf '  ! echo a%*s&&\\n' $((cols - 14)) ''; \
             printf '    echo b%*sc\\n' $((cols - 12)) ''; {below}; \
             printf '\\nREADY\\n'; read end"
        );
        let mut window = Window::tabs_with_undo_grace(&[&script], Duration::ZERO);
        window.see("READY");
        let row_height = window.grid().row_height();
        let (_, top) = window.origin_of(0);
        let runtime = window.runtime();
        let dom = runtime.dom();
        let layout = runtime.computed().unwrap();
        let start = top + expected as f32 * row_height;
        for id in ["bang-overlay-0-0", "bang-run-0-0", "bang-copy-0-0"] {
            let bounds = layout.nodes[dom.by_id(id).expect(id).index()].bounds;
            assert!(
                bounds.y >= start && bounds.y + bounds.height <= start + row_height,
                "{id} {bounds:?} leaves row {expected} ({start}, {row_height} high)"
            );
        }
    }
}

/// What each way of taking a command gets for one that a wide character made
/// wrap one column early.
#[test]
fn every_way_of_taking_a_command_gives_the_same_text_at_a_wide_wrap() {
    let mut results = Vec::new();
    let mut columns = 0;
    for way in ["bang-run-0-0", "bang-tty-0-0", "bang-copy-0-0", "cmd-click"] {
        let file = std::env::temp_dir().join(format!("hg-wide-{}-{way}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let script = format!(
            "stty -echo; echo SIZED?; read go; cols=$(stty size | cut -d' ' -f2); \
             printf '  ! echo '; printf '%*s' $((cols - 10)) '' | tr ' ' x; \
             printf '中文\\n\\nREADY\\n'; IFS= read -r cmd; \
             printf %s \"$cmd\" > '{}'; echo SAVED; read end",
            file.display()
        );
        let mut window = Window::tabs_with_undo_grace(&[&script], Duration::ZERO);
        // The window has given the terminal its size by the time it shows.
        window.see("SIZED?");
        window.enter();
        window.see("READY");
        columns = window.grid().columns() as usize;
        let text = match way {
            "bang-copy-0-0" => {
                window.press(way);
                window.clipboard.get_text().unwrap().unwrap()
            }
            _ => {
                if way == "cmd-click" {
                    cmd_click(&mut window, 6., 1.);
                    window.enter();
                } else {
                    window.press(way);
                }
                window.see("SAVED");
                std::fs::read_to_string(&file).unwrap()
            }
        };
        let _ = std::fs::remove_file(&file);
        results.push((way, text));
    }
    let command = format!("echo {}中文", "x".repeat(columns - 10));
    let tty = format!("rusterm tty -- /bin/sh -c '{command}'");
    for (way, text) in results {
        let expected = if way == "bang-tty-0-0" {
            &tty
        } else {
            &command
        };
        assert_eq!(&text, expected, "{way}");
    }
}

#[test]
fn cmd_click_sends_nothing_when_the_screen_is_not_the_one_drawn() {
    let base = std::env::temp_dir().join(format!("hg-drawn-{}", std::process::id()));
    let (go, gone) = (base.with_extension("go"), base.with_extension("gone"));
    for file in [&go, &gone] {
        let _ = std::fs::remove_file(file);
    }
    let script = format!(
        "stty -echo; printf '  ! echo shown\\n\\nREADY\\n'; \
         while [ ! -f '{}' ]; do sleep 0.05; done; \
         printf '\\033[H\\033[K  ! echo other\\n\\n'; touch '{}'; \
         IFS= read -r cmd; printf '\\n\\n\\ninput=<%s>\\n' \"$cmd\"; read end",
        go.display(),
        gone.display()
    );
    let mut window = Window::tabs_with_undo_grace(&[&script], Duration::ZERO);
    window.see("READY");
    let (x, y) = window.origin_of(0);
    std::fs::write(&go, "").unwrap();
    while !gone.exists() {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(300));
    // The window has not drawn the new screen: the user clicks the old one.
    for (phase, click_count) in [(PointerPhase::Down, 1), (PointerPhase::Up, 0)] {
        window
            .runtime_mut()
            .dispatch_pointer_input(PointerInput {
                phase,
                button: Some(PointerButton::Primary),
                position: (x + 49., y + 1.),
                bounds: surface::Rect::default(),
                modifiers: Modifiers {
                    meta: true,
                    ..Modifiers::default()
                },
                click_count,
            })
            .unwrap();
    }
    let text = received_after_marker(&mut window);
    assert!(text.contains("input=<marker>"), "{text}");
    for file in [go, gone] {
        let _ = std::fs::remove_file(file);
    }
}

#[test]
fn cmd_click_sends_nothing_when_the_drawn_command_was_longer() {
    let base = std::env::temp_dir().join(format!("hg-shorter-{}", std::process::id()));
    let (go, gone) = (base.with_extension("go"), base.with_extension("gone"));
    for file in [&go, &gone] {
        let _ = std::fs::remove_file(file);
    }
    let script = format!(
        "stty -echo; printf '  ! echo a &&\\n    echo b\\n\\nREADY\\n'; \
         while [ ! -f '{}' ]; do sleep 0.05; done; \
         printf '\\033[H\\033[K  ! echo a &&\\n\\033[K'; touch '{}'; \
         IFS= read -r cmd; printf '\\n\\n\\ninput=<%s>\\n' \"$cmd\"; read end",
        go.display(),
        gone.display()
    );
    let mut window = Window::tabs_with_undo_grace(&[&script], Duration::ZERO);
    window.see("READY");
    let (x, y) = window.origin_of(0);
    std::fs::write(&go, "").unwrap();
    while !gone.exists() {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(300));
    // The window has not drawn the new screen: the user clicks the old one.
    for (phase, click_count) in [(PointerPhase::Down, 1), (PointerPhase::Up, 0)] {
        window
            .runtime_mut()
            .dispatch_pointer_input(PointerInput {
                phase,
                button: Some(PointerButton::Primary),
                position: (x + 49., y + 1.),
                bounds: surface::Rect::default(),
                modifiers: Modifiers {
                    meta: true,
                    ..Modifiers::default()
                },
                click_count,
            })
            .unwrap();
    }
    let text = received_after_marker(&mut window);
    assert!(text.contains("input=<marker>"), "{text}");
    for file in [go, gone] {
        let _ = std::fs::remove_file(file);
    }
}

#[test]
fn cmd_click_while_the_screen_switches_sends_only_what_was_drawn() {
    let got = std::env::temp_dir().join(format!("hg-switch-{}", std::process::id()));
    let _ = std::fs::remove_file(&got);
    let script = format!(
        "stty -echo; (while :; do printf '\\033[H  ! echo AAAA\\033[K\\n\\n'; \
         printf '\\033[H  ! echo BBBB\\033[K\\n\\n'; done) & \
         while IFS= read -r line; do printf '%s\\n' \"$line\" >> '{}'; done",
        got.display()
    );
    let mut window = Window::tabs_with_undo_grace(&[&script], Duration::ZERO);
    window.see("! echo");
    let meta = Modifiers {
        meta: true,
        ..Modifiers::default()
    };
    let mut drawn = Vec::new();
    for _ in 0..60 {
        window.wakes_within(Duration::from_millis(5));
        let row = window.grid().text().lines().next().unwrap_or("").to_owned();
        for (phase, clicks) in [(PointerPhase::Down, 1), (PointerPhase::Up, 0)] {
            window.pointer_raw(phase, Some(PointerButton::Primary), 6., 0., meta, clicks);
        }
        window.enter();
        drawn.push(row);
    }
    window.wakes_within(Duration::from_millis(500));
    let received = std::fs::read_to_string(&got).unwrap_or_default();
    let _ = std::fs::remove_file(&got);
    assert_eq!(received.lines().count(), drawn.len(), "{received}");
    // A click that sends nothing is allowed, but not every one of them.
    assert!(
        received.lines().any(|line| !line.is_empty()),
        "nothing was sent"
    );
    for (line, row) in received.lines().zip(&drawn) {
        assert!(
            line.is_empty() || row.trim() == format!("! {line}"),
            "drawn {row:?}, sent {line:?}"
        );
    }
}
