//! The session that runs a real program: its terminal, what the window shows
//! of it, and the keyboard, pointer and clipboard that drive it.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use surface::{
    CellGrid, CellGridFit, CellMetrics, Color, FontFamily, Insets, Length, Node, Rect, Role, Style,
};
use surface_app::{
    CursorStyle, Key, KeyPress, Modifiers, PointDrag, PointDragSession, Queue, ScrollInput, View,
};
use surface_platform::Clipboard;
use weave_desktop::{action, Action};

use crate::cells::{self, Selection};
use crate::terminal::{
    DefaultColors, ExitStatus, Position, ProgramStatus, Snapshot, SpawnOptions, Terminal,
    INPUT_LIMIT,
};
use crate::transport::{InProcessTransport, SessionTransport};
use crate::{folder, git_head, input, look, wake};

/// The least time between two wakes for a changed status of a program.
const STATUS_INTERVAL: Duration = Duration::from_millis(100);
/// The bytes that mark a bracketed paste.
const PASTE_MARKS: usize = 12;

/// Names a session for as long as it lives. It does not change when a tab
/// moves.
pub(crate) type SessionId = u64;

/// The IDs of the nodes of one session.
struct NodeIds {
    area: String,
    /// The node that Surface fits the grid to.
    grid: String,
    /// The node that holds the keyboard focus of the terminal.
    input: String,
    /// The node that takes the pointer and the wheel.
    screen: String,
}

impl NodeIds {
    fn new(session: SessionId) -> Self {
        Self {
            area: format!("terminal-{session}"),
            grid: format!("terminal-grid-{session}"),
            input: format!("terminal-input-{session}"),
            screen: format!("terminal-screen-{session}"),
        }
    }
}

type V = View<Action>;

/// What the window shows. It changes only through [`Live`].
struct Shown {
    snapshot: Arc<Snapshot>,
    grid: Option<CellGrid>,
    selection: Option<Selection>,
    /// Where the drag that goes on now started: the point in the window, and
    /// the cell it was on then. Output can move the text under the point.
    anchor: Option<((f32, f32), Position)>,
    /// The size of a cell, known after the first layout.
    cell: CellMetrics,
    /// Wheel movement that did not add up to a line yet, in pixels.
    wheel: f32,
    /// Number of times `CellGrid` was rebuilt after initial creation.
    redraws: u64,
}

impl Shown {
    fn new(snapshot: Arc<Snapshot>) -> Self {
        Self {
            grid: cells::grid(&snapshot, None),
            snapshot,
            selection: None,
            anchor: None,
            cell: CellMetrics {
                width: look::FONT_SIZE * 0.6,
                height: look::LINE_HEIGHT,
            },
            wheel: 0.,
            redraws: 0,
        }
    }

    fn redraw(&mut self) {
        self.grid = cells::grid(&self.snapshot, self.selection);
        self.redraws += 1;
    }
}

pub(crate) struct Live {
    ids: NodeIds,
    /// The window shows this session. Output of a hidden one wakes nobody.
    visible: Arc<AtomicBool>,
    /// Where the shell is, as last read.
    folder: Arc<Mutex<PathBuf>>,
    /// The git branch of `folder`, as last read without spawning subprocesses.
    branch: Arc<Mutex<Option<String>>>,
    transport: Arc<dyn SessionTransport>,
    shown: RefCell<Shown>,
    clipboard: Clipboard,
    drag: PointDragSession,
    queue: RefCell<Option<Queue<Action>>>,
}

fn rgb(color: Color) -> (u8, u8, u8) {
    (color.0, color.1, color.2)
}

