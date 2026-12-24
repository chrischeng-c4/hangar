//! Screen state. The only file that knows the `alacritty_terminal` types.

use std::sync::{Arc, Mutex, PoisonError};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Row, Scroll};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::{Cell as TermCell, Flags, LineLength};
use alacritty_terminal::term::{Config, Osc52, Term, TermMode};
use alacritty_terminal::vte::ansi::{
    self, ClearMode, Color as TermColor, Handler, NamedColor, Rgb,
};

use super::prompt::Marks;
use super::snapshot::{
    fold, search_needle, Cell, CellFlags, Color, Cursor, CursorShape, DefaultColors, ExitStatus,
    KeyboardFlags, LineSpan, LinkRun, LogicalLine, MouseMode, Position, SearchMatch, Size,
    Snapshot,
};
use super::status::{self, ProgramStatus, Records, Signal};

/// The escape sequence parsers. The I/O thread owns them.
#[derive(Default)]
pub(super) struct Parser {
    pub ansi: ansi::Processor,
    /// Reads the reports that `ansi` drops.
    status: status::Reader,
}

/// Collects the events the terminal raises while it parses.
#[derive(Clone, Default)]
struct Events(Arc<Mutex<Vec<Event>>>);

impl Events {
    fn take(&self) -> Vec<Event> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl EventListener for Events {
    fn send_event(&self, event: Event) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(event);
    }
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }

    fn screen_lines(&self) -> usize {
        usize::from(self.rows)
    }

    fn columns(&self) -> usize {
        usize::from(self.columns)
    }
}

const KEYBOARD_STACK_LIMIT: usize = 64;

/// Kitty keyboard protocol stacks for the main and alternate screens.
#[derive(Default)]
pub(super) struct KeyboardStack {
    main: Vec<KeyboardFlags>,
    alt: Vec<KeyboardFlags>,
    in_alt: bool,
    /// Foreground job PGID that enabled non-zero flags on the main screen.
    main_owner: Option<i32>,
}

impl KeyboardStack {
    pub(super) fn active(&self) -> KeyboardFlags {
        self.current()
            .last()
            .copied()
            .unwrap_or(KeyboardFlags::NONE)
    }

    pub(super) fn reply(&self) -> Vec<u8> {
        format!("\x1b[?{}u", self.active().bits()).into_bytes()
    }

    pub(super) fn push(&mut self, raw: u8, sender: Option<i32>) {
        let flags = KeyboardFlags::from_bits_truncate(raw);
        let in_alt = self.in_alt;
        let stack = self.current_mut();
        if stack.len() >= KEYBOARD_STACK_LIMIT {
            stack.remove(0);
        }
        stack.push(flags);
        if !in_alt {
            self.main_owner = if self.active() == KeyboardFlags::NONE {
                None
            } else {
                sender.or(self.main_owner)
            };
        }
    }

    pub(super) fn pop(&mut self, count: usize) {
        let in_alt = self.in_alt;
        let stack = self.current_mut();
        let new_len = stack.len().saturating_sub(count);
        stack.truncate(new_len);
        if !in_alt && self.active() == KeyboardFlags::NONE {
            self.main_owner = None;
        }
    }

    pub(super) fn set(&mut self, raw: u8, mode: u8, sender: Option<i32>) {
        let flags = KeyboardFlags::from_bits_truncate(raw);
        let in_alt = self.in_alt;
        let stack = self.current_mut();
        match mode {
            1 => {
                if let Some(top) = stack.last_mut() {
                    *top = flags;
                } else {
                    stack.push(flags);
                }
            }
            2 => {
                if let Some(top) = stack.last_mut() {
                    *top |= flags;
                } else {
                    stack.push(flags);
                }
            }
            3 => {
                if let Some(top) = stack.last_mut() {
                    *top = *top & !flags;
                }
            }
            _ => return,
        }
        if !in_alt {
            self.main_owner = if self.active() == KeyboardFlags::NONE {
                None
            } else {
                sender.or(self.main_owner)
            };
        }
    }

    pub(super) fn sync_alt_screen(&mut self, alt_screen: bool) {
        if self.in_alt != alt_screen {
            if !alt_screen {
                // Clear the alternate screen stack on exit so a program that
                // crashed or forgot to pop cannot leak flags to the next one.
                self.alt.clear();
            }
            self.in_alt = alt_screen;
        }
    }

    pub(super) fn reset_main(&mut self) {
        self.main.clear();
        self.main_owner = None;
    }

    pub(super) fn reset_all(&mut self) {
        self.main.clear();
        self.alt.clear();
        self.main_owner = None;
    }

    pub(super) fn has_main_owner(&self) -> bool {
        self.main_owner.is_some()
    }

    pub(super) fn drop_gone_job(&mut self, gone: impl Fn(i32) -> bool) -> bool {
        if let Some(owner) = self.main_owner {
            if gone(owner) {
                self.main.clear();
                self.main_owner = None;
                return true;
            }
        }
        false
    }

    fn current(&self) -> &Vec<KeyboardFlags> {
        if self.in_alt {
            &self.alt
        } else {
            &self.main
        }
    }

    fn current_mut(&mut self) -> &mut Vec<KeyboardFlags> {
        if self.in_alt {
            &mut self.alt
        } else {
            &mut self.main
        }
    }
}

/// The most matches that a search keeps.
pub(super) const MAX_MATCHES: usize = 1000;
/// A longer query matches nothing. It bounds the work of one search.
pub(super) const MAX_QUERY_CHARS: usize = 1000;

fn bounded_needle(query: &str) -> Option<(Vec<char>, bool)> {
    if query.chars().nth(MAX_QUERY_CHARS).is_some() {
        return None;
    }
    search_needle(query)
}

