//! The colors and fonts of rusterm, in one place so that a restyle changes
//! only this file. The colors are those of the design system "Hangar
//! Material Dark".

use crate::names::CLI;
use std::path::PathBuf;

use surface::{Color, Node, Role, Style};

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
pub(crate) const PRIMARY_CONTAINER: Color = Color::rgb(0x12, 0x35, 0x48);
pub(crate) const WAITING: Color = Color::rgb(0xff, 0xb9, 0x5f);
pub(crate) const WARNING_CONTAINER: Color = Color::rgb(0x3a, 0x2a, 0x12);
pub(crate) const RUNNING: Color = PRIMARY;
pub(crate) const DONE: Color = Color::rgb(0x4e, 0xe6, 0xaa);
pub(crate) const ERROR: Color = Color::rgb(0xff, 0xb4, 0xab);
pub(crate) const ERROR_CONTAINER: Color = Color::rgb(0x4a, 0x18, 0x1c);

/// The ring of the keyboard focus of a node with this style: the Secondary
/// color of the theme. It is inside the node, so on a fill that this color
/// does not stand out from (itself, the error color) it cannot be seen. Such a
/// fill is light, and the ring is light too (`ON_SURFACE`): it stands out from
/// what is around the button. A dark ring would look like a smaller button.
fn ring(style: &Style) -> Color {
    let secondary = crate::dialog::theme().colors.secondary;
    let fill = style.background;
    // 3:1 is what WCAG asks of a mark that is not text.
    if fill.3 > 0 && contrast(secondary, fill) < 3. {
        ON_SURFACE
    } else {
        secondary
    }
}

/// A node that takes the keyboard focus. Rusterm makes its own here, which
/// gives their rings the color, and shows them for the keyboard only: a press
/// of the mouse leaves none.
pub(crate) fn focusable(role: Role, name: impl Into<String>, style: Style) -> Node {
    let color = ring(&style);
    Node::new(role, name)
        .styled(style)
        .focus_color(color)
        .keyboard_focus_only()
}

/// The contrast of WCAG, from 1 to 21.
fn contrast(one: Color, other: Color) -> f64 {
    let (one, other) = (luminance(one), luminance(other));
    (one.max(other) + 0.05) / (one.min(other) + 0.05)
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

/// System fallback fonts loaded lazily via zero-copy mmap (`HostConfig::with_font_file`)
/// so color emoji, technical/media symbols (`⏵`, `⏸`, `⏺`, `⎿`), Braille spinners,
/// dingbats, and user-installed Nerd/Powerline fonts render without `.notdef` tofu boxes.
///
/// Missing files and directories are skipped gracefully.
pub fn system_fallback_font_paths() -> Vec<PathBuf> {
    const SYSTEM_FONTS: &[&str] = &[
        "/System/Library/Fonts/Menlo.ttc",
        "/System/Library/Fonts/Apple Symbols.ttf",
        "/System/Library/Fonts/Supplemental/STIXTwoMath.otf",
        "/System/Library/Fonts/ZapfDingbats.ttf",
        "/System/Library/Fonts/Apple Braille.ttf",
        "/System/Library/Fonts/Apple Color Emoji.ttc",
    ];
    let mut paths: Vec<PathBuf> = SYSTEM_FONTS
        .iter()
        .map(PathBuf::from)
        .filter(|path| path.is_file())
        .collect();

    let mut dirs = Vec::new();
    if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        dirs.push(PathBuf::from(home).join("Library/Fonts"));
    }
    dirs.push(PathBuf::from("/Library/Fonts"));
    paths.extend(collect_user_symbol_fonts(&dirs, 4));
    paths
}

