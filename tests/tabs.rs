//! The tab strip of a workspace with many tabs, and the list of all tabs.

mod support;

use std::time::Duration;

use rusterm::{Program, Rusterm, Session, Status, Workspace};
use support::{down, up, Metrics, Window, PATIENCE};
use surface::Rect;
use surface_app::{EditKey, Event, Key, KeyPress, Modifiers, Runtime};
use surface_wgpu::TextSystem;
use weave_desktop::testing::Harness;
use weave_desktop::WeaveApp;

const WIDTH: f32 = 1000.;
const HEIGHT: f32 = 600.;

/// The window with sample data.
struct Sample(Harness);

fn session(name: &str, status: Status) -> Session {
    Session::new(&format!("~/dev/{name}"), None, Program::Claude, status)
}

fn workspace(name: &str, tabs: usize) -> Workspace {
    let sessions = (0..tabs)
        .map(|index| session(&format!("tab-{index:02}"), Status::Running))
        .collect();
    Workspace::new(name, sessions)
}

impl Sample {
    fn of(workspaces: Vec<Workspace>) -> Self {
        let mut rusterm = Rusterm::default();
        rusterm.workspaces = workspaces;
        rusterm.selected = 0;
        let harness = Harness::open(WIDTH, HEIGHT, move |wake| {
            rusterm::app(move || wake.wake(), rusterm)
        });
        let mut sample = Self(harness);
        sample.draw();
        sample
    }

    fn tabs(count: usize) -> Self {
        Self::of(vec![workspace("one", count)])
    }

    fn runtime(&self) -> &Runtime<WeaveApp> {
        self.0.runtime()
    }

    fn draw(&mut self) {
        self.0.draw();
        self.0.draw();
    }

    fn has(&self, id: &str) -> bool {
        self.runtime().dom().by_id(id).is_some()
    }

    fn has_fade(&self, left: bool) -> bool {
        let dom = self.runtime().dom();
        let Some(node) = dom.by_id("tabs").and_then(|id| dom.get(id).ok()) else {
            return false;
        };
        node.edge_fade_value().is_some_and(|fade| {
            if left {
                fade.left > 0.
            } else {
                fade.right > 0.
            }
        })
    }

    fn bounds(&self, id: &str) -> Rect {
        let node = self
            .runtime()
            .dom()
            .by_id(id)
            .unwrap_or_else(|| panic!("no node {id} is shown"));
        self.runtime().computed().expect("a layout").nodes[node.index()].bounds
    }

    /// Whether all of the node is inside the strip.
    fn in_view(&self, id: &str) -> bool {
        let (strip, node) = (self.bounds("tabs"), self.bounds(id));
        node.x >= strip.x - 0.5 && node.x + node.width <= strip.x + strip.width + 0.5
    }

    fn shown(&self, index: usize) -> bool {
        self.in_view(&format!("session-{index}"))
    }

    /// Turns the wheel over the strip.
    fn wheel(&mut self, delta_x: f32, delta_y: f32) {
        let strip = self.bounds("tabs");
        self.0
            .runtime_mut()
            .dispatch(Event::Scroll {
                x: strip.x + strip.width / 2.,
                y: strip.y + strip.height / 2.,
                delta_x,
                delta_y,
            })
            .unwrap();
        self.draw();
    }

    fn press(&mut self, id: &str) {
        self.0.runtime_mut().activate(id).unwrap();
        self.draw();
    }

    /// A key with Command: the focused node first, then the shortcuts.
    fn key(&mut self, key: Key, shift: bool) {
        let modifiers = Modifiers {
            meta: true,
            shift,
            ..Modifiers::default()
        };
        self.send(KeyPress::new(key, modifiers));
    }

    fn send(&mut self, press: KeyPress) {
        let runtime = self.0.runtime_mut();
        if !runtime.key(&press).unwrap() {
            runtime.shortcut(&press).unwrap();
        }
        self.draw();
    }

    fn command(&mut self, letter: &str) {
        self.key(Key::Character(letter.to_owned()), false);
    }

    /// Esc, as the window host sends it.
    fn escape(&mut self) {
        self.0.runtime_mut().dispatch(Event::Cancel).unwrap();
        self.draw();
    }

    fn name(&self, id: &str) -> String {
        let dom = self.runtime().dom();
        let node = dom.by_id(id).unwrap_or_else(|| panic!("no node {id}"));
        dom.get(node).unwrap().name().to_owned()
    }

    fn selected(&self) -> usize {
        (0..100)
            .find(|index| self.has(&format!("close-{index}")))
            .expect("a selected tab")
    }
}

