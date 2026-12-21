//! What the keyboard and the clipboard send to a program.

use surface_app::{Key, KeyPress, Modifiers};

use crate::terminal::KeyboardFlags;

/// The kind of pointer event to encode for terminal mouse reporting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseEventKind {
    Press,
    Drag,
    /// Pointer motion with no button held (DEC private mode 1003).
    Move,
    Release,
    WheelUp,
    WheelDown,
}

/// The bytes for a key press, or `None` when the press is not for the
/// program here: plain text, which arrives as committed text so that input
/// methods work, and Command chords, which belong to rusterm.
///
/// When Kitty keyboard disambiguation is active, modified Enter/Tab/Backspace/
/// Escape/Space/ASCII keys are encoded as CSI u (`ESC [ code ; mods u`).
/// When disabled, plain Enter stays `\r` and Option sends an `ESC`-prefixed
/// Meta sequence for ASCII printable and special keys while leaving non-ASCII
/// layout symbols untouched. F1 to F12 and Insert have the codes of xterm.
pub fn encode(
    press: &KeyPress,
    application_cursor: bool,
    keyboard_flags: KeyboardFlags,
) -> Option<Vec<u8>> {
    let Modifiers {
        shift,
        control,
        alt,
        meta,
    } = press.modifiers;
    if meta {
        return None;
    }
    let disambiguate = keyboard_flags.contains(KeyboardFlags::DISAMBIGUATE);
    let report_all = keyboard_flags.contains(KeyboardFlags::REPORT_ALL_KEYS);
    let kitty = disambiguate || report_all;
    // The xterm / Kitty modifier parameter (1 + bitmask).
    let parameter = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(control);
    let csi_u = |codepoint: u32| match parameter {
        1 => format!("\x1b[{codepoint}u"),
        _ => format!("\x1b[{codepoint};{parameter}u"),
    };
    let cursor = |letter: char| match parameter {
        1 if application_cursor => format!("\x1bO{letter}"),
        1 => format!("\x1b[{letter}"),
        _ => format!("\x1b[1;{parameter}{letter}"),
    };
    let tilde = |number: u8| match parameter {
        1 => format!("\x1b[{number}~"),
        _ => format!("\x1b[{number};{parameter}~"),
    };
    // F1 to F4 have a letter and, without a modifier, SS3.
    let function = |letter: char| match parameter {
        1 => format!("\x1bO{letter}"),
        _ => format!("\x1b[1;{parameter}{letter}"),
    };
    let text = match &press.key {
        Key::Enter if kitty && (parameter > 1 || report_all) => csi_u(13),
        Key::Enter if alt => "\x1b\r".to_owned(),
        Key::Enter => "\r".to_owned(),
        Key::Backspace if kitty && (parameter > 1 || report_all) => csi_u(127),
        Key::Backspace if alt && control => "\x1b\x08".to_owned(),
        Key::Backspace if alt => "\x1b\x7f".to_owned(),
        Key::Backspace if control => "\x08".to_owned(),
        Key::Backspace => "\x7f".to_owned(),
        Key::Tab if kitty && (parameter > 1 || report_all) => csi_u(9),
        Key::Tab if shift && !alt && !control => "\x1b[Z".to_owned(),
        Key::Tab if alt => "\x1b\t".to_owned(),
        Key::Tab => "\t".to_owned(),
        Key::Escape if kitty => csi_u(27),
        Key::Escape if alt => "\x1b\x1b".to_owned(),
        Key::Escape => "\x1b".to_owned(),
        Key::ArrowUp => cursor('A'),
        Key::ArrowDown => cursor('B'),
        Key::ArrowRight if alt && !control && !shift && !application_cursor && !kitty => {
            "\x1bf".to_owned()
        }
        Key::ArrowRight => cursor('C'),
        Key::ArrowLeft if alt && !control && !shift && !application_cursor && !kitty => {
            "\x1bb".to_owned()
        }
        Key::ArrowLeft => cursor('D'),
        Key::Home => cursor('H'),
        Key::End => cursor('F'),
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        Key::F1 => function('P'),
        Key::F2 => function('Q'),
        Key::F3 => function('R'),
        Key::F4 => function('S'),
        Key::F5 => tilde(15),
        Key::F6 => tilde(17),
        Key::F7 => tilde(18),
        Key::F8 => tilde(19),
        Key::F9 => tilde(20),
        Key::F10 => tilde(21),
        Key::F11 => tilde(23),
        Key::F12 => tilde(24),
        Key::Space if kitty && (control || alt || (report_all && shift)) => csi_u(32),
        Key::Space if control && alt => "\x1b\0".to_owned(),
        Key::Space if control => "\0".to_owned(),
        Key::Space if alt => "\x1b ".to_owned(),
        Key::Character(character) if control || alt => {
            if kitty {
                if let Some(ch) = single_ascii_graphic(character) {
                    return Some(csi_u(ch.to_ascii_lowercase() as u32).into_bytes());
                }
                if control {
                    if let Some(code) = kitty_control_codepoint(character) {
                        return Some(csi_u(code).into_bytes());
                    }
                }
            }
            if control && alt {
                return control_code(character).map(|byte| vec![0x1b, byte]);
            }
            if control {
                return control_code(character).map(|byte| vec![byte]);
            }
            if let Some(ch) = single_ascii_graphic(character) {
                return Some(vec![0x1b, ch as u8]);
            }
            return None;
        }
        // Surface will add keys; they are not for the program until
        // rusterm knows their codes.
        _ => return None,
    };
    Some(text.into_bytes())
}

