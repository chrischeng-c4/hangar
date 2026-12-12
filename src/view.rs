//! The main window: title bar, workspace sidebar, session tabs, info line,
//! terminal area and status bar. Layout follows `design/main-window.html`.

use crate::live::Live;
use crate::look::{AMBER, CANVAS, CHROME, CYAN, FAINT, GREEN, LINE, MUTED, RAISED, SELECTED, TEXT};
use crate::sessions::Tab;
use crate::terminal::ExitStatus;
use crate::{close_tab, open_tab, select, start_again, Hangar, Session, Status, Ui, Workspace};
use surface::{Align, Color, Length, Node, Role, Style};
use surface_app::View;
use weave_desktop::Action;
use weave_reactive::WriteSignal;

const SIDEBAR_WIDTH: f32 = 288.;

pub(crate) type V = View<Action>;

/// Where a control writes. The view only reads the state it is given.
type State = WriteSignal<Hangar>;

fn status_color(status: Status) -> Color {
    match status {
        Status::Waiting => AMBER,
        Status::Running => CYAN,
        Status::Done => GREEN,
        Status::Idle => FAINT,
    }
}

fn text(content: &str, size: f32, color: Color) -> V {
    View::new(
        Node::new(Role::Text, content)
            .text(content)
            .styled(Style::default().font_size(size).foreground(color)),
    )
}

fn bold(content: &str, size: f32, color: Color) -> V {
    View::new(
        Node::new(Role::Text, content).text(content).styled(
            Style::default()
                .font_size(size)
                .font_weight(600)
                .foreground(color),
        ),
    )
}

fn group(name: &str, style: Style, children: impl IntoIterator<Item = V>) -> V {
    View::new(Node::new(Role::Group, name).styled(style)).children(children)
}

/// A horizontal run of small items, centred on the cross axis.
fn inline(gap: f32, children: impl IntoIterator<Item = V>) -> V {
    group("", Style::row().gap(gap).align(Align::Center), children)
}

/// An empty box that takes the free space of its row or column.
fn spacer() -> V {
    group("", Style::default().grow(1.), [])
}

fn dot(color: Color) -> V {
    let size = Length::Px(6.);
    group(
        "",
        Style::default()
            .width(size)
            .height(size)
            .radius(3.)
            .background(color),
        [],
    )
}

/// A fixed-width gap. `Style::padding` is the same on all four sides, so a
/// bar of fixed height gets its side margins from two of these.
fn pad(width: f32) -> V {
    group("", Style::default().width(Length::Px(width)), [])
}

/// A full-width bar of fixed height with 12px side margins.
fn bar(name: &str, id: &str, height: f32, gap: f32, children: impl IntoIterator<Item = V>) -> V {
    let style = Style::row()
        .height(Length::Px(height))
        .align(Align::Center)
        .background(CHROME);
    let inner = group(
        "",
        Style::row().grow(1.).gap(gap).align(Align::Center),
        children,
    );
    View::new(Node::new(Role::Group, name).id(id).styled(style)).children([
        pad(12.),
        inner,
        pad(12.),
    ])
}

/// Surface has no border on one side only, so a divider is a 1px box.
fn horizontal_line() -> V {
    group(
        "",
        Style::default().height(Length::Px(1.)).background(LINE),
        [],
    )
}

fn vertical_line() -> V {
    group(
        "",
        Style::default().width(Length::Px(1.)).background(LINE),
        [],
    )
}

/// A status dot with a number, or nothing when the number is zero.
fn counter(status: Status, count: usize) -> Option<V> {
    let color = status_color(status);
    (count > 0).then(|| inline(4., [dot(color), text(&count.to_string(), 11., color)]))
}

fn sessions_label(count: usize) -> String {
    match count {
        1 => "1 session".to_owned(),
        count => format!("{count} sessions"),
    }
}

pub fn window(app: &Hangar, state: State, ui: &Ui) -> V {
    if let Some(sessions) = ui {
        sessions.show(app.shown_live());
    }
    let body = group(
        "",
        Style::row().grow(1.).clip(true),
        [
            sidebar(app, state, ui),
            vertical_line(),
            main_area(app, state, ui),
        ],
    );
    View::new(
        Node::new(Role::Window, "hangar").id("window").styled(
            Style::column()
                .clip(true)
                .background(CANVAS)
                .foreground(TEXT),
        ),
    )
    .children([
        title_bar(app),
        horizontal_line(),
        body,
        horizontal_line(),
        status_bar(),
    ])
}

fn title_bar(app: &Hangar) -> V {
    let summary = [
        (Status::Waiting, "waiting"),
        (Status::Running, "running"),
        (Status::Done, "done"),
    ]
    .map(|(status, word)| {
        let label = format!("{} {word}", app.count(status));
        inline(6., [dot(status_color(status)), text(&label, 11., MUTED)])
    });
    bar(
        "Title bar",
        "title-bar",
        40.,
        16.,
        [bold("hangar", 14., TEXT), spacer()]
            .into_iter()
            .chain(summary),
    )
}

