//! URL and file path link detection on terminal lines, and non-blocking open.

use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use crate::input;
use crate::terminal::{Cell, CellFlags, Color, LinkRun, Position, Snapshot};
use crate::transport::SessionTransport;

/// A link found under a terminal cell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkTarget {
    Url(String),
    File {
        path: PathBuf,
        line: Option<u32>,
        column: Option<u32>,
    },
    /// A Claude Code `! <shell command>` block ready to inject into the terminal.
    BangCommand(String),
}

/// Detects a URL, existing file path, or `! <shell command>` block under `pos`
/// in `terminal`, reconstructing wrapped logical lines so multi-row URLs,
/// paths, and bang commands stay intact.
#[cfg(test)]
pub(crate) fn detect_at(
    transport: &dyn SessionTransport,
    cwd: &Path,
    pos: Position,
) -> Option<LinkTarget> {
    detect_shown_at(transport, &transport.snapshot(), cwd, pos)
}

/// [`detect_at`] for a `pos` on the screen as `shown` has it. What is opened or
/// sent is read from `shown`, the frame the user saw, and from nothing newer. A
/// command is taken only while the terminal still has it there.
pub(crate) fn detect_shown_at(
    transport: &dyn SessionTransport,
    shown: &Snapshot,
    cwd: &Path,
    pos: Position,
) -> Option<LinkTarget> {
    let top = shown.history.saturating_sub(shown.scroll_offset);
    let row = u16::try_from(pos.line.checked_sub(top)?).ok()?;
    if row >= shown.size.rows {
        return None;
    }
    match link_at(shown, cwd, row, pos.column) {
        Some(Link::Url { url, .. }) => return Some(LinkTarget::Url(url)),
        Some(Link::Files(files)) => {
            if let Some(target) = files.into_iter().find_map(FileLink::target) {
                return Some(target);
            }
        }
        // [`Live`](crate::live::Live) knows whether its destination was shown.
        Some(Link::Told { .. }) => return None,
        // Not opened, and nothing else is looked for in its text.
        None if program_link(shown, row, pos.column).is_some() => return None,
        None => {}
    }
    let block = visible_bang_blocks(shown)
        .into_iter()
        .find(|block| block.runnable && (block.start_row..=block.end_row).contains(&row))?;
    still_shown(&transport.snapshot(), shown, &block)
        .then_some(LinkTarget::BangCommand(block.command))
}

/// The cells of one row of the view that belong to a link. Both ends are
/// included, and both halves of a wide character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LinkCells {
    pub row: u16,
    pub start: u16,
    pub end: u16,
}

/// A file that a link in the text can mean, and the cells of its text. Whether
/// it exists is not known here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileLink {
    pub path: PathBuf,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub cells: Vec<LinkCells>,
}

/// What an address or a path under the pointer is. [`detect_shown_at`] opens
/// it, and the window underlines its cells while ⌘ is held.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Link {
    Url {
        url: String,
        cells: Vec<LinkCells>,
    },
    /// The first one that exists is meant.
    Files(Vec<FileLink>),
    /// A link of the program's own whose text says something else. It opens only
    /// after the window has shown where it goes.
    Told {
        to: Destination,
        cells: Vec<LinkCells>,
    },
}

impl FileLink {
    /// The file, when it exists. This asks the disk.
    fn target(self) -> Option<LinkTarget> {
        self.path.exists().then(|| LinkTarget::File {
            path: std::fs::canonicalize(&self.path).unwrap_or(self.path),
            line: self.line,
            column: self.column,
        })
    }
}

/// The run of a link of the program's own at a cell of the view.
fn program_link(shown: &Snapshot, row: u16, column: u16) -> Option<usize> {
    shown
        .links
        .iter()
        .position(|run| run.row == row && (run.start..=run.end).contains(&column))
}

/// The link under a cell of the view. It reads `shown` and nothing else: not
/// the terminal, and not the disk.
pub(crate) fn link_at(shown: &Snapshot, cwd: &Path, row: u16, column: u16) -> Option<Link> {
    // A link of the program's own goes where it says, not where its text
    // does: it is decided here, with no fall back to the text.
    match program_link(shown, row, column) {
        Some(index) => linked_url(shown, index),
        None => address_at(shown, cwd, row, column),
    }
}

/// The cells in view of a part of a line.
fn cells_of(glyphs: &[Glyph]) -> Vec<LinkCells> {
    let mut cells: Vec<LinkCells> = Vec::new();
    for glyph in glyphs {
        let Some(row) = glyph.row else { continue };
        let end = glyph.column + u16::from(glyph.wide);
        match cells.last_mut().filter(|last| last.row == row) {
            Some(last) => last.end = end,
            None => cells.push(LinkCells {
                row,
                start: glyph.column,
                end,
            }),
        }
    }
    cells
}

/// Whether the terminal, as `now` has it, still shows `block` where `drawn` had
/// it. It only decides whether to send: the command is the one drawn.
pub(crate) fn still_shown(now: &Snapshot, drawn: &Snapshot, block: &VisibleBangBlock) -> bool {
    now.size == drawn.size
        && now.history == drawn.history
        && now.scroll_offset == drawn.scroll_offset
        && visible_bang_blocks(now).contains(block)
}

/// A character of a line as drawn, and where it is.
struct Glyph<'a> {
    /// The row of the view, or `None` for a row outside it.
    row: Option<u16>,
    column: u16,
    wide: bool,
    cell: &'a Cell,
}

/// One line as a frame draws it, over all the rows it wraps to. Everything that
/// is run, copied or opened is read from the cells through this.
struct DrawnLine<'a> {
    /// The first and last row of the view that the line is on.
    rows: Option<(u16, u16)>,
    text: String,
    /// One for each `char` of `text`.
    glyphs: Vec<Glyph<'a>>,
    /// Half of a wide character is gone, so the picture does not say what the
    /// cells hold. `text` has a blank there.
    broken: bool,
    /// The line goes on further than the frame holds.
    cut_start: bool,
    cut_end: bool,
}

impl DrawnLine<'_> {
    /// The part of the line that is in view.
    fn view_text(&self) -> String {
        let text: String = self
            .text
            .chars()
            .zip(&self.glyphs)
            .filter(|(_, glyph)| glyph.row.is_some())
            .map(|(c, _)| c)
            .collect();
        text.trim_end().to_owned()
    }

    fn starts_above(&self) -> bool {
        self.cut_start || self.glyphs.first().is_some_and(|glyph| glyph.row.is_none())
    }
}

fn drawn_lines(snapshot: &Snapshot) -> Vec<DrawnLine<'_>> {
    let columns = usize::from(snapshot.size.columns);
    if columns == 0 {
        return Vec::new();
    }
    let outside = |cells| <[Cell]>::chunks_exact(cells, columns).map(|row| (None, row));
    let rows: Vec<(Option<u16>, &[Cell])> = outside(&snapshot.above)
        .chain((0..snapshot.size.rows).map(|row| (Some(row), snapshot.row(row))))
        .chain(outside(&snapshot.below))
        .collect();
    let wraps = |cells: &[Cell]| {
        cells
            .last()
            .is_some_and(|cell| cell.flags.contains(CellFlags::WRAPLINE))
    };
    let wide = |cell: &Cell| cell.flags.contains(CellFlags::WIDE);

    let mut lines: Vec<DrawnLine> = Vec::new();
    let mut goes_on = false;
    for (index, &(row, cells)) in rows.iter().enumerate() {
        if !goes_on {
            lines.push(DrawnLine {
                rows: None,
                text: String::new(),
                glyphs: Vec::new(),
                broken: false,
                cut_start: index == 0 && snapshot.above_cut,
                cut_end: false,
            });
        }
        goes_on = wraps(cells);
        let line = lines.last_mut().expect("a line was started");
        if let Some(row) = row {
            line.rows = Some((line.rows.map_or(row, |(first, _)| first), row));
        }
        for (column, cell) in cells.iter().enumerate() {
            let second_half = column > 0 && wide(&cells[column - 1]);
            let (character, extra) = if cell.character == '\0' {
                // The blank left where a wide character did not fit.
                let filler = column + 1 == columns
                    && goes_on
                    && rows.get(index + 1).is_some_and(|(_, next)| wide(&next[0]));
                if second_half || filler {
                    continue;
                }
                line.broken = true;
                (' ', None)
            } else if second_half {
                line.broken = true;
                (' ', None)
            } else {
                (cell.character, cell.extra.as_deref())
            };
            let whole = wide(cell) && cells.get(column + 1).is_some_and(|c| c.character == '\0');
            line.broken |= wide(cell) && !whole;
            for c in std::iter::once(character).chain(extra.unwrap_or_default().chars()) {
                line.text.push(c);
                line.glyphs.push(Glyph {
                    row,
                    column: column as u16,
                    wide: whole,
                    cell,
                });
            }
        }
    }
    if let Some(line) = lines.last_mut() {
        line.cut_end = goes_on;
    }
    lines
}

/// The URL or file path under a cell of the view, when the frame shows all of
/// it as it is.
fn address_at(snapshot: &Snapshot, cwd: &Path, row: u16, column: u16) -> Option<Link> {
    let lines = drawn_lines(snapshot);
    let (at, index) = lines.iter().enumerate().find_map(|(at, line)| {
        let index = line.glyphs.iter().position(|glyph| {
            glyph.row == Some(row)
                && (glyph.column == column || (glyph.wide && glyph.column + 1 == column))
        })?;
        Some((at, index))
    })?;
    let line = &lines[at];
    if line.broken {
        return None;
    }
    let found = find_in_line(&line.text, index, cwd)?;
    let cells = |part: &Range<usize>| {
        let from = line.text[..part.start].chars().count();
        let count = line.text[part.clone()].chars().count();
        cells_of(&line.glyphs[from..from + count])
    };

    // The word under the pointer, which holds the whole target.
    let characters: Vec<char> = line.text.chars().collect();
    let start = characters[..index]
        .iter()
        .rposition(|&c| c == ' ')
        .map_or(0, |i| i + 1);
    let end = characters[index..]
        .iter()
        .position(|&c| c == ' ')
        .map_or(characters.len(), |i| index + i);
    if (start == 0 && line.cut_start)
        || (end == characters.len() && line.cut_end)
        || !line.glyphs[start..end]
            .iter()
            .all(|glyph| crate::cells::readable(glyph.cell))
    {
        return None;
    }
    match found {
        InLine::Url(part) => {
            let url = &line.text[part.clone()];
            if !host_in_view(line, url, index)
                || url.chars().any(|c| c.is_control() || is_invisible(c))
                || cut_by_program(snapshot, line, lines.get(at + 1), url, index)
            {
                return None;
            }
            Some(Link::Url {
                url: url.to_owned(),
                cells: cells(&part),
            })
        }
        InLine::Files(files) => {
            if line.glyphs[start..end]
                .iter()
                .any(|glyph| glyph.row.is_none())
                || has_unseen_character(&characters[start..end].iter().collect::<String>())
            {
                return None;
            }
            let link = |file: NamedFile| FileLink {
                cells: cells(&file.part),
                path: file.path,
                line: file.line,
                column: file.column,
            };
            Some(Link::Files(files.into_iter().map(link).collect()))
        }
    }
}

/// Where a link of the program's own goes, when its text says something else.
/// The window shows `shown`, and a click opens that same string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Destination {
    shown: String,
    is_file: bool,
}

impl Destination {
    pub fn shown(&self) -> &str {
        &self.shown
    }

    pub fn target(&self) -> LinkTarget {
        if self.is_file {
            LinkTarget::File {
                path: PathBuf::from(&self.shown),
                line: None,
                column: None,
            }
        } else {
            LinkTarget::Url(self.shown.clone())
        }
    }
}

/// The one string that is shown and opened for `uri`, or `None` when it is
/// refused. Whether a file exists is not known here.
pub(crate) fn destination(uri: &str) -> Option<Destination> {
    // A browser reads a backslash as a slash, so the host can be another one.
    let unsafe_ascii = |c: char| c.is_ascii_control() || matches!(c, ' ' | '\\');
    if uri.chars().any(unsafe_ascii) {
        return None;
    }
    if let Some(rest) = uri.strip_prefix("file://") {
        let shown = file_path(rest)?;
        return Some(Destination {
            shown,
            is_file: true,
        });
    }
    let host_start = uri.find("://")? + "://".len();
    if !matches!(&uri[..host_start], "https://" | "http://") {
        return None;
    }
    let host_end = uri[host_start..]
        .find(['/', '?', '#'])
        .map_or(uri.len(), |at| host_start + at);
    let host = &uri[host_start..host_end];
    // No `@`, so no user name, and no `%`: a browser decodes it in a host.
    let plain = |b: u8| b.is_ascii_alphanumeric() || b".-_:[]".contains(&b);
    if !host.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '[')
        || !host.bytes().all(plain)
    {
        return None;
    }
    let mut shown = uri[..host_end].to_owned();
    for c in uri[host_end..].chars() {
        if c.is_ascii_graphic() && !"\"<>^`{|}".contains(c) {
            shown.push(c);
        } else {
            for byte in c.encode_utf8(&mut [0; 4]).bytes() {
                shown.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    Some(Destination {
        shown,
        is_file: false,
    })
}

/// The decoded path of a `file://` address, from what follows the scheme.
fn file_path(rest: &str) -> Option<String> {
    let path = rest.strip_prefix("localhost").unwrap_or(rest);
    if !path.starts_with('/') || path.contains(['?', '#']) {
        return None;
    }
    let mut bytes = Vec::with_capacity(path.len());
    let mut left = path.bytes();
    while let Some(byte) = left.next() {
        bytes.push(if byte == b'%' {
            let mut digit = || char::from(left.next()?).to_digit(16);
            (digit()? * 16 + digit()?) as u8
        } else {
            byte
        });
    }
    let path = String::from_utf8(bytes).ok()?;
    if has_unseen_character(&path)
        || path.contains(is_right_to_left)
        || path.ends_with(' ')
        || can_ask_a_server(Path::new(&path))
    {
        return None;
    }
    Some(path)
}

/// Whether only looking at `path` can mount a folder of a server that the path
/// names. A path with `..` can lead there too, and so can the names that the
/// start volume has for itself. No volume is looked at: `/net` on another one is
/// refused too.
fn can_ask_a_server(path: &Path) -> bool {
    // As the disk compares names: without case, and `ſ` is an `s`.
    let fold = |name: &str| name.to_uppercase().to_lowercase();
    let mut names = Vec::new();
    for part in path.components() {
        match part {
            Component::ParentDir => return true,
            Component::Normal(name) => names.push(fold(&name.to_string_lossy())),
            _ => {}
        }
    }
    let mut names: Vec<&str> = names.iter().map(String::as_str).collect();
    loop {
        names = match names.as_slice() {
            ["system", "volumes", "data", rest @ ..] | ["volumes", _, rest @ ..] => rest.to_vec(),
            _ => break,
        };
    }
    matches!(names.first(), Some(&("net" | "network" | "home")))
}

/// A letter or a mark of a script that is written from right to left. The box
/// would show its path in another order than it has.
fn is_right_to_left(c: char) -> bool {
    matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}'
        | '\u{10800}'..='\u{10fff}' | '\u{1e800}'..='\u{1efff}')
}

/// The OSC 8 link whose run is `index`, when the window may open it. When the
/// text of the link is the address itself, a click opens it at once. One with
/// any other text opens only after its destination was shown.
fn linked_url(snapshot: &Snapshot, index: usize) -> Option<Link> {
    let runs = &snapshot.links;
    let uri = runs[index].uri.as_str();
    let opens_unseen = (uri.starts_with("https://") || uri.starts_with("http://"))
        && !uri.chars().any(|c| {
            c.is_control() || c.is_whitespace() || is_invisible(c) || is_wide_punctuation(c)
        });
    let goes_on = |first: &LinkRun, next: &LinkRun| {
        (first.uri == next.uri)
            .then(|| broken_between(snapshot, first, next))
            .flatten()
    };
    let (mut from, mut to, mut wrapped) = (index, index, false);
    while from > 0 {
        let Some(soft) = goes_on(&runs[from - 1], &runs[from]) else {
            break;
        };
        wrapped |= soft;
        from -= 1;
    }
    while to + 1 < runs.len() {
        let Some(soft) = goes_on(&runs[to], &runs[to + 1]) else {
            break;
        };
        wrapped |= soft;
        to += 1;
    }
    let (top, bottom) = (runs[from].row, runs[to].row);
    let lines = drawn_lines(snapshot);
    let starts_outside = lines.iter().any(|line| {
        let Some(at) = line.glyphs.iter().position(|glyph| {
            glyph.row == Some(runs[from].row) && glyph.column == runs[from].start
        }) else {
            return false;
        };
        let characters: Vec<char> = line.text.chars().collect();
        let word = characters[..at]
            .iter()
            .rposition(|&c| ends_address(c))
            .map_or(0, |i| i + 1);
        line.glyphs[word].row.is_none() || (word == 0 && line.cut_start)
    });
    let broken = lines.iter().any(|line| {
        line.broken
            && line
                .rows
                .is_some_and(|(first, last)| first <= bottom && top <= last)
    });
    if broken {
        return None;
    }
    let text = |run: &LinkRun| {
        let mut text = String::new();
        for cell in &snapshot.row(run.row)[usize::from(run.start)..=usize::from(run.end)] {
            if !crate::cells::readable(cell) {
                return None;
            }
            if cell.character != '\0' {
                text.push(cell.character);
                text.extend(cell.extra.as_deref());
            }
        }
        Some(text)
    };
    // One link over several rows, or the same address on lines of its own.
    let parts: Vec<String> = runs[from..=to].iter().map(text).collect::<Option<_>>()?;
    let one = parts.concat() == uri;
    let whole = one || (!wrapped && parts.iter().all(|part| part == uri));
    let is_the_address = opens_unseen
        && !starts_outside
        && whole
        && stands_alone(snapshot, &runs[from], &runs[to], uri);
    let own = if one || !is_the_address {
        &runs[from..=to]
    } else {
        &runs[index..=index]
    };
    let cells = own.iter().map(|run| LinkCells {
        row: run.row,
        start: run.start,
        end: run.end,
    });
    let cells = cells.collect();
    if is_the_address {
        let url = uri.to_owned();
        return Some(Link::Url { url, cells });
    }
    let to = destination(uri)?;
    Some(Link::Told { to, cells })
}