/// A single printable ASCII character (excludes control bytes and non-ASCII
/// composed layout symbols like `"å"` or Zhuyin).
fn single_ascii_graphic(character: &str) -> Option<char> {
    let mut characters = character.chars();
    let (first, None) = (characters.next()?, characters.next()) else {
        return None;
    };
    first.is_ascii_graphic().then_some(first)
}

/// Base ASCII letter codepoint when a layout reports a raw control byte
/// (`\x01`..=`\x1a`) for `Ctrl+<key>` under Kitty CSI-u.
fn kitty_control_codepoint(character: &str) -> Option<u32> {
    let mut characters = character.chars();
    let (first, None) = (characters.next()?, characters.next()) else {
        return None;
    };
    match first {
        '\x01'..='\x1a' => Some(u32::from(first as u8 - 1 + b'a')),
        _ => None,
    }
}

/// Encodes a pointer or wheel event in SGR (`CSI < cb;cx;cy M/m`) or normal
/// X10 (`CSI M cb cx cy`, coordinates clamped to 223) format.
///
/// `column` and `row` are 0-based grid coordinates; `button` is 0 (left),
/// 1 (middle), or 2 (right).
pub fn encode_mouse(
    kind: MouseEventKind,
    button: u8,
    column: u16,
    row: u16,
    modifiers: Modifiers,
    sgr: bool,
) -> Vec<u8> {
    let mut mod_bits = 0u8;
    if modifiers.shift {
        mod_bits |= 4;
    }
    if modifiers.alt {
        mod_bits |= 8;
    }
    if modifiers.control {
        mod_bits |= 16;
    }
    let btn = button.min(2);
    let cb = match kind {
        MouseEventKind::Press => btn | mod_bits,
        MouseEventKind::Drag => (btn + 32) | mod_bits,
        MouseEventKind::Move => (3 + 32) | mod_bits,
        MouseEventKind::Release if sgr => btn | mod_bits,
        MouseEventKind::Release => 3 | mod_bits,
        MouseEventKind::WheelUp => 64 | mod_bits,
        MouseEventKind::WheelDown => 65 | mod_bits,
    };
    let cx = usize::from(column) + 1;
    let cy = usize::from(row) + 1;
    if sgr {
        let suffix = if kind == MouseEventKind::Release {
            'm'
        } else {
            'M'
        };
        format!("\x1b[<{cb};{cx};{cy}{suffix}").into_bytes()
    } else {
        vec![
            0x1b,
            b'[',
            b'M',
            32u8.saturating_add(cb),
            32 + cx.min(223) as u8,
            32 + cy.min(223) as u8,
        ]
    }
}

/// Encodes wheel scrolling on the alternate screen (`?1007h`) as repeated
/// cursor Up (`lines > 0`) or Down (`lines < 0`) escape sequences.
pub fn encode_alternate_scroll(lines: i32, application_cursor: bool) -> Vec<u8> {
    if lines == 0 {
        return Vec::new();
    }
    let seq: &[u8] = match (lines > 0, application_cursor) {
        (true, true) => b"\x1bOA",
        (true, false) => b"\x1b[A",
        (false, true) => b"\x1bOB",
        (false, false) => b"\x1b[B",
    };
    let count = lines.unsigned_abs().min(200) as usize;
    let mut out = Vec::with_capacity(seq.len() * count);
    for _ in 0..count {
        out.extend_from_slice(seq);
    }
    out
}

