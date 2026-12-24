//! The list of all tabs with the quiet ones folded (#279): its groups, the
//! line of the fold, and the button in the strip that opens it. The rules are
//! in docs/quiet-tabs.md.

use std::collections::HashMap;

use surface::{Align, Color, Insets, Length, Node, Role, Style};
use surface_app::{CursorStyle, Key, Modifiers, View};
use surface_material::MaterialSymbol;
use weave_desktop::{action, Action};

use crate::look::{DIALOG, DONE, ON_SURFACE, ON_SURFACE_VARIANT, OUTLINE, PRIMARY, SURFACE};
use crate::view::{
    control, gap, group, icon, medium, open_tab_list, pad, spacer, status_look, symbol, tab_row,
    TAB_ROW_HEIGHT, V,
};
use crate::{Rusterm, Session, Shared, Status, Ui, Workspace};

const GROUP_LINE: f32 = 26.;
/// Between the groups and the line of the fold.
const FOLD_GAP: f32 = 4.;
/// The switch with the line above it.
pub(crate) const SWITCH_ROW: f32 = 37.;

/// In the order of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Pinned,
    NeedsUser,
    Working,
    JustUsed,
    Quiet,
}

impl Group {
    fn of(tab: &Session) -> Self {
        if tab.pinned {
            Self::Pinned
        } else if tab.needs_the_user() {
            Self::NeedsUser
        } else if tab.status == Status::Running {
            Self::Working
        } else if tab.folded {
            Self::Quiet
        } else {
            Self::JustUsed
        }
    }

    fn look(self) -> (&'static str, &'static str) {
        match self {
            Self::Pinned => ("tab-group-pinned", "Pinned"),
            Self::NeedsUser => ("tab-group-needs-you", "Needs you"),
            Self::Working => ("tab-group-working", "Working"),
            Self::JustUsed => ("tab-group-just-used", "Just used"),
            Self::Quiet => ("tab-group-quiet", "Quiet"),
        }
    }
}

/// The open list: where each tab stands, from the moment at which the list was
/// opened. A tab that changes its state meanwhile stays there.
#[derive(Clone, Debug)]
pub(crate) struct Groups {
    workspace: u64,
    /// The group and the id of each tab, from the top to the bottom.
    rows: Vec<(Group, String)>,
    /// The fold is open.
    open: bool,
    /// The user has opened or closed the fold in this list.
    changed: bool,
    /// The keyboard starts at the fold and not at the shown tab.
    pub(crate) starts_at_fold: bool,
}

/// The groups of the tabs. `None` when no tab is folded: then the list is a
/// plain one.
fn sorted(workspace: &Workspace) -> Option<Vec<(Group, String)>> {
    let tabs = workspace.sessions.iter();
    let mut rows: Vec<_> = tabs
        .map(|tab| (Group::of(tab), tab.tab_id.clone()))
        .collect();
    rows.sort_by_key(|(group, _)| *group);
    let folds = rows.last().is_some_and(|(group, _)| *group == Group::Quiet);
    folds.then_some(rows)
}

impl Rusterm {
    /// Opens the list of all tabs. From the number of the quiet tabs its fold
    /// is open, for this time.
    pub(crate) fn show_tab_list(&mut self, at_fold: bool) {
        self.tab_menu = None;
        self.workspace_menu = None;
        self.workspace_sort_menu = false;
        self.tab_list = true;
        self.tab_groups = self.current().and_then(|w| Groups::of(w, at_fold));
        // It stays until the list closes, also when nothing is left to fold.
        let kept = self.current().is_some_and(|w| w.keep_quiet_tabs);
        self.fold_switch = kept || self.tab_groups.is_some();
    }

    fn switch_folding(&mut self, on: bool) {
        self.set_folding(on);
        self.tab_groups = self.current().and_then(|w| Groups::of(w, false));
    }

    /// The user has chosen another sorting in the open list.
    pub(crate) fn sort_tab_groups(&mut self) {
        let rows = self.current().and_then(sorted);
        self.tab_groups = self
            .tab_groups
            .take()
            .zip(rows)
            .map(|(groups, rows)| Groups { rows, ..groups });
    }

    fn open_fold(&mut self, open: bool) {
        let Some(groups) = &mut self.tab_groups else {
            return;
        };
        groups.open = open;
        groups.changed = true;
        if let Some(workspace) = self.current_mut() {
            workspace.quiet_open = open;
        }
    }

    /// The groups of the open list, unless it shows another workspace now.
    pub(crate) fn tab_groups(&self) -> Option<&Groups> {
        let shown = self.current()?.key.number();
        let groups = self.tab_groups.as_ref();
        groups.filter(|groups| groups.workspace == shown)
    }
}

impl Groups {
    fn of(workspace: &Workspace, at_fold: bool) -> Option<Self> {
        Some(Self {
            workspace: workspace.key.number(),
            rows: sorted(workspace)?,
            open: at_fold || workspace.quiet_open,
            changed: false,
            starts_at_fold: at_fold,
        })
    }