/// The matches in one line, from its start.
fn matches_in(logical: &LogicalLine, needle: &[char], case_sensitive: bool) -> Vec<SearchMatch> {
    let mut haystack = Vec::new();
    let mut char_to_cell = Vec::new();
    for (cell_idx, character) in logical.text.chars().enumerate() {
        fold(character, case_sensitive, &mut haystack);
        char_to_cell.resize(haystack.len(), cell_idx);
    }
    let mut matches = Vec::new();
    let mut i = 0;
    while i + needle.len() <= haystack.len() {
        if haystack[i..i + needle.len()] == *needle {
            matches.push(SearchMatch {
                start: logical.cells[char_to_cell[i]].0,
                end: logical.cells[char_to_cell[i + needle.len() - 1]].1,
            });
            i += needle.len();
        } else {
            i += 1;
        }
    }
    matches
}

pub(super) struct Screen {
    term: Term<Events>,
    events: Events,
    size: Size,
    title: Option<Arc<str>>,
    bells: u64,
    exit: Option<ExitStatus>,
    pub records: Records,
    pub keyboard: KeyboardStack,
    marks: Marks,
    /// The status that was last passed on.
    told: Option<ProgramStatus>,
    colors: Option<DefaultColors>,
    /// Where the view of the main screen stood before the last output.
    view: Option<View>,
    /// The last snapshot. `None` after a change.
    cached: Option<Arc<Snapshot>>,
}

/// A view that is scrolled up: how far, and the row at its top.
///
/// The row is known by the address of its cells, which it keeps when it moves
/// in the history. The address is only compared. A row that leaves the history
/// is used again for a new line, so what it holds must be the same too.
struct View {
    offset: usize,
    address: usize,
    top: Row<TermCell>,
}

impl View {
    /// Whether `row` at `address` is the row at the top of the view.
    ///
    /// One thing in a row of the history can still change: the sign in its last
    /// cell that a wide character did not fit there goes away when that
    /// character, in the row below, is overwritten.
    fn is_topped_by(&self, (address, row): (usize, &Row<TermCell>)) -> bool {
        let last = Column(self.top.len() - 1);
        let end = |row: &Row<TermCell>| {
            let mut cell = row[last].clone();
            cell.flags.remove(Flags::LEADING_WIDE_CHAR_SPACER);
            cell
        };
        address == self.address
            && row.len() == self.top.len()
            && row[..last] == self.top[..last]
            && end(row) == end(&self.top)
    }
}

impl Screen {
    pub(super) fn new(size: Size, scrollback: usize, colors: Option<DefaultColors>) -> Self {
        let events = Events::default();
        let config = Config {
            scrolling_history: scrollback,
            // A program must not write to the clipboard without the user.
            osc52: Osc52::Disabled,
            ..Config::default()
        };
        Self {
            term: Term::new(config, &size, events.clone()),
            events,
            size,
            title: None,
            bells: 0,
            exit: None,
            records: Records::default(),
            keyboard: KeyboardStack::default(),
            marks: Marks::default(),
            told: None,
            colors,
            view: None,
            cached: None,
        }
    }

    /// The row at the top of a view that is `offset` lines up, and the address
    /// of its cells.
    fn top_of(&self, offset: usize) -> (usize, &Row<TermCell>) {
        let row = &self.term.grid()[Line(-(offset as i32))];
        (std::ptr::from_ref(&row[Column(0)]).addr(), row)
    }

    /// Has the terminal carry out some output, and keeps a view that is
    /// scrolled up on its lines.
    ///
    /// `alacritty_terminal` moves such a view up by each line that scrolls, also
    /// when only a part of the screen below the top row does. Then no line goes
    /// into the history, the view drifts away, and in the end it is above the
    /// oldest line, where there is nothing to read. The other screen has no
    /// history, so the view of the main one is put right on the way back. After
    /// a new size in between it is only kept inside the history.
    fn output(&mut self, run: impl FnOnce(&mut Term<Events>)) {
        if !self.alternate() {
            let offset = self.term.grid().display_offset();
            self.view = (offset > 0).then(|| {
                let (address, top) = self.top_of(offset);
                View {
                    offset,
                    address,
                    top: top.clone(),
                }
            });
        }
        run(&mut self.term);
        if self.alternate() {
            return;
        }
        let grid = self.term.grid();
        let (now, history) = (grid.display_offset(), grid.history_size());
        let right = match &self.view {
            // Lines only go up, and never further than the terminal says.
            Some(view) if now > view.offset => (view.offset..=now.min(history))
                .rev()
                .find(|&offset| view.is_topped_by(self.top_of(offset)))
                // It left the history, so the oldest lines are the nearest.
                .unwrap_or(history),
            _ => now.min(history),
        };
        if right != now {
            self.term
                .scroll_display(Scroll::Delta(right as i32 - now as i32));
        }
    }

