//! The Processes page of the Inspector (`docs/inspector.md`, section 3.1.6):
//! the page row of an agent tab, the list, and when command text is asked for.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use surface::{Align, Color, Edges, Length, Node, Role, Style};
use surface_app::View;
use weave_desktop::{action, Action};
use weave_reactive::{effect, ReadSignal};

use crate::inspector::{memory, one_line, WHOLE, WIDTH};
use crate::look::{ON_SURFACE, ON_SURFACE_VARIANT, PRIMARY, SURFACE_HIGH};
use crate::processes::{ProcessRow, RowOrigin, TabProcesses};
use crate::sessions::Sessions;
use crate::view::{group, medium, mono, spacer, text, V};
use crate::{Hangar, Program, Session, Shared, Ui};

/// The color of the tag of a row.
const CYAN: Color = Color::rgb(0x7f, 0xd8, 0xdc);
/// The width inside a row: the panel without its padding and that of the row.
const ROW: f32 = WIDTH - 2. * 16. - 2. * 12.;
/// A column of the 12px mono font, and about one of the 11px tag.
const COMMAND_COLUMN: f32 = 7.2;
const TAG_COLUMN: f32 = 6.2;
/// The page of an agent tab. One choice for the window, never saved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum InspectorPage {
    #[default]
    Overview,
    Processes,
}

/// What one row says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RowView {
    pub pid: u32,
    pub command: String,
    pub tag: Option<String>,
    pub line: String,
}

/// What the page says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Model {
    pub summary: Option<String>,
    pub in_tab: Vec<RowView>,
    pub left: Vec<RowView>,
}

fn running(seconds: u64) -> String {
    match seconds {
        0..=3599 => format!("{:02}:{:02}", seconds / 60, seconds % 60),
        3600..=86_399 => format!("{} h {} min", seconds / 3600, seconds % 3600 / 60),
        _ => format!("{} d {} h", seconds / 86_400, seconds % 86_400 / 3600),
    }
}

fn cpu(percent: f32) -> String {
    let percent = percent.max(0.);
    if percent < 0.05 {
        "0%".to_owned()
    } else if percent < 10. {
        format!("{percent:.1}%")
    } else {
        format!("{percent:.0}%")
    }
}

fn tag(row: &ProcessRow) -> Option<String> {
    let ports = match row.ports.as_slice() {
        [] => None,
        [one] => Some(format!(":{one}")),
        [one, two] => Some(format!(":{one}, :{two}")),
        [one, rest @ ..] => Some(format!(":{one} +{}", rest.len())),
    };
    match (row.origin, ports) {
        (RowOrigin::Detached, Some(ports)) => Some(format!("{ports} · detached")),
        (RowOrigin::Detached, None) => Some("detached".to_owned()),
        (RowOrigin::RushRun, Some(ports)) => Some(format!("{ports} · rush")),
        (RowOrigin::RushRun, None) => Some("run by rush".to_owned()),
        (RowOrigin::InTree, ports) => ports.map(|ports| format!("{ports} listening")),
    }
}

fn row_view(row: &ProcessRow, detailed: bool, now_us: u64) -> RowView {
    let command = one_line(&row.command, WHOLE);
    let command = match (command.is_empty(), detailed) {
        (false, _) => command,
        (true, false) => "Reading…".to_owned(),
        (true, true) => "Command not available".to_owned(),
    };
    let seconds = now_us.saturating_sub(row.started_us) / 1_000_000;
    RowView {
        pid: row.pid,
        command,
        tag: tag(row),
        line: format!(
            "{} · {} CPU · {}",
            running(seconds),
            cpu(row.cpu_pct),
            memory(row.rss_bytes)
        ),
    }
}

