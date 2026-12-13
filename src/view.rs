//! The main window: top bar, workspace drawer, session tabs, context row,
//! terminal pane and shortcut bar. Layout follows `design/main-window.html`.
//!
//! The icons are Surface's Material Symbols. The controls are plain nodes:
//! Surface's Material components keep a 48px touch target, and the design is
//! drawn with 20px to 36px controls.

use std::sync::OnceLock;

use surface::{Align, Color, Insets, Length, Node, Role, Style};
use surface_app::{CursorStyle, View};
use surface_material::{IconSize, MaterialSymbol, Theme, VectorIcon};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
use weave_desktop::Action;

use crate::live::Live;
use crate::look::{
    DONE, ERROR, FONT_FAMILY, ON_SECONDARY_CONTAINER, ON_SURFACE, ON_SURFACE_VARIANT, OUTLINE,
    PRIMARY, RUNNING, SECONDARY_CONTAINER, SURFACE, SURFACE_HIGH, SURFACE_LOWEST, UI_FONT_FAMILY,
    WAITING,
};
use crate::sessions::Tab;
use crate::terminal::ExitStatus;
use crate::{
    close_tab, open_tab, select, start_again, Hangar, Session, Shared, Status, Ui, Workspace,
};

const SIDEBAR_WIDTH: f32 = 264.;

pub(crate) type V = View<Action>;

/// A decorative icon of 16px. The ID only has to be unique.
fn icon(id: &str, artwork: &VectorIcon, color: Color) -> V {
    static THEME: OnceLock<Theme> = OnceLock::new();
    THEME
        .get_or_init(Theme::dark)
        .decorative_icon_with_color(id, artwork, IconSize::Dp16, color)
}

pub(crate) fn symbol(id: &str, symbol: MaterialSymbol, color: Color) -> V {
    icon(id, symbol.icon(), color)
}

/// How a status looks: its icon and color.
fn status_look(status: Status) -> (&'static VectorIcon, Color) {
    match status {
        Status::Waiting => (MaterialSymbol::HourglassEmpty.icon(), WAITING),
        Status::Running => (MaterialSymbol::PlayArrow.icon(), RUNNING),
        Status::Done => (MaterialSymbol::CheckCircle.icon(), DONE),
        Status::Idle => (MaterialSymbol::Terminal.icon(), OUTLINE),
    }
}

/// The icon, color and words for what a session does now.
fn state_of(session: &Session, tab: Option<&Tab>) -> (&'static VectorIcon, Color, String) {
    let error = MaterialSymbol::Error.icon();
    if matches!(tab, Some(Tab::Failed(_))) {
        return (error, ERROR, "Failed to start".to_owned());
    }
    match session.exit {
        Some(ExitStatus::Code(0)) => {
            let (done, color) = status_look(Status::Done);
            (done, color, "Exited".to_owned())
        }
        Some(ExitStatus::Code(code)) => (error, ERROR, format!("Exited with code {code}")),
        Some(ExitStatus::Signal(signal)) => (error, ERROR, format!("Exited by signal {signal}")),
        None => {
            let (icon, color) = status_look(session.status);
            (icon, color, session.status.label().to_owned())
        }
    }
}

fn tab_of(session: &Session, ui: &Ui) -> Option<Tab> {
    ui.as_ref()?.tab(session.live?)
}

fn styled_text(content: &str, style: Style) -> V {
    View::new(Node::new(Role::Text, content).text(content).styled(style))
}

fn type_style(size: f32, color: Color, family: &str) -> Style {
    let line = match size {
        size if size >= 14. => 20.,
        size if size >= 13. => 18.,
        _ => 16.,
    };
    Style::default()
        .font_family(surface::FontFamily::Named(family.to_owned()))
        .font_size(size)
        .line_height(line)
        .foreground(color)
}

fn text(content: &str, size: f32, color: Color) -> V {
    styled_text(content, type_style(size, color, UI_FONT_FAMILY))
}

/// A title: what the design draws in the medium weight.
fn medium(content: &str, size: f32, color: Color) -> V {
    styled_text(
        content,
        type_style(size, color, UI_FONT_FAMILY).font_weight(500),
    )
}

pub(crate) fn mono(content: &str, size: f32, color: Color) -> V {
    styled_text(content, type_style(size, color, FONT_FAMILY))
}