#[test]
fn tabs_that_fit_have_no_fade_and_do_not_move() {
    let mut window = Sample::tabs(1);
    let before = window.bounds("session-0");
    window.wheel(0., 300.);
    window.wheel(300., 0.);
    assert_eq!(window.bounds("session-0"), before);
    assert!(!window.has_fade(true) && !window.has_fade(false));
    assert!(!window.has("fade-left") && !window.has("fade-right"));
    assert_eq!(window.name("tab-count"), "All tabs, 1");
    assert!(window.has("new-session"));
}

#[test]
fn a_workspace_without_tabs_has_only_the_new_tab_button() {
    let window = Sample::tabs(0);
    assert!(window.has("new-session"));
    assert!(!window.has("tab-count"));
    assert!(!window.has_fade(true) && !window.has_fade(false));
    assert!(!window.has("fade-left") && !window.has("fade-right"));
}

#[test]
fn many_tabs_keep_their_width_and_the_cut_off_side_fades() {
    let mut window = Sample::tabs(12);
    for index in 0..12 {
        let width = window.bounds(&format!("session-{index}")).width;
        assert!(width >= 96., "tab {index} is {width} wide");
    }
    assert!(window.has_fade(false) && !window.has_fade(true));
    assert!(window.shown(0) && !window.shown(11));

    window.wheel(0., 100_000.);
    assert!(window.shown(11) && !window.shown(0));
    assert!(window.has_fade(true) && !window.has_fade(false));
}

#[test]
fn the_wheel_and_the_trackpad_both_scroll_the_strip() {
    let mut window = Sample::tabs(12);
    let start = window.bounds("session-0").x;
    window.wheel(0., 120.);
    assert_eq!(window.bounds("session-0").x, start - 120.);
    assert!(window.has_fade(true) && window.has_fade(false));
    window.wheel(60., 0.);
    assert_eq!(window.bounds("session-0").x, start - 180.);
    window.wheel(-100_000., 0.);
    assert_eq!(window.bounds("session-0").x, start);
}

#[test]
fn the_count_and_the_new_tab_button_do_not_move() {
    let mut window = Sample::tabs(12);
    let (count, new) = (window.bounds("tab-count"), window.bounds("new-session"));
    window.wheel(0., 500.);
    assert_eq!(window.bounds("tab-count"), count);
    assert_eq!(window.bounds("new-session"), new);
    let strip = window.bounds("tabs");
    assert!(strip.x + strip.width <= count.x);
    assert!(count.x + count.width <= new.x);
    assert!(new.x + new.width <= WIDTH);
}

#[test]
fn the_selected_tab_comes_into_view_after_a_key() {
    let mut window = Sample::tabs(50);
    window.key(Key::ArrowLeft, false);
    assert_eq!(window.selected(), 49);
    assert!(window.shown(49));
    window.key(Key::ArrowRight, false);
    assert!(window.selected() == 0 && window.shown(0));
    window.key(Key::Character("[".to_owned()), true);
    assert!(window.selected() == 49 && window.shown(49));
    window.key(Key::Character("]".to_owned()), true);
    assert!(window.selected() == 0 && window.shown(0));
    for step in 1..30 {
        window.key(Key::ArrowRight, false);
        assert!(window.shown(step), "tab {step} after a step");
    }
    for step in (10..29).rev() {
        window.key(Key::ArrowLeft, false);
        assert!(window.shown(step), "tab {step} after a step back");
    }
}

#[test]
fn a_new_and_a_closed_tab_leave_the_selected_one_in_view() {
    let mut window = Sample::tabs(12);
    window.command("t");
    assert!(window.selected() == 12 && window.shown(12));
    window.wheel(-100_000., 0.);
    assert!(!window.shown(12), "the user looked elsewhere");
    window.command("w");
    assert!(window.selected() == 11 && window.shown(11));
}

#[test]
fn a_click_brings_a_cut_off_tab_into_view() {
    let mut window = Sample::tabs(12);
    let cut = (0..12).find(|&index| !window.shown(index)).unwrap();
    window.press(&format!("session-{cut}"));
    assert!(window.shown(cut));
}

#[test]
fn a_change_of_workspace_brings_its_selected_tab_into_view() {
    let mut window = Sample::of(vec![workspace("one", 20), workspace("two", 20)]);
    window.key(Key::ArrowLeft, false);
    window.wheel(-100_000., 0.);
    assert!(!window.shown(19));
    window.key(Key::ArrowDown, false);
    assert!(window.shown(0));
    window.key(Key::ArrowUp, false);
    assert!(window.shown(19));
}