/// Whether `next` goes on from `first` over a broken line: the terminal
/// wrapped the row, or the program broke it near the right edge and indented
/// the rest. `Some(true)` for a wrap.
fn broken_between(snapshot: &Snapshot, first: &LinkRun, next: &LinkRun) -> Option<bool> {
    let blank = |cells: &[Cell]| {
        cells
            .iter()
            .all(|cell| matches!(cell.character, ' ' | '\0'))
    };
    if next.row != first.row + 1
        || !blank(&snapshot.row(first.row)[usize::from(first.end) + 1..])
        || !blank(&snapshot.row(next.row)[..usize::from(next.start)])
    {
        return None;
    }
    let columns = snapshot.size.columns;
    // A wide character that did not fit leaves the last column empty.
    if snapshot.row_wrapped(first.row) && next.start == 0 && first.end + 2 >= columns {
        return Some(true);
    }
    (next.start > 0 && near_the_edge(first.end, columns)).then_some(false)
}

fn near_the_edge(last_column: u16, columns: u16) -> bool {
    last_column.saturating_add(BREAK_MARGIN) + 1 >= columns
}

/// Whether nothing around the link from `first` to `last` reads as more of the
/// address: what the user sees as one address must not open as a part of it.
fn stands_alone(snapshot: &Snapshot, first: &LinkRun, last: &LinkRun, uri: &str) -> bool {
    let columns = usize::from(snapshot.size.columns);
    let cells = &snapshot.cells;
    let wraps = |row: usize| snapshot.row_wrapped(row as u16);

    let mut before = Vec::new();
    let mut at = usize::from(first.row) * columns + usize::from(first.start);
    while at > 0 && (at % columns != 0 || wraps(at / columns - 1)) {
        at -= 1;
        match cells[at].character {
            '\0' => {}
            c if ends_address(c) => break,
            c => before.push(c),
        }
    }
    let before: String = before.into_iter().rev().collect();

    let mut after = String::new();
    let mut at = usize::from(last.row) * columns + usize::from(last.end) + 1;
    while at % columns != 0 || wraps(at / columns - 1) {
        if at == cells.len() {
            // It goes on below the view.
            return false;
        }
        match cells[at].character {
            '\0' => {}
            c if ends_address(c) => break,
            c => after.push(c),
        }
        at += 1;
    }

    let below = last.row + 1;
    // Under the bottom row is the row the frame holds from below the view.
    let next = if below < snapshot.size.rows {
        snapshot.row_text(below)
    } else {
        let cells = snapshot.below.iter().take(columns);
        cells
            .filter(|cell| cell.character != '\0')
            .map(|cell| cell.character)
            .collect()
    };
    if !wraps(usize::from(last.row))
        && near_the_edge(last.end, snapshot.size.columns)
        && reads_as_more_of_an_address(next.trim_end())
    {
        return false;
    }
    if before.is_empty() && after.is_empty() {
        return true;
    }
    let line = format!("{before}{uri}{after}");
    find_url_at(&line, before.len()).is_some_and(|part| &line[part] == uri)
}

/// Whether `row` is indented and starts like the rest of an address.
fn reads_as_more_of_an_address(row: &str) -> bool {
    row.starts_with(' ')
        && row.split_whitespace().next().is_some_and(|word| {
            !word.starts_with("http") && word.contains(['/', '?', '&', '=', '%', '#'])
        })
}

/// A character that no address in the text goes past.
fn ends_address(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(c, '<' | '>' | '"' | '`')
        || is_wide_punctuation(c)
}

/// How far from the right edge an address can end when the program broke it:
/// a program leaves a margin of its own.
const BREAK_MARGIN: u16 = 4;

/// Whether the clicked `url` is only the first part of an address that the
/// program broke itself, as Claude Code does. The terminal does not join such
/// rows. The sign is an address that ends its row near the right edge, above
/// an indented row that goes on like an address.
fn cut_by_program(
    snapshot: &Snapshot,
    line: &DrawnLine,
    next: Option<&DrawnLine>,
    url: &str,
    char_index: usize,
) -> bool {
    let Some(before) = line.text.trim_end().strip_suffix(url) else {
        return false;
    };
    if char_index < before.chars().count() {
        return false;
    }
    let last = &line.glyphs[before.chars().count() + url.chars().count() - 1];
    near_the_edge(last.column + u16::from(last.wide), snapshot.size.columns)
        && next.is_some_and(|next| reads_as_more_of_an_address(next.text.trim_end()))
}

/// Whether the view shows `url` from its scheme to the character that ends its
/// host: `/`, `?`, `#` or whatever follows the address. A path further on may
/// be outside the view.
fn host_in_view(line: &DrawnLine, url: &str, index: usize) -> bool {
    let characters: Vec<char> = line.text.chars().collect();
    let wanted: Vec<char> = url.chars().collect();
    let Some(start) = (0..=index)
        .rev()
        .find(|&start| start + wanted.len() > index && characters[start..].starts_with(&wanted))
    else {
        return false;
    };
    let authority = url.find("://").map_or(0, |at| at + 3);
    let host_end = url[authority..]
        .find(['/', '?', '#'])
        .map_or(url.len(), |at| authority + at);
    let end = start + url[..host_end].chars().count();
    // At the end of the line, what ends the host is the end itself.
    let ends = end < characters.len() || !line.cut_end;
    ends && line.glyphs[start..characters.len().min(end + 1)]
        .iter()
        .all(|glyph| glyph.row.is_some())
}

/// A file that a part of a line can mean.
struct NamedFile {
    path: PathBuf,
    line: Option<u32>,
    column: Option<u32>,
    /// The bytes of the line that name it.
    part: Range<usize>,
}

/// What a place in a line may open.
enum InLine {
    /// The bytes of the address.
    Url(Range<usize>),
    /// At least one. The first one that exists is meant.
    Files(Vec<NamedFile>),
}

/// Finds a URL, or the files that may be meant, at `char_index` within a
/// logical line. The disk is not asked.
fn find_in_line(line: &str, char_index: usize, cwd: &Path) -> Option<InLine> {
    let (target_byte, ch) = line.char_indices().nth(char_index)?;
    if ch.is_whitespace() {
        return None;
    }
    if let Some(url) = find_url_at(line, target_byte) {
        return Some(InLine::Url(url));
    }
    let files = files_at(line, target_byte, cwd);
    (!files.is_empty()).then_some(InLine::Files(files))
}

/// Detects a URL or existing file path at `char_index` within a logical line.
#[cfg(test)]
pub(crate) fn detect_in_line(line: &str, char_index: usize, cwd: &Path) -> Option<LinkTarget> {
    match find_in_line(line, char_index, cwd)? {
        InLine::Url(part) => Some(LinkTarget::Url(line[part].to_owned())),
        InLine::Files(files) => files.into_iter().find_map(|file| {
            let link = FileLink {
                path: file.path,
                line: file.line,
                column: file.column,
                cells: Vec::new(),
            };
            link.target()
        }),
    }
}

/// Opens `target` without blocking the UI thread, and says nothing when that
/// fails. `BangCommand` targets are injected directly into the terminal by
/// [`crate::live::Live`].
pub fn open_target(target: &LinkTarget) {
    open_with(&open_program(), target, || {});
}

/// The program that opens addresses and files: `/usr/bin/open`, or
/// `RUSTERM_OPEN_PROGRAM` when it is set, as the tests do.
pub(crate) fn open_program() -> PathBuf {
    std::env::var_os(crate::names::var!("OPEN_PROGRAM"))
        .filter(|path| !path.is_empty())
        .map_or_else(|| PathBuf::from("/usr/bin/open"), PathBuf::from)
}

/// Runs `program` on `target` on a thread of its own, which also reaps it. A
/// file that opening could run is revealed in Finder (`-R`) instead.
/// `failed` runs on that thread when the program does not start or ends with
/// a code other than 0.
pub(crate) fn open_with(
    program: &Path,
    target: &LinkTarget,
    failed: impl FnOnce() + Send + 'static,
) {
    let (arg, file) = match target {
        LinkTarget::Url(url) => (url.as_str().into(), None),
        LinkTarget::File { path, .. } => (path.as_os_str().to_os_string(), Some(path.clone())),
        LinkTarget::BangCommand(_) => return,
    };
    let mut command = Command::new(program);
    // `open` takes an address for a file when its folder has one of that name.
    command
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Without a thread nothing is opened; there is no one left to tell.
    let _ = std::thread::Builder::new()
        .name("rusterm-open".to_owned())
        .spawn(move || {
            // Looked at here: it reads the file and asks macOS.
            // The pool frees what macOS hands out on a thread of our own.
            let reveal = file.is_some_and(|path| {
                objc2::rc::autoreleasepool(|_| {
                    !crate::opening::only_shows(&path, &crate::opening::facts)
                })
            });
            if reveal {
                command.arg("-R");
            }
            if !command
                .arg(arg)
                .status()
                .is_ok_and(|status| status.success())
            {
                failed();
            }
        });
}

/// The bytes of the address that holds `target_byte`.
fn find_url_at(line: &str, target_byte: usize) -> Option<Range<usize>> {
    // One pass over the line: an address starting after the click cannot hold
    // it, so the search stops there. Each address is read once.
    let mut resume = 0;
    for (start, _) in line.match_indices("http") {
        if start > target_byte {
            break;
        }
        if start < resume {
            continue;
        }
        let scheme_len = if line[start..].starts_with("https://") {
            "https://".len()
        } else if line[start..].starts_with("http://") {
            "http://".len()
        } else {
            continue;
        };
        let preceded_by_word = line[..start]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric());
        if preceded_by_word {
            continue;
        }
        let Some(raw_end) = url_end(line, start, scheme_len) else {
            continue;
        };
        let candidate = trim_url_trailing(&line[start..raw_end]);
        let end = start + candidate.len();
        if candidate.len() > scheme_len
            && !candidate[scheme_len..].starts_with('/')
            && target_byte < end
        {
            return Some(start..end);
        }
        resume = raw_end.max(start + scheme_len);
    }
    None
}

/// Full stops and separators that read as a dot or a slash, and so cut a host
/// only when no host part follows them (issue #129).
const HOST_SEPARATOR_CUTS: &[char] = &[
    '\u{3002}', '\u{FF0E}', '\u{FF61}', '\u{FF0F}', '\u{FF1A}', '\u{FF20}',
];

/// Characters that a browser reads as a dot or an at sign in a host: never opened
/// in a host (issue #129).
fn is_host_lookalike(c: char) -> bool {
    matches!(c, '\u{FE52}' | '\u{FE6B}' | '\u{2024}')
}

/// For each kind of bracket, the opening brackets minus the closing ones read so
/// far in an address. It is updated one character at a time, so each closing
/// bracket costs the same, however long the address is.
#[derive(Default)]
struct BracketBalance {
    round: i32,
    square: i32,
    curly: i32,
}

impl BracketBalance {
    fn count(&mut self, c: char) {
        match c {
            '(' => self.round += 1,
            ')' => self.round -= 1,
            '[' => self.square += 1,
            ']' => self.square -= 1,
            '{' => self.curly += 1,
            '}' => self.curly -= 1,
            _ => {}
        }
    }

    /// Whether `closer` closes a bracket that is not open before it.
    fn closes_unopened(&self, closer: char) -> bool {
        match closer {
            ')' => self.round < 0,
            ']' => self.square < 0,
            '}' => self.curly < 0,
            _ => false,
        }
    }
}

/// Where the address that starts at `start` ends in `line`, before trailing
/// punctuation is trimmed (issue #129). The first character that ends it cuts
/// it. `None` when the cut would leave a host that may be another host: see
/// [`is_complete_host`], [`cut_run_reads_as_host`] and [`HOST_SEPARATOR_CUTS`].
fn url_end(line: &str, start: usize, scheme_len: usize) -> Option<usize> {
    let host_start = start + scheme_len;
    let mut in_host = true;
    let mut prev: Option<char> = None;
    let mut brackets = BracketBalance::default();
    for (idx, c) in line[host_start..].char_indices() {
        let at = host_start + idx;
        brackets.count(c);
        if in_host && matches!(c, '/' | '?' | '#') {
            in_host = false;
        }
        if in_host && (is_fullwidth_alnum(c) || is_host_lookalike(c)) {
            return None;
        }
        if ends_address(c) {
            if in_host && !c.is_ascii() && !c.is_whitespace() {
                // A full-width at sign always cuts a host into a possible other host.
                let cut_reads_as_host = c == '\u{FF20}'
                    || (HOST_SEPARATOR_CUTS.contains(&c) && cut_run_reads_as_host(&line[at..]));
                if !is_complete_host(&line[host_start..at]) || cut_reads_as_host {
                    return None;
                }
            }
            return Some(at);
        }
        if is_cjk_letter(c) || is_fullwidth_alnum(c) {
            // A closing bracket with no opening one, or a lone `%`, right before
            // CJK text ends the address before it. Otherwise CJK text ends it in
            // a host, or after an ASCII letter or digit in the path.
            let unmatched = prev.is_some_and(|p| brackets.closes_unopened(p));
            let cut = if unmatched || prev == Some('%') {
                at - 1
            } else if in_host || prev.is_some_and(|p| p.is_ascii_alphanumeric()) {
                at
            } else {
                prev = Some(c);
                continue;
            };
            if in_host
                && (!is_complete_host(&line[host_start..cut]) || cut_run_reads_as_host(&line[at..]))
            {
                return None;
            }
            return Some(cut);
        }
        prev = Some(c);
    }
    Some(line.len())
}