impl Live {
    /// Starts the program of `session`. `wake` runs on the I/O thread of the
    /// terminal, or a little later on a thread of its own, and gets
    /// `session`: about 60 times a second at most for output of a visible
    /// session, once more when the program ends, and when the shell is in
    /// another folder or a program reports another status, visible or not.
    pub fn start(
        session: SessionId,
        mut options: SpawnOptions,
        clipboard: Clipboard,
        wake: impl Fn(SessionId) + Send + Sync + 'static,
    ) -> Result<Rc<Self>, String> {
        options.colors = Some(DefaultColors {
            foreground: rgb(look::TERMINAL_FOREGROUND),
            background: rgb(look::TERMINAL_BACKGROUND),
        });
        let limiter = |error| format!("cannot start a thread: {error}");
        let wake = Arc::new(wake);
        // The system reports a folder with its links resolved.
        let start = std::fs::canonicalize(&options.cwd).unwrap_or_else(|_| options.cwd.clone());
        let start_branch = git_head::branch_for(&start);
        let folder = Arc::new(Mutex::new(start));
        let branch = Arc::new(Mutex::new(start_branch));
        let pid = Arc::new(AtomicU32::new(0));
        // Reads the folder and git HEAD of the shell, and wakes only when
        // either changed. The last output is followed by a read, so a `cd` or
        // `git checkout` is not missed.
        let names = wake::Limiter::new(folder::INTERVAL, {
            let (wake, folder, branch, pid) = (
                Arc::clone(&wake),
                Arc::clone(&folder),
                Arc::clone(&branch),
                Arc::clone(&pid),
            );
            move || {
                // Held over the read, so that an older read cannot win.
                let mut last = folder.lock().unwrap_or_else(PoisonError::into_inner);
                let Some(now) = folder::of_process(pid.load(Ordering::SeqCst)) else {
                    return;
                };
                let next_branch = git_head::branch_for(&now);
                let mut last_branch = branch.lock().unwrap_or_else(PoisonError::into_inner);
                if *last != now || *last_branch != next_branch {
                    *last = now;
                    *last_branch = next_branch;
                    drop(last_branch);
                    drop(last);
                    wake(session);
                }
            }
        })
        .map_err(limiter)?;
        let statuses = wake::Limiter::new(STATUS_INTERVAL, {
            let wake = Arc::clone(&wake);
            move || wake(session)
        })
        .map_err(limiter)?;
        let wakes = wake::Limiter::new(wake::INTERVAL, move || wake(session)).map_err(limiter)?;
        let wakes = Arc::new(wakes);
        let ended = Arc::clone(&wakes);
        let visible = Arc::new(AtomicBool::new(true));
        let seen = Arc::clone(&visible);
        // The terminal stays quiet after a wake until a snapshot is taken,
        // so a hidden session is silent from its first output on.
        let terminal = Terminal::spawn_watched(
            options,
            move || {
                if seen.load(Ordering::SeqCst) {
                    wakes.request();
                }
            },
            move |process| {
                pid.store(process, Ordering::SeqCst);
                names.request();
            },
            move || ended.request(),
            move || statuses.request(),
        )
        .map_err(|error| error.to_string())?;
        let transport: Arc<dyn SessionTransport> = Arc::new(InProcessTransport::new(terminal));
        Ok(Self::from_transport(
            session, visible, folder, branch, transport, clipboard,
        ))
    }

    /// Constructs a [`Live`] view handle backed by any [`SessionTransport`].
    pub fn from_transport(
        session: SessionId,
        visible: Arc<AtomicBool>,
        folder: Arc<Mutex<PathBuf>>,
        branch: Arc<Mutex<Option<String>>>,
        transport: Arc<dyn SessionTransport>,
        clipboard: Clipboard,
    ) -> Rc<Self> {
        let shown = RefCell::new(Shown::new(transport.snapshot()));
        Rc::new(Self {
            ids: NodeIds::new(session),
            visible,
            folder,
            branch,
            transport,
            shown,
            clipboard,
            drag: PointDragSession::new(),
            queue: RefCell::new(None),
        })
    }

    #[allow(dead_code)]
    pub fn transport(&self) -> &Arc<dyn SessionTransport> {
        &self.transport
    }

    pub fn attach(&self, queue: Queue<Action>) {
        *self.queue.borrow_mut() = Some(queue);
    }