#[test]
fn the_next_waiting_tab_comes_into_view() {
    let mut one = workspace("one", 30);
    one.sessions[25] = session("asks", Status::Waiting);
    let mut window = Sample::of(vec![one]);
    window.command("j");
    assert!(window.shown(25));
    window.wheel(-100_000., 0.);
    window.command("j");
    assert!(window.shown(25), "⌘J to the tab that is already selected");
}

#[test]
fn a_smaller_window_keeps_the_selected_tab_in_view() {
    let mut window = Sample::tabs(12);
    window.press("session-3");
    for _ in 0..2 {
        window
            .0
            .runtime_mut()
            .render_extended(700., HEIGHT, &mut Metrics)
            .unwrap();
    }
    assert!(window.shown(3));
    assert!(window.bounds("new-session").x + 32. <= 700.);
}

#[test]
fn long_and_chinese_names_stay_inside_the_strip() {
    let names = [
        "a-very-long-worktree-name-that-goes-on-and-on-and-on",
        "修正退款流程在使用購物金時失敗的問題以及其他很長的中文名稱",
        "WWWWMMMMWWWWMMMMWWWWMMMMWWWW",
    ];
    let sessions = names
        .iter()
        .map(|name| session(name, Status::Waiting))
        .collect();
    let mut window = Sample::of(vec![Workspace::new("long", sessions)]);
    for index in 0..names.len() {
        if index > 0 {
            window.key(Key::ArrowRight, false);
        }
        assert!(window.shown(index), "tab {index}");
        assert!(window.in_view(&format!("close-{index}")));
    }
}

#[test]
fn the_count_opens_a_list_of_all_tabs() {
    let mut window = Sample::tabs(50);
    assert_eq!(window.name("tab-count"), "All tabs, 50");
    assert!(!window.has("tab-list"));
    window.press("tab-count");
    assert!(window.has("tab-list"));
    for index in 0..50 {
        assert!(window.has(&format!("tab-row-{index}")), "row {index}");
        assert!(window.has(&format!("tab-row-{index}-status")));
    }
    assert_eq!(window.name("tab-row-7"), "tab-07, claude");
    let list = window.bounds("tab-list");
    assert!(list.y >= 0. && list.y + list.height <= HEIGHT);
    assert!(list.x >= 0. && list.x + list.width <= WIDTH);
}

#[test]
fn a_list_higher_than_the_window_scrolls() {
    let mut window = Sample::tabs(50);
    window.press("tab-count");
    let first = window.bounds("tab-row-0").y;
    let list = window.bounds("tab-list");
    window
        .0
        .runtime_mut()
        .dispatch(Event::Scroll {
            x: list.x + list.width / 2.,
            y: list.y + list.height / 2.,
            delta_x: 0.,
            delta_y: 100_000.,
        })
        .unwrap();
    window.draw();
    assert!(window.bounds("tab-row-0").y < first);
    let last = window.bounds("tab-row-49");
    assert!(last.y + last.height <= list.y + list.height + 0.5);
}

#[test]
fn a_click_in_the_list_selects_that_tab_and_closes_it() {
    let mut window = Sample::tabs(50);
    window.press("tab-count");
    window.press("tab-row-40");
    assert!(!window.has("tab-list"));
    assert_eq!(window.selected(), 40);
    assert!(window.shown(40));
}

#[test]
fn escape_closes_the_list_and_changes_nothing() {
    let mut window = Sample::tabs(12);
    window.press("tab-count");
    window.escape();
    assert!(!window.has("tab-list"));
    assert_eq!(window.selected(), 0);
}

#[test]
fn the_window_keys_do_nothing_while_the_list_is_open() {
    let mut window = Sample::tabs(12);
    window.press("tab-count");
    window.command("t");
    window.command("w");
    window.key(Key::ArrowRight, false);
    assert!(window.has("tab-list"));
    assert!(window.has("tab-row-11") && !window.has("tab-row-12"));
    window.escape();
    assert_eq!(window.selected(), 0);
}

