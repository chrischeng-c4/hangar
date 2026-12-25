//! The keys that switch between profiles (docs/profile-shortcuts.md, #218).

use super::*;
use std::cell::RefCell;
use surface::NodeId;
use surface_app::{Event, KeyOutcome, KeyStroke, Runtime};
use weave_desktop::testing::Harness;

type Kept = Rc<RefCell<Option<(Shared, Ui)>>>;

const PROFILE: Modifiers = Modifiers {
    shift: false,
    control: true,
    alt: false,
    meta: true,
};
const COMMAND: Modifiers = Modifiers {
    shift: false,
    control: false,
    alt: false,
    meta: true,
};

/// The app of a window with what `make` gives, and a place to find it.
fn app_with(
    wake: impl Fn() + Send + Sync + 'static,
    make: impl FnOnce(&mut Setup) -> (Rusterm, Ui) + 'static,
) -> (WeaveApp, Kept) {
    let kept: Kept = Rc::default();
    let out = Rc::clone(&kept);
    let app = WeaveApp::new(wake, move |cx| {
        let (rusterm, ui) = make(cx);
        let state = signal(rusterm);
        *out.borrow_mut() = Some((state, ui.clone()));
        view_of(cx, state, ui, None)
    });
    (app, kept)
}

pub(super) fn show_window(
    width: f32,
    make: impl FnOnce(&mut Setup) -> (Rusterm, Ui) + 'static,
) -> (Harness, Shared, Ui) {
    let mut kept = None;
    let mut window = Harness::open(width, 800., |wake| {
        let (app, made) = app_with(move || wake.wake(), make);
        kept = Some(made);
        app
    });
    window.draw();
    window.draw();
    let (state, ui) = kept.unwrap().borrow().clone().expect("the window was made");
    (window, state, ui)
}

/// The same window measured with its own fonts: `Harness` counts 8 px for
/// every character, and the measures are kept.
fn measured(
    width: f32,
    make: impl FnOnce(&mut Setup) -> (Rusterm, Ui) + 'static,
) -> Runtime<WeaveApp> {
    let mut fonts = surface_wgpu::TextSystem::default();
    for font in crate::fonts() {
        fonts.add_font(font);
    }
    let mut window = Runtime::new(app_with(|| {}, make).0).expect("a window");
    window.set_viewport(width, 800.).expect("a view");
    for _ in 0..4 {
        window.wake().expect("a wake");
        window
            .render_extended(width, 800., &mut fonts)
            .expect("a frame");
    }
    window
}

/// Default and `count - 1` more, each with two workspaces. No program runs.
fn profiles(count: usize) -> Rusterm {
    let spaces = |profile: usize| {
        ["a", "b"]
            .map(|name| {
                let folder = format!("/p{profile}{name}");
                let tab = Session::new(&folder, None, Program::Shell, Status::Idle);
                Workspace::new(&format!("p{profile}{name}"), vec![tab])
            })
            .into()
    };
    let mut rusterm = Rusterm::new(spaces(0));
    for profile in 1..count {
        let index = rusterm.add_profile(&format!("Profile {profile}")).unwrap();
        rusterm.profiles[index].workspaces = spaces(profile);
    }
    rusterm
}

fn still(count: usize, width: f32) -> (Harness, Shared) {
    let (window, state, _) = show_window(width, move |_| (profiles(count), None));
    (window, state)
}

/// Two profiles with two running shells each; the second tab is selected in
/// both. The shells are open before the window, so that no switch starts one
/// in the folder of a real profile.
fn running(width: f32) -> (Harness, Shared, Rc<Sessions>) {
    let (window, state, ui) = show_window(width, shells);
    (window, state, ui.expect("sessions"))
}