    /// Says whether the window shows this session. A session that comes into
    /// view takes the output that arrived while it was hidden.
    pub fn set_visible(&self, visible: bool) {
        if !self.visible.swap(visible, Ordering::SeqCst) && visible {
            self.refresh();
        }
    }

    /// The process id of the shell running in this session, if known.
    pub fn pid(&self) -> Option<u32> {
        self.transport.pid()
    }

    /// How the program ended. Reads transport state directly so hidden tabs
    /// do not need to rebuild a `CellGrid` just to report an exit.
    pub fn exit(&self) -> Option<ExitStatus> {
        self.transport.program_status().0
    }

    /// Reads both exit status and OSC 7501 program status in one transport call.
    pub fn program_status(&self) -> (Option<ExitStatus>, Option<ProgramStatus>) {
        self.transport.program_status()
    }

    /// Updates cached folder and git branch (used when backed by `hangard`).
    pub fn update_location(&self, folder: PathBuf, branch: Option<String>) {
        *self.folder.lock().unwrap_or_else(PoisonError::into_inner) = folder;
        *self.branch.lock().unwrap_or_else(PoisonError::into_inner) = branch;
    }

    #[cfg(test)]
    pub(crate) fn redraw_count(&self) -> u64 {
        self.shown.borrow().redraws
    }