#[test]
fn the_keyboard_goes_back_to_the_terminal_after_the_list() {
    let mut window = Window::tabs(&["while read line; do echo \"got:$line\"; done", "read line"]);
    window.press("tab-count");
    let first = window.runtime().focused().map(str::to_owned);
    assert_eq!(first.as_deref(), Some("tab-row-0"));
    window.type_text("lost");
    // Enter on a row, as the window host sends it.
    window.runtime_mut().dispatch(Event::Activate).unwrap();
    window.draw();
    window.draw();
    // Enter on the chosen row took it and closed the list.
    assert!(!window.has("tab-list"));
    assert_eq!(window.runtime().focused(), Some("terminal-input-0"));
    window.type_text("kept");
    window.enter();
    window.see("got:kept");
    assert!(!window.grid().text().contains("lost"));

    window.press("tab-count");
    window.runtime_mut().dispatch(Event::Cancel).unwrap();
    window.draw();
    window.draw();
    assert!(!window.has("tab-list"));
    assert_eq!(window.runtime().focused(), Some("terminal-input-0"));
    window.settle(Duration::from_millis(100).min(PATIENCE));
}

#[test]
fn a_status_change_out_of_view_does_not_move_the_strip() {
    let flag = std::env::temp_dir().join(format!("rusterm-strip-{}", std::process::id()));
    let _ = std::fs::remove_file(&flag);
    // The first tab ends when the file is there.
    let ends = format!(
        "while [ ! -e '{}' ]; do sleep 0.02; done; exit 0",
        flag.display()
    );
    let mut window = Window::tabs(&[&ends, "read line"]);
    for _ in 0..11 {
        window.chord("t");
    }
    let at = |window: &Window| {
        let dom = window.runtime().dom();
        let node = dom.by_id("session-11").unwrap();
        window.runtime().computed().unwrap().nodes[node.index()]
            .bounds
            .x
    };
    let before = at(&window);
    std::fs::write(&flag, "").unwrap();
    // The title bar counts it when it is done.
    window.wait("the end of the first tab", |w| w.texts().contains("1 done"));
    window.draw();
    let _ = std::fs::remove_file(&flag);
    assert_eq!(at(&window), before);
}

#[test]
fn every_tab_holds_all_it_shows_in_the_fonts_of_the_app() {
    let names = [
        "a-very-long-worktree-name-that-goes-on-and-on",
        "worktree-0123456789",
        "feature-worktree-mmm",
        "WWWWMMMMWWWWMMMMWWWWMMMMWWWW",
        "修正退款流程在使用購物金時失敗的問題以及其他很長的中文名稱",
        "refund-退款流程-42",
        "🚀🔥✅-deploy-👨‍👩‍👧-🎉🎉🎉🎉🎉",
        "i",
        "long-branch",
    ];
    let programs = [Program::Claude, Program::Codex, Program::Shell];
    let sessions = names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let branch = match *name {
                // Wider than the whole strip.
                "long-branch" => Some("feature/WWWW-MMMM-0123456789-".repeat(4)),
                _ => (index % 2 == 0).then(|| "feature/mmmm-WWWW-0123".to_owned()),
            };
            Session::new(
                &format!("~/dev/{name}"),
                branch.as_deref(),
                programs[index % programs.len()],
                Status::Waiting,
            )
        })
        .collect();
    // The harness measures 8px for a character. This window is drawn by the
    // fonts of the app from its first frame, as a real one is.
    let mut system = TextSystem::default();
    for font in rusterm::fonts() {
        system.add_font(font);
    }
    let mut rusterm = Rusterm::default();
    rusterm.workspaces = vec![Workspace::new("names", sessions)];
    rusterm.selected = 0;
    let mut runtime = Runtime::new(rusterm::app(|| {}, rusterm)).expect("the app starts");
    for (index, name) in names.iter().enumerate() {
        let id = format!("session-{index}");
        for _ in 0..2 {
            runtime
                .render_extended(WIDTH, HEIGHT, &mut system)
                .expect("the view is valid");
        }
        runtime.activate(&id).unwrap();
        for _ in 0..2 {
            runtime
                .render_extended(WIDTH, HEIGHT, &mut system)
                .expect("the view is valid");
        }
        let dom = runtime.dom();
        let computed = runtime.computed().expect("a layout");
        let bounds = |id: &str| computed.nodes[dom.by_id(id).unwrap().index()].bounds;
        let (tab, strip) = (bounds(&id), bounds("tabs"));
        let node = dom.by_id(&id).unwrap();
        for child in dom.children(node) {
            let part = computed.nodes[child.index()].bounds;
            let label = dom.get(child).unwrap().name();
            assert!(
                part.x >= tab.x - 0.5 && part.x + part.width <= tab.x + tab.width + 0.5,
                "{name}: {label:?} at {part:?} is cut by {tab:?}"
            );
            let program = programs[index % programs.len()].label();
            assert!(
                label != program || part.width < 8. * program.len() as f32,
                "{program} is {} wide: not measured with the fonts",
                part.width
            );
        }
        let close = bounds(&format!("close-{index}"));
        assert!(
            close.x >= strip.x && close.x + close.width <= strip.x + strip.width + 0.5,
            "{name}: {close:?} is cut by {strip:?}"
        );
    }
}