/// The control character of Control with `character`.
fn control_code(character: &str) -> Option<u8> {
    let mut characters = character.chars();
    let (first, None) = (characters.next()?, characters.next()) else {
        return None;
    };
    match first {
        'a'..='z' | 'A'..='Z' => Some(first.to_ascii_lowercase() as u8 - b'a' + 1),
        // Some layouts report the control character itself.
        '\x01'..='\x1f' => Some(first as u8),
        '@' => Some(0),
        '[' => Some(0x1b),
        '\\' => Some(0x1c),
        ']' => Some(0x1d),
        '^' => Some(0x1e),
        '_' | '/' => Some(0x1f),
        _ => None,
    }
}

/// The bytes for pasted text. With bracketed paste the program gets the
/// text between two markers; escape characters are removed, so the text
/// cannot end the paste itself. Line ends become Return, as when typed.
pub fn paste(text: &str, bracketed: bool) -> Vec<u8> {
    let lines = text.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        let safe = lines.replace(['\x1b', '\x03'], "");
        format!("\x1b[200~{safe}\x1b[201~").into_bytes()
    } else {
        lines.into_bytes()
    }
}

/// Smart paste for terminal apps: when `text` starts with `"! "` (after
/// optional leading horizontal spaces), unwraps TUI hard-wrapped continuation
/// lines into a single shell command.
///
/// When `claude_code` is true, sends a standalone `b"!"` first so Claude Code's
/// Ink TUI switches into native `!` Bash Mode, followed by a bracketed paste of
/// the unwrapped command without the leading `"! "`. Otherwise, pastes the
/// unwrapped `"! <cmd>"` normally so `rush` executes it natively.
pub fn paste_for_app(text: &str, bracketed: bool, claude_code: bool) -> Vec<u8> {
    if let Some(cmd) = unwrap_bang_command(text) {
        if claude_code {
            encode_bang_command(&cmd, bracketed, true)
        } else {
            paste(&format!("! {cmd}"), bracketed)
        }
    } else {
        paste(text, bracketed)
    }
}

/// Encodes an already-unwrapped shell command `<cmd>` (without leading `"! "`)
/// for injection into the active terminal:
/// - In Claude Code: standalone `b"!"` + bracketed paste `<cmd>`.
/// - At a shell prompt: bracketed paste `<cmd>`.
pub fn encode_bang_command(cmd: &str, bracketed: bool, claude_code: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(cmd.len() + 16);
    if claude_code {
        out.push(b'!');
    }
    out.extend_from_slice(&paste(cmd, bracketed));
    out
}

/// If `text` begins with optional horizontal spaces followed by `"! "`, unwraps
/// TUI-wrapped continuation lines into a single clean shell command (without
/// the leading `"! "`).
pub fn unwrap_bang_command(text: &str) -> Option<String> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<&str> = normalized.split('\n').collect();
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    let first = *lines.first()?;
    let after_indent = first.trim_start_matches([' ', '\t']);
    let first_body = after_indent.strip_prefix("! ")?;
    if first_body.trim().is_empty() && lines.len() == 1 {
        return None;
    }

    let mut result = first_body.trim_start_matches([' ', '\t']).to_owned();
    for raw_next in &lines[1..] {
        let next = raw_next.trim();
        if next.is_empty() {
            continue;
        }
        append_wrapped_continuation(&mut result, next);
    }
    let trimmed = result.trim().to_owned();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn append_wrapped_continuation(acc: &mut String, next: &str) {
    if acc.is_empty() {
        acc.push_str(next);
        return;
    }
    // Explicit shell backslash continuation (`\` at end of line).
    if acc.ends_with('\\') && !acc.ends_with("\\\\") {
        acc.pop();
        acc.push_str(next);
        return;
    }
    // Trailing whitespace on the previous line marks a deliberate token boundary.
    if acc.ends_with([' ', '\t']) {
        while acc.ends_with([' ', '\t']) {
            acc.pop();
        }
        acc.push(' ');
        acc.push_str(next);
        return;
    }

    let last_tok = acc.rsplit([' ', '\t']).next().unwrap_or("");
    let first_tok = next.split([' ', '\t']).next().unwrap_or("");

    if should_join_directly(last_tok, first_tok) {
        acc.push_str(next);
    } else {
        acc.push(' ');
        acc.push_str(next);
    }
}