pub(crate) fn group(name: &str, style: Style, children: impl IntoIterator<Item = V>) -> V {
    View::new(Node::new(Role::Group, name).styled(style)).children(children)
}

/// A horizontal run of small items, centred on the cross axis.
fn inline(gap: f32, children: impl IntoIterator<Item = V>) -> V {
    group("", Style::row().gap(gap).align(Align::Center), children)
}

/// An empty box that takes the free space of its row or column.
pub(crate) fn spacer() -> V {
    group("", Style::default().grow(1.), [])
}

/// A fixed-width gap. `Style::padding` is the same on all four sides, so
/// side margins come from these.
pub(crate) fn pad(width: f32) -> V {
    group("", Style::default().width(Length::Px(width)), [])
}

/// A fixed-height gap.
fn gap(height: f32) -> V {
    group("", Style::default().height(Length::Px(height)), [])
}

/// A row of fixed height with side margins.
fn bar(name: &str, id: &str, height: f32, side: f32, children: impl IntoIterator<Item = V>) -> V {
    let style = Style::row().height(Length::Px(height)).align(Align::Center);
    View::new(Node::new(Role::Group, name).id(id).styled(style))
        .children([pad(side)].into_iter().chain(children).chain([pad(side)]))
}

/// A box with a name that takes presses.
fn control(id: &str, name: &str, style: Style, children: impl IntoIterator<Item = V>) -> V {
    View::new(Node::new(Role::Button, name).id(id).styled(style))
        .children(children)
        .cursor(CursorStyle::Pointer)
}

fn icon_button(id: &str, name: &str, diameter: f32, artwork: MaterialSymbol) -> V {
    let style = Style::row()
        .width(Length::Px(diameter))
        .height(Length::Px(diameter))
        .radius(diameter / 2.)
        .align(Align::Center)
        .justify(Align::Center)
        .foreground(ON_SURFACE_VARIANT)
        .state_layer(ON_SURFACE);
    let art = symbol(&format!("{id}-symbol"), artwork, ON_SURFACE_VARIANT);
    control(id, name, style, [art])
}

fn text_button(id: &str, label: &str, fill: Color, color: Color) -> V {
    let style = Style::row()
        .height(Length::Px(32.))
        .radius(16.)
        .align(Align::Center)
        .background(fill)
        .foreground(color)
        .state_layer(color);
    control(
        id,
        label,
        style,
        [pad(16.), medium(label, 13., color), pad(16.)],
    )
}

fn sessions_label(count: usize) -> String {
    match count {
        1 => "1 session".to_owned(),
        count => format!("{count} sessions"),
    }
}

pub fn window(app: &Hangar, state: Shared, ui: &Ui) -> V {
    if let Some(sessions) = ui {
        sessions.show(app.shown_live());
    }
    let body = group(
        "",
        Style::row().grow(1.).clip(true),
        [sidebar(app, state, ui), main_area(app, state, ui)],
    );
    View::new(
        Node::new(Role::Window, "hangar").id("window").styled(
            Style::column()
                .clip(true)
                .background(SURFACE)
                .foreground(ON_SURFACE),
        ),
    )
    .children(
        [top_bar(app), body]
            .into_iter()
            .chain(dialog(app, state, ui)),
    )
}

fn dialog(app: &Hangar, state: Shared, ui: &Ui) -> Option<V> {
    crate::dialog::new_workspace(app.form.as_ref()?, state, ui.as_ref()?)
}

/// The round button that opens the "New workspace" dialog.
fn new_workspace_button(state: Shared, ui: &Ui) -> V {
    let style = Style::row()
        .width(Length::Px(36.))
        .height(Length::Px(36.))
        .radius(18.)
        .align(Align::Center)
        .justify(Align::Center)
        .background(SURFACE_HIGH)
        .foreground(ON_SURFACE)
        .state_layer(ON_SURFACE);
    let art = symbol("new-workspace-symbol", MaterialSymbol::Add, ON_SURFACE);
    let button = control("new-workspace", "New workspace", style, [art]);
    // Sample data has nothing to make a workspace from.
    match ui {
        Some(_) => button.on_press(crate::change(state.1, |hangar| {
            hangar.form.get_or_insert_with(Default::default);
        })),
        None => button,
    }
}