fn collect_user_symbol_fonts(dirs: &[PathBuf], limit: usize) -> Vec<PathBuf> {
    let mut candidates: Vec<(u8, String, PathBuf)> = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let lower = name.to_ascii_lowercase();
            let valid_ext =
                lower.ends_with(".ttf") || lower.ends_with(".otf") || lower.ends_with(".ttc");
            let matches_kind =
                lower.contains("nerd") || lower.contains("powerline") || lower.contains("symbols");
            if !valid_ext || !matches_kind {
                continue;
            }
            let slanted = lower.contains("italic") || lower.contains("oblique");
            let plain_bold = lower.contains("bold")
                && !lower.contains("extra")
                && !lower.contains("semi")
                && !lower.contains("demi");
            let tier = if slanted {
                4
            } else if lower.contains("symbols") {
                0
            } else if lower.contains("regular") {
                1
            } else if plain_bold {
                2
            } else {
                3
            };
            candidates.push((tier, lower, path));
        }
    }
    candidates.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });

    // Prefer picking at least one Regular/Symbols face and one Bold face before
    // filling remaining slots so bold Nerd Font icons also match weight 700 directly.
    let mut selected: Vec<PathBuf> = Vec::with_capacity(limit);
    let mut used = vec![false; candidates.len()];
    for preferred_tier in [0u8, 1u8, 2u8] {
        if selected.len() >= limit {
            break;
        }
        if let Some((idx, (_, _, path))) = candidates
            .iter()
            .enumerate()
            .find(|(i, c)| !used[*i] && c.0 == preferred_tier)
        {
            used[idx] = true;
            selected.push(path.clone());
        }
    }
    for (idx, (_, _, path)) in candidates.into_iter().enumerate() {
        if selected.len() >= limit {
            break;
        }
        if !used[idx] {
            selected.push(path);
        }
    }
    selected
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
        eprintln!("{CLI}: a terminal font has no GSUB calt feature; ligatures were not turned off");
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
    fn dark_container_roles_meet_wcag_aa_contrast() {
        for (name, fg, bg) in [
            (
                "primary_container",
                ON_SECONDARY_CONTAINER,
                PRIMARY_CONTAINER,
            ),
            (
                "secondary_container",
                ON_SECONDARY_CONTAINER,
                SECONDARY_CONTAINER,
            ),
            ("warning_container", WAITING, WARNING_CONTAINER),
            ("error_container", ERROR, ERROR_CONTAINER),
        ] {
            let ratio = contrast(fg, bg);
            assert!(
                ratio >= 4.5,
                "{name} contrast {ratio:.2}:1 is below WCAG AA (4.5:1)"
            );
        }
    }

    #[test]
    fn a_font_without_the_tables_is_left_as_it_is() {
        assert_eq!(without_ligatures(b"not a font"), b"not a font");
    }

    /// The environment variable that tells the probe how to load the fonts.
    #[cfg(target_os = "macos")]
    const FONT_PROBE_MODE: &str = "RUSTERM_FONT_PROBE_MODE";

    /// The private memory of this process. Pages of a mapped file that nobody
    /// wrote to are not part of it, and a copy of the file is.
    #[cfg(target_os = "macos")]
    fn phys_footprint() -> u64 {
        // SAFETY: `rusage_info_v2` is plain data, and the flavor names it.
        unsafe {
            let mut info: libc::rusage_info_v2 = std::mem::zeroed();
            let status = libc::proc_pid_rusage(
                libc::getpid(),
                libc::RUSAGE_INFO_V2,
                (&mut info as *mut libc::rusage_info_v2).cast(),
            );
            assert_eq!(status, 0, "{}", std::io::Error::last_os_error());
            info.ri_phys_footprint
        }
    }

    /// How the fallback test and the probe load a font file.
    #[cfg(target_os = "macos")]
    fn load_font_file(text: &mut surface_wgpu::TextSystem, path: &std::path::Path) {
        text.add_font_file(path)
            .unwrap_or_else(|e| panic!("failed to mmap {}: {e}", path.display()));
    }

    /// Loads the fallback fonts and prints how much the private memory grew.
    /// `fallback_font_memory_growth` runs it in a process of its own, so that
    /// no other test adds to the number.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "a probe that another test runs in its own process"]
    fn fallback_font_memory_probe() {
        let mode = std::env::var(FONT_PROBE_MODE).unwrap_or_default();
        let mut text = surface_wgpu::TextSystem::default();
        for font in fonts() {
            text.add_font(font);
        }
        let paths = system_fallback_font_paths();

        let before = phys_footprint();
        for path in &paths {
            match mode.as_str() {
                "copy" => text.add_font(std::fs::read(path).expect("read the font")),
                _ => load_font_file(&mut text, path),
            }
        }
        let growth = phys_footprint().saturating_sub(before);
        std::hint::black_box(&text);
        println!("footprint-growth={growth};");
    }

    #[cfg(target_os = "macos")]
    fn fallback_font_memory_growth(mode: &str) -> u64 {
        let module = module_path!().split_once("::").expect("a module path").1;
        let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .arg(format!("{module}::fallback_font_memory_probe"))
            .args(["--exact", "--ignored", "--nocapture", "--test-threads=1"])
            .env(FONT_PROBE_MODE, mode)
            .output()
            .expect("run the probe");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let growth = stdout
            .split_once("footprint-growth=")
            .and_then(|(_, rest)| rest.split_once(';'))
            .and_then(|(number, _)| number.parse().ok());
        match growth {
            Some(growth) if output.status.success() => growth,
            _ => panic!(
                "the probe failed: {stdout}{}",
                String::from_utf8_lossy(&output.stderr)
            ),
        }
    }

    /// Far below a copy of the largest fallback font, Apple Color Emoji with
    /// about 183 MB, and far above what the parsing of the faces allocates.
    #[cfg(target_os = "macos")]
    fn font_memory_limit() -> u64 {
        let largest = system_fallback_font_paths()
            .iter()
            .filter_map(|path| path.metadata().ok())
            .map(|metadata| metadata.len())
            .max()
            .expect("expected macOS system fallback font paths");
        assert!(largest > 100_000_000, "no large font to check: {largest}");
        largest / 4
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_font_memory_check_sees_a_full_copy() {
        let limit = font_memory_limit();
        let copied = fallback_font_memory_growth("copy");
        assert!(copied > limit, "copied {copied} bytes, limit {limit}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn system_fallback_fonts_cover_tui_symbols_and_emoji_in_regular_and_bold() {
        use surface::{FontFamily, TextStyle};
        use surface_wgpu::TextSystem;

        let mut text = TextSystem::default();
        for font in fonts() {
            text.add_font(font);
        }

        let fallback_paths = system_fallback_font_paths();
        assert!(
            !fallback_paths.is_empty(),
            "expected macOS system fallback font paths"
        );
        for path in &fallback_paths {
            load_font_file(&mut text, path);
        }
        // A full copy of a large font file, not a mapping, shows in the
        // private memory. The time the loading takes depends on the machine.
        let growth = fallback_font_memory_growth("map");
        let limit = font_memory_limit();
        assert!(
            growth < limit,
            "loading {} fallback font files added {growth} bytes of private memory (limit {limit})",
            fallback_paths.len()
        );

        let tui_symbols = "⏵⏵ auto mode on ⏸ ⏺ ⎿ ✢ ✳ ✶ ✻ ✽ ⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏ ✔ ✘ ❯";
        let emoji_line = "🚀 🔥 ✅ 🤖 ⚠️ ⏸️ ⏺️ ▶️ ❤️ 👨‍💻 🇹🇼";

        for (label, weight) in [
            ("regular", TextStyle::WEIGHT_REGULAR),
            ("bold", TextStyle::WEIGHT_BOLD),
        ] {
            let style = TextStyle {
                family: FontFamily::Named(FONT_FAMILY.to_owned()),
                weight,
                line_height: Some(LINE_HEIGHT),
                ..TextStyle::new(FONT_SIZE)
            };
            assert_eq!(
                text.missing_glyphs_styled(tui_symbols, &style),
                0,
                "missing glyphs in {label} TUI symbols"
            );
            assert_eq!(
                text.missing_glyphs_styled(emoji_line, &style),
                0,
                "missing glyphs in {label} emoji line"
            );
        }

        // End-to-end VT -> Snapshot -> cells::grid -> surface-wgpu CellGrid row shaping,
        // including bold SGR 1 on `⏵⏵ auto mode on` and VS16/ZWJ/flag emoji sequences.
        let vt = format!(
            "\x1b[1m{tui_symbols}\x1b[0m\r\n{tui_symbols}\r\n{emoji_line}\r\n\x1b[1m{emoji_line}\x1b[0m"
        );
        let snap = crate::terminal::snapshot_from_vt(120, 4, vt.as_bytes());
        assert!(snap.row_text(0).contains("⏵⏵ auto mode on"));
        assert!(snap.row_text(2).contains("⚠️"));
        assert!(snap.row_text(2).contains("👨‍💻"));
        assert!(snap.row_text(2).contains("🇹🇼"));
        let grid = crate::cells::grid(&snap, None).expect("non-empty cell grid");
        assert!(grid.text().contains("⚠️"));
        assert!(grid.text().contains("👨‍💻"));
        assert!(grid.text().contains("🇹🇼"));
        assert_eq!(
            text.missing_cell_grid_glyphs(&grid),
            0,
            "CellGrid shaping had missing glyphs across regular/bold TUI symbols and emoji"
        );
        // 11 color emoji on row 2 (regular) + 11 color emoji on row 3 (bold) = 22 color glyphs.
        assert_eq!(
            text.color_cell_grid_glyphs(&grid),
            22,
            "expected all 11 regular + 11 bold TUI emoji to rasterize as SwashContent::Color bitmaps"
        );
    }
}