/// Decides whether a TUI-wrapped continuation token belongs to the same token
/// as the previous line's trailing token (e.g. a split UUID, `hitl_` prefix,
/// flag assignment, or path) rather than a new space-separated argument.
fn should_join_directly(last_tok: &str, first_tok: &str) -> bool {
    if last_tok.is_empty() || first_tok.is_empty() {
        return false;
    }
    // Punctuation like `;` directly following a token (e.g. `UUID` + `; do`).
    if first_tok.starts_with(';') {
        return true;
    }
    // Trailing `-` on a non-standalone token (e.g. `hitl_12345678-90ab-4cde-8f01-` + `23456789abcd`).
    if last_tok.len() >= 2
        && last_tok.ends_with('-')
        && first_tok
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return true;
    }
    // Trailing `_`, `/`, `=`, or `:` mid-token (e.g. `hitl_` + `59fe...`, `--flag=` + `val`, `/a/b/` + `c`).
    if last_tok.len() >= 2
        && last_tok.ends_with(['_', '/', '=', ':'])
        && !first_tok.starts_with("--")
    {
        return true;
    }
    // Split right inside a `hitl_` token prefix (e.g. `hi` + `tl_59fe...`).
    for split in 1.."hitl_".len() {
        let (head, tail) = "hitl_".split_at(split);
        if last_tok == head && first_tok.starts_with(tail) {
            return true;
        }
    }
    // Mid-UUID split anywhere across a `8-4-4-4-12` hex UUID (hyphen or hex digits).
    let last_clean = last_tok.trim_matches(|c: char| matches!(c, ';' | ',' | '"' | '\''));
    let first_clean = first_tok.trim_matches(|c: char| matches!(c, ';' | ',' | '"' | '\''));
    if !contains_uuid(last_clean) && !contains_uuid(first_clean) {
        let combined = format!("{last_clean}{first_clean}");
        if contains_uuid(&combined) {
            return true;
        }
    }
    false
}