    /// What the program reports of itself.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn status(&self) -> Option<ProgramStatus> {
        self.transport.program_status().1
    }

    /// The folder the shell is in, or was in when it could last be read.
    pub fn folder(&self) -> PathBuf {
        self.folder
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The git branch of the shell's folder, if any.
    pub fn branch(&self) -> Option<String> {
        self.branch
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The columns and rows of the terminal.
    pub fn size(&self) -> (u16, u16) {
        let size = self.shown.borrow().snapshot.size;
        (size.columns, size.rows)
    }

    /// Ends the program without waiting for it.
    pub fn end(&self) {
        self.transport.terminate();
    }

    /// Waits until a program that was told to end is gone.
    pub fn wait_for_end(&self) {
        self.transport.wait();
    }

    /// Asks for the keyboard focus, when the terminal is in the next view.
    pub fn focus(&self) {
        if let Some(queue) = &*self.queue.borrow() {
            queue.focus(&self.ids.input);
        }
    }

    pub fn grid_id(&self) -> &str {
        &self.ids.grid
    }

    /// Takes the screen as it is now.
    pub fn refresh(&self) {
        let snapshot = self.transport.snapshot();
        let mut shown = self.shown.borrow_mut();
        if !Arc::ptr_eq(&snapshot, &shown.snapshot) {
            shown.snapshot = snapshot;
            shown.redraw();
        }
    }

    /// Resizes the program to the cells that fit. Returns true when the view
    /// must be built again.
    pub fn fit(&self, fit: CellGridFit) -> bool {
        let side = |count: u32| u16::try_from(count).unwrap_or(u16::MAX);
        let px = |value: f32| value.round().clamp(0.0, f32::from(u16::MAX)) as u16;
        self.shown.borrow_mut().cell = fit.cell;
        let before = self.shown.borrow().snapshot.size;
        if let Err(error) = self.transport.resize(
            side(fit.columns),
            side(fit.rows),
            px(fit.cell.width),
            px(fit.cell.height),
        ) {
            eprintln!("hangar: cannot resize the terminal: {error}");
        }
        self.refresh();
        let changed = self.shown.borrow().snapshot.size != before;
        if changed {
            let mut shown = self.shown.borrow_mut();
            shown.selection = None;
            shown.anchor = None;
            shown.redraw();
        }
        changed
    }

    /// Sends what the user typed: the view returns to the bottom and the
    /// selection goes away.
    fn send(&self, bytes: &[u8]) {
        self.transport.acknowledge_status();
        // A program that ended or stopped reading takes no input.
        if self.transport.write_user(bytes).is_err() {
            return;
        }
        let (scrolled, selected) = {
            let shown = self.shown.borrow();
            (shown.snapshot.scroll_offset > 0, shown.selection.is_some())
        };
        if selected {
            let mut shown = self.shown.borrow_mut();
            shown.selection = None;
            shown.redraw();
        }
        if scrolled {
            self.transport.scroll_to_bottom();
            self.refresh();
        }
    }

    pub fn copy(&self) {
        let selection = self.shown.borrow().selection;
        let Some(selection) = selection else {
            return;
        };
        let (start, end) = selection.ordered();
        let text = self.transport.text_between(start, end);
        if text.is_empty() {
            return;
        }
        if let Err(error) = self.clipboard.set_text(&text) {
            eprintln!("hangar: {error}");
        }
    }

    pub fn paste(&self) {
        match self.clipboard.get_text() {
            Ok(Some(text)) => self.paste_text(&text),
            Ok(None) => {}
            Err(error) => eprintln!("hangar: {error}"),
        }
    }

    /// Sends `text` to the terminal using bracketed paste when the program
    /// enabled it, respecting `INPUT_LIMIT`.
    pub fn paste_text(&self, text: &str) {
        if text.is_empty() {
            return;
        }
        if text.len() > INPUT_LIMIT - PASTE_MARKS {
            eprintln!(
                "hangar: not pasted: {} bytes are more than the {INPUT_LIMIT} a paste takes",
                text.len()
            );
            return;
        }
        let bracketed = self.shown.borrow().snapshot.bracketed_paste;
        self.send(&input::paste(text, bracketed));
    }

    /// What a key press does, or `None` when it is not for the terminal.
    pub fn key(self: &Rc<Self>, press: &KeyPress) -> Option<Action> {
        let command = Modifiers {
            meta: true,
            ..Modifiers::default()
        };
        let live = Rc::clone(self);
        if press.modifiers == command {
            return match &press.key {
                Key::Character(c) if c.eq_ignore_ascii_case("c") => {
                    Some(action(move || live.copy()))
                }
                Key::Character(c) if c.eq_ignore_ascii_case("v") => {
                    Some(action(move || live.paste()))
                }
                _ => None,
            };
        }
        let (application_cursor, keyboard_flags) = {
            let shown = self.shown.borrow();
            (
                shown.snapshot.application_cursor,
                shown.snapshot.keyboard_flags,
            )
        };
        let bytes = input::encode(press, application_cursor, keyboard_flags)?;
        Some(action(move || live.send(&bytes)))
    }

    /// Text that was typed or that an input method committed.
    pub fn text(&self, text: &str) {
        if !text.is_empty() {
            self.send(&input::paste(text, false));
        }
    }

    /// A tap or a drag on the screen. `bounds` are those of the screen.
    pub fn pointer(&self, drag: PointDrag, bounds: Rect) {
        let mut shown = self.shown.borrow_mut();
        let at = |shown: &Shown, point: (f32, f32)| {
            let (row, column) = cells::cell_at(
                &shown.snapshot,
                shown.cell,
                point.0 - bounds.x,
                point.1 - bounds.y,
            );
            cells::position(&shown.snapshot, row, column)
        };
        let (origin, position, goes_on) = match drag {
            PointDrag::Move { origin, position } => (origin, Some(position), true),
            PointDrag::End { origin, position } => (origin, Some(position), false),
            PointDrag::Tap { origin, .. } => (origin, None, false),
            _ => {
                shown.anchor = None;
                return;
            }
        };
        let selection = position.map(|position| {
            // Surface does not report the press itself, so the first move
            // of a drag fixes the cell it started on.
            let anchor = match shown.anchor {
                Some((point, anchor)) if point == origin => anchor,
                _ => at(&shown, origin),
            };
            let head = at(&shown, position);
            Selection { anchor, head }
        });
        shown.anchor = selection
            .filter(|_| goes_on)
            .map(|selection| (origin, selection.anchor));
        if selection != shown.selection {
            shown.selection = selection;
            shown.redraw();
        }
        drop(shown);
        // A drag keeps the focus it had, which may be a tab or the filter.
        self.focus();
    }

    /// Moves through the history. `pixels` is positive towards the bottom.
    pub fn wheel(&self, pixels: f32) {
        let lines = {
            let mut shown = self.shown.borrow_mut();
            shown.wheel -= pixels;
            let lines = (shown.wheel / shown.cell.height).trunc();
            shown.wheel -= lines * shown.cell.height;
            lines as i32
        };
        if lines != 0 {
            self.transport.scroll(lines);
            self.refresh();
        }
    }

    /// The terminal area: the grid, the input at the cursor over it, and on
    /// top the layer that takes the pointer.
    pub fn view(self: &Rc<Self>, on_terminal_focus: impl Fn() + 'static) -> V {
        let on_terminal_focus = Rc::new(on_terminal_focus);
        let shown = self.shown.borrow();
        let fill = Insets::all(0.);
        let mut children = Vec::new();
        if let Some(grid) = &shown.grid {
            // The label is what a screen reader and a test read.
            let node = Node::new(Role::Group, grid.text())
                .id(&self.ids.grid)
                .cell_grid(grid.clone())
                .styled(Style::column().grow(1.));
            children.push(View::new(node));
        }
        children.push(self.input_view(&shown));

        let pointer = Rc::clone(self);
        let wheel = Rc::clone(self);
        let screen = Node::new(Role::Group, "Terminal screen")
            .id(&self.ids.screen)
            // Only a focusable node takes a press from the input under it.
            .tab_index(0)
            .focus_color(Color(0, 0, 0, 0))
            .styled(Style::default().absolute(fill));
        children.push(
            View::new(screen)
                .cursor(CursorStyle::Text)
                .on_point_drag_with_bounds(self.drag.clone(), move |drag, bounds| {
                    let live = Rc::clone(&pointer);
                    let clear = Rc::clone(&on_terminal_focus);
                    Some(action(move || {
                        clear();
                        live.pointer(drag, bounds);
                    }))
                })
                .on_scroll_input(move |wheeled: ScrollInput| {
                    let live = Rc::clone(&wheel);
                    Some(action(move || live.wheel(wheeled.delta.1)))
                }),
        );
        let area = View::new(
            Node::new(Role::Group, "Terminal area").styled(Style::column().grow(1.).clip(true)),
        )
        .children(children);
        View::new(
            Node::new(Role::Group, "Terminal")
                .id(&self.ids.area)
                .styled(
                    Style::column()
                        .grow(1.)
                        .padding(16.)
                        .radius(16.)
                        .clip(true)
                        .background(look::TERMINAL_BACKGROUND),
                ),
        )
        .children([area])
    }

    /// The input method writes where the cursor is. Its value is always
    /// empty: committed text goes to the program at once.
    fn input_view(self: &Rc<Self>, shown: &Shown) -> V {
        let (column, row) = shown.snapshot.cursor_cell.unwrap_or_default();
        let columns = shown.snapshot.size.columns.saturating_sub(column).max(1);
        let cell = shown.cell;
        let style = Style::default()
            .absolute(Insets {
                left: Length::Px(f32::from(column) * cell.width),
                top: Length::Px(f32::from(row) * cell.height),
                right: Length::Auto,
                bottom: Length::Auto,
            })
            // Wide enough to show the text that is being composed.
            .width(Length::Px(f32::from(columns) * cell.width))
            .height(Length::Px(cell.height))
            .font_family(FontFamily::Named(look::FONT_FAMILY.to_owned()))
            .font_size(look::FONT_SIZE)
            .foreground(look::TERMINAL_FOREGROUND);
        let keys = Rc::clone(self);
        let text = Rc::clone(self);
        View::new(
            Node::new(Role::TextInput, "Terminal input")
                .id(&self.ids.input)
                .text("")
                // The cursor of the program shows where the keys go.
                .focus_color(Color(0, 0, 0, 0))
                .text_input_caret_color(Color(0, 0, 0, 0))
                .styled(style),
        )
        .on_key(move |press| keys.key(press))
        .on_input(move |typed| {
            let live = Rc::clone(&text);
            action(move || live.text(&typed))
        })
    }
}