pub(super) fn shells(cx: &mut Setup) -> (Rusterm, Ui) {
    let (woken, _) = cx.channel();
    let (answered, _) = cx.channel();
    let (telemetry, _) = cx.channel();
    let (system, _) = cx.channel();
    let sessions = Rc::new(Sessions::new(
        || {
            let mut options = SpawnOptions::new("/bin/sh", "/");
            options.args = vec!["-c".into(), "echo needle; read x".into()];
            Ok(Launch {
                options,
                fallback: false,
            })
        },
        Clipboard::memory(),
        woken,
        answered,
        telemetry,
        system,
        Arc::new(|_, _| {}),
    ));
    let space = |name: &str| {
        let tab = || sessions.open(Some(Path::new("/")), Some(name));
        let mut space = Workspace::new(name, vec![tab(), tab()]);
        space.selected = 1;
        space
    };
    let mut rusterm = Rusterm::new(vec![space("home")]);
    let work = rusterm.add_profile("Work").unwrap();
    rusterm.profiles[work].workspaces = vec![space("office")];
    (rusterm, Some(sessions))
}

/// Presses the chord as the platform does. True when a shortcut took it.
fn press(window: &mut Harness, key: Key, modifiers: Modifiers) -> bool {
    let outcome = window.key_stroke(&KeyStroke::new(Some(key), modifiers), None);
    window.draw();
    window.draw();
    matches!(outcome, KeyOutcome::Consumed)
}

fn digit(window: &mut Harness, number: usize) -> bool {
    press(window, Key::Character(number.to_string()), PROFILE)
}

fn click(window: &mut Harness, id: &str) {
    window.runtime_mut().activate(id).unwrap();
    window.draw();
    window.draw();
}

fn selected(state: Shared) -> usize {
    state.0.with(|h| h.profile_index)
}

fn texts(window: &Harness, id: &str) -> Vec<(String, surface::Rect)> {
    texts_of(window.runtime(), id)
}

fn texts_of(window: &Runtime<WeaveApp>, id: &str) -> Vec<(String, surface::Rect)> {
    let dom = window.dom();
    let computed = window.computed().unwrap();
    let mut left: Vec<NodeId> = vec![dom.by_id(id).unwrap_or_else(|| panic!("missing {id}"))];
    let mut texts = Vec::new();
    while let Some(node) = left.pop() {
        let children: Vec<_> = dom.children(node).collect();
        let name = dom.get(node).unwrap().name();
        if children.is_empty() && !name.is_empty() {
            texts.push((name.to_owned(), computed.nodes[node.index()].bounds));
        }
        left.extend(children.into_iter().rev());
    }
    texts
}

fn says(window: &Harness, id: &str, words: &str) -> bool {
    texts(window, id).iter().any(|(text, _)| text == words)
}

/// Every text of `id` is inside it, and none covers the next one.
fn assert_fits(window: &Runtime<WeaveApp>, id: &str) {
    let node = window.dom().by_id(id).unwrap();
    let outer = window.computed().unwrap().nodes[node.index()].bounds;
    let mut end = outer.x;
    for (text, bounds) in texts_of(window, id) {
        assert!(bounds.x >= end - 0.5, "{text:?} at {bounds:?}, after {end}");
        end = bounds.x + bounds.width;
    }
    assert!(end <= outer.x + outer.width + 0.5, "{end} in {outer:?}");
}

#[test]
fn a_digit_selects_the_profile_with_that_number() {
    let (mut window, state) = still(10, 1280.);
    for number in (1..=9).rev() {
        assert!(digit(&mut window, number), "no key for {number}");
        assert_eq!(selected(state), number - 1);
    }
    assert!(!digit(&mut window, 0), "there is no key for the tenth");
}

#[test]
fn the_arrows_step_through_the_profiles_and_wrap() {
    for count in [2, 3, 10] {
        let (mut window, state) = still(count, 1280.);
        for step in 1..=count {
            assert!(press(&mut window, Key::ArrowDown, PROFILE));
            assert_eq!(selected(state), step % count, "down, {count} profiles");
        }
        for step in 1..=count {
            assert!(press(&mut window, Key::ArrowUp, PROFILE));
            assert_eq!(selected(state), (count - step) % count, "up, {count}");
        }
    }
}