    /// Parses output, and returns the answers to the queries in it in the
    /// order of the queries. `sender` names the job that writes now, for a
    /// report in the output.
    pub(super) fn advance(
        &mut self,
        parser: &mut Parser,
        mut bytes: &[u8],
        sender: impl Fn() -> Option<i32>,
        input: impl Fn() -> (u64, bool),
    ) -> Vec<u8> {
        let mut replies = Vec::new();
        while !bytes.is_empty() {
            // Up to the end of a sequence, so that its answer keeps its place
            // among those of the terminal.
            let (count, signal) = parser.status.read(bytes);
            self.output(|term| parser.ansi.advance(term, &bytes[..count]));
            self.keyboard
                .sync_alt_screen(self.term.mode().contains(TermMode::ALT_SCREEN));
            self.cached = None;
            replies.extend(self.handle_events());
            match signal {
                Some(Signal::Query) => replies.extend_from_slice(status::REPLY),
                Some(Signal::Report(report)) => self.records.apply(report, sender()),
                Some(Signal::PromptEnd) => {
                    let (seq, ends_line) = input();
                    let (before, _) = self.cursor_line();
                    self.marks.prompt_ended(before, seq, ends_line);
                }
                Some(Signal::Command) => self.marks.clear(),
                Some(Signal::Prompt) => {
                    self.marks.clear();
                    self.records.end_of_work();
                    self.keyboard.reset_main();
                }
                Some(Signal::Reset) => {
                    self.marks.clear();
                    self.records.reset();
                    self.keyboard.reset_all();
                }
                Some(Signal::KeyboardQuery) => replies.extend(self.keyboard.reply()),
                Some(Signal::KeyboardPush(flags)) => self.keyboard.push(flags, sender()),
                Some(Signal::KeyboardPop(count)) => self.keyboard.pop(count),
                Some(Signal::KeyboardSet { flags, mode }) => {
                    self.keyboard.set(flags, mode, sender());
                }
                None => {}
            }
            bytes = &bytes[count..];
        }
        replies
    }

    pub(super) fn marks(&self) -> &Marks {
        &self.marks
    }

    pub(super) fn alternate(&self) -> bool {
        self.term.mode().contains(TermMode::ALT_SCREEN)
    }

    /// The line of the cursor, with its wrapped rows: the text before the
    /// cursor, and whether nothing but blanks is at and after it.
    pub(super) fn cursor_line(&self) -> (String, bool) {
        let grid = self.term.grid();
        let columns = grid.columns();
        let cursor = grid.cursor.point;
        let wraps = |line: Line| {
            grid[line][Column(columns - 1)]
                .flags
                .contains(Flags::WRAPLINE)
        };
        let mut first = cursor.line;
        while first > grid.topmost_line() && wraps(first - 1) {
            first -= 1;
        }
        let mut before = String::new();
        let mut blank_after = true;
        let mut line = first;
        loop {
            for column in 0..columns {
                let cell = &grid[line][Column(column)];
                if cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                if (line, column) < (cursor.line, cursor.column.0) {
                    before.push(cell.c);
                } else if !matches!(cell.c, ' ' | '\t') {
                    blank_after = false;
                }
            }
            if line >= grid.bottommost_line() || (line >= cursor.line && !wraps(line)) {
                break;
            }
            line += 1;
        }
        (before, blank_after)
    }

    pub(super) fn status(&self) -> Option<ProgramStatus> {
        self.records.shown()
    }

    /// Whether the status is another than the last time this was asked.
    pub(super) fn status_changed(&mut self) -> bool {
        let now = self.records.shown();
        let changed = now != self.told;
        self.told = now;
        changed
    }

    /// Show a synchronized update that the program did not finish in time.
    pub(super) fn end_sync(&mut self, parser: &mut Parser) -> Vec<u8> {
        self.output(|term| parser.ansi.stop_sync(term));
        self.cached = None;
        self.handle_events()
    }

    fn handle_events(&mut self) -> Vec<u8> {
        let mut replies = Vec::new();
        for event in self.events.take() {
            match event {
                Event::PtyWrite(text) => replies.extend_from_slice(text.as_bytes()),
                Event::Title(title) => self.title = Some(title.into()),
                Event::ResetTitle => self.title = None,
                Event::Bell => self.bells += 1,
                Event::ColorRequest(index, format) => {
                    if let Some(color) = self.default_color(index) {
                        replies.extend_from_slice(format(color).as_bytes());
                    }
                }
                // Pixel size queries need the font, which this layer does
                // not have. They get no reply.
                _ => {}
            }
        }
        replies
    }

    /// The color of an OSC 10 or OSC 11 query.
    fn default_color(&self, index: usize) -> Option<Rgb> {
        let colors = self.colors?;
        let (r, g, b) = match index {
            i if i == NamedColor::Foreground as usize => colors.foreground,
            i if i == NamedColor::Background as usize => colors.background,
            _ => return None,
        };
        Some(Rgb { r, g, b })
    }

    pub(super) fn text_between(&self, start: Position, end: Position) -> String {
        let history = self.term.grid().history_size();
        let last_line = history + self.size.screen_lines() - 1;
        let last_column = self.size.columns() - 1;
        let point = |at: Position| {
            Point::new(
                Line(at.line.min(last_line) as i32 - history as i32),
                Column(usize::from(at.column).min(last_column)),
            )
        };
        self.term.bounds_to_string(point(start), point(end))
    }

    /// Reads up to `max_lines` logical bottom lines across scrollback history
    /// and the active screen (independent of `display_offset`), trimming
    /// trailing whitespace on each line and omitting unused blank screen rows
    /// below the last non-empty line.
    pub(super) fn tail_lines(&self, max_lines: usize) -> Vec<String> {
        if max_lines == 0 {
            return Vec::new();
        }
        let grid = self.term.grid();
        let history = grid.history_size() as i32;
        let screen_lines = self.size.screen_lines() as i32;
        let cols = self.size.columns();
        let mut lines = Vec::new();
        let mut started = false;
        let mut row_idx = screen_lines - 1;
        let oldest = -history;
        while row_idx >= oldest && lines.len() < max_lines {
            let row = &grid[Line(row_idx)];
            let mut text = String::with_capacity(cols);
            for col in 0..cols {
                let cell = &row[Column(col)];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                if cell.flags.contains(Flags::HIDDEN) || cell.c == '\t' {
                    text.push(' ');
                } else {
                    text.push(cell.c);
                }
            }
            let trimmed = text.trim_end();
            if !started {
                if trimmed.is_empty() {
                    row_idx -= 1;
                    continue;
                }
                started = true;
            }
            lines.push(trimmed.to_owned());
            row_idx -= 1;
        }
        lines.reverse();
        lines
    }

