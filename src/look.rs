//! The colors and fonts of hangar, in one place so that a restyle changes
//! only this file. The colors are those of the design system "Hangar
//! Material Dark".

use surface::Color;

pub(crate) const SURFACE_LOWEST: Color = Color::rgb(0x09, 0x11, 0x15);
pub(crate) const SURFACE: Color = Color::rgb(0x0f, 0x1d, 0x23);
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

/// The design asks for Roboto Flex and JetBrains Mono. Neither is part of
/// macOS, so two system fonts stand in.
pub const FONT_FILE: &str = "/System/Library/Fonts/Menlo.ttc";
/// The family name that [`FONT_FILE`] declares: the terminal font.
pub const FONT_FAMILY: &str = "Menlo";
const UI_FONT_FILE: &str = "/System/Library/Fonts/HelveticaNeue.ttc";
/// The font of everything but the terminal, paths and key names.
pub(crate) const UI_FONT_FAMILY: &str = "Helvetica Neue";
/// The files a window has to load.
pub const FONT_FILES: [&str; 2] = [FONT_FILE, UI_FONT_FILE];
pub(crate) const FONT_SIZE: f32 = 13.;
/// The height of Menlo's own line, so that box drawing characters join.
pub(crate) const LINE_HEIGHT: f32 = 15.;

/// Default text and background of the terminal. They are opaque, so that
/// inverse video has two real colors to swap.
pub(crate) const TERMINAL_FOREGROUND: Color = ON_SURFACE;
pub(crate) const TERMINAL_BACKGROUND: Color = SURFACE_LOWEST;
pub(crate) const CURSOR: Color = PRIMARY;
pub(crate) const SELECTION: Color = Color::rgb(0x26, 0x4f, 0x78);

/// The 16 ANSI colors: eight normal, then eight bright.
pub(crate) const ANSI: [Color; 16] = [
    SURFACE_HIGH,
    ERROR,
    Color::rgb(0x7d, 0xdb, 0xa3),
    Color::rgb(0xf2, 0xc3, 0x6b),
    Color::rgb(0x8e, 0xd0, 0xff),
    Color::rgb(0xdd, 0xb8, 0xff),
    Color::rgb(0x7f, 0xd8, 0xdc),
    Color::rgb(0xbd, 0xc8, 0xd1),
    ON_SURFACE_VARIANT,
    Color::rgb(0xff, 0xd2, 0xcc),
    Color::rgb(0xa6, 0xec, 0xc4),
    Color::rgb(0xff, 0xda, 0x99),
    Color::rgb(0xbb, 0xe3, 0xff),
    Color::rgb(0xec, 0xd6, 0xff),
    Color::rgb(0xae, 0xea, 0xed),
    Color::rgb(0xff, 0xff, 0xff),
];