#[test]
fn a_wheel_that_drifts_moves_by_its_larger_way() {
    let mut window = Sample::tabs(12);
    let start = window.bounds("session-0").x;
    window.wheel(60., 30.);
    assert_eq!(window.bounds("session-0").x, start - 60.);
    window.wheel(10., -40.);
    assert_eq!(window.bounds("session-0").x, start - 20.);
}

#[test]
fn a_wider_window_shows_more_and_leaves_no_room_at_the_end() {
    let mut window = Sample::tabs(12);
    let at = |window: &mut Sample, width: f32| {
        for _ in 0..2 {
            window
                .0
                .runtime_mut()
                .render_extended(width, HEIGHT, &mut Metrics)
                .unwrap();
        }
    };
    window.press("session-11");
    at(&mut window, 700.);
    assert!(window.shown(11));
    at(&mut window, 1300.);
    let (strip, last) = (window.bounds("tabs"), window.bounds("session-11"));
    assert!(window.shown(11));
    assert!((last.x + last.width - (strip.x + strip.width)).abs() < 0.5);
    at(&mut window, 4000.);
    assert!(window.shown(0) && window.shown(11));
    assert!(!window.has_fade(true) && !window.has_fade(false));
    assert!(!window.has("fade-left") && !window.has("fade-right"));
}

#[test]
fn closing_the_new_workspace_dialog_leaves_the_strip_where_it_is() {
    let mut window = Window::tabs(&["read line"]);
    for _ in 0..11 {
        window.chord("t");
    }
    let strip = |window: &Window| {
        let dom = window.runtime().dom();
        let node = dom.by_id("session-11").unwrap();
        window.runtime().computed().unwrap().nodes[node.index()]
            .bounds
            .x
    };
    let shown = strip(&window);
    let tabs = {
        let dom = window.runtime().dom();
        let node = dom.by_id("tabs").unwrap();
        window.runtime().computed().unwrap().nodes[node.index()].bounds
    };
    window
        .runtime_mut()
        .dispatch(Event::Scroll {
            x: tabs.x + tabs.width / 2.,
            y: tabs.y + tabs.height / 2.,
            delta_x: 0.,
            delta_y: -100_000.,
        })
        .unwrap();
    window.draw();
    let away = strip(&window);
    assert_ne!(away, shown);
    for by_key in [true, false] {
        window.press("new-workspace");
        if by_key {
            window.runtime_mut().dispatch(Event::Cancel).unwrap();
            window.draw();
            window.draw();
        } else {
            window.press("new-workspace-dialog-cancel");
        }
        assert!(!window.has("new-workspace-dialog"));
        assert_eq!(strip(&window), away, "by key: {by_key}");
        assert_eq!(window.runtime().focused(), Some("terminal-input-11"));
    }
}

#[test]
fn a_click_outside_closes_the_list_and_gives_the_keyboard_back() {
    let mut window = Window::tabs(&["read line"]);
    window.press("tab-count");
    window.runtime_mut().dispatch(down(400., 400.)).unwrap();
    window.runtime_mut().dispatch(up(400., 400.)).unwrap();
    window.draw();
    window.draw();
    assert!(!window.has("tab-list"));
    assert_eq!(window.runtime().focused(), Some("terminal-input-0"));
}

#[test]
fn the_arrows_go_through_the_list_and_bring_a_row_into_sight() {
    let mut window = Sample::tabs(50);
    window.press("tab-count");
    // The host sends an arrow outside a field as an edit.
    let step = |window: &mut Sample, key: EditKey| {
        window
            .0
            .runtime_mut()
            .dispatch(Event::Edit {
                key,
                extend: false,
                by_word: false,
            })
            .unwrap();
        window.draw();
    };
    let row_in_sight = |window: &Sample, index: usize| {
        let list = window.bounds("tab-list-rows");
        let row = window.bounds(&format!("tab-row-{index}"));
        row.y >= list.y - 0.5 && row.y + row.height <= list.y + list.height + 0.5
    };
    assert!(!row_in_sight(&window, 30));
    for index in 1..=30 {
        step(&mut window, EditKey::Down);
        let row = format!("tab-row-{index}");
        assert_eq!(window.runtime().focused(), Some(row.as_str()));
        assert!(row_in_sight(&window, index), "row {index}");
    }
    for index in (0..30).rev() {
        step(&mut window, EditKey::Up);
        assert!(row_in_sight(&window, index), "row {index}");
    }
    window.press("tab-row-0");
    assert!(!window.has("tab-list"));
}