/// Whether `host`, the text of an address up to a cut in its host, is a complete
/// host: a name with a dot whose last label is two or more ASCII letters,
/// `localhost`, or an IPv4 address, each with an optional port.
fn is_complete_host(host: &str) -> bool {
    let name = match host.rsplit_once(':') {
        Some((name, port))
            if !port.is_empty() && port.len() <= 5 && port.bytes().all(|b| b.is_ascii_digit()) =>
        {
            name
        }
        Some(_) => return false,
        None => host,
    };
    if name == "localhost" || is_ipv4(name) {
        return true;
    }
    let labels: Vec<&str> = name.split('.').collect();
    labels.len() >= 2
        && labels.iter().all(|label| {
            !label.is_empty()
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        && labels
            .last()
            .is_some_and(|label| label.len() >= 2 && label.bytes().all(|b| b.is_ascii_alphabetic()))
}

fn is_ipv4(name: &str) -> bool {
    let parts: Vec<&str> = name.split('.').collect();
    parts.len() == 4
        && parts.iter().all(|part| {
            !part.is_empty()
                && part.len() <= 3
                && part.bytes().all(|b| b.is_ascii_digit())
                && part.parse::<u8>().is_ok()
        })
}

/// Whether the text from a cut in a host reads as the host going on. `run` starts
/// at the cut character and runs up to a blank, a control character, `<`, `>`,
/// `"`, a backquote or other punctuation; separators in it do not stop it. It
/// reads as the host going on when it has a `.`, `/`, `:` or `@`, a hazard (see
/// [`is_host_run_hazard`]), or a separator, the cut one included, that is followed
/// by anything but CJK text, the end, or punctuation that ends an address. A
/// separator followed by another separator is judged by that one (issue #129).
fn cut_run_reads_as_host(run: &str) -> bool {
    for (idx, c) in run.char_indices() {
        if ends_address(c) && !HOST_SEPARATOR_CUTS.contains(&c) {
            break;
        }
        if matches!(c, '.' | '/' | ':' | '@') || is_host_run_hazard(c) {
            return true;
        }
        if HOST_SEPARATOR_CUTS.contains(&c) {
            let next = run[idx + c.len_utf8()..].chars().next();
            if !next.is_none_or(|n| is_cjk_letter(n) || ends_address(n)) {
                return true;
            }
        }
    }
    false
}

/// Characters that a browser shows as something other than the plain text in a
/// host run: full-width letters and digits, `%`, soft hyphens, zero-width and
/// combining characters and variation selectors. A host run with one of them
/// may be another host, so it opens nothing (issue #129).
fn is_host_run_hazard(c: char) -> bool {
    is_fullwidth_alnum(c)
        || matches!(
            c,
            '%' | '\u{AD}' | '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}'
        )
        || in_ranges(c, COMBINING_AND_SELECTOR_RANGES)
}

/// Whether `c` is in one of the `(first, last)` ranges.
fn in_ranges(c: char, ranges: &[(char, char)]) -> bool {
    ranges
        .iter()
        .any(|&(first, last)| (first..=last).contains(&c))
}

/// Punctuation that always ends an address (issue #129).
fn is_wide_punctuation(c: char) -> bool {
    in_ranges(c, PUNCTUATION_RANGES)
}

/// CJK letters: in a path, they end an address only after an ASCII letter or digit.
fn is_cjk_letter(c: char) -> bool {
    in_ranges(c, CJK_LETTER_RANGES)
}

/// Full-width letters and digits: CJK text in a path, and no part of a host.
fn is_fullwidth_alnum(c: char) -> bool {
    in_ranges(c, FULLWIDTH_ALNUM_RANGES)
}

/// Strips sentence/delimiter punctuation from a URL while preserving balanced
/// parentheses and square brackets (e.g. Wikipedia and Markdown links). A `%` at
/// the very end is not part of the address; a `%` before ASCII stays, as on `main`.
fn trim_url_trailing(mut url: &str) -> &str {
    // Counted once: an address can end in thousands of them. No opening one is
    // ever cut off.
    let count = |bracket| url.chars().filter(|&c| c == bracket).count();
    let mut round = count(')').saturating_sub(count('('));
    let mut square = count(']').saturating_sub(count('['));
    while let Some(last) = url.chars().next_back() {
        let strip = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"' | '>' | '}' | '*' | '%' => true,
            ')' if round > 0 => {
                round -= 1;
                true
            }
            ']' if square > 0 => {
                square -= 1;
                true
            }
            _ => false,
        };
        if !strip {
            break;
        }
        url = &url[..url.len() - last.len_utf8()];
    }
    url
}

/// The files that the word at `target_byte` can mean, the likeliest first.
fn files_at(line: &str, target_byte: usize, cwd: &Path) -> Vec<NamedFile> {
    let tok_start = line[..target_byte]
        .rfind(char::is_whitespace)
        .map_or(0, |idx| {
            let ch = line[idx..].chars().next().unwrap();
            idx + ch.len_utf8()
        });
    let tok_end = line[target_byte..]
        .find(char::is_whitespace)
        .map_or(line.len(), |idx| target_byte + idx);

    let (start, end) = trim_token_wrappers(line, tok_start, tok_end);
    let mut files = Vec::new();
    if target_byte < start || target_byte >= end {
        return files;
    }
    let token = &line[start..end];
    name_files(token, cwd, start..end, &mut files);
    if let Some(stripped) = token.strip_prefix("file://") {
        name_files(stripped, cwd, start..end, &mut files);
    }
    if let Some(eq) = token.find('=') {
        let rhs_start = start + eq + 1;
        if target_byte >= rhs_start && rhs_start < end {
            let (s, e) = trim_token_wrappers(line, rhs_start, end);
            if target_byte >= s && target_byte < e {
                name_files(&line[s..e], cwd, s..e, &mut files);
            }
        }
    }
    files
}

fn trim_token_wrappers(line: &str, mut start: usize, mut end: usize) -> (usize, usize) {
    while start < end {
        let ch = line[start..end].chars().next().unwrap();
        if matches!(ch, '"' | '\'' | '`' | '(' | '[' | '{' | '<') {
            start += ch.len_utf8();
        } else {
            break;
        }
    }
    while start < end {
        let ch = line[start..end].chars().next_back().unwrap();
        if matches!(
            ch,
            '"' | '\'' | '`' | ')' | ']' | '}' | '>' | ',' | ';' | '.' | '?' | '!' | ':'
        ) {
            end -= ch.len_utf8();
        } else {
            break;
        }
    }
    (start, end)
}

/// Adds what `raw`, the text of `part`, can mean: `path:line:col` first, then
/// `path:line`, then plain `path`.
fn name_files(raw: &str, cwd: &Path, part: Range<usize>, files: &mut Vec<NamedFile>) {
    let mut add = |path: &str, line, column| {
        files.extend(resolve_path(path, cwd).map(|path| NamedFile {
            path,
            line,
            column,
            part: part.clone(),
        }));
    };
    if let Some((prefix, last)) = raw.rsplit_once(':') {
        if let Ok(last) = last.parse::<u32>() {
            if let Some((path, line)) = prefix.rsplit_once(':') {
                if let Ok(line) = line.parse::<u32>() {
                    add(path, Some(line), Some(last));
                }
            }
            add(prefix, Some(last), None);
        }
    }
    add(raw, None, None);
}

/// The path that `candidate` names, when it looks like one.
fn resolve_path(candidate: &str, cwd: &Path) -> Option<PathBuf> {
    if candidate.is_empty() || candidate == "." || candidate == ".." {
        return None;
    }
    if candidate.starts_with('/') {
        Some(PathBuf::from(candidate))
    } else if let Some(rest) = candidate.strip_prefix("~/") {
        let home = std::env::var_os("HOME")?;
        Some(PathBuf::from(home).join(rest))
    } else if candidate.contains('/') || has_extension_shape(candidate) {
        Some(cwd.join(candidate))
    } else {
        None
    }
}

fn has_extension_shape(candidate: &str) -> bool {
    let Some((stem, ext)) = candidate.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty() && !ext.is_empty() && ext.chars().all(|c| c.is_ascii_alphanumeric())
}

/// Whether the screen rows `start..=end` show all of `command`: no character
/// without a picture, no text in the color of its background, and no part
/// below the screen.
fn shows_all_of(snapshot: &Snapshot, start: u16, end: u16, command: &str) -> bool {
    let cut =
        end + 1 >= snapshot.size.rows && (snapshot.row_wrapped(end) || snapshot.scroll_offset > 0);
    !cut && !has_unseen_character(command)
        && (start..=end).all(|row| snapshot.row(row).iter().all(crate::cells::readable))
}

/// A character that changes what a program receives and has no picture of its
/// own on the screen. One `U+FE0F` right after an emoji is part of its picture.
fn has_unseen_character(text: &str) -> bool {
    let mut previous = ' ';
    text.chars().any(|c| {
        let styles_emoji = c == '\u{fe0f}' && is_emoji(previous);
        previous = c;
        !styles_emoji && (c.is_control() || (c != ' ' && c.is_whitespace()) || is_invisible(c))
    })
}

/// The blocks of characters that have an emoji picture.
fn is_emoji(c: char) -> bool {
    matches!(c,
        '\u{a9}' | '\u{ae}' | '\u{203c}' | '\u{2049}' | '\u{2122}' | '\u{2139}'
        | '\u{2194}'..='\u{21aa}' | '\u{231a}'..='\u{23ff}' | '\u{24c2}' | '\u{25aa}'..='\u{27bf}'
        | '\u{2934}'..='\u{2935}' | '\u{2b05}'..='\u{2b55}' | '\u{3030}' | '\u{303d}'
        | '\u{3297}' | '\u{3299}' | '\u{1f000}'..='\u{1faff}')
}

/// `command` as Copy gives it: a character without a picture is written as its
/// number, and so is every space but the ASCII one and `U+3000`, which ordinary
/// Chinese and Japanese text uses. The joiners and selectors inside an emoji
/// stay.
pub(crate) fn visible_copy(command: &str) -> String {
    let mut out = String::with_capacity(command.len());
    let mut characters = command.chars().peekable();
    let mut previous = ' ';
    // Whether the last character was an emoji, with its selector or not.
    let mut after_emoji = false;
    while let Some(c) = characters.next() {
        let part_of_emoji = match c {
            '\u{fe0e}' | '\u{fe0f}' => is_emoji(previous),
            '\u{200d}' => after_emoji && characters.peek().is_some_and(|&next| is_emoji(next)),
            _ => false,
        };
        let odd_space = !c.is_ascii() && c.is_whitespace() && c != '\u{3000}';
        if !part_of_emoji && (c.is_control() || odd_space || is_invisible(c)) {
            out.push_str(&format!("<U+{:04X}>", u32::from(c)));
        } else {
            out.push(c);
        }
        after_emoji = is_emoji(c) || (c == '\u{fe0f}' && is_emoji(previous));
        previous = c;
    }
    out
}

/// Unicode `Default_Ignorable_Code_Point`, format characters, the blank braille
/// pattern, and `U+FFFC` and `U+16910`, which the fonts of Rusterm draw as
/// nothing.
fn is_invisible(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{34f}' | '\u{600}'..='\u{605}' | '\u{61c}' | '\u{6dd}' | '\u{70f}'
        | '\u{890}'..='\u{891}' | '\u{8e2}' | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}'
        | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}'
        | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffc}' | '\u{16910}' | '\u{110bd}' | '\u{110cd}'
        | '\u{13430}'..='\u{1345f}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}'
        | '\u{e0000}'..='\u{e0fff}')
}

/// A visible `! <shell command>` block on the terminal viewport, ready for
/// floating Run / Copy overlay buttons.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VisibleBangBlock {
    /// First visible viewport row (`0..rows`) of this `! <cmd>` block.
    pub start_row: u16,
    /// Last visible viewport row (`0..rows`) of this `! <cmd>` block.
    pub end_row: u16,
    /// Clean, unwrapped shell command (without the leading `"! "`).
    pub command: String,
    /// False when the screen does not show all of `command`.
    pub runnable: bool,
}

/// Scans the visible terminal viewport in `snapshot` for `! <shell command>`
/// blocks (single-line, PTY-wrapped, or TUI hard-wrapped).
///
/// Skip the active input box, submitted shell rows, and commands that
/// already have a result or queue status. Other suggestions stay usable.
pub fn visible_bang_blocks(snapshot: &Snapshot) -> Vec<VisibleBangBlock> {
    if snapshot.size.rows == 0 || snapshot.size.columns == 0 {
        return Vec::new();
    }
    let logical: Vec<DrawnLine> = drawn_lines(snapshot)
        .into_iter()
        .filter(|line| line.rows.is_some())
        .collect();
    let texts: Vec<String> = logical.iter().map(DrawnLine::view_text).collect();
    let cursor_row = snapshot.cursor_cell.map(|(_, row)| row);

    let mut blocks = Vec::new();
    let mut i = 0;
    while i < logical.len() {
        let (start_row, _) = logical[i].rows.expect("a line of the view");
        // A line that started above the view is not a line of its own here.
        if !is_bang_header(&texts[i])
            || logical[i].starts_above()
            || is_submitted_bang_row(snapshot, start_row, leading_spaces(&texts[i]))
        {
            i += 1;
            continue;
        }
        let Some((end_idx, command)) = extract_bang_block_from_header(&texts, i) else {
            i += 1;
            continue;
        };
        let (_, end_row) = logical[end_idx].rows.expect("a line of the view");

        let overlaps_cursor = cursor_row.is_some_and(|cr| start_row <= cr && cr <= end_row);
        if !overlaps_cursor && !is_interactive_prompt_bang(&texts, i, end_idx) {
            let runnable = logical[i..=end_idx].iter().all(|line| !line.broken)
                && shows_all_of(snapshot, start_row, end_row, &command);
            blocks.push(VisibleBangBlock {
                start_row,
                end_row,
                command,
                runnable,
            });
        }
        i = end_idx + 1;
    }
    blocks
}

/// Claude Code gives submitted input a shared background across the prompt,
/// command and padding. This still works before feedback arrives and when
/// the next row is below the viewport. Don't depend on a particular theme
/// or mistake a foreground-only syntax highlight for submitted input.
fn is_submitted_bang_row(snapshot: &Snapshot, row: u16, indent: usize) -> bool {
    let cells = snapshot.row(row);
    let Some(marker) = cells.get(indent) else {
        return false;
    };
    let fill = marker.background;
    if fill == Color::Default {
        return false;
    }
    let tail = &cells[indent + 1..];
    let Some(command) = tail.iter().find(|c| !c.character.is_whitespace()) else {
        return false;
    };
    command.background == fill
        && (marker.foreground != command.foreground || tail.iter().all(|c| c.background == fill))
}

/// Extracts and unwraps a `! <shell command>` block containing `lines[clicked_idx]`.
#[cfg(test)]
fn detect_bang_block_in_lines(lines: &[String], clicked_idx: usize) -> Option<String> {
    if clicked_idx >= lines.len() || lines[clicked_idx].trim().is_empty() {
        return None;
    }
    // Locate the `! <cmd>` header at or above `clicked_idx`.
    let mut header_idx = None;
    for i in (0..=clicked_idx).rev() {
        if lines[i].trim().is_empty()
            || is_horizontal_divider(&lines[i])
            || is_prompt_line(&lines[i])
        {
            break;
        }
        if is_bang_header(&lines[i]) {
            header_idx = Some(i);
            break;
        }
    }
    let header_idx = header_idx?;
    let (end_idx, command) = extract_bang_block_from_header(lines, header_idx)?;
    // Ensure the clicked line actually belonged to the extracted block.
    (clicked_idx <= end_idx).then_some(command)
}

fn extract_bang_block_from_header(lines: &[String], header_idx: usize) -> Option<(usize, String)> {
    let header = lines.get(header_idx)?;
    if !is_bang_header(header) {
        return None;
    }
    let header_indent = leading_spaces(header);

    let mut block: Vec<&str> = vec![header.as_str()];
    for line in &lines[header_idx + 1..] {
        // Check before unwrapping indented text: a result isn't an argument.
        if is_bang_feedback(line) {
            return None;
        }
        if line.trim().is_empty()
            || is_bang_header(line)
            || is_horizontal_divider(line)
            || is_prompt_line(line)
            || is_prose_boundary(line)
        {
            break;
        }
        let indent = leading_spaces(line);
        if indent < header_indent {
            break;
        }
        if indent == header_indent && !looks_like_shell_continuation(&block, line) {
            break;
        }
        block.push(line.as_str());
    }

    let end_idx = header_idx + block.len() - 1;
    let command = input::unwrap_bang_command(&block.join("\n"))?;
    Some((end_idx, command))
}

fn leading_spaces(line: &str) -> usize {
    line.chars().take_while(|&c| c == ' ' || c == '\t').count()
}

/// Claude Code may omit the closing fence when it renders Markdown.
/// A list item on the next logical line can then look like a shell flag.
/// Check for a separated marker, leaving '-n', '--flag' and soft wraps intact.
fn is_prose_boundary(line: &str) -> bool {
    let text = line.trim_start();
    if text.starts_with("```") || text.starts_with("~~~") {
        return true;
    }
    let rest = text.trim_start_matches(|c: char| c.is_ascii_digit());
    let body = if rest.len() != text.len() {
        rest.strip_prefix(['.', ')'])
    } else {
        text.strip_prefix(['-', '*', '+', '•', '◦', '▪'])
    };
    body.is_some_and(|s| s.starts_with(char::is_whitespace))
}

fn is_bang_header(line: &str) -> bool {
    let trimmed = line.trim_start_matches([' ', '\t']);
    let Some(rest) = trimmed.strip_prefix("! ") else {
        return false;
    };
    let rest = rest.trim_start();
    if rest.is_empty() || rest.starts_with("for bash mode") || rest.starts_with("for shell mode") {
        return false;
    }
    rest.chars().next().is_some_and(|c| {
        c.is_ascii_alphanumeric() || matches!(c, '.' | '/' | '~' | '$' | '(' | '"' | '\'')
    })
}

fn is_bang_feedback(line: &str) -> bool {
    let text = line.trim_start();
    // The result marker also covers completed output and localized messages.
    if text.starts_with('⎿') {
        return true;
    }
    let status = text.strip_prefix('└').unwrap_or(text).trim_start();
    status == "Queued"
        || status.starts_with("Queued ·")
        || status.starts_with("Running…")
        || status.starts_with("Running...")
}

fn is_horizontal_divider(line: &str) -> bool {
    let trimmed = line.trim();
    let mut count = 0usize;
    for ch in trimmed.chars() {
        if !matches!(ch, '─' | '━' | '═' | '┄' | '┅' | '┈' | '┉') {
            return false;
        }
        count += 1;
    }
    count >= 8
}

fn is_prompt_line(line: &str) -> bool {
    let trimmed = line.trim_start_matches([' ', '\t']);
    trimmed.starts_with(['❯', '›'])
}

fn is_interactive_prompt_bang(lines: &[String], header_idx: usize, end_idx: usize) -> bool {
    let prev_is_divider = header_idx > 0 && is_horizontal_divider(&lines[header_idx - 1]);
    let next_is_divider = lines
        .get(end_idx + 1)
        .is_some_and(|l| is_horizontal_divider(l))
        || (lines.get(end_idx + 1).is_some_and(|l| l.trim().is_empty())
            && lines
                .get(end_idx + 2)
                .is_some_and(|l| is_horizontal_divider(l)));
    let unindented = leading_spaces(&lines[header_idx]) == 0;
    (prev_is_divider && (next_is_divider || unindented)) || (next_is_divider && unindented)
}