/// The window keeps the title bar of macOS, so this has no window controls.
fn top_bar(app: &Hangar) -> V {
    let title = app.current().map_or("hangar", |w| w.name.as_str());
    let chips = [
        (Status::Waiting, "waiting"),
        (Status::Running, "running"),
        (Status::Done, "done"),
    ]
    .map(|(status, word)| {
        let (art, color) = status_look(status);
        let label = format!("{} {word}", app.count(status));
        let style = Style::row()
            .height(Length::Px(32.))
            .radius(16.)
            .gap(6.)
            .align(Align::Center)
            .background(SURFACE_HIGH);
        group(
            "",
            style,
            [
                pad(6.),
                icon(&format!("chip-{word}"), art, color),
                medium(&label, 12., ON_SURFACE),
                pad(6.),
            ],
        )
    });
    bar(
        "Title bar",
        "title-bar",
        48.,
        16.,
        [medium(title, 14., ON_SURFACE), spacer(), inline(8., chips)],
    )
}

fn sidebar(app: &Hangar, state: Shared, ui: &Ui) -> V {
    let input = View::new(
        Node::new(Role::TextInput, "Filter workspaces")
            .id("workspace-filter")
            .text(app.filter.as_str())
            .styled(
                type_style(13., ON_SURFACE, UI_FONT_FAMILY)
                    .height(Length::Px(24.))
                    .grow(1.),
            ),
    )
    .on_input(move |text| crate::change(state.1, move |hangar| hangar.filter.clone_from(&text)))
    .text_input_placeholder("Filter workspaces", ON_SURFACE_VARIANT)
    .center_single_line_text();
    let search = group(
        "",
        Style::row()
            .grow(1.)
            .height(Length::Px(36.))
            .radius(18.)
            .gap(8.)
            .align(Align::Center)
            .background(SURFACE_HIGH)
            .clip(true),
        [
            pad(4.),
            symbol("filter-symbol", MaterialSymbol::Search, ON_SURFACE_VARIANT),
            input,
            pad(4.),
        ],
    );

    let top = group(
        "",
        Style::row().gap(8.).align(Align::Center),
        [search, new_workspace_button(state, ui)],
    );

    let visible = app.visible();
    let rows: Vec<V> = if visible.is_empty() {
        vec![text("No workspace matches.", 12., ON_SURFACE_VARIANT)]
    } else {
        visible
            .into_iter()
            .map(|index| {
                let selected = index == app.selected;
                workspace_row(index, &app.workspaces[index], selected, state, ui)
            })
            .collect()
    };
    let list = group("", Style::column().gap(4.), rows);
    let column = group(
        "",
        Style::column().grow(1.).clip(true),
        [gap(4.), top, gap(12.), list],
    );
    View::new(
        Node::new(Role::Navigation, "Workspaces")
            .id("sidebar")
            .styled(Style::row().width(Length::Px(SIDEBAR_WIDTH)).clip(true)),
    )
    .children([pad(12.), column, pad(12.)])
}

fn workspace_row(index: usize, workspace: &Workspace, selected: bool, state: Shared, ui: &Ui) -> V {
    let (name_color, count_color) = if selected {
        (ON_SECONDARY_CONTAINER, ON_SECONDARY_CONTAINER)
    } else {
        (ON_SURFACE, ON_SURFACE_VARIANT)
    };
    let names = group(
        "",
        Style::column().grow(1.).justify(Align::Center).clip(true),
        [
            medium(&workspace.name, 13., name_color),
            text(&sessions_label(workspace.sessions.len()), 11., count_color),
        ],
    );
    let counters: Vec<V> = [Status::Waiting, Status::Running, Status::Done]
        .into_iter()
        .filter_map(|status| {
            let count = workspace.count(status);
            let (art, color) = status_look(status);
            let id = format!("workspace-{index}-{}", status.label());
            (count > 0).then(|| {
                inline(
                    0.,
                    [
                        icon(&id, art, color),
                        medium(&count.to_string(), 11., color),
                    ],
                )
            })
        })
        .collect();
    let summary = if counters.is_empty() {
        text("idle", 11., OUTLINE)
    } else {
        inline(8., counters)
    };
    let mut style = Style::row()
        .height(Length::Px(50.))
        .radius(25.)
        .gap(8.)
        .align(Align::Center)
        .state_layer(ON_SURFACE);
    if selected {
        style = style.background(SECONDARY_CONTAINER);
    }
    control(
        &format!("workspace-{index}"),
        &workspace.name,
        style,
        [pad(8.), names, summary, pad(8.)],
    )
    .on_press(select(state.1, ui, move |hangar| {
        hangar.select_workspace(index)
    }))
}

