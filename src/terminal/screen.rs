//! Screen state. The only file that knows the `alacritty_terminal` types.

use std::sync::{Arc, Mutex, PoisonError};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::{Cell as TermCell, Flags};
use alacritty_terminal::term::{Config, Osc52, Term, TermMode};
use alacritty_terminal::vte::ansi::{self, Color as TermColor, NamedColor, Rgb};

use super::snapshot::{
    Cell, CellFlags, Color, Cursor, CursorShape, DefaultColors, ExitStatus, Position, Size,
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

pub(super) struct Screen {
    term: Term<Events>,
    events: Events,
    size: Size,
    title: Option<Arc<str>>,
    bells: u64,
    exit: Option<ExitStatus>,
    pub records: Records,
    /// The status that was last passed on.
    told: Option<ProgramStatus>,
    colors: Option<DefaultColors>,
    /// The last snapshot. `None` after a change.
    cached: Option<Arc<Snapshot>>,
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
            told: None,
            colors,
            cached: None,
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
    ) -> Vec<u8> {
        let mut replies = Vec::new();
        while !bytes.is_empty() {
            // Up to the end of a sequence, so that its answer keeps its place
            // among those of the terminal.
            let (count, signal) = parser.status.read(bytes);
            parser.ansi.advance(&mut self.term, &bytes[..count]);
            self.cached = None;
            replies.extend(self.handle_events());
            match signal {
                Some(Signal::Query) => replies.extend_from_slice(status::REPLY),
                Some(Signal::Report(report)) => self.records.apply(report, sender()),
                Some(Signal::Prompt) => self.records.end_of_work(),
                Some(Signal::Reset) => self.records.reset(),
                None => {}
            }
            bytes = &bytes[count..];
        }
        replies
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
        parser.ansi.stop_sync(&mut self.term);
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

    pub(super) fn size(&self) -> Size {
        self.size
    }

    pub(super) fn resize(&mut self, size: Size) {
        self.size = size;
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
        for line in 0..self.size.screen_lines() {
            let row = &grid[Line(line as i32 - offset as i32)];
            cells.extend((0..self.size.columns()).map(|column| convert(&row[Column(column)])));
        }
        let mode = self.term.mode();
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
            history: grid.history_size(),
            scroll_offset: offset,
            exit: self.exit,
        }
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
    ] {
        if cell.flags.intersects(from) {
            flags |= to;
        }
    }
    let character = if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
        '\0'
    } else if cell.flags.contains(Flags::HIDDEN) || cell.c == '\t' {
        ' '
    } else {
        cell.c
    };
    Cell {
        character,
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