#[test]
fn tab_strip_uses_surface_scroll_and_native_edge_fade_without_raster_overlays() {
    let mut window = Sample::tabs(12);
    let scroll_x = |w: &Sample| {
        let dom = w.runtime().dom();
        dom.get(dom.by_id("tabs").unwrap())
            .unwrap()
            .style()
            .scroll_x
    };
    assert_eq!(scroll_x(&window), 0.);
    assert!(!window.has("fade-left") && !window.has("fade-right"));
    assert!(window.has_fade(false) && !window.has_fade(true));

    window.wheel(150., 0.);
    assert!(
        (scroll_x(&window) - 150.).abs() < 0.5,
        "Surface must own the horizontal scroll offset on #tabs, got {}",
        scroll_x(&window)
    );
    assert!(!window.has("fade-left") && !window.has("fade-right"));
    assert!(window.has_fade(true) && window.has_fade(false));
}

#[test]
fn right_click_pins_tab_to_sticky_left_strip_and_protects_from_close() {
    let mut window = Sample::tabs(12);
    assert!(!window.has("pinned-tabs"));
    assert!(!window.has("pinned-tabs-divider"));

    // Select tab-02 (index 2) and open its context menu via secondary press.
    window.press("session-2");
    let tab2 = window.bounds("session-2");
    window
        .0
        .runtime_mut()
        .dispatch(Event::SecondaryDown {
            x: tab2.x + tab2.width / 2.,
            y: tab2.y + tab2.height / 2.,
        })
        .unwrap();
    window.draw();
    assert!(window.has("tab-context-menu"));
    assert!(window.has("tab-menu-pin"));
    assert!(window.has("tab-menu-close"));

    // Pin tab-02: it moves to index 0 inside #pinned-tabs, with divider before #tabs.
    window.press("tab-menu-pin");
    assert!(!window.has("tab-context-menu"));
    assert!(window.has("pinned-tabs"));
    assert!(window.has("pinned-tabs-divider"));
    assert!(window.has("session-0-pin"));
    assert!(!window.has("close-0"), "pinned tab hides close button");

    let pinned_before = window.bounds("session-0");
    let tabs_box = window.bounds("tabs");
    assert!(
        pinned_before.x + pinned_before.width <= tabs_box.x,
        "pinned tab sits to the left of #tabs"
    );

    // Scrolling #tabs horizontally must not move the pinned tab.
    window.wheel(200., 0.);
    let pinned_after = window.bounds("session-0");
    assert!(
        (pinned_after.x - pinned_before.x).abs() < 0.5,
        "pinned tab stayed fixed while #tabs scrolled"
    );

    // ⌘W on the selected pinned tab must NOT close it.
    window.key(Key::Character("w".to_owned()), false);
    assert!(window.has("pinned-tabs"));
    assert!(window.has("session-0-pin"));
    assert!(window.has("session-11"), "all 12 tabs still present");

    // ⌘→ moves from pinned tab (0) to first unpinned tab (1), and ⌘← moves back.
    window.key(Key::ArrowRight, false);
    assert!(window.has("close-1"), "unpinned tab 1 is now selected");
    window.key(Key::ArrowLeft, false);
    assert!(!window.has("close-0"));
    assert!(!window.has("close-1"), "back on pinned tab 0");

    // Right-click pinned tab: shows Unpin tab, hides Close tab.
    let p0 = window.bounds("session-0");
    window
        .0
        .runtime_mut()
        .dispatch(Event::SecondaryDown {
            x: p0.x + p0.width / 2.,
            y: p0.y + p0.height / 2.,
        })
        .unwrap();
    window.draw();
    assert!(window.has("tab-context-menu"));
    assert!(window.has("tab-menu-pin"));
    assert!(
        !window.has("tab-menu-close"),
        "pinned tab context menu omits Close tab"
    );

    // Unpin it -> #pinned-tabs disappears, close-0 reappears, and ⌘W now closes it.
    window.press("tab-menu-pin");
    assert!(!window.has("pinned-tabs"));
    assert!(!window.has("pinned-tabs-divider"));
    assert!(window.has("close-0"));
    window.key(Key::Character("w".to_owned()), false);
    assert!(!window.has("session-11"), "tab was closed after unpinning");
}