fn sidebar(app: &Hangar, state: State, ui: &Ui) -> V {
    let filter = View::new(
        Node::new(Role::TextInput, "Filter workspaces")
            .id("workspace-filter")
            .text(app.filter.as_str())
            .styled(
                Style::default()
                    .height(Length::Px(28.))
                    .padding(6.)
                    .radius(4.)
                    .font_size(12.)
                    .background(RAISED)
                    .foreground(TEXT)
                    .border(1., LINE),
            ),
    )
    .on_input(move |text| crate::change(state, move |hangar| hangar.filter.clone_from(&text)))
    .text_input_placeholder("Filter workspaces", FAINT)
    .center_single_line_text();

    let visible = app.visible();
    let rows: Vec<V> = if visible.is_empty() {
        vec![group(
            "",
            Style::default().padding(8.),
            [text("No workspace matches.", 12., FAINT)],
        )]
    } else {
        visible
            .into_iter()
            .map(|index| {
                let selected = index == app.selected;
                workspace_row(index, &app.workspaces[index], selected, state, ui)
            })
            .collect()
    };

    let header = group(
        "",
        Style::default().padding(4.),
        [bold("WORKSPACES", 10., FAINT)],
    );
    View::new(
        Node::new(Role::Navigation, "Workspaces")
            .id("sidebar")
            .styled(
                Style::column()
                    .width(Length::Px(SIDEBAR_WIDTH))
                    .padding(8.)
                    .gap(4.)
                    .clip(true)
                    .background(CHROME),
            ),
    )
    .children([header, filter].into_iter().chain(rows))
}

fn workspace_row(index: usize, workspace: &Workspace, selected: bool, state: State, ui: &Ui) -> V {
    let waiting = workspace.count(Status::Waiting);
    let name_color = match (selected, waiting > 0, workspace.sessions.len() > 1) {
        (true, _, _) | (_, true, _) => TEXT,
        (_, _, true) => MUTED,
        _ => FAINT,
    };
    let name = if selected {
        bold(&workspace.name, 12., name_color)
    } else {
        text(&workspace.name, 12., name_color)
    };
    let counters = [Status::Waiting, Status::Running, Status::Done]
        .into_iter()
        .filter_map(|status| counter(status, workspace.count(status)));
    let first_line = inline(8., [name, spacer()].into_iter().chain(counters));
    let second_line = text(&sessions_label(workspace.sessions.len()), 11., FAINT);
    let content = group(
        "",
        Style::column().grow(1.).padding(8.).gap(2.),
        [first_line, second_line],
    );
    // The left edge marks a workspace that has a session waiting.
    let edge = group(
        "",
        Style::default()
            .width(Length::Px(2.))
            .background(if waiting > 0 {
                AMBER
            } else {
                Color(0, 0, 0, 0)
            }),
        [],
    );
    let mut style = Style::row().radius(4.).clip(true);
    if selected {
        style = style.background(SELECTED);
    }
    View::new(
        Node::new(Role::Button, workspace.name.as_str())
            .id(format!("workspace-{index}"))
            .styled(style),
    )
    .children([edge, content])
    .on_press(select(state, ui, move |hangar| {
        hangar.select_workspace(index)
    }))
}

fn main_area(app: &Hangar, state: State, ui: &Ui) -> V {
    let style = Style::column().grow(1.).clip(true).background(CANVAS);
    let Some(workspace) = app.current() else {
        return group(
            "Sessions",
            style.padding(16.),
            [text("No workspace yet.", 13., FAINT)],
        );
    };
    let mut children = vec![tab_bar(workspace, state, ui), horizontal_line()];
    match workspace.current() {
        Some(session) => {
            children.push(info_line(session));
            children.push(horizontal_line());
            children.extend(terminal_area(session, state, ui));
        }
        None => children.push(group(
            "",
            Style::default().padding(16.),
            [text("This workspace has no session.", 13., FAINT)],
        )),
    }
    // A child keeps its natural width unless it is told to shrink. Without
    // this, many tabs would widen the terminal beyond the window.
    let main = Node::new(Role::Group, "Sessions")
        .id("main")
        .styled(style)
        .shrink_to_fit_width();
    View::new(main).children(children)
}

