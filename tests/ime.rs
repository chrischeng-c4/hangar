//! Input methods, with Zhuyin as the example, and no window: the events go
//! through the Surface runtime as the native host sends them.
//!
//! What the native host and macOS decide themselves is not covered here.

mod support;

use std::time::Duration;

use rusterm::terminal::SpawnOptions;
use support::*;
use surface::CellFlags;
use surface_app::{ImeEvent, Key, KeyOutcome, KeyPress, KeyStroke, Modifiers};

/// What is composed before "你" is chosen.
const PREEDIT: &str = "ㄋㄧˇ";

/// A script that prints the first `count` bytes it gets, in hexadecimal.
/// Nothing else of its input shows on the screen.
fn reads(count: usize) -> String {
    format!("stty -echo -icanon; echo ready; head -c {count} | od -An -tx1; echo end; read x")
}

/// The bytes that `od` printed, with one space between them.
fn bytes_on(screen: &str) -> String {
    let after = screen.split("ready").nth(1).expect("the program is ready");
    let dump = after.split("end").next().expect("a dump");
    dump.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The next byte the program of `session` gets is `z`: nothing that was
/// done before reached it.
fn assert_nothing_was_sent(window: &mut Window, session: u64) {
    window.type_text("z");
    window.wait("the dump", |w| w.grid_of(session).text().contains("end"));
    assert_eq!(bytes_on(&window.grid_of(session).text()), "7a");
}

fn commit(text: &str) -> ImeEvent {
    ImeEvent::Commit(text.to_owned())
}

/// The cells of the terminal show the preedit. The field takes it too, but
/// paints it in no color, so `draws` alone says nothing here.
fn shows_preedit(window: &Window, session: u64) -> bool {
    window.draws(PREEDIT) && window.grid_of(session).text().contains(PREEDIT)
}

/// Nothing of a composition is left.
fn assert_no_preedit(window: &Window, session: u64) {
    assert!(!window.composing());
    let editor = window
        .runtime()
        .editor(&format!("terminal-input-{session}"));
    assert!(editor.is_none_or(|editor| editor.composition().is_none()));
    assert!(!window.draws(PREEDIT), "the preedit is still drawn");
    assert!(!window.grid_of(session).text().contains(PREEDIT));
}

#[test]
fn a_preedit_is_shown_and_sends_nothing() {
    let mut window = Window::sh(&reads(1));
    window.see("ready");
    let before = window.grid().text();
    window.preedit(PREEDIT);
    assert!(window.composing());
    assert!(shows_preedit(&window, 0));
    assert_eq!(
        window.runtime().editor("terminal-input-0").unwrap().value(),
        ""
    );
    window.settle(Duration::from_millis(200));
    // Nothing but the preedit itself, at the cursor (issue 225).
    let composed = before.replacen("ready\n", &format!("ready\n{PREEDIT}"), 1);
    assert_eq!(window.grid().text(), composed);

    window.ime(ImeEvent::Cancel);
    assert_eq!(window.grid().text(), before);
    assert_nothing_was_sent(&mut window, 0);
}

#[test]
fn a_commit_is_sent_once_as_utf_8() {
    let mut window = Window::sh(&reads(7));
    window.see("ready");
    window.preedit(PREEDIT);
    // The native host gets an empty preedit right before the commit.
    window.preedit("");
    window.ime(commit("你好"));
    assert_no_preedit(&window, 0);
    // A second copy would come before this.
    window.type_text(".");
    window.wait("the dump", |w| w.grid().text().contains("end"));
    assert_eq!(bytes_on(&window.grid().text()), "e4 bd a0 e5 a5 bd 2e");
}

#[test]
fn committed_chinese_takes_two_cells_each() {
    let mut window = Window::sh("echo ready; read line; read x");
    window.see("ready");
    window.preedit(PREEDIT);
    window.ime(commit("你好"));
    let grid = window.see("你好");
    let row = grid.row(1);
    for (column, character) in [(0, '你'), (2, '好')] {
        assert_eq!(row[column].character, character);
        assert!(row[column].flags.contains(CellFlags::WIDE));
        assert_eq!(row[column + 1].character, '\0');
    }
    assert_eq!(grid.cursor_state().expect("a cursor").column, 4);
}

#[test]
fn a_cancel_sends_nothing_and_clears_the_preedit() {
    // Escape in the input method: a cancel, or only an empty preedit.
    for cancel in [
        ImeEvent::Cancel,
        ImeEvent::Preedit {
            text: String::new(),
            selection: None,
        },
    ] {
        let mut window = Window::sh(&reads(1));
        window.see("ready");
        window.preedit(PREEDIT);
        assert!(shows_preedit(&window, 0));
        window.ime(cancel);
        assert!(!window.composing());
        assert!(!window.draws(PREEDIT));
        assert!(!window.grid().text().contains(PREEDIT));
        assert_nothing_was_sent(&mut window, 0);
    }
}

#[test]
fn keys_do_not_reach_the_program_during_a_preedit() {
    let mut window = Window::sh(&reads(1));
    window.see("ready");
    window.preedit(PREEDIT);
    let control = Modifiers {
        control: true,
        ..Modifiers::default()
    };
    let command = Modifiers {
        meta: true,
        ..Modifiers::default()
    };
    for (key, modifiers) in [
        (Key::Enter, Modifiers::default()),
        (Key::Backspace, Modifiers::default()),
        (Key::Delete, Modifiers::default()),
        (Key::Escape, Modifiers::default()),
        (Key::Tab, Modifiers::default()),
        (Key::ArrowUp, Modifiers::default()),
        (Key::ArrowDown, Modifiers::default()),
        (Key::ArrowLeft, Modifiers::default()),
        (Key::ArrowRight, Modifiers::default()),
        (Key::Character("c".into()), control),
        // A shortcut of rusterm.
        (Key::Character("t".into()), command),
    ] {
        // As the window routes it: the host stops at its composition check.
        assert_eq!(window.key(key.clone(), modifiers), Routed::Composing);
        // The runtime refuses the handler and the shortcuts by itself too.
        let press = KeyPress::new(key.clone(), modifiers);
        assert!(
            !window.runtime_mut().key(&press).unwrap(),
            "{key:?} was taken"
        );
        assert!(
            !window.runtime_mut().shortcut(&press).unwrap(),
            "{key:?} ran"
        );
    }
    // Text that is not from the input method is not taken either.
    window.type_text("q");
    assert!(!window.has("session-1"));
    assert!(window.composing() && shows_preedit(&window, 0));

    window.ime(ImeEvent::Cancel);
    assert_nothing_was_sent(&mut window, 0);
}

#[test]
fn keys_reach_the_program_again_once_the_preedit_is_empty() {
    let mut window = Window::sh(&reads(1));
    window.see("ready");
    window.preedit(PREEDIT);
    // The last symbol was deleted in the input method.
    window.preedit("");
    window.enter();
    window.wait("the dump", |w| w.grid().text().contains("end"));
    // Enter is a carriage return; the terminal turns it into a line feed.
    assert_eq!(bytes_on(&window.grid().text()), "0a");
}

#[test]
fn a_tab_switch_drops_the_preedit() {
    let script = reads(1);
    let mut window = Window::tabs(&[&script, &script]);
    window.see("ready");
    window.chord("t");
    window.wait("second tab", |w| w.grid_of(1).text().contains("ready"));
    window.press("session-0");
    window.preedit(PREEDIT);

    window.press("session-1");
    assert_eq!(window.runtime().focused(), Some("terminal-input-1"));
    assert_no_preedit(&window, 1);
    // The host sends a late commit to the field that composed. It is gone.
    assert!(!window.ime_for("terminal-input-0", commit("你")));
    assert_nothing_was_sent(&mut window, 1);

    window.press("session-0");
    assert_no_preedit(&window, 0);
    assert_nothing_was_sent(&mut window, 0);
}

#[test]
fn output_during_a_preedit_keeps_it() {
    let scratch = Scratch::new("ime-output");
    let gate = scratch.0.join("go");
    let mut options = sh("stty -echo -icanon; echo ready; \
         while [ ! -e \"$GATE\" ]; do sleep 0.02; done; echo more; \
         head -c 3 | od -An -tx1; echo end; read x");
    options.env.push(("GATE".into(), gate.clone().into()));
    let mut window = Window::open(Ok(options));
    window.see("ready");
    window.preedit(PREEDIT);
    let before = window.caret();

    std::fs::write(&gate, "").unwrap();
    window.see("more");
    assert!(window.composing() && shows_preedit(&window, 0));
    // The preedit stays at the cursor, one row further down.
    let after = window.caret();
    assert_eq!(after.x, before.x);
    assert!(after.y > before.y, "{before:?} {after:?}");

    window.ime(commit("你"));
    window.wait("the dump", |w| w.grid().text().contains("end"));
    let screen = window.grid().text();
    let dump = screen.split("more").nth(1).unwrap().split("end").next();
    let bytes: Vec<&str> = dump.unwrap().split_whitespace().collect();
    assert_eq!(bytes, ["e4", "bd", "a0"]);
}

#[test]
fn the_exit_of_the_shell_leaves_the_preedit_harmless() {
    let scratch = Scratch::new("ime-exit");
    let gate = scratch.0.join("go");
    let mut first: SpawnOptions =
        sh("echo ready; while [ ! -e \"$GATE\" ]; do sleep 0.02; done; exit 0");
    first.env.push(("GATE".into(), gate.clone().into()));
    let mut window = Window::open(Ok(first));
    window.see("ready");
    window.preedit(PREEDIT);

    std::fs::write(&gate, "").unwrap();
    window.wait("exit notice", |w| w.has("shell-exit"));
    // Nothing ends the composition: the input method still has it.
    assert_eq!(window.runtime().focused(), Some("terminal-input-0"));
    assert!(window.composing() && shows_preedit(&window, 0));
    // A program that ended takes no keys, so there is no cursor.
    assert_eq!(window.grid().cursor_state(), None);
    // The notice takes some rows, so the blank end of the screen is left out.
    // The preedit goes away with the commit, and nothing comes for it.
    let screen = window.grid().text().replace(PREEDIT, "");
    let screen = screen.trim_end().to_owned();
    window.ime(commit("你"));
    assert_no_preedit(&window, 0);
    assert_eq!(window.grid().text().trim_end(), screen);
}

/// The height of a row of the grid: rusterm asks for it in pixels.
const ROW: f32 = 17.;

/// The top left of the cell of the terminal cursor, in window pixels.
fn cursor_at(window: &Window) -> (f32, f32) {
    let grid = window.grid();
    let cursor = grid.cursor_state().expect("a cursor");
    let (x, y) = window.origin_of(0);
    (x + cursor.column as f32 * 8., y + cursor.row as f32 * ROW)
}

#[test]
fn the_candidate_window_follows_the_terminal_cursor() {
    let mut window = Window::sh("echo one; printf 'two> '; read x; printf '\\033[10;20H'; read x");
    window.see("two>");
    let (x, y) = cursor_at(&window);
    let caret = window.caret();
    assert_eq!((caret.x, caret.y), (x, y), "at the prompt");
    assert!(caret.height > 0.);

    // Within a preedit it is at the start of the part that is changing, and
    // that is all of it when the input method names only a cursor (issue 225).
    window.preedit(PREEDIT);
    assert_eq!((window.caret().x, window.caret().y), (x, y));
    // The cursor of the grid is behind it: two, two and one cell.
    assert_eq!(cursor_at(&window), (x + 5. * 8., y));
    for (part, cells) in [((3, 6), 2.), ((6, 8), 4.), ((0, 3), 0.), ((0, 0), 0.)] {
        window.ime(ImeEvent::Preedit {
            text: PREEDIT.to_owned(),
            selection: Some(part),
        });
        assert_eq!(window.caret().x, x + cells * 8., "{part:?}");
    }
    window.ime(ImeEvent::Cancel);

    window.enter();
    window.until("the cursor move", |grid| {
        grid.cursor_state().is_some_and(|c| c.column == 19)
    });
    let caret = window.caret();
    assert_eq!((caret.x, caret.y), cursor_at(&window), "after the move");
}

/// Programs like agent interfaces hide the cursor and draw their own.
#[test]
fn a_hidden_cursor_still_places_the_candidate_window() {
    let mut window = Window::sh("echo one; printf 'two> \\033[?25l'; read x");
    window.see("two>");
    window.draw();
    assert!(window.grid().cursor_state().is_none(), "no cursor is drawn");
    let (x, y) = window.origin_of(0);
    let caret = window.caret();
    assert_eq!((caret.x, caret.y), (x + 5. * 8., y + ROW));
}

#[test]
fn shift_enter_and_option_chords_do_not_bypass_active_composition() {
    let mut window = Window::sh(&format!("printf '\\033[>1u'; {}", reads(1)));
    window.see("ready");
    window.preedit(PREEDIT);
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    let alt = Modifiers {
        alt: true,
        ..Modifiers::default()
    };
    assert_eq!(window.key(Key::Enter, shift), Routed::Composing);
    assert_eq!(window.key(Key::Enter, alt), Routed::Composing);
    assert_eq!(
        window.key(Key::Character("p".into()), alt),
        Routed::Composing
    );
    assert_eq!(
        window.key(Key::Character("j".into()), alt),
        Routed::Composing
    );
    window.ime(ImeEvent::Cancel);
    assert_nothing_was_sent(&mut window, 0);
}

// Drive the same route as the macOS host. A non-Latin input source may
// report a logical character or only a physical key.
fn layout_key(
    window: &mut Window,
    symbol: Option<&str>,
    latin: &str,
    mods: Modifiers,
) -> KeyOutcome {
    let stroke = match symbol {
        Some(s) => KeyStroke::new(Some(Key::Character(s.into())), mods).with_text(s),
        None => KeyStroke::new(None, mods),
    };
    window
        .runtime_mut()
        .key_stroke(&stroke, || Some(Key::Character(latin.into())))
        .unwrap()
}

fn command() -> Modifiers {
    Modifiers {
        meta: true,
        ..Default::default()
    }
}

#[test]
fn zhuyin_command_c_copies_the_grid_selection() {
    let mut window = Window::sh("echo 'hello world'; read line");
    window.see("hello world");
    window.pointer(down, 0., 0.);
    window.pointer(moved, 4., 0.);
    window.pointer(up, 4., 0.);
    assert_eq!(window.runtime().focused(), Some("terminal-input-0"));
    for logical in [Some("ㄏ"), None] {
        window.clipboard.set_text("before").unwrap();
        let result = layout_key(&mut window, logical, "c", command());
        assert!(matches!(result, KeyOutcome::Consumed), "{result:?}");
        assert_eq!(window.clipboard.get_text(), Ok(Some("hello".into())));
    }

    window.pointer(down, 1., 0.);
    window.pointer(up, 1., 0.);
    window.clipboard.set_text("keep").unwrap();
    assert!(matches!(
        layout_key(&mut window, Some("ㄏ"), "c", command()),
        KeyOutcome::Consumed
    ));
    assert_eq!(window.clipboard.get_text(), Ok(Some("keep".into())));
}

#[test]
fn zhuyin_command_v_uses_terminal_bracketed_paste_once() {
    let scratch = Scratch::new("ime-paste");
    let out = scratch.0.join("bytes");
    let expected = "\x1b[200~你好\r世界\x1b[201~.";
    for logical in [Some("ㄒ"), None] {
        let script = "stty raw -echo; printf '\\033[?2004hready\\r\\n'; \
                         head -c \"$COUNT\" > \"$OUT\"; echo end; read x";
        let options = sh(script)
            .env("COUNT", expected.len().to_string())
            .env("OUT", &out);
        let mut window = Window::open(Ok(options));
        window.see("ready");
        window.clipboard.set_text("你好\n世界").unwrap();
        let result = layout_key(&mut window, logical, "v", command());
        assert!(matches!(result, KeyOutcome::Consumed), "{result:?}");
        // A duplicate paste would arrive before the full stop.
        window.type_text(".");
        window.see("end");
        assert_eq!(std::fs::read(&out).unwrap(), expected.as_bytes());
        assert_eq!(window.runtime().focused(), Some("terminal-input-0"));
    }
}

#[test]
fn zhuyin_control_chords_still_send_terminal_bytes() {
    let mut window =
        Window::sh("stty raw -echo; echo ready; head -c 3 | od -An -tx1; echo end; read x");
    window.see("ready");
    window.clipboard.set_text("keep").unwrap();
    let control = Modifiers {
        control: true,
        ..Default::default()
    };
    for (symbol, latin) in [("ㄏ", "c"), ("ㄒ", "v")] {
        assert!(matches!(
            layout_key(&mut window, Some(symbol), latin, control),
            KeyOutcome::Consumed
        ));
    }
    window.type_text(".");
    window.see("end");
    assert_eq!(bytes_on(&window.grid().text()), "03 16 2e");
    assert_eq!(window.clipboard.get_text(), Ok(Some("keep".into())));
}

#[test]
fn zhuyin_typing_and_preedit_keep_their_own_keys() {
    let mut window = Window::sh(&reads(4));
    window.see("ready");
    window.clipboard.set_text("keep").unwrap();
    for (symbol, latin) in [("ㄏ", "c"), ("ㄒ", "v")] {
        let outcome = layout_key(&mut window, Some(symbol), latin, Modifiers::default());
        assert!(
            matches!(outcome, KeyOutcome::Dispatch(surface_app::Event::Text(t)) if t == symbol)
        );
    }
    window.preedit(PREEDIT);
    for (symbol, latin) in [("ㄏ", "c"), ("ㄒ", "v")] {
        assert!(matches!(
            layout_key(&mut window, Some(symbol), latin, command()),
            KeyOutcome::Composing
        ));
    }
    assert!(window.composing() && shows_preedit(&window, 0));
    window.ime(commit("你"));
    window.type_text(".");
    window.see("end");
    assert_eq!(bytes_on(&window.grid().text()), "e4 bd a0 2e");
    assert_eq!(window.clipboard.get_text(), Ok(Some("keep".into())));
}

#[test]
fn zhuyin_clipboard_chords_stay_in_search_and_dialog_fields() {
    let mut window = Window::sh(&reads(1));
    window.see("ready");
    window.clipboard.set_text("keep").unwrap();
    window.chord("f");
    for field in ["terminal-search-input", "workspace-name"] {
        if field == "workspace-name" {
            window.key(Key::Escape, Modifiers::default());
            window.draw();
            window.press("new-workspace");
            window.press(field);
        }
        assert_eq!(window.runtime().focused(), Some(field));
        assert!(matches!(
            layout_key(&mut window, Some("ㄏ"), "c", command()),
            KeyOutcome::Copy
        ));
        assert!(matches!(
            layout_key(&mut window, Some("ㄒ"), "v", command()),
            KeyOutcome::Paste
        ));
    }
    window.press("new-workspace-dialog-cancel");
    assert_nothing_was_sent(&mut window, 0);
}

#[test]
fn zhuyin_paste_on_the_screen_restores_terminal_input_focus() {
    let mut window = Window::sh(&reads(2));
    window.see("ready");
    window.clipboard.set_text("v").unwrap();
    window.press("terminal-screen-0");
    assert_eq!(window.runtime().focused(), Some("terminal-screen-0"));
    let outcome = layout_key(&mut window, Some("ㄒ"), "v", command());
    assert!(matches!(outcome, KeyOutcome::Consumed), "{outcome:?}");
    window.draw();
    assert_eq!(window.runtime().focused(), Some("terminal-input-0"));
    window.type_text(".");
    window.see("end");
    assert_eq!(bytes_on(&window.grid().text()), "76 2e");
}

#[test]
fn zhuyin_command_with_extra_modifiers_bypasses_terminal_clipboard_actions() {
    let mut window = Window::sh(&reads(1));
    window.see("ready");
    window.clipboard.set_text("keep").unwrap();
    for mods in [
        Modifiers {
            shift: true,
            ..command()
        },
        Modifiers {
            alt: true,
            ..command()
        },
        Modifiers {
            control: true,
            ..command()
        },
    ] {
        let outcome = layout_key(&mut window, Some("ㄒ"), "v", mods);
        assert!(!matches!(outcome, KeyOutcome::Consumed), "{mods:?}");
    }
    assert_nothing_was_sent(&mut window, 0);
}