fn main_area(app: &Hangar, state: Shared, ui: &Ui) -> V {
    let mut children = Vec::new();
    match app.current() {
        Some(workspace) => {
            children.push(tab_bar(workspace, state, ui));
            match workspace.current() {
                Some(session) => {
                    children.push(context_row(session, ui));
                    children.extend(terminal_area(workspace.selected, session, state, ui));
                }
                None => children.push(text(
                    "This workspace has no session.",
                    13.,
                    ON_SURFACE_VARIANT,
                )),
            }
        }
        None => children.push(text("No workspace yet.", 13., ON_SURFACE_VARIANT)),
    }
    children.push(shortcut_bar(app, ui));
    // A child keeps its natural width unless it is told to shrink. Without
    // this, many tabs would widen the terminal beyond the window.
    let column = Node::new(Role::Group, "")
        .styled(Style::column().grow(1.).clip(true))
        .shrink_to_fit_width();
    let main = Node::new(Role::Group, "Sessions")
        .id("main")
        .styled(Style::row().grow(1.).clip(true))
        .shrink_to_fit_width();
    View::new(main).children([View::new(column).children(children), pad(8.)])
}

/// A block above the terminal pane or the pane itself, 8px from the sides.
fn inset(style: Style, child: V) -> V {
    group("", style, [pad(8.), child, pad(8.)])
}

/// The terminal of a session, with what has to be said about its shell.
fn terminal_area(index: usize, session: &Session, state: Shared, ui: &Ui) -> Vec<V> {
    let pane = |child: V| {
        let style = Style::row().grow(1.).clip(true);
        [inset(style, child), gap(4.)]
    };
    match tab_of(session, ui) {
        Some(Tab::Running { live, fallback }) => {
            let mut parts = Vec::new();
            let id = session.live;
            if let (Some(shell), Some(id), false) = (fallback, id, session.fallback_dismissed) {
                let message = format!(
                    "rush was not found at ~/.local/bin/rush or on PATH. This tab uses {}.",
                    shell.display()
                );
                let close = dismiss("shell-fallback", state, ui, move |hangar| {
                    if let Some(session) = hangar.live_session(id) {
                        session.fallback_dismissed = true;
                    }
                });
                parts.extend(notice(
                    "shell-fallback",
                    (MaterialSymbol::Warning, WAITING),
                    &message,
                    [close],
                ));
            }
            if let (Some(exit), Some(id), false) = (session.exit, id, session.exit_dismissed) {
                let (kind, message) = match exit {
                    ExitStatus::Code(0) => {
                        ((MaterialSymbol::Info, DONE), "The shell ended.".to_owned())
                    }
                    ExitStatus::Code(code) => (
                        (MaterialSymbol::Error, ERROR),
                        format!("The shell ended with code {code}."),
                    ),
                    ExitStatus::Signal(signal) => (
                        (MaterialSymbol::Error, ERROR),
                        format!("The shell ended by signal {signal}."),
                    ),
                };
                let again = text_button("start-again", "Start again", Color::TRANSPARENT, PRIMARY)
                    .on_press(start_again(state, ui, id));
                let close = dismiss("shell-exit", state, ui, move |hangar| {
                    if let Some(session) = hangar.live_session(id) {
                        session.exit_dismissed = true;
                    }
                });
                parts.extend(notice("shell-exit", kind, &message, [again, close]));
            }
            parts.extend(pane(Live::view(&live)));
            parts
        }
        Some(Tab::Failed(error)) => pane(failed(index, session.live, &error, state, ui)).into(),
        None => pane(placeholder(session)).into(),
    }
}

/// The button that closes a notice. It goes away with the focus, so the
/// keyboard returns to the terminal.
fn dismiss(notice: &str, state: Shared, ui: &Ui, apply: impl Fn(&mut Hangar) + 'static) -> V {
    let id = format!("{notice}-dismiss");
    icon_button(&id, "Dismiss notice", 32., MaterialSymbol::Close)
        .on_press(select(state.1, ui, apply))
}