    /// The tabs of each group, by their places in the workspace. A tab that
    /// was opened after the list was is in use.
    fn places(&self, workspace: &Workspace) -> Vec<(Group, Vec<usize>)> {
        let tabs = workspace.sessions.iter().enumerate();
        let mut places: HashMap<&str, usize> = tabs
            .map(|(index, tab)| (tab.tab_id.as_str(), index))
            .collect();
        let known = self.rows.iter();
        let mut rows: Vec<(Group, usize)> = known
            .filter_map(|(group, id)| Some((*group, places.remove(id.as_str())?)))
            .collect();
        let mut later: Vec<usize> = places.into_values().collect();
        later.sort_unstable();
        rows.extend(later.into_iter().map(|index| (Group::JustUsed, index)));
        rows.sort_by_key(|(group, _)| *group);
        rows.chunk_by(|a, b| a.0 == b.0)
            .map(|rows| (rows[0].0, rows.iter().map(|(_, index)| *index).collect()))
            .collect()
    }

    /// The rows of the list and their height.
    pub(crate) fn view(&self, workspace: &Workspace, state: Shared, ui: &Ui) -> (Vec<V>, f32) {
        let mut height = 0.;
        let mut parts = Vec::new();
        for (group, tabs) in self.places(workspace) {
            let rows = tabs.iter().map(|&index| {
                let tab = &workspace.sessions[index];
                let shown = index == workspace.selected;
                tab_row(index, tab, shown, tab.new_result, state, ui)
            });
            let mut children = Vec::new();
            if group == Group::Quiet {
                let quiet = tabs.iter().map(|&index| &workspace.sessions[index]);
                children.push(gap(FOLD_GAP));
                children.push(fold_line(&Counts::of(quiet), self.open, state));
                height += FOLD_GAP + TAB_ROW_HEIGHT;
            } else {
                children.push(group_line(group, tabs.len()));
                height += GROUP_LINE;
            }
            if group != Group::Quiet || self.open {
                height += TAB_ROW_HEIGHT * tabs.len() as f32;
                children.extend(rows);
            }
            let (id, name) = group.look();
            let name = format!("{name}, {}", counted(tabs.len()));
            let node = Node::new(Role::Group, &name).id(id).styled(Style::column());
            parts.push(View::new(node).children(children));
        }
        parts.push(self.said());
        (parts, height)
    }

    /// Says that the fold was opened or closed. A screen reader is told of a
    /// new text, and not of the changed state of the line. It is always there
    /// and has a size, because only then the text counts as new.
    fn said(&self) -> V {
        let text = match (self.changed, self.open) {
            (false, _) => "",
            (true, true) => "Quiet tabs open",
            (true, false) => "Quiet tabs closed",
        };
        let inset = Insets {
            left: Length::Px(0.),
            right: Length::Px(0.),
            top: Length::Px(0.),
            bottom: Length::Auto,
        };
        let style = Style::default()
            .absolute(inset)
            .height(Length::Px(1.))
            .foreground(Color::TRANSPARENT);
        View::new(
            Node::new(Role::Status, text)
                .id("tab-fold-said")
                .text(text)
                .assertive_live_status()
                .styled(style),
        )
    }
}

fn counted(tabs: usize) -> String {
    format!("{tabs} {}", if tabs == 1 { "tab" } else { "tabs" })
}

/// What the line of the fold and the button in the strip say.
struct Counts {
    quiet: usize,
    need: usize,
    new: usize,
}

impl Counts {
    fn of<'a>(tabs: impl Iterator<Item = &'a Session>) -> Self {
        let none = Self {
            quiet: 0,
            need: 0,
            new: 0,
        };
        tabs.fold(none, |all, tab| Self {
            quiet: all.quiet + 1,
            need: all.need + usize::from(tab.needs_the_user()),
            new: all.new + usize::from(tab.new_result),
        })
    }

    fn needs(&self) -> Option<String> {
        let verb = if self.need == 1 { "needs" } else { "need" };
        (self.need > 0).then(|| format!("{} {verb} you", self.need))
    }

    /// `name` with what else there is to say.
    fn spoken(&self, name: String) -> String {
        let new = match self.new {
            0 => None,
            1 => Some("1 with new results".to_owned()),
            new => Some(format!("{new} with new results")),
        };
        let parts = [Some(name), self.needs(), new];
        parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
    }
}

/// The mark of a new result.
pub(crate) fn dot(id: &str) -> V {
    let style = Style::default()
        .width(Length::Px(7.))
        .height(Length::Px(7.))
        .radius(3.5)
        .background(DONE);
    View::new(Node::new(Role::Group, "").id(id).styled(style))
}

fn group_line(group: Group, tabs: usize) -> V {
    let style = Style::row()
        .height(Length::Px(GROUP_LINE))
        .align(Align::Center);
    self::group(
        "",
        style,
        [
            pad(8.),
            medium(group.look().1, 11., ON_SURFACE_VARIANT),
            spacer(),
            medium(&tabs.to_string(), 11., ON_SURFACE_VARIANT),
            pad(8.),
        ],
    )
}