#[test]
fn a_zhuyin_symbol_counts_as_its_digit() {
    let (mut window, state) = still(3, 1280.);
    let stroke = KeyStroke::new(Some(Key::Character("ㄉ".into())), PROFILE);
    let outcome = window.key_stroke(&stroke, Some("2"));
    assert!(matches!(outcome, KeyOutcome::Consumed), "{outcome:?}");
    assert_eq!(selected(state), 1);
}

#[test]
fn a_key_without_another_profile_changes_nothing() {
    for (count, keys) in [
        (
            1,
            vec![
                Key::Character("1".into()),
                Key::Character("2".into()),
                Key::ArrowUp,
                Key::ArrowDown,
            ],
        ),
        (
            2,
            vec![Key::Character("1".into()), Key::Character("3".into())],
        ),
    ] {
        let (mut window, state) = still(count, 1280.);
        state.1.update(|h| h.search_open = true);
        click(&mut window, "workspace-filter");
        let moves = state.0.with(|h| h.moves);
        for key in keys {
            assert!(press(&mut window, key.clone(), PROFILE), "{key:?} is free");
            assert_eq!(selected(state), 0, "{key:?}");
            assert_eq!(window.runtime().focused(), Some("workspace-filter"));
            state.0.with(|h| {
                assert!(h.search_open, "{key:?} closed the search bar");
                assert_eq!(h.moves, moves, "{key:?} moved the window");
            });
        }
    }
}

#[test]
fn each_profile_keeps_its_workspace_and_its_filter() {
    let (mut window, state) = still(2, 1280.);
    assert!(press(&mut window, Key::Character("2".into()), COMMAND));
    click(&mut window, "workspace-filter");
    window
        .runtime_mut()
        .dispatch(Event::Text("p0".into()))
        .unwrap();
    assert!(digit(&mut window, 2));
    state.0.with(|h| {
        assert_eq!((h.profile_index, h.selected), (1, 0));
        assert_eq!(h.filter, "");
    });
    assert!(digit(&mut window, 1));
    state.0.with(|h| {
        assert_eq!((h.profile_index, h.selected), (0, 1));
        assert_eq!(h.filter, "p0");
    });
}

#[test]
fn a_dialog_blocks_the_keys_and_a_menu_closes() {
    let (mut window, state) = still(3, 1280.);
    click(&mut window, "app-settings-button");
    digit(&mut window, 2);
    press(&mut window, Key::ArrowDown, PROFILE);
    assert_eq!(selected(state), 0);
    assert!(state.0.with(|h| h.app_settings_open), "the dialog stays");

    let (mut window, state) = still(3, 1280.);
    click(&mut window, "profile-menu-button");
    assert!(digit(&mut window, 3));
    assert_eq!(selected(state), 2);
    assert!(state.0.with(|h| !h.has_modal_open()), "the menu is open");
}

#[test]
fn every_dialog_blocks_the_keys_and_every_menu_closes() {
    let ask = |h: &mut Rusterm| h.restart_ask = Some(stop_check::Ask::new(stop_check::Stop::Quit));
    let (mut window, state, _) = running(1280.);
    state.1.update(ask);
    window.draw();
    digit(&mut window, 2);
    assert_eq!(selected(state), 0, "the restart question");

    let (mut window, state) = still(3, 1280.);
    assert!(press(&mut window, Key::Character("p".into()), COMMAND));
    digit(&mut window, 2);
    assert_eq!(selected(state), 0, "Go to tab");
    assert!(state.0.with(|h| h.picker.is_some()), "it stays open");

    let menus: [fn(&mut Rusterm); 2] = [|h| h.tab_list = true, |h| h.workspace_sort_menu = true];
    for (index, open) in menus.into_iter().enumerate() {
        let (mut window, state) = still(3, 1280.);
        state.1.update(open);
        window.draw();
        assert!(state.0.with(Rusterm::has_modal_open), "menu {index}");
        assert!(digit(&mut window, 2));
        assert_eq!(selected(state), 1, "menu {index}");
        assert!(state.0.with(|h| !h.has_modal_open()), "menu {index}");
    }
}