#[test]
fn tab_sort_and_zone_bounded_moves_keep_pinned_order_and_selection() {
    let mut ws = Workspace::new(
        "test-platform",
        vec![
            session("test-platform", Status::Idle),
            session("qa-111-1.71.2", Status::Done),
            session("qa-10", Status::Running),
            session("qa-5", Status::Waiting),
            session("qa-9", Status::Failed),
        ],
    );
    ws.set_pinned(0, true); // "test-platform"
    ws.set_pinned(1, true); // "qa-111-1.71.2"
    ws.selected = 2; // "qa-10"

    let mut window = Sample::of(vec![ws]);
    let tab_names =
        |w: &Sample| -> Vec<String> { (0..5).map(|i| w.name(&format!("session-{i}"))).collect() };

    assert_eq!(
        tab_names(&window),
        ["test-platform", "qa-111-1.71.2", "qa-10", "qa-5", "qa-9"]
    );
    assert!(!window.has("tab-count-sort"));

    // ⌘⇧← on first unpinned tab ("qa-10" at index 2) must NOT cross into pinned zone.
    window.key(Key::ArrowLeft, true);
    assert_eq!(
        tab_names(&window),
        ["test-platform", "qa-111-1.71.2", "qa-10", "qa-5", "qa-9"]
    );

    // ⌘⇧→ moves "qa-10" right within unpinned zone (2 -> 3).
    window.key(Key::ArrowRight, true);
    assert_eq!(
        tab_names(&window),
        ["test-platform", "qa-111-1.71.2", "qa-5", "qa-10", "qa-9"]
    );
    assert_eq!(window.selected(), 3);

    // Open #tab-list and switch Tab Sort to Name -> unpinned sorted naturally, pinned untouched.
    window.press("tab-count");
    assert!(window.has("tab-sort-bar"));
    window.press("tab-sort-name");
    assert!(window.has("tab-count-sort"));
    assert_eq!(
        tab_names(&window),
        ["test-platform", "qa-111-1.71.2", "qa-5", "qa-9", "qa-10"]
    );
    // Selection followed "qa-10" to index 4.
    assert_eq!(window.selected(), 4);

    // Switch Tab Sort to Status -> Failed ("qa-9") > Waiting ("qa-5") > Running ("qa-10").
    window.press("tab-sort-status");
    assert_eq!(
        tab_names(&window),
        ["test-platform", "qa-111-1.71.2", "qa-9", "qa-5", "qa-10"]
    );
    assert_eq!(window.selected(), 4);
    window.escape();
    assert!(!window.has("tab-list"));

    // Right-click pinned tab 0 -> Move right swaps inside pinned zone without resetting unpinned sort.
    let p0 = window.bounds("session-0");
    window
        .0
        .runtime_mut()
        .dispatch(Event::SecondaryDown {
            x: p0.x + p0.width / 2.,
            y: p0.y + p0.height / 2.,
        })
        .unwrap();
    window.draw();
    assert!(window.has("tab-menu-move-left"));
    assert!(window.has("tab-menu-move-right"));
    window.press("tab-menu-move-right");
    assert_eq!(
        tab_names(&window),
        ["qa-111-1.71.2", "test-platform", "qa-9", "qa-5", "qa-10"]
    );
    assert!(
        window.has("tab-count-sort"),
        "moving pinned tab preserves unpinned tab_sort"
    );

    // Moving an unpinned tab (⌘⇧← on selected "qa-10" at index 4) switches back to Manual.
    window.key(Key::ArrowLeft, true);
    assert_eq!(
        tab_names(&window),
        ["qa-111-1.71.2", "test-platform", "qa-9", "qa-10", "qa-5"]
    );
    assert!(
        !window.has("tab-count-sort"),
        "manual move in unpinned zone resets tab_sort to Manual"
    );
}