/// True when `s` contains an RFC 4122 hex UUID (`8-4-4-4-12` hex digits).
fn contains_uuid(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() < 36 {
        return false;
    }
    for start in 0..=bytes.len() - 36 {
        let w = &bytes[start..start + 36];
        if w[8] == b'-'
            && w[13] == b'-'
            && w[18] == b'-'
            && w[23] == b'-'
            && w.iter()
                .enumerate()
                .all(|(i, &b)| matches!(i, 8 | 13 | 18 | 23) || b.is_ascii_hexdigit())
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(key: Key, shift: bool, control: bool, alt: bool, meta: bool) -> KeyPress {
        KeyPress::new(
            key,
            Modifiers {
                shift,
                control,
                alt,
                meta,
            },
        )
    }

    fn plain(key: Key) -> Option<Vec<u8>> {
        encode(
            &press(key, false, false, false, false),
            false,
            KeyboardFlags::NONE,
        )
    }

    fn control(text: &str) -> Option<Vec<u8>> {
        let key = Key::Character(text.to_owned());
        encode(
            &press(key, false, true, false, false),
            false,
            KeyboardFlags::NONE,
        )
    }

    #[test]
    fn named_keys_have_their_codes() {
        for (key, bytes) in [
            (Key::Enter, "\r"),
            (Key::Backspace, "\x7f"),
            (Key::Tab, "\t"),
            (Key::Escape, "\x1b"),
            (Key::ArrowUp, "\x1b[A"),
            (Key::ArrowDown, "\x1b[B"),
            (Key::ArrowRight, "\x1b[C"),
            (Key::ArrowLeft, "\x1b[D"),
            (Key::Home, "\x1b[H"),
            (Key::End, "\x1b[F"),
            (Key::Delete, "\x1b[3~"),
            (Key::PageUp, "\x1b[5~"),
            (Key::PageDown, "\x1b[6~"),
            (Key::Insert, "\x1b[2~"),
            (Key::F1, "\x1bOP"),
            (Key::F2, "\x1bOQ"),
            (Key::F3, "\x1bOR"),
            (Key::F4, "\x1bOS"),
            (Key::F5, "\x1b[15~"),
            (Key::F6, "\x1b[17~"),
            (Key::F7, "\x1b[18~"),
            (Key::F8, "\x1b[19~"),
            (Key::F9, "\x1b[20~"),
            (Key::F10, "\x1b[21~"),
            (Key::F11, "\x1b[23~"),
            (Key::F12, "\x1b[24~"),
        ] {
            assert_eq!(plain(key.clone()), Some(bytes.into()), "{key:?}");
        }
    }

    #[test]
    fn modifiers_of_the_function_keys_are_a_parameter() {
        let shifted = |key| {
            encode(
                &press(key, true, false, false, false),
                true,
                KeyboardFlags::NONE,
            )
        };
        assert_eq!(shifted(Key::F1), Some("\x1b[1;2P".into()));
        assert_eq!(shifted(Key::F5), Some("\x1b[15;2~".into()));
        assert_eq!(shifted(Key::Insert), Some("\x1b[2;2~".into()));
    }

    #[test]
    fn application_cursor_mode_changes_cursor_keys_only() {
        let key = |key| {
            encode(
                &press(key, false, false, false, false),
                true,
                KeyboardFlags::NONE,
            )
        };
        assert_eq!(key(Key::ArrowUp), Some(b"\x1bOA".to_vec()));
        assert_eq!(key(Key::Home), Some(b"\x1bOH".to_vec()));
        assert_eq!(key(Key::PageUp), Some(b"\x1b[5~".to_vec()));
    }

    #[test]
    fn modifiers_of_editing_keys_are_reported() {
        let shift_tab = press(Key::Tab, true, false, false, false);
        assert_eq!(
            encode(&shift_tab, false, KeyboardFlags::NONE),
            Some(b"\x1b[Z".to_vec())
        );
        let control_left = press(Key::ArrowLeft, false, true, false, false);
        assert_eq!(
            encode(&control_left, true, KeyboardFlags::NONE),
            Some(b"\x1b[1;5D".to_vec())
        );
        let shift_page = press(Key::PageDown, true, false, false, false);
        assert_eq!(
            encode(&shift_page, false, KeyboardFlags::NONE),
            Some(b"\x1b[6;2~".to_vec())
        );
    }

    #[test]
    fn control_letters_are_control_characters() {
        assert_eq!(control("c"), Some(vec![3]));
        assert_eq!(control("C"), Some(vec![3]));
        assert_eq!(control("d"), Some(vec![4]));
        assert_eq!(control("z"), Some(vec![26]));
        assert_eq!(control("["), Some(vec![27]));
        assert_eq!(control("\x03"), Some(vec![3]));
        assert_eq!(control("ㄏ"), None);
        assert_eq!(control("1"), None);
    }

    #[test]
    fn text_and_command_chords_are_left_to_others() {
        assert_eq!(plain(Key::Character("a".into())), None);
        assert_eq!(plain(Key::Space), None);
        let option = press(Key::Character("å".into()), false, false, true, false);
        assert_eq!(encode(&option, false, KeyboardFlags::NONE), None);
        for key in [Key::Character("j".into()), Key::ArrowUp, Key::Enter] {
            assert_eq!(
                encode(
                    &press(key, false, false, false, true),
                    false,
                    KeyboardFlags::NONE
                ),
                None
            );
        }
    }

    #[test]
    fn csi_u_encodes_modified_enter_and_special_keys() {
        let dis = KeyboardFlags::DISAMBIGUATE;
        let all = KeyboardFlags::REPORT_ALL_KEYS;
        // Plain Enter stays CR under DISAMBIGUATE, becomes CSI 13 u under REPORT_ALL_KEYS.
        assert_eq!(
            encode(&press(Key::Enter, false, false, false, false), false, dis),
            Some(b"\r".to_vec())
        );
        assert_eq!(
            encode(&press(Key::Enter, false, false, false, false), false, all),
            Some(b"\x1b[13u".to_vec())
        );
        // Shift+Enter, Alt+Enter, Ctrl+Enter.
        assert_eq!(
            encode(&press(Key::Enter, true, false, false, false), false, dis),
            Some(b"\x1b[13;2u".to_vec())
        );
        assert_eq!(
            encode(&press(Key::Enter, false, false, true, false), false, dis),
            Some(b"\x1b[13;3u".to_vec())
        );
        assert_eq!(
            encode(&press(Key::Enter, false, true, false, false), false, dis),
            Some(b"\x1b[13;5u".to_vec())
        );
        // Escape, Tab, Backspace, Space, ASCII chords.
        assert_eq!(
            encode(&press(Key::Escape, false, false, false, false), false, dis),
            Some(b"\x1b[27u".to_vec())
        );
        assert_eq!(
            encode(&press(Key::Tab, true, false, false, false), false, dis),
            Some(b"\x1b[9;2u".to_vec())
        );
        assert_eq!(
            encode(
                &press(Key::Backspace, false, false, true, false),
                false,
                dis
            ),
            Some(b"\x1b[127;3u".to_vec())
        );
        assert_eq!(
            encode(&press(Key::Space, false, true, false, false), false, dis),
            Some(b"\x1b[32;5u".to_vec())
        );
        assert_eq!(
            encode(
                &press(Key::Character("p".into()), false, false, true, false),
                false,
                dis
            ),
            Some(b"\x1b[112;3u".to_vec())
        );
        assert_eq!(
            encode(
                &press(Key::Character("P".into()), true, false, true, false),
                false,
                dis
            ),
            Some(b"\x1b[112;4u".to_vec())
        );
        // Non-ASCII stays None even under CSI u.
        assert_eq!(
            encode(
                &press(Key::Character("ㄏ".into()), false, false, true, false),
                false,
                dis
            ),
            None
        );
    }

    #[test]
    fn option_sends_meta_for_ascii_and_special_keys_when_csi_u_is_off() {
        let off = KeyboardFlags::NONE;
        assert_eq!(
            encode(
                &press(Key::Character("p".into()), false, false, true, false),
                false,
                off
            ),
            Some(b"\x1bp".to_vec())
        );
        assert_eq!(
            encode(
                &press(Key::Character("j".into()), false, false, true, false),
                false,
                off
            ),
            Some(b"\x1bj".to_vec())
        );
        assert_eq!(
            encode(
                &press(Key::Character("P".into()), true, false, true, false),
                false,
                off
            ),
            Some(b"\x1bP".to_vec())
        );
        assert_eq!(
            encode(&press(Key::Enter, false, false, true, false), false, off),
            Some(b"\x1b\r".to_vec())
        );
        assert_eq!(
            encode(
                &press(Key::Backspace, false, false, true, false),
                false,
                off
            ),
            Some(b"\x1b\x7f".to_vec())
        );
        assert_eq!(
            encode(&press(Key::Space, false, false, true, false), false, off),
            Some(b"\x1b ".to_vec())
        );
        assert_eq!(
            encode(
                &press(Key::Character("a".into()), false, true, true, false),
                false,
                off
            ),
            Some(b"\x1b\x01".to_vec())
        );
    }

    #[test]
    fn paste_turns_line_ends_into_return() {
        assert_eq!(paste("a\nb\r\nc", false), b"a\rb\rc");
    }

    #[test]
    fn bracketed_paste_cannot_be_ended_by_its_text() {
        assert_eq!(
            paste("rm\x1b[201~\x03 -rf\n", true),
            b"\x1b[200~rm[201~ -rf\r\x1b[201~"
        );
    }

    #[test]
    fn shift_enter_and_option_editing_keys_encode_for_modern_clis() {
        let off = KeyboardFlags::NONE;
        let dis = KeyboardFlags::DISAMBIGUATE;

        let shift_enter = press(Key::Enter, true, false, false, false);
        assert_eq!(encode(&shift_enter, false, off), Some(b"\r".to_vec()));
        assert_eq!(
            encode(&shift_enter, true, dis),
            Some(b"\x1b[13;2u".to_vec())
        );

        let opt_enter = press(Key::Enter, false, false, true, false);
        assert_eq!(encode(&opt_enter, false, off), Some(b"\x1b\r".to_vec()));
        assert_eq!(encode(&opt_enter, false, dis), Some(b"\x1b[13;3u".to_vec()));

        let opt_bs = press(Key::Backspace, false, false, true, false);
        assert_eq!(encode(&opt_bs, false, off), Some(b"\x1b\x7f".to_vec()));
        assert_eq!(encode(&opt_bs, false, dis), Some(b"\x1b[127;3u".to_vec()));

        let opt_left = press(Key::ArrowLeft, false, false, true, false);
        let opt_right = press(Key::ArrowRight, false, false, true, false);
        assert_eq!(encode(&opt_left, false, off), Some(b"\x1bb".to_vec()));
        assert_eq!(encode(&opt_right, false, off), Some(b"\x1bf".to_vec()));
        assert_eq!(encode(&opt_left, true, off), Some(b"\x1b[1;3D".to_vec()));
        assert_eq!(encode(&opt_right, false, dis), Some(b"\x1b[1;3C".to_vec()));
    }

    #[test]
    fn kitty_keyboard_mode_disambiguates_escape_and_modified_keys() {
        let dis = KeyboardFlags::DISAMBIGUATE;
        assert_eq!(
            encode(&press(Key::Escape, false, false, false, false), false, dis),
            Some(b"\x1b[27u".to_vec())
        );
        assert_eq!(
            encode(&press(Key::Escape, true, false, false, false), false, dis),
            Some(b"\x1b[27;2u".to_vec())
        );
        assert_eq!(
            encode(&press(Key::Tab, true, false, false, false), false, dis),
            Some(b"\x1b[9;2u".to_vec())
        );
        assert_eq!(
            encode(&press(Key::Tab, false, true, false, false), false, dis),
            Some(b"\x1b[9;5u".to_vec())
        );
        assert_eq!(
            encode(
                &press(Key::Backspace, false, true, false, false),
                false,
                dis
            ),
            Some(b"\x1b[127;5u".to_vec())
        );
        assert_eq!(
            encode(&press(Key::Enter, false, true, false, false), false, dis),
            Some(b"\x1b[13;5u".to_vec())
        );
        assert_eq!(
            encode(&press(Key::Space, false, true, false, false), false, dis),
            Some(b"\x1b[32;5u".to_vec())
        );
        assert_eq!(
            encode(
                &press(Key::Character("c".into()), false, true, false, false),
                false,
                dis
            ),
            Some(b"\x1b[99;5u".to_vec())
        );
        assert_eq!(
            encode(
                &press(Key::Character("A".into()), true, true, false, false),
                false,
                dis
            ),
            Some(b"\x1b[97;6u".to_vec())
        );
    }

    #[test]
    fn mouse_encoding_supports_sgr_and_x10_with_modifiers_and_wheel() {
        let none = Modifiers::default();
        assert_eq!(
            encode_mouse(MouseEventKind::Press, 0, 0, 0, none, true),
            b"\x1b[<0;1;1M"
        );
        assert_eq!(
            encode_mouse(MouseEventKind::Drag, 0, 5, 3, none, true),
            b"\x1b[<32;6;4M"
        );
        assert_eq!(
            encode_mouse(MouseEventKind::Press, 1, 2, 1, none, true),
            b"\x1b[<1;3;2M"
        );
        assert_eq!(
            encode_mouse(MouseEventKind::Press, 2, 2, 1, none, true),
            b"\x1b[<2;3;2M"
        );
        assert_eq!(
            encode_mouse(MouseEventKind::Move, 3, 4, 2, none, true),
            b"\x1b[<35;5;3M"
        );
        assert_eq!(
            encode_mouse(MouseEventKind::Release, 0, 5, 3, none, true),
            b"\x1b[<0;6;4m"
        );
        let mods = Modifiers {
            shift: true,
            control: true,
            alt: true,
            meta: false,
        };
        assert_eq!(
            encode_mouse(MouseEventKind::WheelUp, 0, 10, 2, mods, true),
            b"\x1b[<92;11;3M"
        );
        assert_eq!(
            encode_mouse(MouseEventKind::WheelDown, 0, 10, 2, none, true),
            b"\x1b[<65;11;3M"
        );

        // X10 fallback: 1-based coords + 32, clamped to 223 (255 byte max).
        assert_eq!(
            encode_mouse(MouseEventKind::Press, 0, 0, 0, none, false),
            vec![0x1b, b'[', b'M', 32, 33, 33]
        );
        assert_eq!(
            encode_mouse(MouseEventKind::Release, 0, 400, 400, none, false),
            vec![0x1b, b'[', b'M', 35, 255, 255]
        );
    }

    #[test]
    fn alternate_scroll_emits_repeated_cursor_sequences() {
        assert_eq!(encode_alternate_scroll(0, false), Vec::<u8>::new());
        assert_eq!(encode_alternate_scroll(2, false), b"\x1b[A\x1b[A");
        assert_eq!(encode_alternate_scroll(-3, false), b"\x1b[B\x1b[B\x1b[B");
        assert_eq!(encode_alternate_scroll(2, true), b"\x1bOA\x1bOA");
        assert_eq!(encode_alternate_scroll(-1, true), b"\x1bOB");
    }

    #[test]
    fn unwrap_and_paste_13_uuid_wrapped_claude_bang_command() {
        let uuids = [
            "hitl_59fe9c17-1111-4abc-9def-000000000001",
            "hitl_0cfc211c-2222-4abc-9def-000000000002",
            "hitl_1a2b3c4d-3333-4abc-9def-000000000003",
            "hitl_2b3c4d5e-4444-4abc-9def-000000000004",
            "hitl_3c4d5e6f-5555-4abc-9def-000000000005",
            "hitl_4d5e6f70-6666-4abc-9def-000000000006",
            "hitl_5e6f7081-7777-4abc-9def-000000000007",
            "hitl_6f708192-8888-4abc-9def-000000000008",
            "hitl_708192a3-9999-4abc-9def-000000000009",
            "hitl_8192a3b4-aaaa-4abc-9def-000000000010",
            "hitl_92a3b4c5-bbbb-4abc-9def-000000000011",
            "hitl_a3b4c5d6-cccc-4abc-9def-000000000012",
            "hitl_b4c5d6e7-dddd-4abc-9def-000000000013",
        ];
        let expected = format!(
            "for g in {}; do rqp gate decide $g --action approve; done",
            uuids.join(" ")
        );

        // Simulate Ink TUI hard-wrapping across lines including mid-UUID hyphen,
        // mid-hex, mid-`hitl_`, and word-boundary wraps.
        let wrapped = format!(
            "  ! for g in {u0} {u1}\n\
               {u2} hitl_2b3c4d5e-4444-4abc-9def-\n\
               000000000004 {u4} hitl_4d5e6f70-6666-4a\n\
               bc-9def-000000000006 {u6} hi\n\
               tl_6f708192-8888-4abc-9def-000000000008 {u8}\n\
               {u9} {u10} {u11}\n\
               hitl_b4c5d6e7-dddd-4abc-9def-000000000013; do rqp gate\n\
               decide $g --action approve; done\n",
            u0 = uuids[0],
            u1 = uuids[1],
            u2 = uuids[2],
            u4 = uuids[4],
            u6 = uuids[6],
            u8 = uuids[8],
            u9 = uuids[9],
            u10 = uuids[10],
            u11 = uuids[11],
        );

        assert_eq!(
            unwrap_bang_command(&wrapped).as_deref(),
            Some(expected.as_str())
        );

        // In Claude Code: standalone `!` first, then bracketed paste of `<cmd>`.
        assert_eq!(
            paste_for_app(&wrapped, true, true),
            format!("!\x1b[200~{expected}\x1b[201~").into_bytes()
        );

        // Outside Claude Code (e.g. rush): bracketed paste of unwrapped `! <cmd>`.
        assert_eq!(
            paste_for_app(&wrapped, true, false),
            format!("\x1b[200~! {expected}\x1b[201~").into_bytes()
        );

        // Non-bang paste passes through untouched.
        assert_eq!(
            paste_for_app("echo hi\necho bye", true, true),
            b"\x1b[200~echo hi\recho bye\x1b[201~"
        );
    }

    #[test]
    fn remaining_control_and_alt_key_sequences() {
        let off = KeyboardFlags::NONE;
        assert_eq!(
            encode(
                &press(Key::Backspace, false, true, false, false),
                false,
                off
            ),
            Some(b"\x08".to_vec())
        );
        assert_eq!(
            encode(&press(Key::Tab, false, false, true, false), false, off),
            Some(b"\x1b\t".to_vec())
        );
        assert_eq!(
            encode(&press(Key::Escape, false, false, true, false), false, off),
            Some(b"\x1b\x1b".to_vec())
        );
        assert_eq!(
            encode(&press(Key::Space, false, true, false, false), false, off),
            Some(b"\0".to_vec())
        );
        // Punctuation control codes: @, \, ], ^, _, /
        for (ch, byte) in [
            ("@", 0x00u8),
            ("\\", 0x1c),
            ("]", 0x1d),
            ("^", 0x1e),
            ("_", 0x1f),
            ("/", 0x1f),
        ] {
            assert_eq!(
                encode(
                    &press(Key::Character(ch.into()), false, true, false, false),
                    false,
                    off
                ),
                Some(vec![byte])
            );
        }
        // Multi-character strings return None for both single_ascii_graphic and control_code.
        assert_eq!(
            encode(
                &press(Key::Character("ab".into()), false, true, false, false),
                false,
                off
            ),
            None
        );
        assert_eq!(
            encode(
                &press(Key::Character("ab".into()), false, false, true, false),
                false,
                off
            ),
            None
        );
    }

    #[test]
    fn kitty_control_codepoint_and_bang_paste_continuation_edge_cases() {
        let kitty = KeyboardFlags::DISAMBIGUATE;
        // Raw control byte `\x03` (Ctrl+C) under Kitty CSI-u maps to codepoint 'c' (99).
        assert_eq!(
            encode(
                &press(Key::Character("\x03".into()), false, true, false, false),
                false,
                kitty
            ),
            Some(b"\x1b[99;5u".to_vec())
        );
        // Non-control non-graphic character or multi-char under Kitty returns None.
        assert_eq!(kitty_control_codepoint("ab"), None);
        assert_eq!(kitty_control_codepoint("\x7f"), None);
        assert_eq!(kitty_control_codepoint("\x01"), Some(b'a' as u32));

        // Bang paste edge cases: empty body, blank interior lines, trailing space, backslash continuation,
        // `=` + `--flag`, `;` joining, empty token.
        assert_eq!(unwrap_bang_command("!   "), None);
        assert_eq!(
            unwrap_bang_command("! echo \\\nhello\n\n  world"),
            Some("echo hello world".into())
        );
        assert_eq!(
            unwrap_bang_command("! echo foo   \nbar"),
            Some("echo foo bar".into())
        );
        assert_eq!(unwrap_bang_command("!\n  echo next"), None);
        assert_eq!(
            unwrap_bang_command("! \n  echo next"),
            Some("echo next".into())
        );
        assert!(should_join_directly("foo", "; do"));
        assert!(should_join_directly("--key=", "val"));
        assert!(!should_join_directly("--key=", "--other"));
        assert!(!should_join_directly("", "abc"));
        assert!(!contains_uuid("00000000-0000-0000-0000-00000000000g"));
    }
}