    pub(super) fn bracketed_paste_enabled(&self) -> bool {
        self.term.mode().contains(TermMode::BRACKETED_PASTE)
    }

    pub(super) fn size(&self) -> Size {
        self.size
    }

    pub(super) fn resize(&mut self, size: Size) {
        self.size = size;
        // The rows can be other ones after this.
        self.view = None;
        self.term.resize(size);
        self.cached = None;
    }

    /// Positive `lines` scrolls up into the history.
    pub(super) fn scroll(&mut self, lines: i32) {
        self.term.scroll_display(Scroll::Delta(lines));
        self.events.take();
        self.cached = None;
    }

    pub(super) fn scroll_to_bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
        self.events.take();
        self.cached = None;
    }

    /// Clears saved scrollback history and returns to the bottom of the screen.
    pub(super) fn clear_scrollback(&mut self) {
        self.term.clear_screen(ClearMode::Saved);
        self.term.scroll_display(Scroll::Bottom);
        self.events.take();
        self.cached = None;
    }

    /// Scrolls the viewport so `pos.line` is visible, centered when possible.
    pub(super) fn scroll_to_position(&mut self, pos: Position) {
        let grid = self.term.grid();
        let history = grid.history_size();
        let rows = self.size.screen_lines();
        let total = history + rows;
        if total == 0 {
            return;
        }
        let target_line = pos.line.min(total - 1);
        let desired_top = target_line.saturating_sub(rows / 2).min(history);
        let desired_offset = history - desired_top;
        let current_offset = grid.display_offset();
        let delta = desired_offset as i32 - current_offset as i32;
        if delta != 0 {
            self.term.scroll_display(Scroll::Delta(delta));
            self.events.take();
            self.cached = None;
        }
    }

    /// Reads one physical row (0 = oldest line of history) with wide-character
    /// spacers omitted and each character mapped back to its inclusive grid span.
    pub(super) fn line_span(&self, line: usize) -> Option<LineSpan> {
        let grid = self.term.grid();
        let history = grid.history_size();
        let total = history + self.size.screen_lines();
        if line >= total {
            return None;
        }
        let cols = self.size.columns();
        let grid_row = &grid[Line(line as i32 - history as i32)];
        let wrapped = cols > 0 && grid_row[Column(cols - 1)].flags.contains(Flags::WRAPLINE);
        let occupied = grid_row.line_length().0.min(cols);
        let mut text = String::with_capacity(occupied);
        let mut cells = Vec::with_capacity(occupied);
        for col in 0..occupied {
            let cell = &grid_row[Column(col)];
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            let ch = if cell.flags.contains(Flags::HIDDEN) || cell.c == '\t' {
                ' '
            } else {
                cell.c
            };
            let start = Position {
                line,
                column: col as u16,
            };
            let end_col = if cell.flags.contains(Flags::WIDE_CHAR) && col + 1 < cols {
                (col + 1) as u16
            } else {
                col as u16
            };
            let end = Position {
                line,
                column: end_col,
            };
            text.push(ch);
            cells.push((start, end));
            if !cell.flags.contains(Flags::HIDDEN) && cell.c != '\t' {
                if let Some(zerowidth) = cell.zerowidth() {
                    for &zw in zerowidth {
                        text.push(zw);
                        cells.push((start, end));
                    }
                }
            }
        }
        Some(LineSpan {
            line,
            text,
            cells,
            wrapped,
        })
    }

    /// Reconstructs the full wrapped logical line containing `line`.
    pub(super) fn logical_line(&self, line: usize) -> Option<LogicalLine> {
        let grid = self.term.grid();
        let history = grid.history_size();
        let total = history + self.size.screen_lines();
        if line >= total {
            return None;
        }
        let cols = self.size.columns();
        let is_wrapped = |l: usize| -> bool {
            cols > 0
                && grid[Line(l as i32 - history as i32)][Column(cols - 1)]
                    .flags
                    .contains(Flags::WRAPLINE)
        };
        let mut start_line = line;
        while start_line > 0 && is_wrapped(start_line - 1) {
            start_line -= 1;
        }
        let mut text = String::new();
        let mut cells = Vec::new();
        let mut end_line = start_line;
        loop {
            let span = self.line_span(end_line)?;
            text.push_str(&span.text);
            cells.extend(span.cells);
            if !span.wrapped || end_line + 1 >= total {
                break;
            }
            end_line += 1;
        }
        Some(LogicalLine {
            start_line,
            end_line,
            text,
            cells,
        })
    }

    /// Searches across history and screen lines using smart-case matching
    /// (case-insensitive unless `query` contains an uppercase character).
    /// Keeps the newest [`MAX_MATCHES`], in the order of the screen.
    pub(super) fn search(&self, query: &str) -> Vec<SearchMatch> {
        let Some((needle, case_sensitive)) = bounded_needle(query) else {
            return Vec::new();
        };
        let grid = self.term.grid();
        let total = grid.history_size() + self.size.screen_lines();
        let mut matches = Vec::new();
        // From the newest line, so the work ends when there are enough.
        let mut line = total;
        while line > 0 && matches.len() < MAX_MATCHES {
            let Some(logical) = self.logical_line(line - 1) else {
                break;
            };
            line = logical.start_line;
            let room = MAX_MATCHES - matches.len();
            let in_line = matches_in(&logical, &needle, case_sensitive);
            matches.extend(in_line.into_iter().rev().take(room));
        }
        matches.reverse();
        matches
    }

    /// See [`super::Terminal::scroll_to_match`].
    pub(super) fn scroll_to_match(
        &mut self,
        query: &str,
        found: SearchMatch,
    ) -> Option<SearchMatch> {
        let (needle, case_sensitive) = bounded_needle(query)?;
        let total = self.term.grid().history_size() + self.size.screen_lines();
        // The same columns over the same number of rows.
        let shape = |m: &SearchMatch| {
            let rows = m.end.line.checked_sub(m.start.line);
            (rows, m.start.column, m.end.column)
        };
        let mut line = total.min(found.start.line.saturating_add(1));
        while line > 0 {
            let logical = self.logical_line(line - 1)?;
            line = logical.start_line;
            let now = matches_in(&logical, &needle, case_sensitive)
                .into_iter()
                .rev()
                .find(|m| m.start.line <= found.start.line && shape(m) == shape(&found));
            if let Some(now) = now {
                self.scroll_to_position(now.start);
                return Some(now);
            }
        }
        None
    }

    pub(super) fn invalidate(&mut self) {
        self.cached = None;
    }
    pub(super) fn set_exit(&mut self, status: ExitStatus) {
        self.exit = Some(status);
        self.cached = None;
    }

    pub(super) fn exit(&self) -> Option<ExitStatus> {
        self.exit
    }

    pub(super) fn snapshot(&mut self) -> Arc<Snapshot> {
        if let Some(snapshot) = &self.cached {
            return Arc::clone(snapshot);
        }
        let snapshot = Arc::new(self.build());
        self.cached = Some(Arc::clone(&snapshot));
        snapshot
    }

    fn build(&self) -> Snapshot {
        let grid = self.term.grid();
        let offset = grid.display_offset();
        let mut cells = Vec::with_capacity(self.size.screen_lines() * self.size.columns());
        let mut links = Links::default();
        for line in 0..self.size.screen_lines() {
            let row = &grid[Line(line as i32 - offset as i32)];
            cells.extend((0..self.size.columns()).map(|column| convert(&row[Column(column)])));
            for column in 0..self.size.columns() {
                if let Some(link) = row[Column(column)].hyperlink() {
                    links.add(line as u16, column as u16, link.uri());
                }
            }
        }
        let links = links.runs;
        let (above, above_cut, below) = self.outside_view();
        let mode = self.term.mode();
        let mouse_mode = if mode.contains(TermMode::MOUSE_MOTION) {
            MouseMode::Motion
        } else if mode.contains(TermMode::MOUSE_DRAG) {
            MouseMode::Drag
        } else if mode.contains(TermMode::MOUSE_REPORT_CLICK) {
            MouseMode::Click
        } else {
            MouseMode::None
        };
        Snapshot {
            size: self.size,
            cells: cells.into(),
            cursor: self.cursor(offset),
            cursor_cell: self.cursor_cell(offset),
            title: self.title.clone(),
            bells: self.bells,
            alternate_screen: mode.contains(TermMode::ALT_SCREEN),
            bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
            application_cursor: mode.contains(TermMode::APP_CURSOR),
            mouse_mode,
            sgr_mouse: mode.contains(TermMode::SGR_MOUSE),
            alternate_scroll: mode.contains(TermMode::ALTERNATE_SCROLL),
            keyboard_flags: self.keyboard.active(),
            history: grid.history_size(),
            scroll_offset: offset,
            exit: self.exit,
            links,
            above: above.into(),
            above_cut,
            below: below.into(),
        }
    }

    /// `above`, `above_cut` and `below` of a [`Snapshot`].
    fn outside_view(&self) -> (Vec<Cell>, bool, Vec<Cell>) {
        let grid = self.term.grid();
        let columns = self.size.columns();
        let top = -(grid.display_offset() as i32);
        let bottom = top + self.size.screen_lines() as i32 - 1;
        let topmost = -(grid.history_size() as i32);
        let wraps = |line: i32| {
            grid[Line(line)][Column(columns - 1)]
                .flags
                .contains(Flags::WRAPLINE)
        };
        let row =
            |line: i32| (0..columns).map(move |column| convert(&grid[Line(line)][Column(column)]));

        let mut first = top;
        while first > topmost && top - first < OUTSIDE_ROWS && wraps(first - 1) {
            first -= 1;
        }
        let above_cut = first > topmost && wraps(first - 1);
        let above = (first..top).flat_map(row).collect();

        let mut below = Vec::new();
        for line in bottom + 1..self.size.screen_lines() as i32 {
            below.extend(row(line));
            if !wraps(line - 1) || line - bottom > OUTSIDE_ROWS {
                break;
            }
        }
        (above, above_cut, below)
    }

    fn cursor(&self, offset: usize) -> Option<Cursor> {
        let cursor = self.term.renderable_content().cursor;
        let shape = match cursor.shape {
            ansi::CursorShape::Block => CursorShape::Block,
            ansi::CursorShape::HollowBlock => CursorShape::HollowBlock,
            ansi::CursorShape::Beam => CursorShape::Bar,
            ansi::CursorShape::Underline => CursorShape::Underline,
            ansi::CursorShape::Hidden => return None,
        };
        let (column, row) = self.cursor_cell(offset)?;
        Some(Cursor {
            column,
            row,
            shape,
            blinking: self.term.cursor_style().blinking,
        })
    }

    fn cursor_cell(&self, offset: usize) -> Option<(u16, u16)> {
        let point = self.term.renderable_content().cursor.point;
        let row = usize::try_from(point.line.0 + offset as i32).ok()?;
        (row < self.size.screen_lines()).then_some((point.column.0 as u16, row as u16))
    }
}

