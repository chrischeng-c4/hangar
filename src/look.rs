//! The colors and fonts of hangar, in one place so that a restyle changes
//! only this file. The colors are those of the design system "Hangar
//! Material Dark".

use surface::Color;

pub(crate) const SURFACE_LOWEST: Color = Color::rgb(0x09, 0x11, 0x15);
pub(crate) const SURFACE: Color = Color::rgb(0x0f, 0x1d, 0x23);
/// Behind the dialog's content.
pub(crate) const DIALOG: Color = Color::rgb(0x14, 0x25, 0x2c);
pub(crate) const SURFACE_HIGH: Color = Color::rgb(0x1a, 0x2f, 0x38);
pub(crate) const SECONDARY_CONTAINER: Color = Color::rgb(0x1e, 0x3a, 0x4a);
pub(crate) const ON_SECONDARY_CONTAINER: Color = Color::rgb(0xcd, 0xe7, 0xf5);
pub(crate) const ON_SURFACE: Color = Color::rgb(0xe1, 0xe8, 0xec);
pub(crate) const ON_SURFACE_VARIANT: Color = Color::rgb(0x8b, 0x9d, 0xa7);
pub(crate) const OUTLINE: Color = Color::rgb(0x52, 0x64, 0x6e);
pub(crate) const PRIMARY: Color = Color::rgb(0x38, 0xbd, 0xf8);
pub(crate) const WAITING: Color = Color::rgb(0xff, 0xb9, 0x5f);
pub(crate) const RUNNING: Color = PRIMARY;
pub(crate) const DONE: Color = Color::rgb(0x4e, 0xe6, 0xaa);
pub(crate) const ERROR: Color = Color::rgb(0xff, 0xb4, 0xab);

/// The font of the terminal, paths and key names.
pub const FONT_FAMILY: &str = "JetBrains Mono";
/// The font of all other text, at weight 400 and, for titles, 500.
pub(crate) const UI_FONT_FAMILY: &str = "Roboto Flex";
const MONO_REGULAR: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf");
const MONO_BOLD: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Bold.ttf");
// Two static instances of the variable Roboto Flex: the README says how they
// are made. The shaper picks between them by weight.
const UI_REGULAR: &[u8] = include_bytes!("../assets/fonts/RobotoFlex-Regular.ttf");
const UI_MEDIUM: &[u8] = include_bytes!("../assets/fonts/RobotoFlex-Medium.ttf");

/// The fonts a window has to load. Their sources and licences are beside
/// them in `assets/fonts/`.
pub fn fonts() -> [Vec<u8>; 4] {
    [
        without_ligatures(MONO_REGULAR),
        without_ligatures(MONO_BOLD),
        UI_REGULAR.to_vec(),
        UI_MEDIUM.to_vec(),
    ]
}

/// A copy of `font` in which no shaper finds the `calt` feature, which draws
/// the ligatures of JetBrains Mono. A terminal must show `=>` as two
/// characters, and Surface has no setting for font features. The tag becomes
/// `calu`, which nothing asks for and which keeps the list in order. A font
/// without that feature is returned as it is, with a line on stderr.
fn without_ligatures(font: &[u8]) -> Vec<u8> {
    let mut font = font.to_vec();
    let mut found = false;
    for record in feature_records(&font) {
        if font[record..record + 4] == *b"calt" {
            font[record + 3] = b'u';
            found = true;
        }
    }
    if !found {
        eprintln!(
            "hangar: a terminal font has no GSUB calt feature; ligatures were not turned off"
        );
    }
    font
}

/// Where the tags of the `GSUB` feature list of `font` start. Empty if the
/// font does not have the expected tables.
fn feature_records(font: &[u8]) -> Vec<usize> {
    let u16_at = |at: usize| {
        let bytes = font.get(at..at + 2)?;
        Some(usize::from(u16::from_be_bytes([bytes[0], bytes[1]])))
    };
    let records = || {
        let table = (0..u16_at(4)?)
            .map(|index| 12 + 16 * index)
            .find(|at| font.get(*at..*at + 4) == Some(b"GSUB"))?;
        let gsub = u16_at(table + 8)? << 16 | u16_at(table + 10)?;
        let list = gsub + u16_at(gsub + 6)?;
        let records = (0..u16_at(list)?).map(|index| list + 2 + 6 * index);
        Some(records.filter(|at| at + 4 <= font.len()).collect())
    };
    records().unwrap_or_default()
}