/// A line above the terminal pane, with its actions at the right.
fn notice(
    id: &str,
    (kind, color): (MaterialSymbol, Color),
    message: &str,
    actions: impl IntoIterator<Item = V>,
) -> [V; 2] {
    let style = Style::row()
        .grow(1.)
        .height(Length::Px(40.))
        .radius(12.)
        .gap(8.)
        .align(Align::Center)
        .background(SURFACE_HIGH);
    let parts = [
        pad(4.),
        symbol(&format!("{id}-kind"), kind, color),
        text(message, 13., ON_SURFACE),
        spacer(),
    ]
    .into_iter()
    .chain(actions)
    .chain([pad(0.)]);
    let line = View::new(Node::new(Role::Group, message).id(id).styled(style)).children(parts);
    [inset(Style::row(), line), gap(8.)]
}

/// The look of the terminal pane where there is no terminal.
fn pane_style() -> Style {
    Style::column()
        .grow(1.)
        .radius(16.)
        .clip(true)
        .background(SURFACE_LOWEST)
}

/// Stands where the shell did not start, with the reason.
fn failed(
    index: usize,
    id: Option<crate::live::SessionId>,
    error: &str,
    state: Shared,
    ui: &Ui,
) -> V {
    let mut again = text_button(
        "try-again",
        "Try again",
        SECONDARY_CONTAINER,
        ON_SECONDARY_CONTAINER,
    );
    if let Some(id) = id {
        again = again.on_press(start_again(state, ui, id));
    }
    let close = text_button(
        "failed-close",
        "Close tab",
        Color::TRANSPARENT,
        ON_SURFACE_VARIANT,
    )
    .on_press(close_tab(state, ui, Some(index)));
    let block = group(
        "",
        Style::column().width(Length::Px(480.)).gap(8.),
        [
            symbol("failed-symbol", MaterialSymbol::Error, ERROR),
            medium("The shell did not start", 14., ON_SURFACE),
            text(error, 13., ON_SURFACE_VARIANT),
            gap(8.),
            inline(8., [again, close]),
        ],
    );
    let middle = group("", Style::row().justify(Align::Center), [block]);
    View::new(
        Node::new(Role::Group, "Terminal")
            .id("terminal")
            .styled(pane_style().justify(Align::Center)),
    )
    .children([middle])
}

/// Stands where a sample session has no terminal.
fn placeholder(session: &Session) -> V {
    let command = format!("{} in {}", session.program.label(), session.folder);
    View::new(
        Node::new(Role::Group, "Terminal")
            .id("terminal")
            .styled(pane_style().padding(16.).gap(4.)),
    )
    .children([
        mono(&command, 13., ON_SURFACE),
        mono(
            "The terminal view is not implemented yet.",
            13.,
            ON_SURFACE_VARIANT,
        ),
    ])
}

fn tab_bar(workspace: &Workspace, state: Shared, ui: &Ui) -> V {
    let tabs: Vec<V> = workspace
        .sessions
        .iter()
        .enumerate()
        .map(|(index, session)| tab(index, session, index == workspace.selected, state, ui))
        .collect();
    let list = Node::new(Role::TabList, "Sessions")
        .id("tabs")
        .styled(Style::row().gap(6.).align(Align::Center).clip(true))
        .shrink_to_fit_width();
    let new = icon_button("new-session", "New tab", 32., MaterialSymbol::Add)
        .on_press(open_tab(state, ui));
    group(
        "",
        Style::row()
            .height(Length::Px(40.))
            .gap(6.)
            .align(Align::Center),
        [pad(2.), View::new(list).children(tabs), new],
    )
}

/// A folder name as a tab shows it: a long one must not push the rest of the
/// strip out of the window. The limit is in columns, as a terminal counts
/// them, and a character of many code points is kept whole.
fn title(name: &str) -> String {
    const LONGEST: usize = 28;
    let mut width = 0;
    for (start, grapheme) in name.grapheme_indices(true) {
        width += grapheme.width();
        if width > LONGEST {
            return format!("{}…", &name[..start]);
        }
    }
    name.to_owned()
}

