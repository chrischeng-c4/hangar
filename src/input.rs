//! What the keyboard and the clipboard send to a program.

use surface_app::{Key, KeyPress, Modifiers};

/// The bytes for a key press, or `None` when the press is not for the
/// program here: plain text, which arrives as committed text so that input
/// methods work, and Command chords, which belong to hangar.
///
/// Option is left to the keyboard layout and is not Meta. F1 to F12 and
/// Insert have the codes of xterm.
pub fn encode(press: &KeyPress, application_cursor: bool) -> Option<Vec<u8>> {
    let Modifiers {
        shift,
        control,
        alt,
        meta,
    } = press.modifiers;
    if meta {
        return None;
    }
    // The xterm modifier parameter of cursor and editing keys.
    let parameter = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(control);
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
        Key::Enter => "\r".to_owned(),
        Key::Backspace if control => "\x08".to_owned(),
        Key::Backspace => "\x7f".to_owned(),
        Key::Tab if shift => "\x1b[Z".to_owned(),
        Key::Tab => "\t".to_owned(),
        Key::Escape => "\x1b".to_owned(),
        Key::ArrowUp => cursor('A'),
        Key::ArrowDown => cursor('B'),
        Key::ArrowRight => cursor('C'),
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
        Key::Space if control => "\0".to_owned(),
        Key::Character(character) if control && !alt => {
            return control_code(character).map(|byte| vec![byte]);
        }
        // Surface will add keys; they are not for the program until
        // hangar knows their codes.
        _ => return None,
    };
    Some(text.into_bytes())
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
        encode(&press(key, false, false, false, false), false)
    }

    fn control(text: &str) -> Option<Vec<u8>> {
        let key = Key::Character(text.to_owned());
        encode(&press(key, false, true, false, false), false)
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
        let shifted = |key| encode(&press(key, true, false, false, false), true);
        assert_eq!(shifted(Key::F1), Some("\x1b[1;2P".into()));
        assert_eq!(shifted(Key::F5), Some("\x1b[15;2~".into()));
        assert_eq!(shifted(Key::Insert), Some("\x1b[2;2~".into()));
    }

    #[test]
    fn application_cursor_mode_changes_cursor_keys_only() {
        let key = |key| encode(&press(key, false, false, false, false), true);
        assert_eq!(key(Key::ArrowUp), Some(b"\x1bOA".to_vec()));
        assert_eq!(key(Key::Home), Some(b"\x1bOH".to_vec()));
        assert_eq!(key(Key::PageUp), Some(b"\x1b[5~".to_vec()));
    }

    #[test]
    fn modifiers_of_editing_keys_are_reported() {
        let shift_tab = press(Key::Tab, true, false, false, false);
        assert_eq!(encode(&shift_tab, false), Some(b"\x1b[Z".to_vec()));
        let control_left = press(Key::ArrowLeft, false, true, false, false);
        assert_eq!(encode(&control_left, true), Some(b"\x1b[1;5D".to_vec()));
        let shift_page = press(Key::PageDown, true, false, false, false);
        assert_eq!(encode(&shift_page, false), Some(b"\x1b[6;2~".to_vec()));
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
        assert_eq!(encode(&option, false), None);
        for key in [Key::Character("j".into()), Key::ArrowUp, Key::Enter] {
            assert_eq!(encode(&press(key, false, false, false, true), false), None);
        }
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
}