#[test]
fn nothing_goes_on_behind_the_restart_question() {
    let (mut window, state, sessions) = running(1280.);
    state.1.update(|h| {
        h.telemetry_open = true;
        h.restart_ask = Some(stop_check::Ask::new(stop_check::Stop::Quit));
    });
    window.draw();
    // From the command line.
    let to = serde_json::json!({"profile": "Work"});
    let answer = answer_control(state, &sessions, "profile.select", &to);
    assert!(answer.is_err(), "{answer:?}");
    assert_eq!(selected(state), 0);
    // Escape is for the question, not for the panel under it.
    press(&mut window, Key::Escape, Modifiers::default());
    assert!(state.0.with(|h| h.telemetry_open), "the panel closed");
}

#[test]
fn a_switch_shows_the_last_tab_with_the_keyboard_and_ends_nothing() {
    let (mut window, state, sessions) = running(1280.);
    let live = |profile: usize, tab: usize| {
        state
            .0
            .with(|h| h.profiles[profile].workspaces[0].sessions[tab].live)
            .expect("a running shell")
    };
    let all: Vec<_> = [(0, 0), (0, 1), (1, 0), (1, 1)]
        .map(|(profile, tab)| live(profile, tab))
        .into();
    for (number, profile) in [(2, 1), (1, 0)] {
        click(&mut window, "workspace-filter");
        assert!(digit(&mut window, number));
        let shown = live(profile, 1);
        assert_eq!(state.0.with(Rusterm::shown_live), Some(shown));
        let input = format!("terminal-input-{shown}");
        assert_eq!(window.runtime().focused(), Some(input.as_str()));
    }
    for id in all {
        let live = sessions.live(id).expect("the shell is kept");
        assert!(live.exit().is_none(), "shell {id} ended");
    }
}

/// The ways to another profile, and the index of the one they lead to.
#[derive(Clone, Copy, Debug)]
enum Way {
    Key,
    Click,
    NewProfile,
}
const WAYS: [(Way, usize); 3] = [(Way::Key, 1), (Way::Click, 1), (Way::NewProfile, 2)];

fn leave(window: &mut Harness, way: Way) {
    match way {
        Way::Key => assert!(digit(window, 2), "no key"),
        Way::Click => click(window, "profile-1"),
        Way::NewProfile => {
            click(window, "profile-menu-button");
            click(window, "profile-add");
            click(window, "profile-name");
            let name = Event::Text("Third".into());
            window.runtime_mut().dispatch(name).unwrap();
            window.draw();
            click(window, "profile-confirm");
        }
    }
}