/// The most runs of one screen that carry an address, and the longest one.
const MAX_LINKS: usize = 256;
const MAX_LINK_URI: usize = 2048;

/// The linked stretches of the rows in view, gathered cell by cell.
#[derive(Default)]
struct Links {
    runs: Vec<LinkRun>,
    addressed: usize,
    /// The address of the last run, also when it was not kept, and where the
    /// cell's copy of it is: the cells of one link share it.
    last: String,
    last_at: usize,
}

impl Links {
    fn add(&mut self, row: u16, column: u16, uri: &str) {
        if let Some(run) = self.runs.last_mut() {
            let same = self.last_at == uri.as_ptr() as usize || self.last == uri;
            if run.row == row && run.end + 1 == column && same {
                self.last_at = uri.as_ptr() as usize;
                run.end = column;
                return;
            }
        }
        uri.clone_into(&mut self.last);
        self.last_at = uri.as_ptr() as usize;
        // Over a limit the run stays, without an address: the cells are still
        // a link, and must not be read as the text they show.
        let kept = uri.len() <= MAX_LINK_URI && self.addressed < MAX_LINKS;
        self.addressed += usize::from(kept);
        self.runs.push(LinkRun {
            row,
            start: column,
            end: column,
            uri: if kept { uri.to_owned() } else { String::new() },
        });
    }
}