fn tab(index: usize, session: &Session, selected: bool, state: Shared, ui: &Ui) -> V {
    let (art, color, _) = state_of(session, tab_of(session, ui).as_ref());
    let mut parts = vec![
        pad(4.),
        icon(&format!("session-{index}-status"), art, color),
        medium(&title(session.name()), 13., ON_SURFACE),
    ];
    if let Some(branch) = &session.branch {
        parts.push(text(branch, 12., ON_SURFACE_VARIANT));
    }
    parts.push(text(session.program.label(), 11., OUTLINE));
    let mut style = Style::row()
        .height(Length::Px(36.))
        .radius(8.)
        .gap(8.)
        .align(Align::Center)
        .state_layer(ON_SURFACE);
    if selected {
        style = style.background(SURFACE_HIGH);
        let close = icon_button(
            &format!("close-{index}"),
            "Close tab",
            20.,
            MaterialSymbol::Close,
        );
        parts.push(close.on_press(close_tab(state, ui, Some(index))));
    }
    parts.push(pad(4.));
    if selected {
        let indicator = Style::default()
            .absolute(Insets {
                left: Length::Px(12.),
                right: Length::Px(12.),
                top: Length::Auto,
                bottom: Length::Px(0.),
            })
            .height(Length::Px(3.))
            .radius(1.5)
            .background(PRIMARY);
        parts.push(group("", indicator, []));
    }
    let mut node = Node::new(Role::Tab, session.name())
        .id(format!("session-{index}"))
        .styled(style.clip(true));
    // With many tabs, the others narrow so that the selected one stays.
    if !selected {
        node = node.shrink_to_fit_width();
    }
    View::new(node)
        .children(parts)
        .on_press(select(state.1, ui, move |hangar| {
            hangar.select_session(index)
        }))
        .cursor(CursorStyle::Pointer)
}

fn context_row(session: &Session, ui: &Ui) -> V {
    let mut parts = vec![mono(&session.folder, 12., ON_SURFACE_VARIANT)];
    if let Some(branch) = &session.branch {
        let style = Style::row()
            .height(Length::Px(24.))
            .radius(8.)
            .align(Align::Center)
            .background(SURFACE_HIGH);
        parts.push(pad(4.));
        parts.push(group(
            "",
            style,
            [pad(10.), medium(branch, 11., ON_SURFACE), pad(10.)],
        ));
    }
    let (art, color, label) = state_of(session, tab_of(session, ui).as_ref());
    let label_color = if color == ERROR {
        ERROR
    } else {
        ON_SURFACE_VARIANT
    };
    parts.push(spacer());
    parts.push(inline(
        6.,
        [
            icon("info-status", art, color),
            text(&label, 12., label_color),
        ],
    ));
    bar("Session", "info", 36., 12., parts)
}

fn shortcut_bar(app: &Hangar, ui: &Ui) -> V {
    let hints = [
        ("⌘T", "New tab"),
        ("⌘← →", "Switch tab"),
        ("⌘1-9", "Workspace"),
        ("⌘J", "Next waiting"),
    ]
    .map(|(keys, action)| {
        let key = group(
            "",
            Style::row()
                .height(Length::Px(18.))
                .radius(4.)
                .align(Align::Center)
                .background(SURFACE_HIGH),
            [pad(6.), mono(keys, 11., ON_SURFACE), pad(6.)],
        );
        inline(6., [key, text(action, 11., ON_SURFACE_VARIANT)])
    });
    let size = app
        .shown_live()
        .and_then(|id| ui.as_ref()?.live(id))
        .map(|live| live.size());
    let mut parts = vec![inline(16., hints), spacer()];
    if let Some((columns, rows)) = size {
        parts.push(mono(
            &format!("{columns} × {rows}"),
            11.,
            ON_SURFACE_VARIANT,
        ));
    }
    bar("Shortcuts", "status-bar", 32., 12., parts)
}

#[cfg(test)]
mod tests {
    use super::title;

    #[test]
    fn a_long_tab_name_is_cut_by_its_width() {
        let short = "a".repeat(28);
        assert_eq!(title(&short), short);
        assert_eq!(title(&"a".repeat(29)), format!("{short}…"));
        // A Chinese character takes two columns.
        let chinese = "專".repeat(14);
        assert_eq!(title(&chinese), chinese);
        assert_eq!(title(&"專".repeat(15)), format!("{chinese}…"));
        assert_eq!(
            title(&format!("a{chinese}")),
            format!("a{}…", "專".repeat(13))
        );
        // A joined emoji is one character of two columns, and is not split.
        let family = "👨\u{200d}👩\u{200d}👧\u{200d}👦";
        let head = "a".repeat(26);
        assert_eq!(title(&format!("{head}{family}")), format!("{head}{family}"));
        assert_eq!(title(&format!("{head}a{family}")), format!("{head}a…"));
    }
}