#[test]
fn option_c_tab_shows_session_name_and_agent_icon_while_context_row_shows_full_details() {
    let mut named = Session::new(
        "~/dev/test-platform",
        Some("feat/console-ux"),
        Program::Claude,
        Status::Running,
    );
    named.session_name = Some("qa:console".to_owned());

    let plain = Session::new("~/dev/plain-repo", None, Program::Shell, Status::Idle);

    let mut window = Sample::of(vec![Workspace::new("work", vec![named, plain])]);

    // Option C tab 0: shows status icon + agent icon + session_name, omitting program label and branch.
    assert_eq!(window.name("session-0"), "qa:console");
    assert!(window.has("session-0-status"));
    assert!(window.has("session-0-agent"));
    let tab0_texts: Vec<String> = {
        let dom = window.runtime().dom();
        let root = dom.by_id("session-0").unwrap();
        let mut stack = vec![root];
        let mut out = Vec::new();
        while let Some(node) = stack.pop() {
            let item = dom.get(node).unwrap();
            if node != root && !item.name().is_empty() {
                out.push(item.name().to_owned());
            }
            stack.extend(dom.children(node));
        }
        out
    };
    assert!(
        tab0_texts.iter().any(|t| t == "qa:console"),
        "tab displays session_name: {tab0_texts:?}"
    );
    assert!(
        !tab0_texts.iter().any(|t| t == "claude"),
        "Option C tab omits program text label: {tab0_texts:?}"
    );
    assert!(
        !tab0_texts.iter().any(|t| t == "feat/console-ux"),
        "Option C tab omits branch text: {tab0_texts:?}"
    );

    // The context row (#info) has the full folder and the branch; the program
    // and the session name are in the Inspector.
    window.0.resize(1280., 800.);
    window.press("inspector-toggle-btn");
    assert_eq!(window.name("info-branch"), "feat/console-ux");
    assert_eq!(window.name("info-agent"), "claude");
    assert!(window.has("info-agent-icon"));
    assert_eq!(window.name("info-session-name"), "qa:console");
    assert!(window.has("info-session-name-icon"));
    let info_texts: Vec<String> = {
        let dom = window.runtime().dom();
        let root = dom.by_id("info").unwrap();
        let mut stack = vec![root];
        let mut out = Vec::new();
        while let Some(node) = stack.pop() {
            let item = dom.get(node).unwrap();
            if !item.name().is_empty() {
                out.push(item.name().to_owned());
            }
            stack.extend(dom.children(node));
        }
        out
    };
    assert!(
        info_texts.iter().any(|t| t == "~/dev/test-platform"),
        "context row shows full folder path: {info_texts:?}"
    );

    // #tab-list dropdown shows session_name plus muted folder/branch metadata.
    window.press("tab-count");
    assert!(window.has("tab-list"));
    assert_eq!(window.name("tab-row-0"), "qa:console, claude");
    let row0_texts: Vec<String> = {
        let dom = window.runtime().dom();
        let root = dom.by_id("tab-row-0").unwrap();
        let mut stack = vec![root];
        let mut out = Vec::new();
        while let Some(node) = stack.pop() {
            let item = dom.get(node).unwrap();
            if node != root && !item.name().is_empty() {
                out.push(item.name().to_owned());
            }
            stack.extend(dom.children(node));
        }
        out
    };
    assert!(
        row0_texts.iter().any(|t| t == "qa:console"),
        "{row0_texts:?}"
    );
    assert!(
        row0_texts
            .iter()
            .any(|t| t == "test-platform · feat/console-ux"),
        "dropdown shows folder and branch alongside session_name: {row0_texts:?}"
    );

    // Switching to plain tab hides #info-session-name and updates #info-agent to shell.
    window.press("tab-row-1");
    assert!(!window.has("info-session-name"));
    assert_eq!(window.name("info-agent"), "shell");
}

#[test]
fn tab_list_reopen_closed_tab_footer_appears_after_close_and_restores_tab() {
    let mut window = Sample::tabs(3);

    // Before closing any tab, #reopen-closed-tab is hidden.
    window.press("tab-count");
    assert!(window.has("tab-list"));
    assert!(!window.has("reopen-closed-tab"));
    window.escape();

    // Close tab 0 (tab-00) via Cmd+W.
    window.command("w");
    assert_eq!(window.name("session-0"), "tab-01");
    assert!(!window.has("session-2"));

    // Open #tab-list: #reopen-closed-tab footer row is now shown.
    window.press("tab-count");
    assert!(window.has("tab-list"));
    assert!(window.has("reopen-closed-tab"));
    assert_eq!(window.name("reopen-closed-tab"), "Reopen closed tab  ⌘⇧T");

    // Clicking #reopen-closed-tab restores tab-00 at index 0 and closes #tab-list.
    window.press("reopen-closed-tab");
    assert!(!window.has("tab-list"));
    assert_eq!(window.name("session-0"), "tab-00");
    assert_eq!(window.selected(), 0);
    assert!(window.has("session-2"));

    // Stack is now empty again so #reopen-closed-tab disappears.
    window.press("tab-count");
    assert!(!window.has("reopen-closed-tab"));
}