/// The most rows of a wrapped line that a [`Snapshot`] holds past either edge
/// of the view.
const OUTSIDE_ROWS: i32 = 64;

fn convert(cell: &TermCell) -> Cell {
    let mut flags = CellFlags::NONE;
    for (from, to) in [
        (Flags::BOLD, CellFlags::BOLD),
        (Flags::ALL_UNDERLINES, CellFlags::UNDERLINE),
        (Flags::INVERSE, CellFlags::INVERSE),
        (Flags::WIDE_CHAR, CellFlags::WIDE),
        (Flags::DIM, CellFlags::DIM),
        (Flags::ITALIC, CellFlags::ITALIC),
        (Flags::STRIKEOUT, CellFlags::STRIKETHROUGH),
        (Flags::WRAPLINE, CellFlags::WRAPLINE),
    ] {
        if cell.flags.intersects(from) {
            flags |= to;
        }
    }
    // Nor is the blank that stays in the last column when a wide character
    // does not fit there.
    let character = if cell
        .flags
        .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
    {
        '\0'
    } else if cell.flags.contains(Flags::HIDDEN) || cell.c == '\t' {
        ' '
    } else {
        cell.c
    };
    // Concealed text reads as a blank. An empty `extra` tells it from one.
    let extra = if cell.flags.contains(Flags::HIDDEN) && !matches!(cell.c, ' ' | '\t') {
        Some(Arc::<str>::from(""))
    } else if cell
        .flags
        .intersects(Flags::WIDE_CHAR_SPACER | Flags::HIDDEN)
        || cell.c == '\t'
    {
        None
    } else {
        cell.zerowidth()
            .filter(|chars| !chars.is_empty())
            .map(|chars| Arc::<str>::from(chars.iter().copied().collect::<String>()))
    };
    Cell {
        character,
        extra,
        foreground: color(cell.fg),
        background: color(cell.bg),
        flags,
    }
}