fn looks_like_shell_continuation(block: &[&str], next: &str) -> bool {
    let trimmed = next.trim();
    if trimmed.is_empty() {
        return false;
    }
    let joined = block.join(" ");
    // If a `for`/`while`/`until` loop or `if` block has not closed yet, keep reading.
    let has_open_loop = (joined.contains("for ") || joined.contains("while "))
        && !joined.trim_end().ends_with("done");
    let has_open_if = joined.contains("if ") && !joined.trim_end().ends_with("fi");
    let prev = block.last().copied().unwrap_or("").trim_end();
    if has_open_loop || has_open_if || prev.ends_with(['\\', '|', '&', ';', '-', '_', '/', '=']) {
        return true;
    }
    // Continuation starting with shell flags, operators, or IDs (not capitalized prose).
    trimmed.starts_with(['-', '|', '&', ';', '/', '.'])
        || trimmed.starts_with("hitl_")
        || trimmed
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// Punctuation that always ends an address (issue #129), as (first, last) of each range.
const PUNCTUATION_RANGES: &[(char, char)] = &[
    ('\u{3001}', '\u{3004}'),
    ('\u{3008}', '\u{3020}'),
    ('\u{30FB}', '\u{30FB}'),
    ('\u{3030}', '\u{3030}'),
    ('\u{303D}', '\u{303F}'),
    ('\u{2014}', '\u{2014}'),
    ('\u{2018}', '\u{201F}'),
    ('\u{2026}', '\u{2026}'),
    ('\u{FF01}', '\u{FF0F}'),
    ('\u{FF1A}', '\u{FF20}'),
    ('\u{FF3B}', '\u{FF40}'),
    ('\u{FF5B}', '\u{FF65}'),
];

/// CJK letters, which end an address only after an ASCII letter or digit in the path.
const CJK_LETTER_RANGES: &[(char, char)] = &[
    ('\u{3005}', '\u{3007}'),
    ('\u{3021}', '\u{3029}'),
    ('\u{3031}', '\u{3035}'),
    ('\u{3038}', '\u{303C}'),
    ('\u{3041}', '\u{3096}'),
    ('\u{309D}', '\u{309F}'),
    ('\u{30A1}', '\u{30FA}'),
    ('\u{30FC}', '\u{30FF}'),
    ('\u{3105}', '\u{312F}'),
    ('\u{3131}', '\u{318E}'),
    ('\u{31A0}', '\u{31BF}'),
    ('\u{3400}', '\u{4DBF}'),
    ('\u{4E00}', '\u{9FFF}'),
    ('\u{AC00}', '\u{D7A3}'),
    ('\u{F900}', '\u{FAFF}'),
    ('\u{FF66}', '\u{FF9F}'),
    ('\u{20000}', '\u{2FA1F}'),
];

/// Full-width letters and digits: they count as CJK letters in a path, and no host has one.
const FULLWIDTH_ALNUM_RANGES: &[(char, char)] = &[
    ('\u{FF10}', '\u{FF19}'),
    ('\u{FF21}', '\u{FF3A}'),
    ('\u{FF41}', '\u{FF5A}'),
];

/// Combining marks and variation selectors: a browser shows them on the character
/// before, so they make a host run hard to read (issue #129).
const COMBINING_AND_SELECTOR_RANGES: &[(char, char)] = &[
    ('\u{0300}', '\u{036F}'),
    ('\u{1AB0}', '\u{1AFF}'),
    ('\u{1DC0}', '\u{1DFF}'),
    ('\u{20D0}', '\u{20FF}'),
    ('\u{FE00}', '\u{FE0F}'),
    ('\u{FE20}', '\u{FE2F}'),
    ('\u{E0100}', '\u{E01EF}'),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::Terminal;
    use crate::transport::InProcessTransport;

    /// What ⌘+Click on the first row finds in a block of `rows` rows.
    fn clicked_block_of(rows: u16) -> Option<LinkTarget> {
        let script = format!(
            "printf '  ! echo a &&\\n'; i=2; while [ $i -lt {rows} ]; do \
             printf '    echo b &&\\n'; i=$((i + 1)); done; \
             printf '    echo end\\n\\nDone.\\n'; read x"
        );
        let options = crate::terminal::SpawnOptions::new("/bin/sh", "/tmp")
            .args(["-c", script.as_str()])
            .size(80, 60);
        let (tx, rx) = std::sync::mpsc::channel();
        let terminal = Terminal::spawn(options, move || {
            let _ = tx.send(());
        })
        .unwrap();
        while !terminal.snapshot().text().contains("Done.") {
            rx.recv_timeout(std::time::Duration::from_secs(30)).unwrap();
        }
        let transport = InProcessTransport::new(terminal);
        let first = crate::cells::position(&transport.snapshot(), 0, 4);
        detect_at(&transport, Path::new("/tmp"), first)
    }

    #[test]
    fn cmd_click_types_a_long_block_whole_or_not_at_all() {
        let Some(LinkTarget::BangCommand(command)) = clicked_block_of(40) else {
            panic!("a block of 40 rows is all in view");
        };
        assert_eq!(command.matches("&&").count(), 39, "{command}");
        assert!(command.ends_with("echo end"), "{command}");
        // Its first row is above the view.
        assert_eq!(clicked_block_of(70), None);
    }

    fn scratch_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rusterm-links-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::canonicalize(&dir).unwrap()
    }

    #[test]
    fn detects_http_and_https_urls_with_balanced_parens_and_trailing_punct() {
        let cwd = Path::new("/tmp");
        let line = "See https://en.wikipedia.org/wiki/Rust_(programming_language).";
        let idx = line.find("wikipedia").unwrap();
        assert_eq!(
            detect_in_line(line, idx, cwd),
            Some(LinkTarget::Url(
                "https://en.wikipedia.org/wiki/Rust_(programming_language)".into()
            ))
        );

        let wrapped = "(check https://example.com/path_(a)_(b)?q=1&x=2), thanks!";
        let idx = wrapped.find("example").unwrap();
        assert_eq!(
            detect_in_line(wrapped, idx, cwd),
            Some(LinkTarget::Url(
                "https://example.com/path_(a)_(b)?q=1&x=2".into()
            ))
        );

        let markdown = "Read [the docs](http://docs.rs/rusterm/0.1.0/) now";
        let idx = markdown.find("docs.rs").unwrap();
        assert_eq!(
            detect_in_line(markdown, idx, cwd),
            Some(LinkTarget::Url("http://docs.rs/rusterm/0.1.0/".into()))
        );

        // Clicking outside the URL returns None.
        assert_eq!(detect_in_line(line, 0, cwd), None);
        assert_eq!(detect_in_line(line, line.len() - 1, cwd), None);
    }

    /// The URL that a click on `needle` in `line` opens, if any.
    fn opened(line: &str, needle: &str) -> Option<String> {
        let char_index = line[..line.find(needle).unwrap()].chars().count();
        match detect_in_line(line, char_index, Path::new("/")) {
            Some(LinkTarget::Url(url)) => Some(url),
            _ => None,
        }
    }

    /// One test for each row of the table in `docs/terminal-input-and-rendering.md`
    /// (issue #129).
    macro_rules! address_row {
        ($name:ident, $line:expr, $needle:expr, $expected:expr) => {
            #[test]
            fn $name() {
                assert_eq!(opened($line, $needle).as_deref(), $expected, "{:?}", $line);
            }
        };
    }

    address_row!(
        row_01_space_then_cjk_full_stop,
        "請看 https://example.com/x。",
        "example",
        Some("https://example.com/x")
    );
    address_row!(
        row_02_no_space_then_cjk_full_stop,
        "請看https://example.com/x。",
        "example",
        Some("https://example.com/x")
    );
    address_row!(
        row_03_cjk_letters_after_ascii_letter,
        "https://example.com/x請看",
        "example",
        Some("https://example.com/x")
    );
    address_row!(
        row_04_cjk_letters_after_complete_host,
        "https://example.com請看",
        "example",
        Some("https://example.com")
    );
    address_row!(
        row_05_full_width_comma_then_cjk,
        "https://example.com/x，請看",
        "example",
        Some("https://example.com/x")
    );
    address_row!(
        row_06_full_width_brackets,
        "（https://example.com/x）",
        "example",
        Some("https://example.com/x")
    );
    address_row!(
        row_07_trailing_star,
        "https://example.com/x*",
        "example",
        Some("https://example.com/x")
    );
    address_row!(
        row_08_lone_trailing_percent,
        "https://example.com/x%",
        "example",
        Some("https://example.com/x")
    );
    address_row!(
        row_09_percent_encoded_stays_whole,
        "https://example.com/%E4%B8%AD",
        "example",
        Some("https://example.com/%E4%B8%AD")
    );
    address_row!(
        row_10_unencoded_cjk_path_stays_whole,
        "https://zh.wikipedia.org/wiki/中文",
        "wikipedia",
        Some("https://zh.wikipedia.org/wiki/中文")
    );
    address_row!(
        row_11_cjk_after_underscore_stays_whole,
        "https://zh.wikipedia.org/wiki/Python_語言",
        "wikipedia",
        Some("https://zh.wikipedia.org/wiki/Python_語言")
    );
    address_row!(
        row_12_cjk_query_value_stays_whole,
        "https://example.com/?q=中文",
        "example",
        Some("https://example.com/?q=中文")
    );
    address_row!(
        row_13_cjk_after_escape_ends,
        "https://example.com/%E4%B8%AD文",
        "example",
        Some("https://example.com/%E4%B8%AD")
    );
    address_row!(
        row_14_full_stop_inside_path_ends,
        "https://example.com/a.b。",
        "example",
        Some("https://example.com/a.b")
    );
    address_row!(
        row_15_full_stop_then_cjk,
        "https://example.com/x。請看",
        "example",
        Some("https://example.com/x")
    );
    address_row!(
        row_16_unspaced_sentence_in_cjk_path_is_whole,
        "https://zh.wikipedia.org/wiki/中文請看",
        "wikipedia",
        Some("https://zh.wikipedia.org/wiki/中文請看")
    );
    address_row!(
        row_17_bracket_after_slash_opens_the_site,
        "https://example.com/「x」",
        "example",
        Some("https://example.com/")
    );
    address_row!(
        row_18_cjk_in_host_without_dot_opens_nothing,
        "https://x中.example/",
        "example",
        None
    );
    address_row!(
        row_19_cjk_before_host_without_dot_opens_nothing,
        "請看https://x中.example/",
        "example",
        None
    );
    address_row!(
        row_23_localhost_with_port_is_complete,
        "https://localhost:3000請看",
        "localhost",
        Some("https://localhost:3000")
    );
    address_row!(
        row_24_longer_host_opens_nothing,
        "https://example.com請看.tw",
        "example",
        None
    );
    address_row!(
        row_25_userinfo_after_cut_opens_nothing,
        "https://example.com請看@evil.example",
        "example",
        None
    );
    address_row!(
        row_26_cut_inside_host_without_dot_opens_nothing,
        "https://good。evil.com",
        "good",
        None
    );
    address_row!(
        row_27_cjk_letter_after_ascii_letter_in_path,
        "https://zh.wikipedia.org/wiki/C語言",
        "wikipedia",
        Some("https://zh.wikipedia.org/wiki/C")
    );
    address_row!(
        row_28_full_stop_right_after_complete_host,
        "https://example.com。",
        "example",
        Some("https://example.com")
    );
    address_row!(
        row_29_percent_before_ascii_stays_whole,
        "https://example.com/x%2",
        "example",
        Some("https://example.com/x%2")
    );
    address_row!(
        row_30_full_width_letter_in_host_opens_nothing,
        "https://ｅxample.com/",
        "xample",
        None
    );
    address_row!(
        row_31_full_width_letter_in_path_belongs,
        "https://example.com/ｘ",
        "example",
        Some("https://example.com/ｘ")
    );
    address_row!(
        row_32_full_stop_in_host_then_host_opens_nothing,
        "https://evil.com。google.com",
        "evil",
        None
    );
    address_row!(
        row_33_full_width_at_in_host_then_host_opens_nothing,
        "https://google.com＠evil.com/x",
        "google",
        None
    );
    address_row!(
        row_34_full_stop_in_host_then_cjk_text,
        "https://example.com。謝謝",
        "example",
        Some("https://example.com")
    );
    address_row!(
        row_35_full_width_comma_in_host_then_cjk_text,
        "https://example.com，請看",
        "example",
        Some("https://example.com")
    );
    address_row!(
        row_36_small_full_stop_in_host_opens_nothing,
        "https://evil﹒com",
        "evil",
        None
    );
    address_row!(
        row_37_one_dot_leader_in_host_opens_nothing,
        "https://evil․com",
        "evil",
        None
    );
    address_row!(
        row_38_small_at_in_host_opens_nothing,
        "https://evil﹫com",
        "evil",
        None
    );
    address_row!(
        row_39_closing_bracket_before_cjk_in_markdown,
        "[文](https://example.com/x)請看",
        "example",
        Some("https://example.com/x")
    );
    address_row!(
        row_40_closing_bracket_before_cjk,
        "(https://example.com/x)請看",
        "example",
        Some("https://example.com/x")
    );
    address_row!(
        row_41_balanced_pair_before_cjk_stays_whole,
        "https://zh.wikipedia.org/wiki/A_(B)中文",
        "wikipedia",
        Some("https://zh.wikipedia.org/wiki/A_(B)中文")
    );
    address_row!(
        row_42_lone_percent_before_cjk,
        "https://example.com/x%請看",
        "example",
        Some("https://example.com/x")
    );
    address_row!(
        row_43_white_corner_bracket,
        "https://example.com/x』",
        "example",
        Some("https://example.com/x")
    );
    address_row!(
        row_44_black_lenticular_bracket,
        "https://example.com/x】",
        "example",
        Some("https://example.com/x")
    );
    address_row!(
        row_45_full_width_semicolon,
        "https://example.com/x；",
        "example",
        Some("https://example.com/x")
    );
    address_row!(
        row_46_full_width_exclamation,
        "https://example.com/x！",
        "example",
        Some("https://example.com/x")
    );
    address_row!(
        row_47_full_width_question_mark,
        "https://example.com/x？",
        "example",
        Some("https://example.com/x")
    );
    address_row!(
        row_48_full_width_colon,
        "https://example.com/x：",
        "example",
        Some("https://example.com/x")
    );
    address_row!(
        row_49_ideographic_full_stop_in_path,
        "https://example.com/x。",
        "example",
        Some("https://example.com/x")
    );

    address_row!(
        row_50_full_stop_then_host_then_full_stop_opens_nothing,
        "https://good.com。evil。com",
        "good",
        None
    );
    address_row!(
        row_51_full_stop_then_full_width_dot_opens_nothing,
        "https://good.com。evil．com/x",
        "good",
        None
    );
    address_row!(
        row_52_two_full_width_dots_then_host_opens_nothing,
        "https://good.com．．evil.com",
        "good",
        None
    );
    address_row!(
        row_53_full_width_at_cut_then_full_stop_opens_nothing,
        "https://good.com＠evil。com",
        "good",
        None
    );
    address_row!(
        row_54_full_width_at_before_cjk_opens_nothing,
        "https://example.com＠請看",
        "example",
        None
    );
    address_row!(
        row_55_full_stops_around_cjk_text_open_the_host,
        "https://example.com。請看。謝謝",
        "example",
        Some("https://example.com")
    );
    address_row!(
        row_56_full_stop_then_cjk_text_with_ascii_letters_opens_the_host,
        "https://example.com。支援API。謝謝",
        "example",
        Some("https://example.com")
    );
    address_row!(
        row_57_full_width_colon_then_cjk_text_opens_the_host,
        "https://example.com：請看",
        "example",
        Some("https://example.com")
    );
    address_row!(
        row_58_percent_before_ascii_in_path_stays_whole,
        "https://example.com/users/%d",
        "example",
        Some("https://example.com/users/%d")
    );
    address_row!(
        row_59_percent_between_ascii_letters_stays_whole,
        "https://example.com/a%b",
        "example",
        Some("https://example.com/a%b")
    );
    address_row!(
        row_60_full_width_letters_after_full_stop_open_nothing,
        "https://good.com。ｅvil。ｃｏｍ",
        "good",
        None
    );
    address_row!(
        row_61_full_width_digits_after_full_stop_open_nothing,
        "https://example.com。１２３",
        "example",
        None
    );
    address_row!(
        row_62_percent_after_full_stop_opens_nothing,
        "https://example.com。%65vil",
        "example",
        None
    );
    address_row!(
        row_63_hyphen_after_full_stop_opens_nothing,
        "https://example.com。-evil",
        "example",
        None
    );
    address_row!(
        row_64_underscore_after_full_stop_opens_nothing,
        "https://example.com。_evil",
        "example",
        None
    );
    address_row!(
        row_65_tilde_after_full_stop_opens_nothing,
        "https://example.com。~evil",
        "example",
        None
    );
    address_row!(
        row_66_soft_hyphen_after_full_stop_opens_nothing,
        "https://example.com。\u{AD}evil",
        "example",
        None
    );
    address_row!(
        row_67_zero_width_space_after_full_stop_opens_nothing,
        "https://example.com。\u{200B}evil",
        "example",
        None
    );
    address_row!(
        row_68_combining_mark_after_full_stop_opens_nothing,
        "https://example.com。\u{301}evil",
        "example",
        None
    );
    address_row!(
        row_69_closing_punctuation_after_full_stop_ends_the_host,
        "https://example.com。」evil.com",
        "example",
        Some("https://example.com")
    );
    address_row!(
        row_70_cjk_text_after_full_stop_accepted_limit,
        "https://example.com。公司",
        "example",
        Some("https://example.com")
    );
    address_row!(
        row_71_ascii_words_after_full_stop_known_limit,
        "https://example.com。API 文件",
        "example",
        None
    );
    address_row!(
        row_72_latin_letter_after_full_stop_known_limit,
        "https://example.com。évil",
        "example",
        None
    );

    #[test]
    fn after_a_host_separator_only_cjk_text_or_punctuation_may_follow() {
        // Each separator, the cut one included, followed by every visible ASCII
        // character and every full-width character from U+FF01 to U+FF5E, then `vil`.
        // Only the punctuation that ends an address, and `<`, `>`, `"` and a
        // backquote, may come next; a separator after a separator is judged by its
        // own next character, so it is never the one that opens.
        let mut next_chars: Vec<char> = (0x21u8..=0x7E).map(char::from).collect();
        next_chars.extend((0xFF01u32..=0xFF5E).filter_map(char::from_u32));
        for &separator in HOST_SEPARATOR_CUTS {
            for &next in &next_chars {
                let line = format!("https://good.com{separator}{next}vil");
                let opens = if separator == '\u{FF20}' || HOST_SEPARATOR_CUTS.contains(&next) {
                    false
                } else if next.is_ascii() {
                    matches!(next, '<' | '>' | '"' | '`')
                } else {
                    !matches!(
                        next as u32,
                        0xFF10..=0xFF19 | 0xFF21..=0xFF3A | 0xFF41..=0xFF5A
                    )
                };
                let expected = opens.then(|| "https://good.com".to_owned());
                assert_eq!(opened(&line, "good"), expected, "{line:?}");
            }
        }
    }

    #[test]
    fn a_click_on_cjk_text_after_a_url_opens_nothing() {
        let line = "https://example.com/x。請看";
        let at = line.chars().position(|c| c == '請').unwrap();
        assert_eq!(detect_in_line(line, at, Path::new("/")), None);
    }

    #[test]
    fn a_line_of_many_addresses_is_read_in_one_pass_up_to_the_click() {
        // Each address was searched again from its start, so the time grew with
        // the square of the count. A click on the last one must take well under a
        // second; the bound is loose on purpose.
        let line = "https://a.example/x ".repeat(30_000);
        let at = line.rfind("https").unwrap() + 3;
        let char_index = line[..at].chars().count();
        let started = std::time::Instant::now();
        let target = detect_in_line(&line, char_index, Path::new("/"));
        assert_eq!(target, url("https://a.example/x"));
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn many_closing_brackets_after_an_address_are_trimmed_in_one_pass() {
        // Each one counted the whole address again. It runs for each cell that
        // the pointer passes with the key held.
        for brackets in [")", "]"] {
            let line = format!("https://a.example/{}", brackets.repeat(40_000));
            let started = std::time::Instant::now();
            assert_eq!(
                detect_in_line(&line, 3, Path::new("/")),
                url("https://a.example/")
            );
            assert!(started.elapsed() < std::time::Duration::from_secs(2));
        }
        let kept = "https://a.example/(a)[b]";
        for tail in ["", ")", "])", ").)]"] {
            let line = format!("{kept}{tail}");
            assert_eq!(detect_in_line(&line, 3, Path::new("/")), url(kept));
        }
    }

    #[test]
    fn a_line_of_many_closing_brackets_before_cjk_text_is_read_in_one_pass() {
        // Each closing bracket counted the whole address again, so the time grew
        // with the square of its length. A click on the last character must take
        // well under a second; the bound is loose on purpose.
        let line = format!("https://a.example/{}", "(a)中".repeat(80_000));
        let char_index = line.chars().count() - 1;
        let started = std::time::Instant::now();
        let target = detect_in_line(&line, char_index, Path::new("/"));
        assert_eq!(target, url(&line));
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn the_ranges_of_the_rule_hold_their_first_and_last_character() {
        for (first, last) in PUNCTUATION_RANGES.iter().copied() {
            assert!(is_wide_punctuation(first), "{first:?}");
            assert!(is_wide_punctuation(last), "{last:?}");
        }
        for (first, last) in CJK_LETTER_RANGES.iter().copied() {
            assert!(is_cjk_letter(first), "{first:?}");
            assert!(is_cjk_letter(last), "{last:?}");
        }
        for (first, last) in FULLWIDTH_ALNUM_RANGES.iter().copied() {
            assert!(is_fullwidth_alnum(first), "{first:?}");
            assert!(is_fullwidth_alnum(last), "{last:?}");
        }
    }

    #[test]
    fn kana_middle_dot_is_punctuation_and_long_vowel_mark_is_a_letter() {
        assert!(is_wide_punctuation('・'));
        assert!(!is_cjk_letter('・'));
        assert!(is_cjk_letter('ー'));
        assert!(!is_wide_punctuation('ー'));
        for letter in ['々', '〆', '〇'] {
            assert!(is_cjk_letter(letter), "{letter}");
        }
    }

    #[test]
    fn detects_relative_absolute_and_line_col_file_paths() {
        let dir = scratch_dir("files");
        let nested = dir.join("src");
        std::fs::create_dir_all(&nested).unwrap();
        let file = nested.join("main.rs");
        std::fs::write(&file, "fn main() {}\n").unwrap();
        let canon = std::fs::canonicalize(&file).unwrap();

        // Relative path with :line:col (compiler output).
        let line = "  --> src/main.rs:42:7: error";
        let idx = line.find("main.rs").unwrap();
        assert_eq!(
            detect_in_line(line, idx, &dir),
            Some(LinkTarget::File {
                path: canon.clone(),
                line: Some(42),
                column: Some(7),
            })
        );

        // ./ relative path with :line.
        let dot_line = "open ./src/main.rs:12.";
        let idx = dot_line.find("./src").unwrap();
        assert_eq!(
            detect_in_line(dot_line, idx, &dir),
            Some(LinkTarget::File {
                path: canon.clone(),
                line: Some(12),
                column: None,
            })
        );

        // Absolute path.
        let abs_line = format!("path is {}", canon.display());
        let idx = abs_line.find('/').unwrap();
        assert_eq!(
            detect_in_line(&abs_line, idx + 2, &dir),
            Some(LinkTarget::File {
                path: canon.clone(),
                line: None,
                column: None,
            })
        );

        // ../ relative path from nested dir.
        let parent_line = "see ../src/main.rs";
        let idx = parent_line.find("..").unwrap();
        assert_eq!(
            detect_in_line(parent_line, idx, &nested),
            Some(LinkTarget::File {
                path: canon.clone(),
                line: None,
                column: None,
            })
        );

        // Non-existent file returns None.
        let missing = "see src/does_not_exist.rs:10";
        assert_eq!(
            detect_in_line(missing, missing.find("src").unwrap(), &dir),
            None
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_home_relative_file_path() {
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
            return;
        };
        let marker = format!(".rusterm-link-test-{}", std::process::id());
        let file = home.join(&marker);
        // Skip cleanly if sandbox blocks writes to $HOME.
        if std::fs::write(&file, "ok").is_err() {
            return;
        }
        let canon = std::fs::canonicalize(&file).unwrap();
        let line = format!("config: ~/{marker}:3");
        let idx = line.find('~').unwrap();
        let found = detect_in_line(&line, idx + 2, Path::new("/tmp"));
        let _ = std::fs::remove_file(&file);
        assert_eq!(
            found,
            Some(LinkTarget::File {
                path: canon,
                line: Some(3),
                column: None,
            })
        );
    }

    #[test]
    fn detects_wrapped_url_and_file_path_in_real_pty() {
        use std::sync::mpsc;
        use std::time::{Duration, Instant};

        use crate::terminal::SpawnOptions;

        let dir = scratch_dir("pty-wrap");
        let deep = dir.join("very_long_directory_name/nested_module");
        std::fs::create_dir_all(&deep).unwrap();
        let file = deep.join("implementation_file.rs");
        std::fs::write(&file, "pub fn ok() {}\n").unwrap();
        let canon = std::fs::canonicalize(&file).unwrap();

        let url = "https://example.com/docs/very/long/path/that/wraps/across/rows_(v2)";
        let rel = "very_long_directory_name/nested_module/implementation_file.rs:14:2";
        let script = format!("printf '{url}\\n{rel}\\nDONE\\n'");
        let mut opts = SpawnOptions::new("/bin/sh", &dir)
            .args(["-c", &script])
            .env("PATH", "/usr/bin:/bin")
            .size(24, 12);
        opts.inherit_env = false;

        let (tx, rx) = mpsc::channel();
        let terminal = Terminal::spawn(opts, move || {
            let _ = tx.send(());
        })
        .unwrap();

        let deadline = Instant::now() + Duration::from_secs(30);
        let snap = loop {
            let snap = terminal.snapshot();
            if snap.exit.is_some() && snap.text().contains("DONE") {
                break snap;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(rx.recv_timeout(left).is_ok(), "timed out:\n{}", snap.text());
        };

        // URL starts at row 0 and wraps onto row 1 and row 2 (24 columns wide).
        let row0 = Position {
            line: snap.history,
            column: 5,
        };
        let row2 = Position {
            line: snap.history + 2,
            column: 4,
        };
        let transport = InProcessTransport::new(terminal);
        assert_eq!(
            detect_at(&transport, &dir, row0),
            Some(LinkTarget::Url(url.to_owned()))
        );
        assert_eq!(
            detect_at(&transport, &dir, row2),
            Some(LinkTarget::Url(url.to_owned()))
        );

        // Wrapped file path starts on row 3 (since url is 68 chars -> 3 rows of 24).
        let path_row_start = Position {
            line: snap.history + 3,
            column: 3,
        };
        let path_row_wrapped = Position {
            line: snap.history + 5,
            column: 5,
        };
        let expected_file = Some(LinkTarget::File {
            path: canon,
            line: Some(14),
            column: Some(2),
        });
        assert_eq!(detect_at(&transport, &dir, path_row_start), expected_file);
        assert_eq!(detect_at(&transport, &dir, path_row_wrapped), expected_file);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_bang_command_block_across_indented_and_wrapped_rows() {
        let lines: Vec<String> = vec![
            "  Run after step-up auth:".into(),
            "".into(),
            "  ! for g in hitl_59fe9c17-1234-4abc-9def-0123456789ab hitl_0cfc211c-5678-4def-8abc-"
                .into(),
            "    fedcba987654 hitl_11112222-3333-4444-8555-666677778888; do rqp gate decide $g"
                .into(),
            "    --action approve; done".into(),
            "".into(),
            "  After approving, press Enter to continue.".into(),
        ];
        let expected = Some(
            "for g in hitl_59fe9c17-1234-4abc-9def-0123456789ab \
             hitl_0cfc211c-5678-4def-8abc-fedcba987654 \
             hitl_11112222-3333-4444-8555-666677778888; \
             do rqp gate decide $g --action approve; done"
                .to_owned(),
        );
        // Clicking any row of the block extracts the full unwrapped command.
        assert_eq!(detect_bang_block_in_lines(&lines, 2), expected);
        assert_eq!(detect_bang_block_in_lines(&lines, 3), expected);
        assert_eq!(detect_bang_block_in_lines(&lines, 4), expected);
        // Clicking prose before or after does not match.
        assert_eq!(detect_bang_block_in_lines(&lines, 0), None);
        assert_eq!(detect_bang_block_in_lines(&lines, 6), None);
    }

    #[test]
    fn detects_bang_command_block_in_real_pty() {
        use std::sync::mpsc;
        use std::time::{Duration, Instant};

        use crate::terminal::SpawnOptions;

        let script = "printf '  ! for g in hitl_59fe9c17-1234-4abc-9def-0123456789ab; do\\n    rqp gate decide $g --action approve; done\\n\\nDone.\\n'";
        let mut opts = SpawnOptions::new("/bin/sh", "/tmp")
            .args(["-c", script])
            .env("PATH", "/usr/bin:/bin")
            .size(40, 12);
        opts.inherit_env = false;

        let (tx, rx) = mpsc::channel();
        let terminal = Terminal::spawn(opts, move || {
            let _ = tx.send(());
        })
        .unwrap();

        let deadline = Instant::now() + Duration::from_secs(30);
        let snap = loop {
            let snap = terminal.snapshot();
            if snap.exit.is_some() && snap.text().contains("Done.") {
                break snap;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(rx.recv_timeout(left).is_ok(), "timed out:\n{}", snap.text());
        };

        // Row 0 wraps onto row 1 (40 cols), row 2 is the indented continuation.
        let expected = Some(LinkTarget::BangCommand(
            "for g in hitl_59fe9c17-1234-4abc-9def-0123456789ab; do \
             rqp gate decide $g --action approve; done"
                .into(),
        ));
        let row0 = Position {
            line: snap.history,
            column: 5,
        };
        let row2 = Position {
            line: snap.history + 2,
            column: 6,
        };
        let transport = InProcessTransport::new(terminal);
        assert_eq!(detect_at(&transport, Path::new("/tmp"), row0), expected);
        assert_eq!(detect_at(&transport, Path::new("/tmp"), row2), expected);
    }

    /// The bytes of an OSC 8 link to `uri` around `text`.
    fn osc(uri: &str, text: &str) -> String {
        format!("\x1b]8;;{uri}\x1b\\{text}\x1b]8;;\x1b\\")
    }

    /// An in-process tab that has written `bytes`, with the cursor below them.
    fn still(columns: u16, rows: u16, bytes: &str) -> InProcessTransport {
        let dir = scratch_dir(&format!("still-{}", bytes.len()));
        let file = dir.join("screen");
        std::fs::write(&file, format!("{bytes}\r\n\r\nEND")).unwrap();
        let script = format!("cat '{}'; read x", file.display());
        let options = crate::terminal::SpawnOptions::new("/bin/sh", "/tmp")
            .args(["-c", script.as_str()])
            .size(columns, rows);
        let (tx, rx) = std::sync::mpsc::channel();
        let terminal = Terminal::spawn(options, move || {
            let _ = tx.send(());
        })
        .unwrap();
        while !terminal.snapshot().text().contains("END") {
            rx.recv_timeout(std::time::Duration::from_secs(30)).unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
        InProcessTransport::new(terminal)
    }

    fn click(transport: &dyn SessionTransport, row: u16, column: u16) -> Option<LinkTarget> {
        let position = crate::cells::position(&transport.snapshot(), row, column);
        detect_at(transport, Path::new("/"), position)
    }

    /// The cells that are underlined for the pointer at a cell, and what a
    /// click there opens.
    fn held(shown: &Snapshot, cwd: &Path, row: u16, column: u16) -> Option<Vec<LinkCells>> {
        match link_at(shown, cwd, row, column)? {
            Link::Url { cells, .. } => Some(cells),
            // It opens only from the window, which shows its destination.
            Link::Told { .. } => None,
            Link::Files(files) => {
                let found = files.into_iter().find(|file| file.path.exists())?;
                Some(found.cells)
            }
        }
    }

    /// For each cell of the view: it is underlined exactly when a click opens
    /// an address or a file, the pointer is on the underline, and each of the
    /// underlined cells opens the same. Returns the underlined texts.
    fn underlines(columns: u16, rows: u16, cwd: &Path, bytes: &str) -> Vec<String> {
        let tab = still(columns, rows, bytes);
        let shown = tab.snapshot();
        let mut found: Vec<Vec<LinkCells>> = Vec::new();
        for row in 0..rows {
            for column in 0..columns {
                let at = |row, column| {
                    let position = crate::cells::position(&shown, row, column);
                    detect_shown_at(&tab, &shown, cwd, position)
                        .filter(|target| !matches!(target, LinkTarget::BangCommand(_)))
                };
                let (cells, opens) = (held(&shown, cwd, row, column), at(row, column));
                assert_eq!(cells.is_some(), opens.is_some(), "{bytes:?} {row} {column}");
                let Some(cells) = cells else { continue };
                let on = |c: &LinkCells| c.row == row && (c.start..=c.end).contains(&column);
                assert!(cells.iter().any(on), "{bytes:?} {row} {column}: {cells:?}");
                if found.contains(&cells) {
                    continue;
                }
                for c in &cells {
                    for column in c.start..=c.end {
                        assert_eq!(at(c.row, column), opens, "{bytes:?} {c:?} {column}");
                    }
                }
                found.push(cells);
            }
        }
        let text = |cells: &Vec<LinkCells>| {
            let rows = cells.iter().map(|c| {
                shown.row(c.row)[usize::from(c.start)..=usize::from(c.end)]
                    .iter()
                    .filter(|cell| cell.character != '\0')
                    .map(|cell| cell.character)
                    .collect::<String>()
            });
            rows.collect::<Vec<_>>().join("|")
        };
        found.iter().map(text).collect()
    }

    #[test]
    fn an_address_is_underlined_where_a_click_opens_it() {
        let root = Path::new("/");
        let a = "https://a.example/";
        for (bytes, wanted) in [
            ("nothing here", vec![]),
            (
                "see https://a.example/x, and more",
                vec!["https://a.example/x"],
            ),
            (
                "https://a.example/x https://b.example/y",
                vec!["https://a.example/x", "https://b.example/y"],
            ),
            (
                "[text](https://a.example/x)請看",
                vec!["https://a.example/x"],
            ),
            (
                "中文 https://a.example/wiki/中文 後",
                vec!["https://a.example/wiki/中文"],
            ),
            // On three rows of 40.
            (
                "a https://a.example/01234567890123456789012345678901234567890123456789012345678901234567 b",
                vec![
                    "https://a.example/01234567890123456789|\
                     0123456789012345678901234567890123456789|01234567",
                ],
            ),
            // The wide character does not fit in the last column.
            (
                "https://a.example/12345678901234567890/中文",
                vec!["https://a.example/12345678901234567890/|中文"],
            ),
            // The program broke it.
            (
                "  https://a.example/0123456789012345678\r\n  /and/more?x=1",
                vec![],
            ),
            ("! open https://a.example/x", vec!["https://a.example/x"]),
            ("https://good。evil.com", vec![]),
        ] {
            assert_eq!(underlines(40, 8, root, bytes), wanted, "{bytes:?}");
        }
        for (bytes, wanted) in [
            (osc(a, a), vec![a]),
            (osc(a, "the page"), vec![]),
            (osc("https://evil.example/", a), vec![]),
            (osc("file:///etc/hosts", "file:///etc/hosts"), vec![]),
        ] {
            assert_eq!(underlines(40, 8, root, &bytes), wanted, "{bytes:?}");
        }
        let long = "https://a.example/0123456789012345678901234567890123456789";
        assert_eq!(
            underlines(40, 8, root, &osc(long, long)),
            ["https://a.example/0123456789012345678901|234567890123456789"]
        );
    }

    /// The shown string is what the program that opens is given, for every
    /// destination that is accepted.
    #[test]
    fn an_accepted_destination_is_shown_as_it_is_opened() {
        let long = format!("https://a.example/{}", "x".repeat(2000));
        for (uri, wanted) in [
            ("https://a.example", "https://a.example"),
            (
                "http://a.example:8080/x?y=1&z=%2F#w",
                "http://a.example:8080/x?y=1&z=%2F#w",
            ),
            ("https://127.0.0.1:3000/", "https://127.0.0.1:3000/"),
            ("http://[::1]:3000/", "http://[::1]:3000/"),
            ("http://localhost", "http://localhost"),
            ("https://a_b.a-b.example?q", "https://a_b.a-b.example?q"),
            ("https://xn--fsq.example/", "https://xn--fsq.example/"),
            (long.as_str(), long.as_str()),
            // An at sign after the host names no user.
            ("https://a.example/@me?m=a@b", "https://a.example/@me?m=a@b"),
            (
                "https://a.example/中?中#中",
                "https://a.example/%E4%B8%AD?%E4%B8%AD#%E4%B8%AD",
            ),
            (
                "https://a.example/\u{202e}gpj",
                "https://a.example/%E2%80%AEgpj",
            ),
            (
                "https://a.example/a\u{200b}b",
                "https://a.example/a%E2%80%8Bb",
            ),
            ("https://a.example/a\u{a0}b", "https://a.example/a%C2%A0b"),
            (
                "https://a.example/<\">^`{|}",
                "https://a.example/%3C%22%3E%5E%60%7B%7C%7D",
            ),
        ] {
            let to = destination(uri).unwrap_or_else(|| panic!("{uri:?} is refused"));
            assert_eq!(to.shown(), wanted);
            assert!(to.shown().bytes().all(|b| b.is_ascii_graphic()), "{uri:?}");
            assert_eq!(to.target(), LinkTarget::Url(to.shown().to_owned()));
        }
        for (uri, wanted) in [
            ("file:///etc/hosts", "/etc/hosts"),
            ("file://localhost/etc/hosts", "/etc/hosts"),
            ("file:///a%20b/%E4%B8%AD.md", "/a b/中.md"),
            ("file:///a/中.md", "/a/中.md"),
            ("file:///a/100%25%3F%23.md", "/a/100%?#.md"),
            ("file:///network.txt", "/network.txt"),
            ("file:///srv/net/x", "/srv/net/x"),
            ("file:///srv/home/x", "/srv/home/x"),
            ("file:///Volumes/USB/x", "/Volumes/USB/x"),
        ] {
            let to = destination(uri).unwrap_or_else(|| panic!("{uri:?} is refused"));
            assert_eq!(to.shown(), wanted);
            let path = PathBuf::from(to.shown());
            let (line, column) = (None, None);
            assert_eq!(to.target(), LinkTarget::File { path, line, column });
        }
    }

    #[test]
    fn a_destination_that_could_deceive_is_refused() {
        for (why, uris) in [
            ("over a limit", vec![""]),
            (
                "another scheme",
                vec![
                    "ftp://a.example/",
                    "javascript:alert(1)",
                    "ssh://a.example",
                    "mailto:a@b.example",
                    "x-man-page://ls",
                    "HTTPS://a.example",
                    "//a.example",
                    "a.example",
                    "/etc/hosts",
                    "https:a.example",
                    "https:/a.example",
                ],
            ),
            (
                "no host",
                vec![
                    "https://",
                    "https:///a.example",
                    "https://?a.example",
                    "https://:80/",
                ],
            ),
            (
                "a user name",
                vec![
                    "https://good.example@evil.example",
                    "https://a:b@evil.example/",
                    "https://@evil.example/",
                ],
            ),
            (
                "a host that is not plain ASCII",
                vec![
                    "https://ex\u{430}mple.org/",
                    "https://中.example/",
                    "https://a\u{200b}.example/",
                    "https://\u{202e}elpmaxe.a/",
                    "https://\u{5d0}.example/",
                    "https://good.example\u{3002}evil.example/",
                    "https://good.example\u{2215}evil.example/",
                    "https://good.example%2eevil.example/",
                    "https://good.example%00.evil.example/",
                ],
            ),
            (
                "a backslash, a blank or a control character",
                vec![
                    "https://good.example\\.evil.example/",
                    "https://a.example/a\\b",
                    "https://a.example/a b",
                    "https://a.example/a\nb",
                    "https://a.example/a\u{7f}",
                    "https://a.example/a\tb",
                    "file:///a b",
                    "file:///a\\b",
                    "file:///a\nb",
                ],
            ),
            (
                "another host",
                vec![
                    "file://a.example/etc/hosts",
                    "file://127.0.0.1/etc/hosts",
                    "file://localhost.a/x",
                ],
            ),
            (
                "no absolute path",
                vec![
                    "file://",
                    "file://localhost",
                    "file:etc/hosts",
                    "file:/etc/hosts",
                ],
            ),
            (
                "a part that is no path",
                vec!["file:///a?b", "file:///a#L4"],
            ),
            ("not UTF-8", vec!["file:///a%FF", "file:///a%E4%B8"]),
            (
                "no escape",
                vec!["file:///a%", "file:///a%2", "file:///a%zz", "file:///a%+1"],
            ),
            (
                "a character that is not seen",
                vec![
                    "file:///a%00",
                    "file:///a%0Ab",
                    "file:///a%1Bb",
                    "file:///a%E2%80%AEb",
                    "file:///a%E2%80%8Bb",
                    "file:///a%C2%A0b",
                    "file:///a%20",
                    "file:///a\u{202e}b",
                    "file:///a%C2%85b",
                ],
            ),
            (
                "a path that is written from right to left",
                vec![
                    "file:///a/%D7%90.md",
                    "file:///a/%D8%A7%D8%A8/b.md",
                    "file:///a/%F0%90%B4%80",
                    "file:///a/\u{fe8d}",
                ],
            ),
            (
                "a path that can ask a server",
                vec![
                    "file:///net/a.example/x",
                    "file:///Network/x",
                    "file:////net/a.example",
                    "file:///./net/a",
                    "file:///NET/a",
                    "file:///%6Eet/a",
                    "file:///net",
                    "file:///etc/../net/a",
                    "file:///System/Volumes/Data/net/a",
                    "file:///system/VOLUMES/data/Net/a",
                    "file:///home/a.example/x",
                    "file:///HOME",
                    "file:///Volumes/Macintosh%20HD/net/a",
                    "file:///volumes/Macintosh%20HD/System/Volumes/Data/home/a",
                    // Letters that a disk without case takes for K and S.
                    "file:///Networ%E2%84%AA/x",
                    "file:///%C5%BFystem/Volumes/Data/net/a",
                ],
            ),
        ] {
            for uri in uris {
                assert_eq!(destination(uri), None, "{why}: {uri:?}");
            }
        }
    }

    /// `open` takes an address for a file when there is one with that name in its
    /// folder.
    #[test]
    fn the_program_that_opens_runs_in_a_folder_without_such_files() {
        let dir = scratch_dir("open-folder");
        let (program, record) = (dir.join("open"), dir.join("folder"));
        let script = format!("#!/bin/sh\npwd > '{}'\n", record.display());
        std::fs::write(&program, script).unwrap();
        let may_run = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(&program, may_run).unwrap();
        let target = LinkTarget::Url("https://a.example/".to_owned());
        open_with(&program, &target, || {});
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let folder = loop {
            let folder = std::fs::read_to_string(&record).unwrap_or_default();
            if folder.ends_with('\n') {
                break folder;
            }
            assert!(std::time::Instant::now() < deadline, "nothing was run");
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert_eq!(folder, "/\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Text right against a link of the program: the link opens nothing. A
    /// click on the text opens the address that is read there as a whole, and
    /// that is what is underlined, over the link too.
    #[test]
    fn text_right_against_a_link_is_underlined_with_all_that_it_opens() {
        let link = osc("https://a.example", "https://a.example");
        let tab = still(40, 6, &format!("{link}.evil"));
        let shown = tab.snapshot();
        let root = Path::new("/");
        assert_eq!(click(&tab, 0, 3), None);
        assert_eq!(held(&shown, root, 0, 3), None);
        assert_eq!(click(&tab, 0, 19), url("https://a.example.evil"));
        let whole = LinkCells {
            row: 0,
            start: 0,
            end: 21,
        };
        assert_eq!(held(&shown, root, 0, 19), Some(vec![whole]));
    }

    #[test]
    fn a_path_is_underlined_where_a_click_opens_it() {
        let dir = scratch_dir("underlined-files");
        std::fs::write(dir.join("main.rs"), "").unwrap();
        std::fs::write(dir.join("中文.md"), "").unwrap();
        let whole = format!("file://{}/main.rs", dir.display());
        for (bytes, wanted) in [
            ("at ./main.rs:42:7: error", vec!["./main.rs:42:7"]),
            ("(main.rs:3) 'gone.rs'", vec!["main.rs:3"]),
            ("FILE=main.rs, gone=./gone.rs", vec!["main.rs"]),
            ("開 中文.md 看", vec!["中文.md"]),
            ("中文.md:9", vec!["中文.md:9"]),
            (whole.as_str(), vec![whole.as_str()]),
        ] {
            assert_eq!(underlines(200, 6, &dir, bytes), wanted, "{bytes:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_link_on_the_drawn_frame_is_found_without_the_disk() {
        let shown = still(60, 6, "see ./no/such/file.rs:4").snapshot();
        let Some(Link::Files(files)) = link_at(&shown, Path::new("/none"), 0, 8) else {
            panic!("a path that may be a file");
        };
        let named = files.iter().map(|file| (file.path.as_path(), file.line));
        let wanted = [
            (Path::new("/none/./no/such/file.rs"), Some(4)),
            (Path::new("/none/./no/such/file.rs:4"), None),
        ];
        assert_eq!(named.collect::<Vec<_>>(), wanted);
    }

    /// The command and whether it can run, from the screen of `bytes`.
    fn drawn_block(bytes: &str) -> (String, bool) {
        let snap = still(40, 8, bytes).snapshot();
        let blocks = visible_bang_blocks(&snap);
        assert_eq!(blocks.len(), 1, "{}", snap.text());
        (blocks[0].command.clone(), blocks[0].runnable)
    }

    #[test]
    fn half_of_a_wide_character_leaves_no_command_to_send() {
        for (what, bytes, seen) in [
            (
                "a character under a wide one",
                "  ! echo 中;echo hid\x1b[11G\x1b[P",
                "echo 中 echo hid",
            ),
            (
                "a second half alone",
                "  ! echo a中#;echo hid\x1b[11G\x1b[P",
                "echo a #;echo hid",
            ),
        ] {
            let (command, runnable) = drawn_block(bytes);
            assert!(!runnable, "{what}: {command:?}");
            assert_eq!(command, seen, "{what}");
            assert_eq!(click(&still(40, 8, bytes), 0, 6), None, "{what}");
        }
    }

    #[test]
    fn half_of_a_wide_character_leaves_no_address_to_open() {
        let uri = "https://good.example.evil.example/";
        let text = "https://good.example中.evil.example/";
        for bytes in [
            format!("{}\x1b[21G\x1b[P", osc(uri, text)),
            format!("{text}\x1b[21G\x1b[P"),
        ] {
            let tab = still(60, 6, &bytes);
            for column in [2, 25] {
                assert_eq!(click(&tab, 0, column), None, "{bytes:?} {column}");
            }
        }
    }

    #[test]
    fn a_tab_of_rustermd_sends_and_opens_nothing_from_half_a_wide_character() {
        let tab = DaemonTab::start(
            "half",
            60,
            8,
            "stty -echo; printf '  ! echo a中#;echo hid\x1b[11G\x1b[P\r\n\r\n'; \
             printf 'https://good.example中.evil.example/\x1b[21G\x1b[P\r\n\r\nREADY'; \
             read x",
        );
        tab.wait("READY");
        let blocks = visible_bang_blocks(&tab.transport.snapshot());
        assert_eq!(blocks[0].command, "echo a #;echo hid");
        assert!(!blocks[0].runnable);
        assert_eq!(tab.at(0, 6), None);
        assert_eq!(tab.at(2, 3), None);
    }

    #[test]
    fn a_tab_of_rustermd_opens_no_address_whose_host_goes_on_below_the_view() {
        let tab = DaemonTab::start(
            "host",
            40,
            6,
            "printf '1\\n2\\n3\\n4\\n5\\n%20shttps://good.example.evil.example/\\n\\n\\n\\n\\n\\nREADY' ''; \
             exec sleep 30",
        );
        tab.wait("READY");
        tab.transport.scroll(i32::MAX);
        let view = tab.transport.snapshot();
        assert!(
            view.row_text(5).ends_with("https://good.example"),
            "{}",
            view.text()
        );
        assert_eq!(tab.at(5, 25), None);
    }

    #[test]
    fn a_click_on_a_screen_that_has_scrolled_since_sends_nothing() {
        // Rows above the screen, so that it has a history to move in.
        let screen = format!(
            "{}\x1b[2J\x1b[H  ! echo AAAA\r\n\r\n  ! echo BBBB",
            "q\r\n".repeat(12)
        );
        let tab = still(40, 8, &screen);
        let now = tab.snapshot();
        let at = |shown: &Snapshot| {
            let position = crate::cells::position(shown, 2, 6);
            detect_shown_at(&tab, shown, Path::new("/"), position)
        };
        assert_eq!(at(&now), Some(LinkTarget::BangCommand("echo BBBB".into())));
        let mut before = (*now).clone();
        before.history = now.history - 2;
        assert_eq!(at(&before), None);
    }

    #[test]
    fn a_command_comes_from_the_screen_drawn_and_never_from_a_newer_one() {
        let drawn = still(40, 8, "  ! echo shown").snapshot();
        let newer = still(40, 8, "  ! echo other.");
        let position = crate::cells::position(&drawn, 0, 6);
        assert_eq!(
            detect_shown_at(&newer, &drawn, Path::new("/"), position),
            None
        );
    }

    #[test]
    fn a_link_with_a_character_that_does_not_show_is_not_opened() {
        for c in ['\u{2800}', '\u{fffc}', '\u{16910}'] {
            let address = format!("https://a.example/{c}x");
            let tab = still(40, 6, &osc(&address, &address));
            assert_eq!(click(&tab, 0, 3), None, "{c:?} link");
            let tab = still(40, 6, &address);
            assert_eq!(click(&tab, 0, 3), None, "{c:?} text");
        }
    }

    #[test]
    fn an_address_with_a_part_that_cannot_be_read_is_not_opened() {
        let tab = still(
            60,
            6,
            "https://good.example\x1b[38;2;30;35;40m\x1b[48;2;30;35;40m.evil.example\x1b[0m",
        );
        assert_eq!(click(&tab, 0, 3), None);
    }

    #[test]
    fn a_narrowed_window_still_opens_a_link_with_a_wide_character() {
        let address = "https://a.example/中";
        let tab = still(40, 8, &osc(address, address));
        assert_eq!(click(&tab, 0, 3), url(address));
        tab.resize(19, 8, 8, 16).unwrap();
        // The reflow moved the first row of the link out of the view.
        tab.scroll(1);
        let narrow = tab.snapshot();
        assert!(narrow.row_wrapped(0), "{}", narrow.text());
        assert_eq!(narrow.row_text(1), "中");
        assert_eq!(click(&tab, 0, 3), url(address));
    }

    #[test]
    fn a_tab_in_the_window_opens_no_address_that_starts_above_the_view() {
        let address = format!("https://example.com/{}", "a".repeat(50));
        let tab = still(20, 4, &address);
        tab.scroll(1);
        let top = tab.snapshot();
        assert!(!top.row_text(0).starts_with("https"), "{}", top.text());
        assert_eq!(click(&tab, 0, 3), None);
    }

    /// 40 characters that start an address: what follows them on the wrapped
    /// line starts the second row.
    fn first_row_of_another_address() -> String {
        format!("https://evil.example/?{}", "a".repeat(18))
    }

    #[test]
    fn the_end_of_another_address_is_not_opened_as_one_of_its_own() {
        let good = "https://good.example/";
        for (what, rest) in [("text", good.to_owned()), ("link", osc(good, good))] {
            let screen = format!("{}{rest}\r\n\r\n\r\n", first_row_of_another_address());
            let tab = still(40, 6, &screen);
            let top = tab.snapshot();
            assert_eq!(top.row_text(0), good, "{}", top.text());
            assert_eq!(click(&tab, 0, 3), None, "{what}");
        }
    }

    #[test]
    fn an_address_whose_host_goes_on_below_the_view_is_not_opened() {
        let corner = format!(
            "1\r\n2\r\n3\r\n4\r\n5\r\n{}https://good.example",
            " ".repeat(20)
        );
        for rest in [
            ".evil.example/",
            ":8443/",
            "@evil.example/",
            "/path",
            " text",
        ] {
            let tab = still(40, 6, &format!("{corner}{rest}{}", "\r\n".repeat(6)));
            tab.scroll(i32::MAX);
            let view = tab.snapshot();
            assert!(
                view.row_text(5).ends_with("https://good.example"),
                "{}",
                view.text()
            );
            assert_eq!(click(&tab, 5, 25), None, "{rest:?}");
        }
    }

    #[test]
    fn an_address_whose_path_goes_on_below_the_view_opens_whole() {
        let address = format!("https://a.example/{}", "b".repeat(60));
        let screen = format!("1\r\n2\r\n3\r\n4\r\n5\r\n{address}{}", "\r\n".repeat(6));
        let tab = still(40, 6, &screen);
        tab.scroll(i32::MAX);
        assert_eq!(click(&tab, 5, 3), url(&address));
    }

    #[test]
    fn a_file_path_with_a_part_outside_the_view_is_not_opened() {
        let dir = scratch_dir("outside");
        let file = dir.join(format!("{}.txt", "n".repeat(60)));
        std::fs::write(&file, "x").unwrap();
        let path = file.display().to_string();
        // Its first rows are above the view.
        let tab = still(20, 4, &path);
        tab.scroll(1);
        assert_eq!(click(&tab, 0, 3), None, "the start is above");
        // Its last rows are below the view.
        let screen = format!("1\r\n2\r\n3\r\n{path}{}", "\r\n".repeat(20));
        let tab = still(20, 4, &screen);
        tab.scroll(i32::MAX);
        assert_eq!(click(&tab, 3, 3), None, "the end is below");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_address_that_an_indented_row_below_the_view_goes_on_is_not_opened() {
        let first = "https://a.example/1234567890123456";
        for (what, shown) in [("text", first.to_owned()), ("link", osc(first, first))] {
            let screen = format!(
                "1\r\n2\r\n3\r\n4\r\n5\r\n     {shown}\r\n  78/90{}",
                "\r\n".repeat(6)
            );
            let tab = still(40, 6, &screen);
            tab.scroll(i32::MAX);
            let view = tab.snapshot();
            assert!(view.row_text(5).ends_with(first), "{}", view.text());
            assert_eq!(click(&tab, 5, 8), None, "{what}");
        }
    }

    #[test]
    fn a_file_that_runs_is_shown_in_finder() {
        let dir = std::env::temp_dir().join(format!("hg-reveal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (program, record, file) = (dir.join("open"), dir.join("args"), dir.join("x.command"));
        std::fs::write(
            &program,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n",
                record.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(
            &program,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        std::fs::write(&file, "echo\n").unwrap();
        let target = LinkTarget::File {
            path: file.clone(),
            line: None,
            column: None,
        };
        open_with(&program, &target, || {});
        let last = format!("{}\n", file.display());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let got = std::fs::read_to_string(&record).unwrap_or_default();
            if got.ends_with(&last) {
                assert_eq!(got, format!("-R\n{last}"));
                break;
            }
            assert!(std::time::Instant::now() < deadline, "nothing was run");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_ordinary_file_is_opened_and_not_only_shown() {
        let dir = scratch_dir("opened");
        let (program, record, file) = (dir.join("open"), dir.join("args"), dir.join("n.txt"));
        std::fs::write(
            &program,
            format!("#!/bin/sh\necho \"$@\" > '{}'\n", record.display()),
        )
        .unwrap();
        std::fs::set_permissions(
            &program,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        std::fs::write(&file, "text\n").unwrap();
        let target = LinkTarget::File {
            path: file.clone(),
            line: None,
            column: None,
        };
        open_with(&program, &target, || {});
        let expected = format!("{}\n", file.display());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::fs::read_to_string(&record).unwrap_or_default() != expected {
            assert!(
                std::time::Instant::now() < deadline,
                "got {:?}",
                std::fs::read_to_string(&record)
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_link_that_can_hardly_be_read_is_not_opened() {
        let vt = "\x1b[38;2;30;35;40m\x1b]8;;https://a.example/\x1b\\https://a.example/\
                  \x1b]8;;\x1b\\\x1b[0m\r\n";
        let snap = crate::terminal::snapshot_from_vt(40, 3, vt.as_bytes());
        assert_eq!(snap.links.len(), 1);
        assert_eq!(linked_url(&snap, 0), None);
    }

    #[test]
    fn a_plain_address_before_a_cjk_full_stop_opens_without_a_space() {
        let tab = still(60, 4, "請看https://example.com/x。");
        assert_eq!(click(&tab, 0, 14), url("https://example.com/x"));
    }

    #[test]
    fn an_osc_link_to_an_address_with_cjk_letters_opens_it_whole() {
        let u = "https://zh.wikipedia.org/wiki/C語言";
        let tab = still(60, 4, &osc(u, u));
        assert_eq!(click(&tab, 0, 3), url(u));
    }

    #[test]
    fn a_cut_on_a_wrapped_row_opens_the_address_up_to_it() {
        // The first row ends with the "a" of the address, and the CJK text that
        // cuts it starts the next row: the cut falls exactly on the wrap.
        let tab = still(21, 4, "https://example.com/a請看");
        assert_eq!(tab.snapshot().row_text(1).chars().next(), Some('請'));
        assert_eq!(click(&tab, 0, 5), url("https://example.com/a"));
        assert_eq!(click(&tab, 1, 0), None);
    }

    #[test]
    fn a_cjk_letter_after_an_osc_link_does_not_stop_it() {
        let u = "https://example.com/x";
        let tab = still(60, 4, &format!("{}請看", osc(u, u)));
        assert_eq!(click(&tab, 0, 3), url(u));
    }

    #[test]
    fn a_cjk_full_stop_after_an_osc_link_is_not_part_of_it() {
        let u = "https://example.com/x";
        let tab = still(60, 4, &format!("請看{}。", osc(u, u)));
        assert_eq!(click(&tab, 0, 6), url(u));
    }

    #[test]
    fn an_osc_link_whose_destination_ends_in_a_cjk_full_stop_is_not_opened() {
        let u = "https://example.com/x。";
        let tab = still(60, 4, &osc(u, u));
        assert_eq!(click(&tab, 0, 3), None);
    }

    #[test]
    fn a_link_that_wraps_before_a_wide_character_is_opened() {
        let url = "https://x中";
        let vt = format!("\x1b]8;;{url}\x1b\\{url}\x1b]8;;\x1b\\\r\n");
        let snap = crate::terminal::snapshot_from_vt(10, 4, vt.as_bytes());
        let row = |row, end| LinkCells { row, start: 0, end };
        let link = Link::Url {
            url: url.to_owned(),
            // The run of the program goes to the edge, and a click opens there.
            cells: vec![row(0, 9), row(1, 1)],
        };
        assert_eq!(linked_url(&snap, 0), Some(link));
    }

    #[test]
    fn visible_bang_blocks_finds_single_line_command() {
        let snap = crate::terminal::snapshot_from_vt(
            80,
            6,
            b"Run this:\r\n  ! gcloud auth login\r\n\r\nDone.\r\n",
        );
        assert_eq!(
            visible_bang_blocks(&snap),
            vec![VisibleBangBlock {
                start_row: 1,
                end_row: 1,
                command: "gcloud auth login".into(),
                runnable: true,
            }]
        );
    }

    #[test]
    fn submitted_bang_rows_are_not_suggestions_even_before_the_status_arrives() {
        // Claude Code paints a row-wide background on submitted shell input.
        // The result line can arrive in a later frame or be outside the viewport.
        let vt = concat!(
            "  ! echo suggested\r\n\r\n",
            "\x1b[48;2;65;60;65m\x1b[38;2;253;93;177m! ",
            "\x1b[38;2;255;255;255mecho submitted\x1b[39m\x1b[K\x1b[0m\r\n\r\n",
            "\x1b[48;5;237m! echo other_theme\x1b[K\x1b[0m\r\n\r\n",
            "  \x1b[35m! \x1b[0mecho suggested\r\n\r\n",
            "  ! for shell mode\r\n",
        );
        let snap = crate::terminal::snapshot_from_vt(60, 12, vt.as_bytes());
        let blocks = visible_bang_blocks(&snap);
        assert_eq!(
            blocks.iter().map(|b| b.start_row).collect::<Vec<_>>(),
            [0, 6]
        );
        assert!(blocks.iter().all(|b| b.command == "echo suggested"));
    }

    #[test]
    fn a_list_item_or_fence_after_a_command_is_never_an_argument() {
        // Claude renders assistant code fences without the backticks. The
        // following list item can be aligned with the command or indented.
        for boundary in [
            "  - 其他事項",
            "    - other work",
            "  • Next step",
            "    * Other tasks",
            "  2. Follow up",
            "    3) Review",
            "    ```",
            "    ~~~",
        ] {
            let lines = vec![
                "  ! echo demo".into(),
                "    --mode preview".into(),
                boundary.into(),
                "    more prose".into(),
            ];
            let expected = "echo demo --mode preview";
            assert_eq!(
                detect_bang_block_in_lines(&lines, 0).as_deref(),
                Some(expected),
                "{boundary}"
            );
            assert_eq!(
                detect_bang_block_in_lines(&lines, 1).as_deref(),
                Some(expected)
            );
            assert_eq!(detect_bang_block_in_lines(&lines, 2), None);
            assert_eq!(detect_bang_block_in_lines(&lines, 3), None);
        }
        let lines = vec![
            "! echo demo - single line".into(),
            "  -n".into(),
            "  --verbose".into(),
        ];
        assert_eq!(
            detect_bang_block_in_lines(&lines, 0).as_deref(),
            Some("echo demo - single line -n --verbose")
        );
    }

    #[test]
    fn running_and_queued_feedback_never_becomes_a_command_continuation() {
        for feedback in [
            "  ⎿ \u{a0}Running…",
            "  ⎿  Queued · ctrl+enter to send now",
            "  ⎿  Queued · ctrl+x ctrl+s to send now",
            "  ⎿  (Bash completed with no output)",
            "  └  Queued · ctrl+enter to send now",
            "    Running… (1s)",
            "    Queued · ctrl+enter to send now",
        ] {
            let lines = vec![
                "! echo submitted".into(),
                "   more_text".into(),
                feedback.to_owned(),
            ];
            let vt = format!("{}\r\n\r\n  ! echo next\r\n\r\n", lines.join("\r\n"));
            let snap = crate::terminal::snapshot_from_vt(14, 14, vt.as_bytes());
            let blocks = visible_bang_blocks(&snap);
            assert_eq!(blocks.len(), 1, "{feedback}: {blocks:?}");
            assert_eq!(blocks[0].command, "echo next");
            for clicked in 0..lines.len() {
                assert_eq!(detect_bang_block_in_lines(&lines, clicked), None);
            }
        }
    }

    #[test]
    fn visible_bang_blocks_finds_multiline_wrapped_command() {
        let vt = b"! gl mr merge 3844 --project foo --sha \r\n \
                   8882f4a1b2c3d4e5 --yes\r\n\r\nNext step.\r\n";
        let snap = crate::terminal::snapshot_from_vt(80, 8, vt);
        assert_eq!(
            visible_bang_blocks(&snap),
            vec![VisibleBangBlock {
                start_row: 0,
                end_row: 1,
                command: "gl mr merge 3844 --project foo --sha 8882f4a1b2c3d4e5 --yes".into(),
                runnable: true,
            }]
        );

        // Also handles PTY soft-wrapped rows (WRAPLINE) across narrow viewports.
        let narrow = crate::terminal::snapshot_from_vt(
            32,
            8,
            b"  ! gl mr merge 3844 --sha 8882f4a1b2c3 --yes\r\n\r\nReady.\r\n",
        );
        assert_eq!(
            visible_bang_blocks(&narrow),
            vec![VisibleBangBlock {
                start_row: 0,
                end_row: 1,
                command: "gl mr merge 3844 --sha 8882f4a1b2c3 --yes".into(),
                runnable: true,
            }]
        );
    }

    #[test]
    fn visible_bang_blocks_finds_multiple_blocks_and_skips_cursor_and_prompt() {
        // Two output blocks, a Claude Code prompt box (`────` + `! typing` + `────`),
        // a footer hint (`! for bash mode`), and an active typing line at the cursor.
        let vt = concat!(
            "Step 1:\r\n",
            "  ! gcloud auth login\r\n",
            "\r\n",
            "Step 2:\r\n",
            "  ! gl mr merge 3844 --sha\r\n",
            "    8882f4 --yes\r\n",
            "────────────────────────────────────────\r\n",
            "! echo interactive_prompt\r\n",
            "────────────────────────────────────────\r\n",
            "  ! for bash mode\r\n",
            "! echo typing_now",
        );
        let snap = crate::terminal::snapshot_from_vt(80, 14, vt.as_bytes());
        assert_eq!(snap.cursor_cell.map(|(_, r)| r), Some(10));
        assert_eq!(
            visible_bang_blocks(&snap),
            vec![
                VisibleBangBlock {
                    start_row: 1,
                    end_row: 1,
                    command: "gcloud auth login".into(),
                    runnable: true,
                },
                VisibleBangBlock {
                    start_row: 4,
                    end_row: 5,
                    command: "gl mr merge 3844 --sha 8882f4 --yes".into(),
                    runnable: true,
                },
            ]
        );
    }

    #[test]
    fn shell_continuation_brackets_and_rhs_file_paths() {
        // looks_like_shell_continuation covers open loops, open ifs, trailing ops,
        // flags, hitl_ IDs, lowercase/digit continuations, capitalized prose, and empty lines.
        assert!(!looks_like_shell_continuation(&["echo hi"], "   "));
        assert!(looks_like_shell_continuation(
            &["for x in 1 2; do"],
            "Echo $x"
        ));
        assert!(looks_like_shell_continuation(&["if true; then"], "Echo ok"));
        assert!(looks_like_shell_continuation(&["cmd --flag \\"], "Next"));
        assert!(looks_like_shell_continuation(&["cmd arg"], "--verbose"));
        assert!(looks_like_shell_continuation(&["cmd arg"], "hitl_abc123"));
        assert!(looks_like_shell_continuation(&["cmd arg"], "subarg"));
        assert!(!looks_like_shell_continuation(
            &["for x in 1; do echo $x; done"],
            "Done running the command."
        ));

        // URL with balanced square brackets and trailing unbalanced `]`.
        let cwd = scratch_dir("rhs-bracket");
        let f = cwd.join("config.toml");
        std::fs::write(&f, "k = 1\n").unwrap();
        let url_line = "check [https://example.com/a[0]] and https://example.com/x";
        let pos = url_line.find("https://example.com/a").unwrap() + 10;
        assert_eq!(
            detect_in_line(url_line, pos, &cwd),
            Some(LinkTarget::Url("https://example.com/a[0]".into()))
        );

        // `KEY=path/to/file` detects RHS file path.
        let rhs_line = "CONFIG=config.toml";
        let rhs_pos = rhs_line.find("config").unwrap() + 2;
        assert_eq!(
            detect_in_line(rhs_line, rhs_pos, &cwd),
            Some(LinkTarget::File {
                path: f.clone(),
                line: None,
                column: None,
            })
        );

        // Quoted file path & non-existent path returns None.
        let quoted_line = "\"config.toml\"";
        assert_eq!(
            detect_in_line(quoted_line, 3, &cwd),
            Some(LinkTarget::File {
                path: f,
                line: None,
                column: None,
            })
        );
        assert_eq!(detect_in_line("not_a_real_file_xyz.rs", 5, &cwd), None);
        let _ = std::fs::remove_dir_all(&cwd);
    }

    /// A tab of `rustermd` on a socket of its own. The daemon and its session
    /// stop when this is dropped.
    struct DaemonTab {
        transport: std::sync::Arc<crate::daemon_client::DaemonSessionTransport>,
        server: crate::daemon::DaemonServer,
        socket: PathBuf,
    }

    impl DaemonTab {
        fn start(name: &str, columns: u16, rows: u16, script: &str) -> Self {
            Self::bound(name, columns, rows, script, Default::default())
        }

        /// A tab with the sign-in of a profile.
        fn bound(
            name: &str,
            columns: u16,
            rows: u16,
            script: &str,
            binding: crate::profiles::Binding,
        ) -> Self {
            let socket = PathBuf::from(format!("/tmp/hg-ln-{}-{name}.sock", std::process::id()));
            let server = crate::daemon::DaemonServer::start(&socket).unwrap();
            let client =
                std::sync::Arc::new(crate::daemon_client::DaemonClient::connect(&socket).unwrap());
            let mut options = crate::terminal::SpawnOptions::new("/bin/sh", "/")
                .args(["-c", script])
                .env("PATH", "/usr/bin:/bin")
                .size(columns, rows);
            options.inherit_env = false;
            let mut request =
                crate::daemon::SpawnSessionRequest::from_options("links".into(), options, false);
            request.binding = binding;
            let id = client.spawn_session(request).unwrap().id;
            let transport = std::sync::Arc::new(crate::daemon_client::DaemonSessionTransport::new(
                client, id,
            ));
            Self {
                transport,
                server,
                socket,
            }
        }

        fn wait(&self, needle: &str) {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while !self.transport.snapshot().text().contains(needle) {
                assert!(
                    std::time::Instant::now() < deadline,
                    "no {needle:?} on the screen:\n{}",
                    self.transport.snapshot().text()
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }

        /// What is under a cell of the screen as it is shown.
        fn at(&self, row: u16, column: u16) -> Option<LinkTarget> {
            let position = crate::cells::position(&self.transport.snapshot(), row, column);
            detect_at(self.transport.as_ref(), Path::new("/"), position)
        }
    }

    impl Drop for DaemonTab {
        fn drop(&mut self) {
            self.server.shutdown();
            let _ = std::fs::remove_file(&self.socket);
        }
    }

    fn url(text: &str) -> Option<LinkTarget> {
        Some(LinkTarget::Url(text.to_owned()))
    }

    #[test]
    fn a_tab_of_a_profile_finds_an_address() {
        let tab = DaemonTab::bound(
            "profile",
            80,
            6,
            "echo 'see https://example.com/page now'; echo READY; exec sleep 30",
            crate::profiles::Binding {
                profile_id: "0123456789abcdef0123456789abcdef".into(),
                auth_source: crate::profiles::AuthSource::OAuth,
            },
        );
        tab.wait("READY");
        assert_eq!(tab.at(0, 6), url("https://example.com/page"));
    }

    #[test]
    fn a_tab_of_rustermd_finds_an_address() {
        let tab = DaemonTab::start(
            "shell",
            80,
            6,
            "echo 'see https://example.com/page now'; echo READY; exec sleep 30",
        );
        tab.wait("READY");
        assert_eq!(tab.at(0, 6), url("https://example.com/page"));
        assert_eq!(tab.at(0, 0), None);
    }

    #[test]
    fn a_tab_of_rustermd_finds_an_address_while_the_program_reads_the_mouse() {
        let tab = DaemonTab::start(
            "agent",
            80,
            6,
            "printf '\\033[?1003h\\033[?1006h'; echo 'https://example.com/agent'; \
             echo READY; exec sleep 30",
        );
        tab.wait("READY");
        assert_eq!(tab.at(0, 3), url("https://example.com/agent"));
    }

    #[test]
    fn a_tab_of_rustermd_joins_a_wrapped_address() {
        let tab = DaemonTab::start(
            "wrap",
            20,
            8,
            "echo 'https://example.com/a/very/long/path'; echo READY; exec sleep 30",
        );
        tab.wait("READY");
        let whole = url("https://example.com/a/very/long/path");
        assert_eq!(tab.at(0, 2), whole);
        assert_eq!(tab.at(1, 2), whole);
    }

    /// Opening half of an address would open another page.
    #[test]
    fn a_tab_of_rustermd_opens_no_address_beyond_the_top_of_the_screen() {
        // 80 characters on 4 rows of 20, then blank rows push 2 of them out.
        let address = "https://example.com/0123456789/0123456789/0123456789/0123456789/end-of-it";
        let tab = DaemonTab::start(
            "top",
            20,
            4,
            &format!("echo '{address}'; printf 'READY'; exec sleep 30"),
        );
        tab.wait("READY");
        let snapshot = tab.transport.snapshot();
        assert!(!snapshot.row_text(0).starts_with("https://"));
        assert_eq!(tab.at(0, 2), None);
    }

    #[test]
    fn a_tab_of_rustermd_reads_a_wrapped_address_beyond_the_bottom_of_the_screen() {
        let address = "https://example.com/0123456789/0123456789/0123456789/0123456789/end-of-it";
        let tab = DaemonTab::start(
            "bottom",
            20,
            4,
            &format!(
                "printf '1\\n2\\n3\\n'; echo '{address}'; printf '4\\n5\\nREADY'; exec sleep 30"
            ),
        );
        tab.wait("READY");
        // Scroll up until only the first row of the address is in view.
        tab.transport.scroll(i32::MAX);
        let row = (0..4).find(|&row| {
            tab.transport
                .snapshot()
                .row_text(row)
                .starts_with("https://")
        });
        let row = match row {
            Some(row) => row,
            None => panic!("{}", tab.transport.snapshot().text()),
        };
        assert_eq!(tab.at(row, 2), url(address));
    }

    /// A tab of `rustermd` and a tab of the window read the same lines.
    #[test]
    fn a_tab_of_rustermd_reads_the_same_logical_lines() {
        let script = "printf 'plain\\n\\344\\270\\255\\346\\226\\207 https://example.com/wide/and/long\\n\\n\
                      e\\314\\201 combining\\nREADY'; exec sleep 30";
        let tab = DaemonTab::start("parity", 20, 10, script);
        tab.wait("READY");
        let mut options = crate::terminal::SpawnOptions::new("/bin/sh", "/")
            .args(["-c", script])
            .env("PATH", "/usr/bin:/bin")
            .size(20, 10);
        options.inherit_env = false;
        let (woken, wakes) = std::sync::mpsc::channel();
        let terminal = Terminal::spawn(options, move || {
            let _ = woken.send(());
        })
        .unwrap();
        let local = InProcessTransport::new(terminal);
        while !local.snapshot().text().contains("READY") {
            wakes
                .recv_timeout(std::time::Duration::from_secs(30))
                .expect("output");
        }
        for line in 0..10 {
            assert_eq!(
                tab.transport.logical_line(line),
                local.logical_line(line),
                "line {line}"
            );
        }
    }

    impl DaemonTab {
        /// The view of this tab, as the window holds it.
        fn view(&self, clipboard: &surface_platform::Clipboard) -> std::rc::Rc<crate::live::Live> {
            crate::live::Live::from_transport(
                0,
                std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
                std::sync::Arc::new(std::sync::Mutex::new(PathBuf::from("/"))),
                std::sync::Arc::new(std::sync::Mutex::new(None)),
                self.transport.clone(),
                clipboard.clone(),
            )
        }
    }

    /// A primary button event over column 1 of the top row.
    fn pointer(
        live: &crate::live::Live,
        phase: surface_app::PointerPhase,
        meta: bool,
        click_count: u8,
    ) {
        live.pointer_input(surface_app::PointerInput {
            phase,
            button: Some(surface_app::PointerButton::Primary),
            // A cell is 0.6 of the font size wide before the first layout.
            position: (crate::look::FONT_SIZE * 0.6 * 1.5, 1.),
            bounds: surface::Rect::default(),
            modifiers: surface_app::Modifiers {
                meta,
                ..surface_app::Modifiers::default()
            },
            click_count,
        });
    }

    /// The text that a double or triple click selects and `⌘C` copies.
    fn selected(tab: &DaemonTab, click_count: u8) -> String {
        let clipboard = surface_platform::Clipboard::memory();
        let live = tab.view(&clipboard);
        pointer(&live, surface_app::PointerPhase::Down, false, click_count);
        pointer(&live, surface_app::PointerPhase::Up, false, 0);
        live.copy();
        clipboard.get_text().unwrap().unwrap_or_default()
    }

    #[test]
    fn a_tab_of_rustermd_selects_a_wrapped_word_and_line() {
        let tab = DaemonTab::start(
            "select",
            20,
            8,
            "echo 'abcdefghij_0123456789_abcdefghij end'; echo READY; exec sleep 30",
        );
        tab.wait("READY");
        assert_eq!(selected(&tab, 2), "abcdefghij_0123456789_abcdefghij");
        assert_eq!(selected(&tab, 3), "abcdefghij_0123456789_abcdefghij end");
    }

    #[test]
    fn a_tab_of_rustermd_opens_no_address_cut_at_both_ends_of_the_view() {
        let address = format!("https://example.com/{}end", "0123456789/".repeat(12));
        let tab = DaemonTab::start(
            "middle",
            20,
            3,
            &format!("echo '{address}'; printf '1\\n2\\n3\\n4\\nREADY'; exec sleep 30"),
        );
        tab.wait("READY");
        // 8 rows of the address, then 5 rows. Show rows 3 to 5 of it.
        tab.transport.scroll(i32::MAX);
        tab.transport.scroll(-3);
        assert!(!tab.transport.snapshot().row_text(0).starts_with("https://"));
        for row in 0..3 {
            assert_eq!(tab.at(row, 2), None, "row {row}");
        }
    }

    #[test]
    fn a_tab_of_rustermd_finds_an_address_after_wide_characters() {
        let tab = DaemonTab::start(
            "wide",
            20,
            8,
            "printf '\\344\\270\\255\\346\\226\\207\\344\\270\\255\\346\\226\\207 https://example.com/wide\\nREADY'; exec sleep 30",
        );
        tab.wait("READY");
        assert_eq!(tab.at(0, 10), url("https://example.com/wide"));
        assert_eq!(tab.at(1, 2), url("https://example.com/wide"));
    }

    /// An address that is too long to read whole opens nothing.
    #[test]
    fn a_tab_of_rustermd_opens_no_part_of_an_address_it_cannot_read_whole() {
        let tab = DaemonTab::start(
            "long",
            20,
            4,
            "printf 'https://example.com/'; i=0; while [ $i -lt 1100 ]; do printf '0123456789'; \
             i=$((i+1)); done; printf '\\nREADY'; exec sleep 30",
        );
        tab.wait("READY");
        assert_eq!(tab.at(0, 2), None);
    }

    /// A program such as Claude Code breaks a long address itself. The rows
    /// are not joined by the terminal, so the first part is not the address.
    #[test]
    fn an_address_that_the_program_broke_is_not_opened_in_part() {
        let tab = DaemonTab::start(
            "hard",
            40,
            8,
            "printf '  https://example.com/a/long/path?q=1\\r\\n  234567&page=2\\r\\n'; \
             printf '  see https://example.com/a/path/to/x\\r\\n  y/z\\r\\nREADY'; exec sleep 30",
        );
        tab.wait("READY");
        assert_eq!(tab.at(0, 10), None);
        assert_eq!(tab.at(2, 10), None);
    }

    /// Text on the next row does not by itself mean that an address was cut.
    #[test]
    fn an_address_before_other_text_is_still_opened() {
        let tab = DaemonTab::start(
            "whole",
            40,
            12,
            "printf 'https://example.com/short\\r\\n  next/item\\r\\n'; \
             printf '  https://example.com/to/the/edge/12\\r\\nDone.\\r\\n'; \
             printf '  https://example.com/to/the/edge/34\\r\\n  Then this\\r\\n'; \
             printf '  https://example.com/to/the/edge/56\\r\\nhttps://example.com/b\\r\\n'; \
             printf READY; exec sleep 30",
        );
        tab.wait("READY");
        assert_eq!(tab.at(0, 3), url("https://example.com/short"));
        assert_eq!(tab.at(2, 3), url("https://example.com/to/the/edge/12"));
        assert_eq!(tab.at(4, 3), url("https://example.com/to/the/edge/34"));
        assert_eq!(tab.at(6, 3), url("https://example.com/to/the/edge/56"));
    }

    /// The command that was under the pointer on `Down` is the one that is
    /// typed, also when the screen changed before `Up`.
    #[test]
    fn cmd_click_takes_what_was_under_the_pointer_when_the_button_went_down() {
        let tab = DaemonTab::start(
            "press",
            40,
            8,
            "stty -echo -icanon; printf '! echo first\\r\\n\\r\\nREADY'; dd bs=1 count=1 2>/dev/null; \
             printf '\\033[H! echo second\\033[K\\033[4;1HCHANGED\\r\\n'; exec cat -v",
        );
        tab.wait("READY");
        let live = tab.view(&surface_platform::Clipboard::memory());
        pointer(&live, surface_app::PointerPhase::Down, true, 1);
        tab.transport.write_user(b"x").unwrap();
        tab.wait("CHANGED");
        live.refresh();
        pointer(&live, surface_app::PointerPhase::Up, true, 0);
        tab.wait("echo first");
        assert!(tab.transport.snapshot().text().contains("echo second"));
    }

    /// The `printf` text of an OSC 8 link.
    fn link(uri: &str, text: &str) -> String {
        format!("\\033]8;;{uri}\\033\\\\{text}\\033]8;;\\033\\\\")
    }

    /// A tab of `rustermd` that printed `shown`, 40 columns wide.
    fn linked_tab(name: &str, shown: &str) -> DaemonTab {
        let script = format!("printf '{shown}\\r\\nDONE'; exec sleep 30");
        let tab = DaemonTab::start(name, 40, 12, &script);
        tab.wait("DONE");
        tab
    }

    #[test]
    fn a_link_that_the_program_broke_over_two_rows_opens_whole() {
        let whole = "https://example.com/team/project/pull/112/files?diff=unified";
        let (first, second) = whole.split_at(38);
        let tab = linked_tab(
            "osc-broken",
            &format!("{}\\r\\n  {}", link(whole, first), link(whole, second)),
        );
        assert_eq!(tab.at(0, 5), url(whole));
        assert_eq!(tab.at(1, 4), url(whole));
        assert_eq!(tab.at(1, 0), None, "the indent is not the link");
    }

    #[test]
    fn a_link_with_other_text_never_opens_the_address_in_the_text() {
        let tab = linked_tab(
            "osc-other",
            &format!(
                "{}\\r\\n{}\\r\\n{}",
                link("https://other.example/", "https://example.com/shown"),
                link("https://other.example/", "the pull request"),
                link("ftp://example.com/x", "https://example.com/ftp"),
            ),
        );
        for row in 0..3 {
            assert_eq!(tab.at(row, 3), None, "row {row}");
        }
    }

    #[test]
    fn a_link_with_hidden_characters_is_not_opened() {
        // U+202E changes the direction, U+200B has no width.
        let turned = "https://example.com/\\342\\200\\256gpj";
        let empty = "https://example.com/a\\342\\200\\213b";
        let tab = linked_tab(
            "osc-hidden",
            &format!("{}\\r\\n{}", link(turned, turned), link(empty, empty)),
        );
        assert_eq!(tab.at(0, 3), None);
        assert_eq!(tab.at(1, 3), None);
    }

    #[test]
    fn the_same_link_on_two_rows_opens_but_a_longer_text_does_not() {
        let same = "https://example.com/same";
        let tab = linked_tab(
            "osc-twice",
            &format!(
                "{}\\r\\n{}\\r\\nnext\\r\\n{}\\r\\n{}",
                link(same, same),
                link(same, same),
                link(same, same),
                link(same, ".other.example"),
            ),
        );
        for row in [0, 1] {
            assert_eq!(tab.at(row, 3), url(same), "row {row}");
        }
        assert_eq!(tab.at(3, 3), url(same), "a row of its own");
        assert_eq!(tab.at(4, 3), None);
    }

    #[test]
    fn links_over_a_limit_are_not_opened() {
        let long = format!("https://example.com/{}", "a".repeat(2100));
        let tab = linked_tab("osc-long", &link(&long, "https://example.com/short"));
        assert_eq!(tab.at(0, 3), None);

        // 300 links of one column each: only 256 keep their address.
        let many: String = (0..300)
            .map(|_| link("https://example.com/", "x"))
            .collect();
        let bytes = many
            .replace("\\033", "\x1b")
            .replace("\\\\", "\\")
            .replace("\\r\\n", "\r\n");
        let spaced = bytes.replace("x\x1b]8;;\x1b\\", "x\x1b]8;;\x1b\\ ");
        let snapshot = crate::terminal::snapshot_from_vt(40, 20, spaced.as_bytes());
        assert_eq!(snapshot.links.len(), 300);
        assert_eq!(
            snapshot
                .links
                .iter()
                .filter(|run| !run.uri.is_empty())
                .count(),
            256
        );
    }

    /// A daemon or a client of before the field must still be understood.
    #[test]
    fn snapshots_with_and_without_links_are_read() {
        let bytes = b"\x1b]8;;https://example.com/\x1b\\ab\x1b]8;;\x1b\\";
        let linked = crate::terminal::snapshot_from_vt(10, 2, bytes);
        let run = crate::terminal::LinkRun {
            row: 0,
            start: 0,
            end: 1,
            uri: "https://example.com/".to_owned(),
        };
        assert_eq!(linked.links, [run]);
        let mut value = serde_json::to_value(&linked).unwrap();
        let back: Snapshot = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(back, linked);

        // What an old client does with a field it does not know.
        #[derive(serde::Deserialize)]
        struct Before {
            history: usize,
            scroll_offset: usize,
        }
        let old: Before = serde_json::from_value(value.clone()).unwrap();
        assert_eq!((old.history, old.scroll_offset), (0, 0));

        value.as_object_mut().unwrap().remove("links");
        let from_old: Snapshot = serde_json::from_value(value).unwrap();
        assert!(from_old.links.is_empty());
        let plain = crate::terminal::snapshot_from_vt(10, 2, b"ab");
        assert!(serde_json::to_value(&plain).unwrap().get("links").is_none());
    }

    /// Whether opening `url` with `program` is reported as failed.
    fn reports_failure(program: &str) -> bool {
        let (failed, told) = std::sync::mpsc::channel();
        open_with(
            Path::new(program),
            &LinkTarget::Url("https://example.com/".to_owned()),
            move || {
                let _ = failed.send(());
            },
        );
        match told.recv_timeout(std::time::Duration::from_secs(30)) {
            Ok(()) => true,
            // The sender is dropped without a word when it went well.
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => false,
            Err(error) => panic!("{error}"),
        }
    }

    #[test]
    fn a_program_that_fails_or_does_not_start_is_reported() {
        assert!(reports_failure("/usr/bin/false"));
        assert!(reports_failure("/nonexistent/open"));
        assert!(!reports_failure("/usr/bin/true"));
    }

    #[test]
    fn a_link_with_text_right_against_it_is_not_opened() {
        let uri = "https://a.com/x";
        let own = link(uri, uri);
        // 39 columns of blanks and text, so that the link ends at the edge.
        let at_edge = format!("{}{own}yz", " ".repeat(25));
        let tab = linked_tab(
            "osc-against",
            &format!("{own}yz\\r\\nxyz{own}\\r\\n({own}).\\r\\n{at_edge}"),
        );
        assert_eq!(tab.at(0, 3), None, "text after");
        assert_eq!(tab.at(1, 6), None, "text before");
        assert_eq!(tab.at(2, 3), url(uri), "punctuation around");
        assert_eq!(tab.at(3, 30), None, "text after a wrap");
    }

    #[test]
    fn a_link_that_an_indented_row_goes_on_is_not_opened() {
        let uri = "https://a.com/a/long/address/here";
        let tab = linked_tab(
            "osc-goes-on",
            &format!("123456 {}\\r\\n  /and/more", link(uri, uri)),
        );
        assert_eq!(tab.at(0, 9), None);
    }

    #[test]
    fn parts_are_joined_only_across_a_broken_line() {
        let uri = "https://a.com/x";
        let near = "https://a.com/a/long/address/up/to/x";
        let tab = linked_tab(
            "osc-apart",
            &format!(
                "{}      {}\\r\\n{}\\r\\n  {}",
                link(uri, "https://a.com"),
                link(uri, "/x"),
                link(near, near),
                link(near, ".other.example"),
            ),
        );
        for (row, column) in [(0, 3), (0, 20), (1, 3), (2, 4)] {
            assert_eq!(tab.at(row, column), None, "{row},{column}");
        }
    }

    #[test]
    fn a_link_that_cannot_be_seen_is_not_opened() {
        let uri = "https://a.com/x";
        let own = link(uri, uri);
        let tab = linked_tab(
            "osc-unseen",
            &format!(
                "\\033[30;40m{own}\\033[0m\\r\\n\
                 \\033[38;2;9;9;9;48;2;9;9;9m{own}\\033[0m\\r\\n{own}"
            ),
        );
        assert_eq!(tab.at(0, 3), None);
        assert_eq!(tab.at(1, 3), None);
        assert_eq!(tab.at(2, 3), url(uri));
    }

    #[test]
    fn the_link_after_the_limit_is_not_opened() {
        let uri = "http://a";
        let row = vec![link(uri, uri); 4].join(" ");
        // 65 rows of four links; the 257th is the first of the last row.
        let script = format!(
            "printf '{}DONE'; exec sleep 30",
            format!("{row}\\r\\n").repeat(65)
        );
        let tab = DaemonTab::start("osc-many", 40, 70, &script);
        tab.wait("DONE");
        assert_eq!(tab.at(63, 30), url(uri), "the 256th");
        assert_eq!(tab.at(64, 3), None, "the 257th");
    }

    #[test]
    fn a_link_half_scrolled_away_opens_only_when_all_of_it_is_in_view() {
        let uri = "https://example.com/a/long/address/that/wraps/once";
        let script = format!(
            "printf '{}\\r\\n1\\r\\n2\\r\\n3\\r\\n4\\r\\nDONE'; exec sleep 30",
            link(uri, uri)
        );
        let tab = DaemonTab::start("osc-scrolled", 40, 6, &script);
        tab.wait("DONE");
        assert_eq!(tab.at(0, 3), None, "its second row alone");
        tab.transport.scroll(1);
        assert_eq!(tab.transport.snapshot().scroll_offset, 1);
        assert_eq!(tab.at(0, 3), url(uri));
        assert_eq!(tab.at(1, 3), url(uri));
    }

    #[test]
    fn a_link_keeps_its_destination_when_the_window_gets_narrower() {
        let uri = "https://example.com/a/long/address/that/wraps/once";
        let tab = linked_tab("osc-narrow", &link(uri, uri));
        tab.transport.resize(30, 12, 8, 16).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while tab.transport.snapshot().size.columns != 30 {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(tab.at(0, 3), url(uri));
        assert_eq!(tab.at(1, 3), url(uri));
    }

    /// A combining mark is part of the address when the text has it too.
    #[test]
    fn a_link_with_a_combining_mark_opens_when_its_text_is_the_same() {
        let shown = "https://example.com/e\\314\\201";
        let tab = linked_tab("osc-mark", &link(shown, shown));
        assert_eq!(tab.at(0, 3), url("https://example.com/e\u{301}"));
    }
}