fn set_fold((_, set_state): Shared, open: bool) -> Action {
    action(move || set_state.update(|h| h.open_fold(open)))
}

/// The line of the fold: a press opens or closes it, → opens and ← closes.
fn fold_line(counts: &Counts, open: bool, state: Shared) -> V {
    let arrow = if open {
        MaterialSymbol::ExpandMore
    } else {
        MaterialSymbol::ChevronRight
    };
    let mut parts = vec![
        pad(2.),
        symbol("tab-fold-arrow", arrow, ON_SURFACE_VARIANT),
        medium(&format!("{} quiet", counts.quiet), 13., ON_SURFACE),
        spacer(),
    ];
    if let Some(needs) = counts.needs() {
        let (artwork, color) = status_look(Status::Waiting);
        parts.push(icon("tab-fold-needs", artwork, color));
        parts.push(medium(&needs, 11., color));
    } else if counts.new > 0 {
        parts.push(dot("tab-fold-new"));
        parts.push(medium(&format!("{} new", counts.new), 11., DONE));
    }
    parts.push(pad(4.));
    let name = counts.spoken(format!("Quiet, {}", counted(counts.quiet)));
    let style = Style::row()
        .height(Length::Px(TAB_ROW_HEIGHT))
        .radius(8.)
        .gap(6.)
        .align(Align::Center)
        .background(DIALOG)
        .state_layer(ON_SURFACE);
    let node = Node::new(Role::MenuItem, &name)
        .id("tab-fold")
        .submenu_expanded(open)
        .styled(style);
    View::new(node)
        .children(parts)
        .cursor(CursorStyle::Pointer)
        .on_press(set_fold(state, !open))
        .on_key(move |press| {
            let turns = match press.key {
                Key::ArrowRight => !open,
                Key::ArrowLeft => open,
                _ => false,
            };
            (turns && press.modifiers == Modifiers::default()).then(|| set_fold(state, !open))
        })
}

/// Below the rows: whether this workspace folds its quiet tabs.
pub(crate) fn fold_switch(on: bool, state: Shared) -> V {
    let style = Style::row()
        .height(Length::Px(SWITCH_ROW - 5.))
        .radius(8.)
        .align(Align::Center)
        .state_layer(ON_SURFACE);
    let node = Node::new(Role::MenuItem, "Fold quiet tabs")
        .id("fold-quiet-tabs")
        .checked(on)
        .styled(style);
    let set_state = state.1;
    let row = View::new(node)
        .children([
            pad(8.),
            medium("Fold quiet tabs", 12.5, ON_SURFACE),
            spacer(),
            switch(on),
            pad(8.),
        ])
        .cursor(CursorStyle::Pointer)
        .on_press(action(move || set_state.update(|h| h.switch_folding(!on))));
    let style = Style::column().height(Length::Px(SWITCH_ROW)).gap(4.);
    group("", style, [crate::view::menu_line(), row])
}

/// Only drawn: the row around it is what is pressed.
fn switch(on: bool) -> V {
    let knob = Style::default()
        .width(Length::Px(14.))
        .height(Length::Px(14.))
        .radius(7.)
        .background(if on { SURFACE } else { ON_SURFACE_VARIANT });
    let mut track = Style::row()
        .width(Length::Px(34.))
        .height(Length::Px(20.))
        .radius(10.)
        .align(Align::Center);
    track = if on {
        track.background(PRIMARY)
    } else {
        track.border(1., OUTLINE)
    };
    let knob = group("", knob, []);
    let parts = if on {
        vec![spacer(), knob, pad(3.)]
    } else {
        vec![pad(3.), knob, spacer()]
    };
    group("", track, parts)
}

/// In the strip: how many tabs are folded, and how many of them need the user
/// while the strip may not move. It opens the list at the fold.
pub(crate) fn quiet_button(workspace: &Workspace, height: f32, state: Shared) -> Option<V> {
    let counts = Counts::of(workspace.sessions.iter().filter(|tab| tab.folded));
    if counts.quiet == 0 {
        return None;
    }
    let style = Style::row()
        .height(Length::Px(height))
        .radius(16.)
        .gap(6.)
        .align(Align::Center)
        .border(1., OUTLINE)
        .state_layer(ON_SURFACE);
    let text = format!("{} quiet", counts.quiet);
    let mut parts = vec![pad(6.), medium(&text, 12., ON_SURFACE)];
    if let Some(needs) = counts.needs() {
        let (artwork, color) = status_look(Status::Waiting);
        parts.push(icon("quiet-count-needs", artwork, color));
        parts.push(medium(&needs, 12., color));
    }
    if counts.new > 0 {
        parts.push(dot("quiet-count-new"));
    }
    parts.push(pad(6.));
    let name = counts.spoken(text);
    Some(control("quiet-count", &name, style, parts).on_press(open_tab_list(state, true)))
}