fn color(color: TermColor) -> Color {
    match color {
        TermColor::Spec(rgb) => Color::Rgb(rgb.r, rgb.g, rgb.b),
        TermColor::Indexed(index) => Color::Indexed(index),
        TermColor::Named(name) => {
            let index = name as usize;
            let dim = NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize;
            if index < 16 {
                Color::Indexed(index as u8)
            } else if dim.contains(&index) {
                Color::Indexed((index - NamedColor::DimBlack as usize) as u8)
            } else {
                Color::Default
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::Size;

    #[test]
    fn keyboard_stack_overflow_modes_and_zerowidth_snapshot_edges() {
        let mut ks = KeyboardStack::default();
        // Set on empty stack (mode 1 and 2 push; mode 3 and unknown mode 9 are no-ops).
        ks.set(0, 9, Some(10));
        ks.set(1, 3, Some(10));
        ks.set(1, 2, Some(10));
        assert_eq!(ks.active(), KeyboardFlags::DISAMBIGUATE);
        ks.pop(1);
        assert_eq!(ks.active(), KeyboardFlags::NONE);
        ks.set(1, 1, Some(10));
        assert_eq!(ks.active(), KeyboardFlags::DISAMBIGUATE);
        // Push past KEYBOARD_STACK_LIMIT to exercise eviction.
        for i in 0..20 {
            ks.push(1, Some(i));
        }
        ks.push(0, Some(99));
        assert_eq!(ks.active(), KeyboardFlags::NONE);

        // Screen with combining zerowidth mark (`e\u{0301}`), title set + reset, and total_lines.
        let mut screen = Screen::new(
            Size {
                columns: 20,
                rows: 4,
            },
            10,
            None,
        );
        let mut parser = Parser::default();
        screen.advance(
            &mut parser,
            b"\x1b]0;my-title\x07e\xcc\x81 hello\r\n",
            || None,
            || (0, true),
        );
        let snap = screen.snapshot();
        assert_eq!(snap.title.as_deref(), Some("my-title"));
        assert!(screen.size.total_lines() >= 4);
        assert!(screen.tail_lines(4).join("\n").contains("hello"));
        let text = screen.text_between(
            Position { line: 0, column: 0 },
            Position { line: 0, column: 6 },
        );
        assert!(text.contains("e\u{0301}"));
        EventListener::send_event(&screen.events, Event::ResetTitle);
        screen.cached = None;
        let _ = screen.handle_events();
        let snap2 = screen.snapshot();
        assert!(snap2.title.is_none());
    }

    /// Rows 3 to 8 scroll, the ones around them stand still.
    const PART: &str = "\x1b[3;8r\x1b[8;1H";

    /// A screen of 10 rows with lines from 1 to `lines`, as after `echo`.
    fn printed(lines: usize, scrollback: usize) -> (Screen, Parser) {
        let size = Size {
            columns: 20,
            rows: 10,
        };
        let mut screen = Screen::new(size, scrollback, None);
        let mut parser = Parser::default();
        let text: String = (1..=lines).map(|line| format!("line {line}\r\n")).collect();
        print(&mut screen, &mut parser, &text);
        (screen, parser)
    }

    fn print(screen: &mut Screen, parser: &mut Parser, text: &str) {
        screen.advance(parser, text.as_bytes(), || None, || (0, true));
    }

    /// The history, how far the view is scrolled up, and its first two rows.
    fn view(screen: &mut Screen) -> (usize, usize, [String; 2]) {
        let now = screen.snapshot();
        let rows = [now.row_text(0), now.row_text(1)];
        (now.history, now.scroll_offset, rows)
    }

    fn lines(first: usize) -> [String; 2] {
        [format!("line {first}"), format!("line {}", first + 1)]
    }

    #[test]
    fn a_view_keeps_its_lines_while_a_part_of_the_screen_scrolls() {
        // The history has room, or it is full.
        for (count, scrollback, history) in [(15, 100, 6), (15, 6, 6), (40, 6, 6)] {
            let (mut screen, mut parser) = printed(count, scrollback);
            screen.scroll(2);
            let before = view(&mut screen);
            assert_eq!(before, (history, 2, lines(count - 10)));
            // One at a time, and more than the history in one piece.
            for text in ["one\n".to_owned(), "more\n".repeat(3000)] {
                print(&mut screen, &mut parser, &format!("{PART}{text}"));
                assert_eq!(view(&mut screen), before, "{count} lines, {scrollback}");
            }
            // Lines that are deleted below the top scroll the rest too.
            print(&mut screen, &mut parser, "\x1b[r\x1b[4;1H\x1b[5M\x1b[5M");
            assert_eq!(view(&mut screen), before, "{count} lines, {scrollback}");
        }
    }

    #[test]
    fn a_view_keeps_its_lines_when_a_part_and_the_whole_screen_scroll_together() {
        let whole = "\x1b[r\x1b[10;1H\n\n\n";
        for scrollback in [100, 6] {
            let (mut screen, mut parser) = printed(15, scrollback);
            screen.scroll(2);
            let part = "part\n".repeat(50);
            print(&mut screen, &mut parser, &format!("{PART}{part}{whole}"));
            // Three lines went into the history, so the view is three further up.
            let history = scrollback.min(9);
            assert_eq!(view(&mut screen), (history, 5, lines(5)), "{scrollback}");
        }
    }

    #[test]
    fn a_view_whose_lines_left_the_history_shows_the_oldest_ones() {
        let (mut screen, mut parser) = printed(15, 6);
        screen.scroll(5);
        assert_eq!(view(&mut screen), (6, 5, lines(2)));
        let whole = "\n".repeat(4);
        print(
            &mut screen,
            &mut parser,
            &format!("{PART}x\n\x1b[r\x1b[10;1H{whole}"),
        );
        assert_eq!(view(&mut screen), (6, 6, lines(5)));
    }

    #[test]
    fn a_view_does_not_take_a_new_line_for_its_own() {
        // The rows of the grid are used again after about a thousand lines, and
        // one of these counts puts the row of the view back where it was.
        for count in 1000..1030 {
            let (mut screen, mut parser) = printed(15, 6);
            screen.scroll(2);
            print(&mut screen, &mut parser, &"new\r\n".repeat(count));
            let new = ["new".to_owned(), "new".to_owned()];
            assert_eq!(view(&mut screen), (6, 6, new), "{count}");
        }
    }

    #[test]
    fn a_view_keeps_its_place_among_lines_that_are_all_the_same() {
        for line in ["", "GET / 200"] {
            // The history has room, or it is full.
            for scrollback in [100, 6] {
                let size = Size {
                    columns: 20,
                    rows: 10,
                };
                let mut screen = Screen::new(size, scrollback, None);
                let mut parser = Parser::default();
                print(&mut screen, &mut parser, &format!("{line}\r\n").repeat(40));
                screen.scroll(2);
                let part = format!("{PART}{}", format!("{line}\r\n").repeat(50));
                print(&mut screen, &mut parser, &part);
                let history = scrollback.min(31);
                let rows = [line.to_owned(), line.to_owned()];
                assert_eq!(view(&mut screen), (history, 2, rows.clone()), "{line:?}");
                print(
                    &mut screen,
                    &mut parser,
                    &format!("{part}\x1b[r\x1b[10;1H\n"),
                );
                let history = scrollback.min(32);
                assert_eq!(view(&mut screen), (history, 3, rows), "{line:?}");
            }
        }
    }

    /// The row above a wide character that did not fit at its end carries a sign
    /// of it, and loses it when the character is overwritten.
    #[test]
    fn a_view_keeps_its_lines_when_a_wide_character_below_its_top_is_overwritten() {
        for scrollback in [100, 6] {
            for column in [1, 2] {
                let size = Size {
                    columns: 21,
                    rows: 10,
                };
                let mut screen = Screen::new(size, scrollback, None);
                let mut parser = Parser::default();
                let text = format!(
                    "{}{}\r\n{}",
                    "a\r\n".repeat(5),
                    "終".repeat(11),
                    "b\r\n".repeat(8)
                );
                print(&mut screen, &mut parser, &text);
                screen.scroll(1);
                let before = view(&mut screen);
                let rows = ["終".repeat(10), "終".to_owned()];
                assert_eq!(before, (6, 1, rows));
                // The wide character is in the top row of the screen itself.
                let over = format!("\x1b[1;{column}Hx\x1b[10;1H\n");
                print(&mut screen, &mut parser, &over);
                let (history, offset, rows) = view(&mut screen);
                assert_eq!((history, offset), (scrollback.min(7), 2), "{column}");
                assert_eq!(rows[0], before.2[0], "{column}");
            }
        }
    }

    #[test]
    fn a_view_keeps_its_lines_with_each_way_to_scroll() {
        let around = format!("{PART}part\n\x1b[6npart\n\x1b[6n\x1b[r\x1b[10;1H\n\x1b[6n\n");
        // What is printed, and how many lines go into the history.
        for (text, more) in [
            // Up by a command: the whole screen, and a part of it.
            ("\x1b[2S", 2),
            ("\x1b[3;8r\x1b[2S", 0),
            // Down: back over the top row, and lines put in.
            ("\x1b[1;1H\x1bM\x1bM", 0),
            ("\x1b[3;8r\x1b[3;1H\x1bM", 0),
            ("\x1b[1;1H\x1b[3L", 0),
            ("\x1b[4;1H\x1b[3L", 0),
            ("\x1b[2T", 0),
            // Questions of the program in the middle cut the output in pieces.
            (around.as_str(), 2),
        ] {
            let (mut screen, mut parser) = printed(15, 100);
            screen.scroll(2);
            print(&mut screen, &mut parser, text);
            assert_eq!(
                view(&mut screen),
                (6 + more, 2 + more, lines(5)),
                "{text:?}"
            );
        }
        // Without a history there is nothing to scroll up to.
        let (mut screen, mut parser) = printed(15, 0);
        screen.scroll(2);
        print(
            &mut screen,
            &mut parser,
            &format!("{PART}{}", "x\n".repeat(50)),
        );
        let now = screen.snapshot();
        assert_eq!((now.history, now.scroll_offset), (0, 0));
    }

    #[test]
    fn a_view_keeps_its_lines_when_the_size_changes_on_the_other_screen() {
        for size in [(20, 6), (30, 6), (30, 10), (20, 12), (30, 12), (12, 8)] {
            for other in [true, false] {
                let (columns, rows) = size;
                let (mut screen, mut parser) = printed(40, 100);
                screen.scroll(5);
                let before = view(&mut screen);
                assert_eq!(before, (31, 5, lines(27)));
                if other {
                    print(&mut screen, &mut parser, "\x1b[?1049h");
                }
                screen.resize(Size { columns, rows });
                if other {
                    print(&mut screen, &mut parser, "\x1b[?1049l");
                }
                let after = view(&mut screen);
                assert_eq!(after.2, before.2, "{size:?}, {other}: {after:?}");
                // The next output starts from there.
                print(&mut screen, &mut parser, "\x1b[2;3r\x1b[3;1Hx\nx\n");
                assert_eq!(view(&mut screen), after, "{size:?}, {other}");
            }
        }
    }

    #[test]
    fn a_view_keeps_its_lines_over_a_synchronized_update_and_the_other_screen() {
        let part = format!("{PART}{}", "part\n".repeat(50));
        let (mut screen, mut parser) = printed(15, 100);
        screen.scroll(2);
        let before = view(&mut screen);

        // An update that the program ends, and one that runs out of time.
        print(&mut screen, &mut parser, "\x1b[?2026h");
        print(&mut screen, &mut parser, &part);
        print(&mut screen, &mut parser, "\x1b[?2026l");
        assert_eq!(view(&mut screen), before);
        print(&mut screen, &mut parser, &format!("\x1b[?2026h{part}"));
        assert_eq!(view(&mut screen), before);
        screen.end_sync(&mut parser);
        assert_eq!(view(&mut screen), before);

        // To the other screen and back, in the same piece as the scrolling.
        print(&mut screen, &mut parser, &format!("{part}\x1b[?1049h"));
        assert_eq!(view(&mut screen).1, 0);
        print(&mut screen, &mut parser, &part);
        assert_eq!(view(&mut screen).1, 0);
        print(&mut screen, &mut parser, "\x1b[?1049l");
        assert_eq!(view(&mut screen), before);
    }

    #[test]
    fn a_view_stays_inside_the_history_when_the_size_or_the_history_changes() {
        let part = format!("{PART}{}", "part\n".repeat(50));
        let sizes = [(20, 14), (20, 4), (7, 10), (3, 3), (60, 30), (20, 10)];
        for with_size in [false, true] {
            let (mut screen, mut parser) = printed(40, 100);
            for (columns, rows) in sizes {
                screen.scroll(3);
                print(&mut screen, &mut parser, &part);
                // On the other screen the size of both changes.
                print(&mut screen, &mut parser, &format!("{part}\x1b[?1049h"));
                if with_size {
                    screen.resize(Size { columns, rows });
                }
                print(&mut screen, &mut parser, "\x1b[?1049l");
                if with_size {
                    screen.resize(Size {
                        columns: 20,
                        rows: 10,
                    });
                }
                let now = screen.snapshot();
                assert!(now.scroll_offset <= now.history, "{columns}x{rows}");
            }
        }
        for clear in ["\x1b[3J", "\x1bc", "\x1b[2J\x1b[3J"] {
            let (mut screen, mut parser) = printed(40, 100);
            screen.scroll(3);
            print(&mut screen, &mut parser, &format!("{part}{clear}{part}"));
            assert_eq!(view(&mut screen).1, 0, "{clear:?}");
        }
        let (mut screen, mut parser) = printed(40, 100);
        screen.scroll(3);
        print(&mut screen, &mut parser, &part);
        screen.clear_scrollback();
        print(&mut screen, &mut parser, &part);
        assert_eq!((view(&mut screen).0, view(&mut screen).1), (0, 0));
    }
}