#[test]
fn a_switch_clears_the_search_marks_of_the_tab_that_is_left() {
    for (way, target) in WAYS {
        let (mut window, state, sessions) = running(1280.);
        let id = state.0.with(Rusterm::shown_live).unwrap();
        let live = sessions.live(id).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while live.set_search("needle").1 == 0 {
            assert!(std::time::Instant::now() < deadline, "no output");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        state.1.update(|h| {
            h.search_open = true;
            h.search_query = "needle".into();
        });
        window.draw();
        leave(&mut window, way);
        assert_eq!(selected(state), target, "{way:?}");
        assert!(state.0.with(|h| !h.search_open));
        assert_eq!(live.search_count(), (0, 0), "{way:?}");
    }
}

#[test]
fn a_switch_ends_the_sampling_for_the_telemetry_panel() {
    for (way, target) in WAYS {
        let (mut window, state, sessions) = running(1280.);
        assert!(press(
            &mut window,
            Key::Character("m".into()),
            Modifiers {
                shift: true,
                ..COMMAND
            }
        ));
        assert!(sessions.telemetry_sampling(), "the panel is open");
        leave(&mut window, way);
        assert_eq!(selected(state), target, "{way:?}");
        assert!(state.0.with(|h| !h.telemetry_open));
        assert!(!sessions.telemetry_sampling(), "{way:?}");
    }
}

#[test]
fn the_menu_shows_the_key_of_the_first_nine_profiles() {
    let (mut window, _) = still(10, 1280.);
    click(&mut window, "profile-menu-button");
    for index in 0..10 {
        let row = format!("profile-pick-{index}");
        let mark = format!("⌃⌘{}", index + 1);
        assert_eq!(says(&window, &row, &mark), index < 9, "{mark}");
    }
    let (mut window, _) = still(1, 1280.);
    click(&mut window, "profile-menu-button");
    assert!(!says(&window, "profile-pick-0", "⌃⌘1"));
}

#[test]
fn a_long_name_leaves_room_for_its_key() {
    let window = measured(1280., |_| {
        let mut rusterm = profiles(3);
        rusterm.profiles[1].profile.name = "Research and prototypes of the team".into();
        for space in &mut rusterm.profiles[1].workspaces {
            space.sessions[0].status = Status::Waiting;
        }
        rusterm.panel.page = profile_view::Page::Menu;
        (rusterm, None)
    });
    let row = texts_of(&window, "profile-pick-1");
    assert!(row.iter().any(|(text, _)| text.contains('…')), "{row:?}");
    assert!(row.iter().any(|(text, _)| text == "⌃⌘2"), "{row:?}");
    assert_fits(&window, "profile-pick-1");
}

#[test]
fn the_bar_names_the_profile_keys_when_there_is_a_choice_and_room() {
    for (count, width, shown) in [
        (2, 1280., true),
        (2, 1180., true),
        (2, 1179., false),
        (1, 1280., false),
    ] {
        let (window, _) = still(count, width);
        let bar: Vec<_> = texts(&window, "status-bar")
            .into_iter()
            .map(|(text, _)| text)
            .collect();
        let at = bar.iter().position(|text| text == "⌃⌘1-9");
        assert_eq!(at.is_some(), shown, "{count} profiles at {width}: {bar:?}");
        if let Some(at) = at {
            assert_eq!(bar[at - 1..=at + 1], ["Workspace", "⌃⌘1-9", "Profile"]);
        }
    }
    // With the size of the terminal at the end of the bar. An open panel or
    // search adds a hint for Escape, which needs the room below 1280 px.
    let plain: fn(&mut Rusterm) = |_| {};
    let search: fn(&mut Rusterm) = |h| h.search_open = true;
    let telemetry: fn(&mut Rusterm) = |h| h.telemetry_open = true;
    for (width, open, shown, escape) in [
        (1180., plain, true, None),
        (1180., search, false, Some("Close find")),
        (1180., telemetry, false, Some("Terminal")),
        (1279., search, false, Some("Close find")),
        (1280., search, true, Some("Close find")),
        (1280., telemetry, true, Some("Terminal")),
    ] {
        let window = measured(width, move |cx| {
            let (mut rusterm, ui) = shells(cx);
            open(&mut rusterm);
            (rusterm, ui)
        });
        let bar = texts_of(&window, "status-bar");
        let has = |words: &str| bar.iter().any(|(text, _)| text == words);
        assert!(bar.iter().any(|(text, _)| text.contains(" × ")), "{bar:?}");
        assert_eq!(has("⌃⌘1-9"), shown, "{width}, {escape:?}: {bar:?}");
        assert!(escape.is_none_or(has), "{width}, {escape:?}: {bar:?}");
        assert_fits(&window, "status-bar");
    }
}