/// The words of the page for the last snapshot of a tab. The oldest process
/// is first, so a row does not move when a new process appears.
pub(crate) fn model(tab: Option<&TabProcesses>, now_us: u64) -> Model {
    let Some(tab) = tab else {
        return Model {
            summary: Some("Reading…".to_owned()),
            ..Model::default()
        };
    };
    let mut rows: Vec<&ProcessRow> = tab.rows.iter().collect();
    rows.sort_by_key(|row| (row.started_us, row.pid));
    let summary = if rows.is_empty() {
        "No processes".to_owned()
    } else {
        let word = if rows.len() == 1 {
            "process"
        } else {
            "processes"
        };
        format!(
            "{} {word} · {} CPU · {}",
            rows.len(),
            cpu(rows.iter().map(|row| row.cpu_pct.max(0.)).sum()),
            memory(rows.iter().map(|row| row.rss_bytes).sum())
        )
    };
    let (left, in_tab): (Vec<&ProcessRow>, Vec<&ProcessRow>) = rows
        .into_iter()
        .partition(|row| row.origin == RowOrigin::Detached);
    let shown = |rows: Vec<&ProcessRow>| {
        rows.into_iter()
            .map(|row| row_view(row, tab.detailed, now_us))
            .collect()
    };
    Model {
        summary: Some(summary),
        in_tab: shown(in_tab),
        left: shown(left),
    }
}

/// A named box with an id.
fn part(id: &str, name: &str, style: Style, children: impl IntoIterator<Item = V>) -> V {
    V::new(Node::new(Role::Group, name).id(id).styled(style)).children(children)
}

fn card(row: RowView) -> V {
    let tag_width = row
        .tag
        .as_ref()
        .map_or(0., |tag| tag.chars().count() as f32 * TAG_COLUMN + 8.);
    // One column stays for the ellipsis.
    let columns = ((ROW - tag_width) / COMMAND_COLUMN) as usize - 1;
    let mut first = vec![group(
        "",
        Style::row().clip(true),
        [mono(&one_line(&row.command, columns), 12., ON_SURFACE)],
    )];
    if let Some(tag) = &row.tag {
        first.push(spacer());
        first.push(group("", Style::row().shrink(0.), [text(tag, 11., CYAN)]));
    }
    let name = match &row.tag {
        Some(tag) => format!("{}, {tag}, {}", row.command, row.line),
        None => format!("{}, {}", row.command, row.line),
    };
    part(
        &format!("inspector-process-{}", row.pid),
        &name,
        Style::column()
            .gap(4.)
            .padding_edges(Edges {
                left: 12.,
                right: 12.,
                top: 10.,
                bottom: 10.,
            })
            .radius(12.)
            .background(SURFACE_HIGH),
        [
            group("", Style::row().gap(8.).align(Align::Center), first),
            text(&row.line, 11., ON_SURFACE_VARIANT),
        ],
    )
}

fn cards(id: &str, heading: &str, rows: Vec<RowView>) -> Option<V> {
    if rows.is_empty() {
        return None;
    }
    let heading = medium(heading, 11., ON_SURFACE_VARIANT);
    Some(part(
        id,
        "",
        Style::column().gap(8.),
        [heading].into_iter().chain(rows.into_iter().map(card)),
    ))
}

/// The page itself: the summary, the two groups and the note.
pub(crate) fn list(tab: Option<&TabProcesses>, now_us: u64) -> V {
    let shown = model(tab, now_us);
    let mut parts = Vec::new();
    parts.extend(
        shown
            .summary
            .map(|summary| text(&summary, 12., ON_SURFACE_VARIANT)),
    );
    parts.extend(cards(
        "inspector-processes-here",
        "IN THIS TAB",
        shown.in_tab,
    ));
    parts.extend(cards(
        "inspector-processes-left",
        "LEFT THIS TAB (STILL RUNNING)",
        shown.left,
    ));
    parts.push(text(
        "Command text and ports are read while this page is open.",
        11.,
        ON_SURFACE_VARIANT,
    ));
    part(
        "inspector-processes",
        "Processes",
        Style::column().gap(12.),
        parts,
    )
}