/// The terminal of a session, with what has to be said about its shell.
fn terminal_area(session: &Session, state: State, ui: &Ui) -> Vec<V> {
    let tab = session
        .live
        .and_then(|id| ui.as_ref().and_then(|sessions| sessions.tab(id)));
    match tab {
        Some(Tab::Running { live, fallback }) => {
            let mut parts = Vec::new();
            if let Some(shell) = fallback {
                let message = format!("rush was not found. This tab runs {}.", shell.display());
                parts.push(notice("shell-fallback", &message, []));
            }
            if let (Some(exit), Some(id)) = (session.exit, session.live) {
                let message = match exit {
                    ExitStatus::Code(0) => "The shell ended.".to_owned(),
                    ExitStatus::Code(code) => format!("The shell exited with code {code}."),
                    ExitStatus::Signal(signal) => format!("The shell ended by signal {signal}."),
                };
                let again =
                    button("start-again", "Start again").on_press(start_again(state, ui, id));
                parts.push(notice("shell-exit", &message, [again]));
            }
            parts.push(Live::view(&live));
            parts
        }
        Some(Tab::Failed(error)) => vec![terminal_message(session, &error)],
        None => vec![terminal_message(
            session,
            "The terminal view is not implemented yet.",
        )],
    }
}

fn button(id: &str, label: &str) -> V {
    View::new(
        Node::new(Role::Button, label).id(id).text(label).styled(
            Style::default()
                .padding(4.)
                .radius(4.)
                .font_size(11.)
                .background(RAISED)
                .foreground(TEXT)
                .border(1., LINE),
        ),
    )
}

/// A line above the terminal.
fn notice(id: &str, message: &str, actions: impl IntoIterator<Item = V>) -> V {
    let parts = [pad(4.), text(message, 11., TEXT), spacer()]
        .into_iter()
        .chain(actions)
        .chain([pad(4.)]);
    let style = Style::row()
        .height(Length::Px(32.))
        .gap(8.)
        .align(Align::Center)
        .background(CHROME);
    View::new(Node::new(Role::Group, message).id(id).styled(style)).children(parts)
}

fn tab_bar(workspace: &Workspace, state: State, ui: &Ui) -> V {
    let tabs = workspace
        .sessions
        .iter()
        .enumerate()
        .flat_map(|(index, session)| {
            [
                tab(index, session, index == workspace.selected, state, ui),
                vertical_line(),
            ]
        });
    let new = button("new-session", "+").on_press(open_tab(state, ui));
    let tabs = tabs.chain([inline(0., [pad(6.), new])]);
    View::new(
        Node::new(Role::TabList, "Sessions").id("tabs").styled(
            Style::row()
                .height(Length::Px(36.))
                .clip(true)
                .background(CHROME),
        ),
    )
    .children(tabs)
}

fn tab(index: usize, session: &Session, selected: bool, state: State, ui: &Ui) -> V {
    let name = if selected {
        bold(session.name(), 12., TEXT)
    } else {
        text(session.name(), 12., MUTED)
    };
    let mut parts = vec![dot(status_color(session.status)), name];
    if let Some(branch) = &session.branch {
        parts.push(text(branch, 11., FAINT));
    }
    parts.push(badge(session.program.label(), MUTED));
    let close = button(&format!("close-{index}"), "×");
    parts.push(close.on_press(close_tab(state, ui, Some(index))));
    parts.insert(0, pad(4.));
    parts.push(pad(4.));
    let mut style = Style::row().gap(8.).align(Align::Center);
    if selected {
        // Same colour as the terminal, so the tab reads as joined to it.
        style = style.background(CANVAS);
    }
    View::new(
        Node::new(Role::Tab, session.name())
            .id(format!("session-{index}"))
            .styled(style),
    )
    .children(parts)
    .on_press(select(state, ui, move |hangar| {
        hangar.select_session(index)
    }))
}

fn badge(label: &str, color: Color) -> V {
    group(
        "",
        Style::row()
            .padding(3.)
            .radius(4.)
            .background(RAISED)
            .border(1., LINE),
        [text(label, 11., color)],
    )
}

fn info_line(session: &Session) -> V {
    let mut parts = vec![text(&session.folder, 11., MUTED)];
    if let Some(branch) = &session.branch {
        parts.push(text("·", 11., FAINT));
        parts.push(text(branch, 11., CYAN));
    }
    parts.push(spacer());
    let color = status_color(session.status);
    let label = match session.exit {
        Some(_) => "Exited",
        None => session.status.label(),
    };
    parts.push(inline(6., [dot(color), text(label, 11., color)]));
    bar("Session", "info", 28., 8., parts)
}

/// Stands where there is no terminal, with the reason.
fn terminal_message(session: &Session, message: &str) -> V {
    let command = format!("{} in {}", session.program.label(), session.folder);
    View::new(
        Node::new(Role::Group, "Terminal")
            .id("terminal")
            .styled(Style::column().grow(1.).padding(12.).gap(6.).clip(true)),
    )
    .children([text(&command, 13., MUTED), text(message, 13., FAINT)])
}

fn status_bar() -> V {
    let hints = [
        ("⌘J", "Next waiting"),
        ("⌘T", "New session"),
        ("⌘1..9", "Switch tab"),
        ("⌘⇧[ ]", "Switch workspace"),
    ]
    .map(|(keys, action)| inline(4., [text(keys, 11., TEXT), text(action, 11., MUTED)]));
    bar("Shortcuts", "status-bar", 28., 16., hints)
}
