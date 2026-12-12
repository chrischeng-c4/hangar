//! The colors and the terminal font of hangar, in one place so that a
//! restyle changes only this file.

use surface::Color;

pub(crate) const CANVAS: Color = Color::rgb(0x0c, 0x0e, 0x11);
pub(crate) const CHROME: Color = Color::rgb(0x1a, 0x1c, 0x1f);
pub(crate) const RAISED: Color = Color::rgb(0x1e, 0x20, 0x23);
pub(crate) const SELECTED: Color = Color::rgb(0x28, 0x2a, 0x2d);
pub(crate) const LINE: Color = Color::rgb(0x3e, 0x48, 0x4f);
pub(crate) const TEXT: Color = Color::rgb(0xe2, 0xe2, 0xe6);
pub(crate) const MUTED: Color = Color::rgb(0xbd, 0xc8, 0xd1);
pub(crate) const FAINT: Color = Color::rgb(0x87, 0x92, 0x9a);
pub(crate) const AMBER: Color = Color::rgb(0xff, 0xb9, 0x5f);
pub(crate) const CYAN: Color = Color::rgb(0x38, 0xbd, 0xf8);
pub(crate) const GREEN: Color = Color::rgb(0x4e, 0xe6, 0xaa);

/// The font file of the terminal, part of macOS.
pub const FONT_FILE: &str = "/System/Library/Fonts/Menlo.ttc";
/// The family name that [`FONT_FILE`] declares.
pub const FONT_FAMILY: &str = "Menlo";
pub(crate) const FONT_SIZE: f32 = 13.;
/// The height of Menlo's own line, so that box drawing characters join.
pub(crate) const LINE_HEIGHT: f32 = 15.;

/// Default text and background of the terminal. They are opaque, so that
/// inverse video has two real colors to swap.
pub(crate) const TERMINAL_FOREGROUND: Color = TEXT;
pub(crate) const TERMINAL_BACKGROUND: Color = CANVAS;
pub(crate) const CURSOR: Color = CYAN;
pub(crate) const SELECTION: Color = Color::rgb(0x26, 0x4f, 0x78);

/// The 16 ANSI colors: eight normal, then eight bright.
pub(crate) const ANSI: [Color; 16] = [
    Color::rgb(0x28, 0x2a, 0x2d),
    Color::rgb(0xff, 0x6b, 0x68),
    Color::rgb(0x4e, 0xe6, 0xaa),
    Color::rgb(0xff, 0xb9, 0x5f),
    Color::rgb(0x5c, 0x9c, 0xff),
    Color::rgb(0xd0, 0x8c, 0xff),
    Color::rgb(0x38, 0xbd, 0xf8),
    Color::rgb(0xbd, 0xc8, 0xd1),
    Color::rgb(0x87, 0x92, 0x9a),
    Color::rgb(0xff, 0x8f, 0x8c),
    Color::rgb(0x7d, 0xf2, 0xc4),
    Color::rgb(0xff, 0xd0, 0x8f),
    Color::rgb(0x8d, 0xbb, 0xff),
    Color::rgb(0xe0, 0xb3, 0xff),
    Color::rgb(0x7d, 0xd3, 0xfc),
    Color::rgb(0xff, 0xff, 0xff),
];