impl Hangar {
    /// The tab whose command text and ports are wanted now: the one whose
    /// Processes page is on the screen.
    pub(crate) fn process_detail(&self) -> Option<String> {
        if self.quit_confirmed || self.inspector_page != InspectorPage::Processes {
            return None;
        }
        self.inspected()
            .filter(|session| session.program != Program::Shell)
            .map(|session| session.tab_id.clone())
    }
}

fn open_page((_, set_state): Shared, ui: &Ui, page: InspectorPage) -> Action {
    let ui = ui.clone();
    action(move || {
        let mut shown = None;
        set_state.update(|hangar| {
            hangar.inspector_page = page;
            shown = hangar.shown_live();
        });
        if let Some(sessions) = &ui {
            sessions.focus(shown);
        }
    })
}

fn page_tab(id: &str, name: &str, page: InspectorPage, open: bool, press: Action) -> V {
    let (color, line) = if open {
        (ON_SURFACE, PRIMARY)
    } else {
        (ON_SURFACE_VARIANT, Color(0, 0, 0, 0))
    };
    let words = if page == InspectorPage::Processes && open {
        medium(name, 13., color)
    } else {
        text(name, 13., color)
    };
    let underline = group(
        "",
        Style::row()
            .height(Length::Px(3.))
            .radius(1.5)
            .background(line),
        [],
    );
    V::new(
        Node::new(Role::Tab, name)
            .id(id)
            .selected(open)
            .styled(Style::column().gap(6.).state_layer(ON_SURFACE)),
    )
    .children([words, underline])
    .cursor(surface_app::CursorStyle::Pointer)
    .on_press(press)
}

fn page_row(open: InspectorPage, state: Shared, ui: &Ui) -> V {
    let tabs = [
        (
            "inspector-tab-overview",
            "Overview",
            InspectorPage::Overview,
        ),
        (
            "inspector-tab-processes",
            "Processes",
            InspectorPage::Processes,
        ),
    ]
    .map(|(id, name, page)| page_tab(id, name, page, open == page, open_page(state, ui, page)));
    View::new(Node::new(Role::TabList, "Inspector pages").styled(
        Style::row().gap(16.).border_edges(
            Edges {
                left: 0.,
                right: 0.,
                top: 0.,
                bottom: 1.,
            },
            SURFACE_HIGH,
        ),
    ))
    .children(tabs)
}

/// Adds the page row below the status line of an agent tab. On the Processes
/// page it replaces the parts of the overview.
pub(crate) fn pages(
    app: &Hangar,
    session: &Session,
    state: Shared,
    ui: &Ui,
    below_status: usize,
    parts: &mut Vec<V>,
) {
    if session.program == Program::Shell {
        return;
    }
    let row = page_row(app.inspector_page, state, ui);
    if app.inspector_page != InspectorPage::Processes {
        parts.insert(below_status, row);
        return;
    }
    let tab = ui.as_ref().and_then(|sessions| {
        sessions
            .processes()
            .into_iter()
            .find(|tab| tab.tab_id == session.tab_id)
    });
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_micros() as u64);
    parts.truncate(below_status);
    parts.push(row);
    parts.push(list(tab.as_ref(), now));
}

/// Tells the sampler which tab is on the page, whenever that changes.
pub(crate) fn watch(state: ReadSignal<Hangar>, sessions: Rc<Sessions>) {
    let last = RefCell::new(None::<String>);
    effect(move || {
        let next = state.with(Hangar::process_detail);
        if *last.borrow() != next {
            last.replace(next.clone());
            #[cfg(test)]
            sent::SENT.with(|sent| sent.borrow_mut().push(next.clone()));
            sessions.set_process_detail(next);
        }
    });
}

/// The values that were asked of the sampler, for the tests of the wiring.
#[cfg(test)]
pub(crate) mod sent {
    use std::cell::RefCell;
    thread_local! {
        pub(crate) static SENT: RefCell<Vec<Option<String>>> = const { RefCell::new(Vec::new()) };
    }
}