pub(crate) const FONT_SIZE: f32 = 13.;
/// The height of JetBrains Mono's own line. The design has 20px rows, but the
/// box lines of the font are 19.8px and its blocks 17.2px high at this size,
/// so taller rows leave gaps.
pub(crate) const LINE_HEIGHT: f32 = 17.;

/// Default text and background of the terminal. They are opaque, so that
/// inverse video has two real colors to swap.
pub(crate) const TERMINAL_FOREGROUND: Color = ON_SURFACE;
pub(crate) const TERMINAL_BACKGROUND: Color = SURFACE_LOWEST;
pub(crate) const CURSOR: Color = PRIMARY;
pub(crate) const SELECTION: Color = Color::rgb(0x26, 0x4f, 0x78);

/// The 16 ANSI colors: eight normal, then eight bright.
///
/// The terminal has a palette of its own. These are plain values and not
/// the roles of the interface above, so that a change of the interface does
/// not change the terminal. The six normal colors from red to cyan are read
/// as text on the terminal background and also carry the default text as a
/// background.
pub(crate) const ANSI: [Color; 16] = [
    Color::rgb(0x1a, 0x2f, 0x38), // black
    Color::rgb(0xdf, 0x48, 0x3d), // red
    Color::rgb(0x22, 0x8f, 0x59), // green
    Color::rgb(0xa6, 0x75, 0x12), // yellow
    Color::rgb(0x1e, 0x81, 0xd3), // blue
    Color::rgb(0xa7, 0x60, 0xca), // magenta
    Color::rgb(0x15, 0x8c, 0x94), // cyan
    Color::rgb(0xbd, 0xc8, 0xd1), // white
    Color::rgb(0x8b, 0x9d, 0xa7), // bright black
    Color::rgb(0xff, 0x8a, 0x80), // bright red
    Color::rgb(0x6f, 0xdc, 0x9c), // bright green
    Color::rgb(0xf2, 0xc1, 0x4e), // bright yellow
    Color::rgb(0x74, 0xc0, 0xff), // bright blue
    Color::rgb(0xd3, 0xa4, 0xff), // bright magenta
    Color::rgb(0x62, 0xd6, 0xdc), // bright cyan
    Color::rgb(0xff, 0xff, 0xff), // bright white
];

#[cfg(test)]
mod tests {
    use super::*;

    fn has(font: &[u8], tag: &[u8]) -> bool {
        feature_records(font)
            .iter()
            .any(|at| font[*at..*at + 4] == *tag)
    }

    #[test]
    fn the_terminal_fonts_load_without_ligatures() {
        let [regular, bold, ..] = fonts();
        for (loaded, file) in [(regular, MONO_REGULAR), (bold, MONO_BOLD)] {
            assert!(has(file, b"calt"));
            assert!(!has(&loaded, b"calt"));
            assert_eq!(loaded.len(), file.len());
        }
    }

    /// The relative luminance of WCAG.
    fn luminance(color: Color) -> f64 {
        let linear = |channel: u8| {
            let part = f64::from(channel) / 255.;
            if part <= 0.040_45 {
                part / 12.92
            } else {
                ((part + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(color.0) + 0.7152 * linear(color.1) + 0.0722 * linear(color.2)
    }

    fn contrast(one: Color, other: Color) -> f64 {
        let (one, other) = (luminance(one), luminance(other));
        (one.max(other) + 0.05) / (one.min(other) + 0.05)
    }

    #[test]
    fn the_normal_colors_read_as_text_and_as_background() {
        for (index, color) in ANSI.iter().enumerate().take(7).skip(1) {
            let text = contrast(*color, TERMINAL_BACKGROUND);
            assert!(text >= 4.5, "color {index} as text: {text:.2}");
            let background = contrast(TERMINAL_FOREGROUND, *color);
            assert!(
                background >= 3.2,
                "color {index} as background: {background:.2}"
            );
        }
    }

    #[test]
    fn a_font_without_the_tables_is_left_as_it_is() {
        assert_eq!(without_ligatures(b"not a font"), b"not a font");
    }
}
