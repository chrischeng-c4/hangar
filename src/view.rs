//! The main window: top bar, workspace drawer, session tabs, context row,
//! terminal pane and shortcut bar. Layout follows `design/main-window.html`.
//!
//! The icons are Surface's Material Symbols. The controls are plain nodes:
//! Surface's Material components keep a 48px touch target, and the design is
//! drawn with 20px to 36px controls.

use std::sync::OnceLock;

use surface::{Align, Color, EdgeFade, Insets, Length, Node, Role, Style};
use surface_app::{CursorStyle, View};
use surface_material::{IconSize, MaterialSymbol, Theme, VectorIcon};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
use weave_desktop::{action, Action};

use crate::live::Live;
use crate::look::{
    DONE, ERROR, FONT_FAMILY, ON_SECONDARY_CONTAINER, ON_SURFACE, ON_SURFACE_VARIANT, OUTLINE,
    PRIMARY, RUNNING, SECONDARY_CONTAINER, SURFACE, SURFACE_HIGH, SURFACE_LOWEST, UI_FONT_FAMILY,
    WAITING,
};
use crate::review::{Finding, ReviewAgent, Severity};
use crate::sessions::Tab;
use crate::strip::{FADE, GAP};
use crate::terminal::{BlockKind, ExitStatus};
use crate::worktree_diff::{DiffBase, DiffLineKind};
use crate::{
    archive_finding, close_tab, close_tab_list, close_telemetry, dismiss_auto_nudge_notice,
    open_tab, paste_finding, run_session_review, select, select_diff_file, set_diff_base,
    set_review_agent, set_session_view, start_again, telemetry_view, toggle_auto_nudge, Hangar,
    Session, SessionView, Shared, Status, Ui, Workspace,
};

const SIDEBAR_WIDTH: f32 = 264.;
const TOP_BAR_HEIGHT: f32 = 48.;
const TAB_BAR_HEIGHT: f32 = 40.;
const TAB_HEIGHT: f32 = 36.;
/// The space to the right of the tabs and the terminal.
const MARGIN: f32 = 8.;
const COUNT_WIDTH: f32 = 56.;
const NEW_TAB_SIZE: f32 = 32.;
const TAB_LIST_WIDTH: f32 = 240.;
const TAB_ROW_HEIGHT: f32 = 36.;

pub(crate) type V = View<Action>;

/// A decorative icon of 16px. The ID only has to be unique.
pub(crate) fn icon(id: &str, artwork: &VectorIcon, color: Color) -> V {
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
        Status::Failed => (MaterialSymbol::Error.icon(), ERROR),
        Status::Waiting => (MaterialSymbol::HourglassEmpty.icon(), WAITING),
        Status::Running => (MaterialSymbol::PlayArrow.icon(), RUNNING),
        Status::Done => (MaterialSymbol::CheckCircle.icon(), DONE),
        Status::Idle => (MaterialSymbol::Terminal.icon(), OUTLINE),
    }
}

/// The icon, color and words for what a session does now.
pub(crate) fn state_of(
    session: &Session,
    tab: Option<&Tab>,
) -> (&'static VectorIcon, Color, String) {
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

pub(crate) fn tab_of(session: &Session, ui: &Ui) -> Option<Tab> {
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

pub(crate) fn text(content: &str, size: f32, color: Color) -> V {
    styled_text(content, type_style(size, color, UI_FONT_FAMILY))
}

/// A title: what the design draws in the medium weight.
pub(crate) fn medium(content: &str, size: f32, color: Color) -> V {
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
pub(crate) fn inline(gap: f32, children: impl IntoIterator<Item = V>) -> V {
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
pub(crate) fn gap(height: f32) -> V {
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
        [top_bar(app, state, ui), body]
            .into_iter()
            .chain(dialog(app, state, ui))
            .chain(crate::dialog::quit_dialog(app, state, ui))
            .chain(tab_list(app, state, ui))
            .chain(crate::picker::view(app, state, ui)),
    )
}

fn dialog_theme() -> &'static Theme {
    crate::dialog::theme()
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
        Some(_) => button.on_press(crate::open_workspace_dialog(state)),
        None => button,
    }
}

/// The window keeps the title bar of macOS, so this has no window controls.
fn top_bar(app: &Hangar, state: Shared, ui: &Ui) -> V {
    let title = app.current().map_or("hangar", |w| w.name.as_str());
    let mut left: Vec<V> = vec![medium(title, 14., ON_SURFACE)];
    if app.daemon_connected {
        let dot = group(
            "",
            Style::default()
                .width(Length::Px(6.))
                .height(Length::Px(6.))
                .radius(3.)
                .background(DONE),
            [],
        );
        let badge = View::new(
            Node::new(Role::Group, "hangard • live")
                .id("hangard-badge")
                .styled(
                    Style::row()
                        .height(Length::Px(24.))
                        .radius(12.)
                        .gap(6.)
                        .align(Align::Center)
                        .background(SURFACE_HIGH),
                ),
        )
        .children([pad(8.), dot, mono("hangard • live", 11., DONE), pad(8.)]);
        left.push(badge);
    }
    let mut right: Vec<V> = Vec::new();
    let failed_count = app.count(Status::Failed);
    if failed_count > 0 {
        let (art, color) = status_look(Status::Failed);
        let label = format!("{failed_count} failed");
        let style = Style::row()
            .height(Length::Px(32.))
            .radius(16.)
            .gap(6.)
            .align(Align::Center)
            .background(Color(147, 0, 10, 255));
        right.push(group(
            "",
            style,
            [
                pad(6.),
                icon("chip-failed", art, color),
                medium(&label, 12., ERROR),
                pad(6.),
            ],
        ));
    }
    right.extend(
        [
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
        }),
    );
    right.push(telemetry_view::sys_capsule(app, state, ui));
    right.push(telemetry_view::top_capsule(app, state, ui));
    bar(
        "Title bar",
        "title-bar",
        TOP_BAR_HEIGHT,
        16.,
        [inline(10., left), spacer(), inline(8., right)],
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
    .on_press(action(move || {
        state.0.with(|hangar| hangar.filter_focused.set(true));
    }))
    .on_input(move |text| {
        crate::change(state.1, move |hangar| {
            hangar.filter_focused.set(true);
            hangar.filter.clone_from(&text);
        })
    })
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
    let counters: Vec<V> = [
        Status::Failed,
        Status::Waiting,
        Status::Running,
        Status::Done,
    ]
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
            children.push(tab_bar(app, workspace, state, ui));
            match workspace.current() {
                Some(session) => {
                    children.push(context_row(app, session, state, ui));
                    if app.telemetry_open {
                        children.push(telemetry_view::panel(app, state, ui));
                        children.push(gap(4.));
                    } else {
                        children.extend(terminal_area(workspace.selected, session, state, ui));
                    }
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
    View::new(main).children([View::new(column).children(children), pad(MARGIN)])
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
            if session.status == Status::Failed && session.exit.is_none() {
                parts.extend(notice(
                    "agent-error",
                    (MaterialSymbol::Error, ERROR),
                    "Agent reported error via OSC 7501 · Included in ⌘J attention cycle",
                    [],
                ));
            }
            if let Some(strip) = osc7501_status_strip(session) {
                parts.extend(strip);
            }
            if let Some(strip) = auto_nudge_strip(session, state) {
                parts.extend(strip);
            }
            let body = match session.view {
                SessionView::Chat => Live::view(&live, move || {
                    state.0.with(|hangar| hangar.filter_focused.set(false));
                }),
                SessionView::Diff => worktree_diff_pane(session, state, ui),
                SessionView::Review => worktree_review_pane(session, state, ui),
            };
            parts.extend(pane(body));
            parts
        }
        Some(Tab::Failed(error)) => pane(failed(index, session.live, &error, state, ui)).into(),
        None => {
            let mut parts = Vec::new();
            if let Some(strip) = auto_nudge_strip(session, state) {
                parts.extend(strip);
            }
            parts.extend(pane(placeholder(session)));
            parts
        }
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

/// `Chat | Diff | Review` segmented control in the session header for git-backed tabs.
fn view_switcher(active: SessionView, state: Shared, ui: &Ui) -> V {
    let [chat_btn, diff_btn, review_btn] = [
        (SessionView::Chat, "view-chat", "Chat"),
        (SessionView::Diff, "view-diff", "Diff"),
        (SessionView::Review, "view-review", "Review"),
    ]
    .map(|(mode, id, label)| {
        let selected = active == mode;
        let (bg, fg) = if selected {
            (SECONDARY_CONTAINER, ON_SECONDARY_CONTAINER)
        } else {
            (Color::TRANSPARENT, ON_SURFACE_VARIANT)
        };
        let style = Style::row()
            .height(Length::Px(24.))
            .radius(999.)
            .align(Align::Center)
            .background(bg)
            .state_layer(ON_SURFACE);
        control(
            id,
            label,
            style,
            [pad(10.), medium(label, 11., fg), pad(10.)],
        )
        .on_press(set_session_view(state, ui, mode))
    });
    group(
        "Session views",
        Style::row()
            .height(Length::Px(28.))
            .radius(999.)
            .gap(2.)
            .align(Align::Center)
            .background(SURFACE_HIGH),
        [pad(2.), chat_btn, diff_btn, review_btn, pad(2.)],
    )
}

/// Lock-free Live Diff pane (Stitch screen `20ced9b394b34990808e370208220a66`).
fn worktree_diff_pane(session: &Session, state: Shared, ui: &Ui) -> V {
    let [head_btn, merge_btn] = [
        (DiffBase::Head, "diff-base-head", "Base: HEAD"),
        (DiffBase::MergeBase, "diff-base-merge", "main (merge-base)"),
    ]
    .map(|(base, id, label)| {
        let selected = session.diff_base == base;
        let (bg, fg) = if selected {
            (SECONDARY_CONTAINER, ON_SECONDARY_CONTAINER)
        } else {
            (SURFACE_HIGH, ON_SURFACE_VARIANT)
        };
        text_button(id, label, bg, fg).on_press(set_diff_base(state, ui, base))
    });

    let summary_text = match &session.diff {
        Some(diff) => format!(
            "+{} −{} across {} files",
            diff.total_additions,
            diff.total_deletions,
            diff.files.len()
        ),
        None => "No diff loaded".to_owned(),
    };
    let refresh = text_button("diff-refresh", "Refresh", SURFACE_HIGH, ON_SURFACE)
        .on_press(set_session_view(state, ui, SessionView::Diff));
    let toolbar = group(
        "Diff toolbar",
        Style::row()
            .height(Length::Px(40.))
            .gap(8.)
            .align(Align::Center),
        [
            head_btn,
            merge_btn,
            mono("Lock-free · GIT_OPTIONAL_LOCKS=0", 11., OUTLINE),
            spacer(),
            mono(&summary_text, 12., ON_SURFACE_VARIANT),
            refresh,
        ],
    );

    let (file_rows, diff_rows) = match &session.diff {
        Some(diff) if !diff.files.is_empty() => {
            let files: Vec<V> = diff
                .files
                .iter()
                .enumerate()
                .map(|(i, file)| {
                    let selected = diff.selected_file.as_deref() == Some(file.path.as_str());
                    let bg = if selected {
                        SECONDARY_CONTAINER
                    } else {
                        Color::TRANSPARENT
                    };
                    let fg = if selected {
                        ON_SECONDARY_CONTAINER
                    } else {
                        ON_SURFACE
                    };
                    let stats = format!("+{} -{}", file.additions, file.deletions);
                    control(
                        &format!("diff-file-{i}"),
                        &file.path,
                        Style::row()
                            .height(Length::Px(32.))
                            .radius(8.)
                            .gap(6.)
                            .align(Align::Center)
                            .background(bg)
                            .state_layer(ON_SURFACE),
                        [
                            pad(8.),
                            mono(file.status.badge(), 11., WAITING),
                            mono(&file.path, 12., fg),
                            spacer(),
                            mono(&stats, 11., ON_SURFACE_VARIANT),
                            pad(8.),
                        ],
                    )
                    .on_press(select_diff_file(state, ui, file.path.clone()))
                })
                .collect();
            let lines: Vec<V> = diff
                .diff_lines
                .iter()
                .map(|line| {
                    let (fg, bg) = match line.kind {
                        DiffLineKind::Added => (DONE, Color(18, 51, 33, 255)),
                        DiffLineKind::Removed => (ERROR, Color(59, 22, 27, 255)),
                        DiffLineKind::Hunk => (PRIMARY, Color(30, 58, 74, 255)),
                        DiffLineKind::Header => (ON_SURFACE_VARIANT, Color::TRANSPARENT),
                        DiffLineKind::Context => (ON_SURFACE, Color::TRANSPARENT),
                    };
                    group(
                        "",
                        Style::row()
                            .height(Length::Px(20.))
                            .align(Align::Center)
                            .background(bg),
                        [pad(8.), mono(&line.text, 12., fg)],
                    )
                })
                .collect();
            (files, lines)
        }
        _ => (
            vec![text("Working tree is clean.", 12., ON_SURFACE_VARIANT)],
            vec![text(
                "No changes against selected base.",
                12.,
                ON_SURFACE_VARIANT,
            )],
        ),
    };

    let rail = View::new(
        Node::new(Role::Group, "Changed files")
            .id("diff-file-rail")
            .styled(
                Style::column()
                    .width(Length::Px(248.))
                    .gap(4.)
                    .padding(8.)
                    .radius(12.)
                    .clip(true)
                    .background(SURFACE_HIGH),
            ),
    )
    .children(file_rows);
    let viewer = View::new(
        Node::new(Role::Group, "Diff content")
            .id("diff-content")
            .styled(
                Style::column()
                    .grow(1.)
                    .gap(1.)
                    .padding(8.)
                    .radius(12.)
                    .clip(true)
                    .background(SURFACE_LOWEST),
            ),
    )
    .children(diff_rows);
    let split = group(
        "",
        Style::row().grow(1.).gap(12.).clip(true),
        [rail, viewer],
    );

    View::new(
        Node::new(Role::Group, "Worktree Diff")
            .id("worktree-diff-pane")
            .styled(pane_style().padding(16.).gap(12.)),
    )
    .children([toolbar, split])
}

/// Agent-agnostic Code Review pane (Stitch screen `5ceed44fb5d34ff791f6e8ff953f9d92`).
fn worktree_review_pane(session: &Session, state: Shared, ui: &Ui) -> V {
    let [claude_btn, codex_btn, agy_btn] = [
        (ReviewAgent::Claude, "review-agent-claude"),
        (ReviewAgent::Codex, "review-agent-codex"),
        (ReviewAgent::Agy, "review-agent-agy"),
    ]
    .map(|(agent, id)| {
        let selected = session.review.agent == agent;
        let (bg, fg) = if selected {
            (SECONDARY_CONTAINER, ON_SECONDARY_CONTAINER)
        } else {
            (SURFACE_HIGH, ON_SURFACE_VARIANT)
        };
        text_button(id, agent.label(), bg, fg).on_press(set_review_agent(state, agent))
    });

    let archived_label = format!("Archived ({})", session.review.archived_count());
    let run_btn = text_button("review-run", "Run Review", PRIMARY, SURFACE_LOWEST)
        .on_press(run_session_review(state, ui));
    let toolbar = group(
        "Review toolbar",
        Style::row()
            .height(Length::Px(40.))
            .gap(8.)
            .align(Align::Center),
        [
            claude_btn,
            codex_btn,
            agy_btn,
            mono(session.review.agent.badge(), 11., OUTLINE),
            spacer(),
            text(&archived_label, 12., ON_SURFACE_VARIANT),
            run_btn,
        ],
    );

    let mut body_items: Vec<V> = Vec::new();
    if let Some(err) = &session.review.error {
        body_items.push(text(err, 12., ERROR));
    }
    let active = session.review.active_findings();
    if active.is_empty() {
        body_items.push(text(
            "No active review findings. Click Run Review to analyze this worktree read-only.",
            13.,
            ON_SURFACE_VARIANT,
        ));
    } else {
        for finding in active {
            body_items.push(finding_card(finding, state, ui));
        }
    }

    let list = group("", Style::column().grow(1.).gap(10.).clip(true), body_items);
    View::new(
        Node::new(Role::Group, "Code Review")
            .id("worktree-review-pane")
            .styled(pane_style().padding(16.).gap(12.)),
    )
    .children([toolbar, list])
}

fn finding_card(finding: &Finding, state: Shared, ui: &Ui) -> V {
    let (sev_fg, sev_bg) = match finding.severity {
        Severity::High => (ERROR, Color(147, 0, 10, 255)),
        Severity::Medium => (WAITING, Color(72, 48, 16, 255)),
        Severity::Low => (PRIMARY, Color(18, 52, 72, 255)),
    };
    let sev_pill = group(
        "",
        Style::row()
            .height(Length::Px(20.))
            .radius(999.)
            .align(Align::Center)
            .background(sev_bg),
        [
            pad(8.),
            medium(finding.severity.label(), 11., sev_fg),
            pad(8.),
        ],
    );
    let loc = finding.location();
    let header = group(
        "",
        Style::row().gap(8.).align(Align::Center),
        [
            sev_pill,
            mono(&loc, 12., ON_SURFACE_VARIANT),
            medium(&finding.title, 13., ON_SURFACE),
        ],
    );
    let archive_btn = text_button(
        &format!("finding-archive-{}", finding.id),
        "Archive",
        Color::TRANSPARENT,
        ON_SURFACE_VARIANT,
    )
    .on_press(archive_finding(state, finding.id));
    let paste_btn = text_button(
        &format!("finding-paste-{}", finding.id),
        "Paste to Chat",
        SECONDARY_CONTAINER,
        ON_SECONDARY_CONTAINER,
    )
    .on_press(paste_finding(state, ui, finding.clone()));
    let actions = group(
        "",
        Style::row().gap(8.).align(Align::Center),
        [spacer(), archive_btn, paste_btn],
    );
    View::new(
        Node::new(Role::Group, &finding.title)
            .id(format!("finding-{}", finding.id))
            .styled(
                Style::column()
                    .padding(12.)
                    .radius(12.)
                    .gap(6.)
                    .background(SURFACE_HIGH),
            ),
    )
    .children([
        header,
        text(&finding.rationale, 12., ON_SURFACE_VARIANT),
        actions,
    ])
}

/// 44 px OSC 7501 detail strip (Stitch screen `d206cd9cbb684503bf7b1e3307fb4e10`):
/// shows block kind pill (`Permission` / `Question` / `Auth`), `title`, `msg`,
/// determinate `#38bdf8` progress bar + `%`, and active sub-task count.
fn osc7501_status_strip(session: &Session) -> Option<[V; 2]> {
    let has_details = session.block_kind.is_some()
        || session.task_title.is_some()
        || session.task_message.is_some()
        || session.progress.is_some()
        || session.subtasks > 0;
    if !has_details {
        return None;
    }

    let mut parts: Vec<V> = vec![pad(8.)];
    if let Some(kind) = session.block_kind {
        let (fg, bg) = match kind {
            BlockKind::Permission => (Color(255, 185, 95, 255), Color(72, 48, 16, 255)),
            BlockKind::Question => (Color(56, 189, 248, 255), Color(18, 52, 72, 255)),
            BlockKind::Auth => (Color(221, 184, 255, 255), Color(58, 34, 82, 255)),
        };
        let pill = View::new(
            Node::new(Role::Group, kind.label())
                .id("osc7501-kind")
                .styled(
                    Style::row()
                        .height(Length::Px(22.))
                        .radius(999.)
                        .align(Align::Center)
                        .background(bg),
                ),
        )
        .children([pad(8.), medium(kind.label(), 11., fg), pad(8.)]);
        parts.push(pill);
    }
    if let Some(title) = &session.task_title {
        parts.push(medium(title, 13., ON_SURFACE));
    }
    if let Some(msg) = &session.task_message {
        if session.task_title.as_deref() != Some(msg.as_str()) {
            parts.push(text(msg, 12., ON_SURFACE_VARIANT));
        }
    }
    parts.push(spacer());
    if let Some(pct) = session.progress {
        let clamped = pct.min(100);
        let fill_width = (f32::from(clamped) / 100.0) * 80.0;
        let fill = View::new(
            Node::new(Role::Group, "").styled(
                Style::row()
                    .width(Length::Px(fill_width))
                    .height(Length::Px(6.))
                    .radius(3.)
                    .background(Color(56, 189, 248, 255)),
            ),
        );
        let track = View::new(
            Node::new(Role::Group, format!("{clamped}%"))
                .id("osc7501-progress")
                .styled(
                    Style::row()
                        .width(Length::Px(80.))
                        .height(Length::Px(6.))
                        .radius(3.)
                        .clip(true)
                        .background(SURFACE_LOWEST),
                ),
        )
        .children([fill]);
        parts.push(track);
        parts.push(mono(&format!("{clamped}%"), 11., ON_SURFACE_VARIANT));
    }
    if session.subtasks > 0 {
        let label = if session.subtasks == 1 {
            "1 sub-task".to_owned()
        } else {
            format!("{} sub-tasks", session.subtasks)
        };
        let chip = View::new(
            Node::new(Role::Group, &label)
                .id("osc7501-subtasks")
                .styled(
                    Style::row()
                        .height(Length::Px(22.))
                        .radius(999.)
                        .align(Align::Center)
                        .background(SECONDARY_CONTAINER),
                ),
        )
        .children([pad(8.), text(&label, 11., ON_SECONDARY_CONTAINER), pad(8.)]);
        parts.push(chip);
    }
    parts.push(pad(8.));

    let style = Style::row()
        .grow(1.)
        .height(Length::Px(44.))
        .radius(12.)
        .gap(8.)
        .align(Align::Center)
        .background(SURFACE_HIGH);
    let strip = View::new(
        Node::new(Role::Group, "Session status details")
            .id("osc7501-status-strip")
            .styled(style),
    )
    .children(parts);
    Some([inset(Style::row(), strip), gap(8.)])
}

/// 40px inline auto-nudge status strip (Stitch Screen `c63ede278bcb4b7792ba368670c0f8aa`):
/// displays `Auto-nudged → AskUserQuestion (1.5s)`, `anti-loop 1/1`, and dismiss `×`.
fn auto_nudge_strip(session: &Session, state: Shared) -> Option<[V; 2]> {
    let notice = session.auto_nudge_notice.as_ref()?;
    let secs = notice.debounce_ms as f32 / 1000.0;
    let label = format!("Auto-nudged → AskUserQuestion ({secs:.1}s)");
    let chip = View::new(
        Node::new(Role::Group, "anti-loop 1/1")
            .id("auto-nudge-antiloop")
            .styled(
                Style::row()
                    .height(Length::Px(22.))
                    .radius(999.)
                    .align(Align::Center)
                    .background(SECONDARY_CONTAINER),
            ),
    )
    .children([
        pad(8.),
        mono("anti-loop 1/1", 11., ON_SECONDARY_CONTAINER),
        pad(8.),
    ]);
    let dismiss = icon_button(
        "auto-nudge-dismiss",
        "Dismiss auto-nudge notice",
        24.,
        MaterialSymbol::Close,
    )
    .on_press(dismiss_auto_nudge_notice(state));

    let style = Style::row()
        .grow(1.)
        .height(Length::Px(40.))
        .radius(12.)
        .gap(8.)
        .align(Align::Center)
        .background(SURFACE_HIGH);
    let strip = View::new(
        Node::new(Role::Group, &label)
            .id("auto-nudge-strip")
            .styled(style),
    )
    .children([
        pad(10.),
        symbol("auto-nudge-icon", MaterialSymbol::Bolt, PRIMARY),
        medium(&label, 12., ON_SURFACE),
        chip,
        spacer(),
        dismiss,
        pad(8.),
    ]);
    Some([inset(Style::row(), strip), gap(8.)])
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

fn tab_bar(app: &Hangar, workspace: &Workspace, state: Shared, ui: &Ui) -> V {
    let count = workspace.sessions.len();
    let mut children = vec![pad(2.)];
    children.push(tab_strip(app, workspace, state, ui));
    if count > 0 {
        children.push(count_button(count, state));
    }
    children.push(
        icon_button("new-session", "New tab", NEW_TAB_SIZE, MaterialSymbol::Add)
            .on_press(open_tab(state, ui)),
    );
    group(
        "",
        Style::row()
            .height(Length::Px(TAB_BAR_HEIGHT))
            .gap(GAP)
            .align(Align::Center),
        children,
    )
}

/// The tabs, scrolled horizontally by Surface with native edge fades.
fn tab_strip(app: &Hangar, workspace: &Workspace, state: Shared, ui: &Ui) -> V {
    let tabs = workspace
        .sessions
        .iter()
        .enumerate()
        .map(|(index, session)| {
            let selected = index == workspace.selected;
            tab(index, session, selected, state, ui)
        });
    let row = Style::row().height(Length::Px(TAB_HEIGHT)).gap(GAP);
    let (left, right) = app.strip_fade;
    let mut node = Node::new(Role::TabList, "Sessions")
        .id("tabs")
        .shrink_to_fit_width()
        .styled(
            Style::row()
                .height(Length::Px(TAB_BAR_HEIGHT))
                .align(Align::Center)
                .clip(true),
        );
    if left || right {
        node = node.edge_fade(EdgeFade::horizontal(
            if left { FADE } else { 0. },
            if right { FADE } else { 0. },
        ));
    }
    let strip_ctl = app.strip_ctl.clone();
    View::new(node)
        .children([group("", row, tabs)])
        .on_scroll_input(move |input| {
            let delta = input.delta;
            let strip_ctl = strip_ctl.clone();
            Some(action(move || {
                strip_ctl.wheel(delta);
            }))
        })
}

/// Stays at the end of the strip, and opens the list of all tabs.
fn count_button(count: usize, (_, set_state): Shared) -> V {
    let style = Style::row()
        .width(Length::Px(COUNT_WIDTH))
        .height(Length::Px(NEW_TAB_SIZE))
        .radius(16.)
        .gap(2.)
        .align(Align::Center)
        .justify(Align::Center)
        .background(SURFACE_HIGH)
        .state_layer(ON_SURFACE);
    let parts = [
        medium(&count.to_string(), 12., ON_SURFACE),
        symbol(
            "tab-count-symbol",
            MaterialSymbol::ExpandMore,
            ON_SURFACE_VARIANT,
        ),
    ];
    control("tab-count", &format!("All tabs, {count}"), style, parts).on_press(action(move || {
        set_state.update(|hangar| hangar.tab_list = true)
    }))
}

/// All tabs of the workspace, below the count button. It is over the window,
/// so no key reaches the terminal while it is open.
fn tab_list(app: &Hangar, state: Shared, ui: &Ui) -> Option<V> {
    let workspace = app.current().filter(|_| app.tab_list)?;
    let top = TOP_BAR_HEIGHT + TAB_BAR_HEIGHT;
    let right = MARGIN + NEW_TAB_SIZE + GAP;
    let left = (app.window.0 - right - TAB_LIST_WIDTH).max(MARGIN);
    let all = TAB_ROW_HEIGHT * workspace.sessions.len() as f32;
    // The menu pads its items by 8px; 8px stay free below it.
    let height = all.min(app.window.1 - top - 24.).max(TAB_ROW_HEIGHT);
    let rows = workspace
        .sessions
        .iter()
        .enumerate()
        .map(|(index, session)| tab_row(index, session, index == workspace.selected, state, ui));
    let list = Node::new(Role::Group, "Tabs")
        .id("tab-list-rows")
        .styled(Style::column().height(Length::Px(height)).clip(true));
    let list = View::new(list)
        .children([group("", Style::column(), rows)])
        .vertical_touch_scroll()
        .accessibility_scroll_pages();
    let menu = dialog_theme().menu_at(
        "tab-list",
        "All tabs",
        (left, top),
        [list],
        close_tab_list(state, ui),
    );
    Some(menu.modal_initial_focus(format!("tab-row-{}", workspace.selected)))
}

fn tab_row(index: usize, session: &Session, selected: bool, state: Shared, ui: &Ui) -> V {
    let (art, color, _) = state_of(session, tab_of(session, ui).as_ref());
    let mut style = Style::row()
        .height(Length::Px(TAB_ROW_HEIGHT))
        .radius(8.)
        .gap(8.)
        .align(Align::Center)
        .state_layer(ON_SURFACE);
    let ink = if selected {
        style = style.background(SECONDARY_CONTAINER);
        ON_SECONDARY_CONTAINER
    } else {
        ON_SURFACE
    };
    let name = Node::new(Role::Group, "")
        .styled(Style::row().grow(1.).clip(true))
        .shrink_to_fit_width();
    let parts = [
        pad(0.),
        icon(&format!("tab-row-{index}-status"), art, color),
        View::new(name).children([medium(&title(session.name()), 13., ink)]),
        text(session.program.label(), 11., OUTLINE),
        pad(0.),
    ];
    let label = format!("{}, {}", session.name(), session.program.label());
    let id = format!("tab-row-{index}");
    // The row does not clip: a clip with an ID would take the wheel from the
    // list around it.
    let node = Node::new(Role::MenuItem, &label).id(id).styled(style);
    View::new(node)
        .children(parts)
        .cursor(CursorStyle::Pointer)
        .on_press(select(state.1, ui, move |hangar| {
            hangar.select_session(index);
            hangar.tab_list = false;
        }))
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
        pad(8.),
        icon(&format!("session-{index}-status"), art, color),
        medium(&title(session.name()), 13., ON_SURFACE),
    ];
    if let Some(branch) = &session.branch {
        parts.push(text(branch, 12., ON_SURFACE_VARIANT));
    }
    parts.push(text(session.program.label(), 11., OUTLINE));
    if session.status == Status::Failed {
        let badge = View::new(
            Node::new(Role::Group, "Failed")
                .id(format!("session-{index}-failed"))
                .styled(
                    Style::row()
                        .height(Length::Px(18.))
                        .radius(999.)
                        .align(Align::Center)
                        .background(Color(147, 0, 10, 255)),
                ),
        )
        .children([pad(6.), medium("Failed", 11., ERROR), pad(6.)]);
        parts.push(badge);
    }
    let mut style = Style::row()
        .height(Length::Px(TAB_HEIGHT))
        .radius(8.)
        .gap(8.)
        .align(Align::Center)
        .justify(Align::Center)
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
    parts.push(pad(8.));
    if selected {
        let indicator_color = if session.status == Status::Failed {
            ERROR
        } else {
            PRIMARY
        };
        let indicator = Style::default()
            .absolute(Insets {
                left: Length::Px(12.),
                right: Length::Px(12.),
                top: Length::Auto,
                bottom: Length::Px(0.),
            })
            .height(Length::Px(3.))
            .radius(1.5)
            .background(indicator_color);
        parts.push(group("", indicator, []));
        parts.push(View::new(
            Node::new(Role::Group, "")
                .id("selected-tab-bounds")
                .styled(Style::default().absolute(Insets::all(0.))),
        ));
    }
    let node = Node::new(Role::Tab, session.name())
        .id(format!("session-{index}"))
        .styled(style.clip(true));
    View::new(node)
        .children(parts)
        .on_press(select(state.1, ui, move |hangar| {
            hangar.select_session(index)
        }))
        .cursor(CursorStyle::Pointer)
}

fn context_row(app: &Hangar, session: &Session, state: Shared, ui: &Ui) -> V {
    let mut parts = vec![mono(&session.folder, 12., ON_SURFACE_VARIANT)];
    if let Some(branch) = &session.branch {
        let style = Style::row()
            .height(Length::Px(24.))
            .radius(8.)
            .align(Align::Center)
            .background(SURFACE_HIGH);
        parts.push(pad(4.));
        parts.push(
            View::new(
                Node::new(Role::Group, branch)
                    .id("info-branch")
                    .styled(style),
            )
            .children([pad(10.), medium(branch, 11., ON_SURFACE), pad(10.)]),
        );
        parts.push(pad(8.));
        parts.push(view_switcher(session.view, state, ui));
    }
    let session_id = session
        .live
        .map_or_else(|| "0".to_owned(), |id| id.to_string());
    let active_cmds = app
        .telemetry
        .as_ref()
        .map_or(0, |snap| snap.active_cmds_for(&session_id));
    if active_cmds > 0 {
        let cmds_label = if active_cmds == 1 {
            "1 active cmd".to_owned()
        } else {
            format!("{active_cmds} active cmds")
        };
        let style = Style::row()
            .height(Length::Px(24.))
            .radius(8.)
            .align(Align::Center)
            .background(SECONDARY_CONTAINER);
        parts.push(pad(4.));
        parts.push(
            View::new(
                Node::new(Role::Group, &cmds_label)
                    .id("info-active-cmds")
                    .styled(style),
            )
            .children([
                pad(8.),
                medium(&cmds_label, 11., ON_SECONDARY_CONTAINER),
                pad(8.),
            ]),
        );
    }
    let live_id = session.live.unwrap_or(0);
    if let Some(tree_badge) = app
        .sys_metrics
        .as_ref()
        .and_then(|sys| sys.session(live_id))
        .and_then(crate::sys_metrics::format_session_badge)
    {
        let style = Style::row()
            .height(Length::Px(24.))
            .radius(8.)
            .align(Align::Center)
            .background(SURFACE_HIGH);
        parts.push(pad(4.));
        parts.push(
            View::new(
                Node::new(Role::Group, &tree_badge)
                    .id("info-sys-tree")
                    .styled(style),
            )
            .children([pad(8.), mono(&tree_badge, 11., ON_SURFACE_VARIANT), pad(8.)]),
        );
    }
    if let Some(summary) = &session.task_summary {
        let label = match session.progress {
            Some(pct) => format!("{summary} ({pct}%)"),
            None => summary.clone(),
        };
        parts.push(pad(8.));
        parts.push(
            View::new(
                Node::new(Role::Group, &label)
                    .id("info-task-summary")
                    .styled(Style::row().align(Align::Center).clip(true)),
            )
            .children([text(&label, 12., ON_SURFACE)]),
        );
    }
    let (art, color, label) = state_of(session, tab_of(session, ui).as_ref());
    let label_color = if color == ERROR {
        ERROR
    } else {
        ON_SURFACE_VARIANT
    };
    parts.push(spacer());
    let (auto_label, auto_bg, auto_fg) = if app.auto_nudge_enabled {
        ("Auto-Ask ON", SECONDARY_CONTAINER, ON_SECONDARY_CONTAINER)
    } else {
        ("Auto-Ask OFF", SURFACE_HIGH, ON_SURFACE_VARIANT)
    };
    let auto_pill = control(
        "info-auto-nudge",
        auto_label,
        Style::row()
            .height(Length::Px(28.))
            .radius(14.)
            .align(Align::Center)
            .background(auto_bg)
            .foreground(auto_fg)
            .state_layer(auto_fg),
        [pad(10.), medium(auto_label, 11., auto_fg), pad(10.)],
    )
    .on_press(toggle_auto_nudge(state));
    parts.push(auto_pill);
    parts.push(pad(8.));
    parts.push(inline(
        6.,
        [
            icon("info-status", art, color),
            text(&label, 12., label_color),
        ],
    ));
    if app.telemetry_open {
        parts.push(pad(8.));
        parts.push(
            text_button(
                "telemetry-close",
                "Back to Terminal",
                SECONDARY_CONTAINER,
                ON_SECONDARY_CONTAINER,
            )
            .on_press(close_telemetry(state, ui)),
        );
    }
    bar("Session", "info", 36., 12., parts)
}

fn shortcut_bar(app: &Hangar, ui: &Ui) -> V {
    let mut hint_pairs = vec![
        ("⌘T", "New tab"),
        ("⌘← →", "Switch tab"),
        ("⌘P", "Go to tab"),
        ("⌘1-9", "Workspace"),
        ("⌘J", "Next waiting"),
    ];
    if app.telemetry_open {
        hint_pairs.push(("Esc", "Terminal"));
    }
    let hints: Vec<V> = hint_pairs
        .into_iter()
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
        })
        .collect();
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
