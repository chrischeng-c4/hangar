//! Which tabs are quiet and folded (docs/quiet-tabs.md, #279).

use super::*;
use crate::profile_keys_tests::{shells, show_window};
use crate::quiet::{FEWEST, QUIET_AFTER};
use surface::Rect;
use surface_app::{Event, KeyPress, PointerButton, PointerInput, PointerPhase};
use weave_desktop::testing::Harness;

pub(super) const NOW: u64 = 1_800_000_000;
pub(super) const LONG_AGO: u64 = NOW - 2 * QUIET_AFTER;

/// A tab that the user has not used for an hour.
pub(super) fn tab(name: &str, status: Status) -> Session {
    let mut tab = Session::new(&format!("~/dev/{name}"), None, Program::Claude, status);
    tab.last_used = Some(LONG_AGO);
    tab
}

/// A tab that has a conversation and no shell yet.
pub(super) fn not_started(name: &str) -> Session {
    let mut tab = tab(name, Status::Idle);
    tab.claude_session_id = Some("11111111-2222-4333-8444-555555555555".to_owned());
    assert!(tab.not_started());
    tab
}

/// A workspace that shows `shown` and has `quiet` quiet tabs after it.
pub(super) fn workspace(quiet: usize) -> Workspace {
    let mut tabs = vec![tab("shown", Status::Idle)];
    tabs.extend((0..quiet).map(|n| tab(&format!("quiet-{n}"), Status::Done)));
    Workspace::new("shop", tabs)
}

fn names(workspace: &Workspace) -> Vec<&str> {
    workspace.sessions.iter().map(Session::name).collect()
}

pub(super) fn folded(workspace: &Workspace) -> Vec<&str> {
    let folded = workspace.sessions.iter().filter(|tab| tab.folded);
    folded.map(Session::name).collect()
}

fn used(rusterm: &Rusterm, name: &str) -> Option<u64> {
    let mut all = rusterm
        .profiles
        .iter()
        .flat_map(|desk| &desk.workspaces)
        .flat_map(|workspace| &workspace.sessions);
    all.find(|tab| tab.name() == name).unwrap().last_used
}

#[test]
fn a_tab_is_quiet_when_it_rests_and_the_user_has_not_used_it_for_30_minutes() {
    let resting = [
        tab("done", Status::Done),
        tab("idle", Status::Idle),
        not_started("saved"),
    ];
    for mut tab in resting {
        tab.last_used = Some(NOW - 30 * 60);
        assert!(tab.is_quiet(false, NOW), "{} after 30 minutes", tab.name());
        tab.last_used = Some(NOW - 30 * 60 + 1);
        assert!(!tab.is_quiet(false, NOW), "{} a second before", tab.name());
    }
}

#[test]
fn a_tab_that_works_or_needs_the_user_is_never_quiet() {
    assert!(tab("done", Status::Done).is_quiet(false, NOW));
    for status in [Status::Running, Status::Waiting, Status::Failed] {
        assert!(!tab("busy", status).is_quiet(false, NOW), "{status:?}");
    }
}

#[test]
fn the_shown_tab_a_pinned_one_and_a_private_terminal_are_never_quiet() {
    let plain = tab("plain", Status::Idle);
    assert!(plain.is_quiet(false, NOW));
    assert!(!plain.is_quiet(true, NOW), "shown");
    let mut pinned = plain.clone();
    pinned.pinned = true;
    assert!(!pinned.is_quiet(false, NOW), "pinned");
    let mut private = plain;
    private.tty_parent = Some(7);
    assert!(!private.is_quiet(false, NOW), "private terminal");
}

#[test]
fn a_tab_without_a_time_was_not_used() {
    let mut old = tab("old", Status::Idle);
    old.last_used = None;
    assert!(
        old.is_quiet(false, NOW),
        "from the file of an older version"
    );
}

#[test]
fn a_time_in_the_future_counts_only_when_it_is_near() {
    let mut tab = tab("tab", Status::Idle);
    // The clock was set back a little.
    tab.last_used = Some(NOW + 60);
    assert!(!tab.is_quiet(false, NOW));
    // The clock was wrong by a year: this says nothing about the use.
    tab.last_used = Some(NOW + 365 * 24 * 60 * 60);
    assert!(tab.is_quiet(false, NOW));
}

/// A window whose shells cannot start.
fn sessions_that_fail(cx: &mut Setup) -> Rc<Sessions> {
    let (woken, _) = cx.channel();
    let (answered, _) = cx.channel();
    let (telemetry, _) = cx.channel();
    let (system, _) = cx.channel();
    Rc::new(Sessions::new(
        || {
            Ok(Launch {
                options: SpawnOptions::new("/nowhere/shell", "/"),
                fallback: false,
            })
        },
        Clipboard::memory(),
        woken,
        answered,
        telemetry,
        system,
        Arc::new(|_, _| {}),
    ))
}

#[test]
fn a_tab_whose_shell_could_not_start_is_never_quiet() {
    let (_window, (state, _), _) = show_window(1280., |cx| {
        let sessions = sessions_that_fail(cx);
        let failed = sessions.open(Some(Path::new("/")), Some("shop"));
        let id = failed.live.expect("a number");
        assert!(matches!(sessions.tab(id), Some(Tab::Failed(_))));
        let mut shop = workspace(FEWEST);
        // One is opened so, the other gets the shell that it asked for.
        apply_started_session(&mut shop.sessions[2], failed.clone());
        shop.sessions.push(failed);
        (Rusterm::new(vec![shop]), Some(sessions))
    });
    state.with(|h| {
        let shop = &h.workspaces[0];
        for index in [2, FEWEST + 1] {
            let mut tab = shop.sessions[index].clone();
            tab.last_used = Some(LONG_AGO);
            assert!(!tab.is_quiet(false, NOW), "tab {index}");
            // It is to be started again when it is shown.
            tab.live = None;
            assert!(tab.is_quiet(false, NOW), "tab {index}");
        }
    });
}

#[test]
fn a_shell_that_ended_with_an_error_is_never_quiet() {
    let mut ended = tab("ended", Status::Idle);
    ended.live = Some(7);
    for exit in [ExitStatus::Code(1), ExitStatus::Signal(9)] {
        ended.exit = Some(exit);
        assert!(!ended.is_quiet(false, NOW), "{exit:?}: its icon is red");
    }
    ended.exit = Some(ExitStatus::Code(0));
    assert!(ended.is_quiet(false, NOW), "it ended well");
    // A folded one comes out when its shell ends so.
    let mut shop = workspace(FEWEST);
    shop.fold_quiet(NOW);
    shop.sessions[2].exit = Some(ExitStatus::Code(1));
    assert!(shop.has_to_unfold());
    shop.unfold();
    assert_eq!(folded(&shop), ["quiet-0", "quiet-2", "quiet-3", "quiet-4"]);
}

#[test]
fn a_new_tab_counts_as_used_when_it_is_opened() {
    quiet::set_now(Some(NOW));
    let new = Session::new("~/dev/new", None, Program::Shell, Status::Idle);
    quiet::set_now(None);
    assert_eq!(new.last_used, Some(NOW));
    assert!(!new.is_quiet(false, NOW));
    assert!(new.is_quiet(false, NOW + QUIET_AFTER));
}

#[test]
fn five_quiet_tabs_are_folded_and_four_are_not() {
    let mut few = workspace(FEWEST - 1);
    few.fold_quiet(NOW);
    assert_eq!(folded(&few), [""; 0]);
    let mut enough = workspace(FEWEST);
    let before = names(&enough).join(" ");
    enough.fold_quiet(NOW);
    assert_eq!(
        folded(&enough),
        ["quiet-0", "quiet-1", "quiet-2", "quiet-3", "quiet-4"]
    );
    assert_eq!(names(&enough).join(" "), before, "the order stays");
}

#[test]
fn of_50_tabs_with_44_quiet_ones_6_stay() {
    let mut tabs = vec![
        tab("pinned", Status::Idle),
        tab("waits", Status::Waiting),
        tab("works", Status::Running),
        tab("shown", Status::Done),
        tab("asks", Status::Waiting),
        tab("failed", Status::Failed),
    ];
    tabs[0].pinned = true;
    for n in 0..44 {
        let at = tabs.len().min(1 + n);
        tabs.insert(at, not_started(&format!("saved-{n}")));
    }
    let mut shop = Workspace::new("shop", tabs);
    shop.selected = names(&shop).iter().position(|n| *n == "shown").unwrap();
    shop.fold_quiet(NOW);
    let stay: Vec<_> = shop.sessions.iter().filter(|tab| !tab.folded).collect();
    let stay: Vec<_> = stay.into_iter().map(Session::name).collect();
    assert_eq!(
        stay,
        ["pinned", "waits", "works", "shown", "asks", "failed"]
    );
}

#[test]
fn a_folded_tab_that_works_or_needs_the_user_comes_out_at_its_own_place() {
    for status in [Status::Running, Status::Waiting, Status::Failed] {
        let mut shop = workspace(FEWEST + 1);
        shop.fold_quiet(NOW);
        let before = names(&shop).join(" ");
        assert!(!shop.has_to_unfold());
        shop.sessions[3].status = status;
        assert!(shop.has_to_unfold(), "{status:?}");
        shop.unfold();
        assert!(!shop.has_to_unfold());
        assert!(!shop.sessions[3].folded);
        assert_eq!(folded(&shop).len(), FEWEST);
        assert_eq!(names(&shop).join(" "), before);
    }
}

#[test]
fn a_folded_tab_that_is_shown_or_pinned_comes_out() {
    let mut shop = workspace(FEWEST + 2);
    shop.fold_quiet(NOW);
    shop.selected = 2;
    shop.sessions[4].pinned = true;
    assert!(shop.has_to_unfold());
    shop.unfold();
    assert!(!shop.sessions[2].folded && !shop.sessions[4].folded);
    assert_eq!(folded(&shop).len(), FEWEST);
}

#[test]
fn only_the_busy_tab_comes_out_also_when_fewer_than_five_stay_folded() {
    let mut shop = workspace(FEWEST);
    shop.fold_quiet(NOW);
    assert_eq!(folded(&shop).len(), FEWEST);
    shop.sessions[1].status = Status::Running;
    shop.unfold();
    assert_eq!(
        folded(&shop),
        ["quiet-1", "quiet-2", "quiet-3", "quiet-4"],
        "a program does not put five tabs into the strip"
    );
    // The user changes the tab: now the four come out too.
    shop.fold_quiet(NOW);
    assert_eq!(folded(&shop), [""; 0]);
}

#[test]
fn a_tab_goes_into_the_fold_only_when_the_user_changes_the_tab() {
    let mut shop = workspace(FEWEST + 1);
    shop.sessions[1].status = Status::Running;
    shop.fold_quiet(NOW);
    assert_eq!(folded(&shop).len(), FEWEST);
    // It is done, and time goes by: the strip stays as it is.
    shop.sessions[1].status = Status::Done;
    assert!(!shop.has_to_unfold());
    shop.unfold();
    assert!(!shop.sessions[1].folded);
    shop.fold_quiet(NOW);
    assert!(shop.sessions[1].folded);
}

#[test]
fn the_tab_that_the_user_leaves_and_the_one_that_is_shown_were_used_now() {
    let mut rusterm = Rusterm::new(vec![workspace(6), workspace(0)]);
    rusterm.workspaces[1].sessions[0] = tab("other", Status::Idle);
    assert!(rusterm.shows_another_tab(), "the first tab of the window");
    rusterm.note_use(NOW);
    assert_eq!(used(&rusterm, "shown"), Some(NOW));
    assert!(!rusterm.shows_another_tab());

    rusterm.select_session(2);
    assert!(rusterm.shows_another_tab());
    rusterm.note_use(NOW + 100);
    assert_eq!(used(&rusterm, "shown"), Some(NOW + 100), "left");
    assert_eq!(used(&rusterm, "quiet-1"), Some(NOW + 100), "shown");
    assert_eq!(used(&rusterm, "quiet-0"), Some(LONG_AGO), "not touched");
    assert_eq!(used(&rusterm, "other"), Some(LONG_AGO), "not touched");

    rusterm.select_workspace(1);
    rusterm.note_use(NOW + 200);
    assert_eq!(used(&rusterm, "quiet-1"), Some(NOW + 200));
    assert_eq!(used(&rusterm, "other"), Some(NOW + 200));
}

#[test]
fn a_change_of_the_tab_folds_the_quiet_ones() {
    let mut rusterm = Rusterm::new(vec![workspace(6)]);
    rusterm.note_use(NOW);
    assert_eq!(folded(&rusterm.workspaces[0]).len(), 6);
    rusterm.select_session(3);
    rusterm.note_use(NOW + 1);
    let shop = &rusterm.workspaces[0];
    assert!(!shop.sessions[3].folded, "shown");
    assert!(!shop.sessions[0].folded, "just left");
    assert_eq!(folded(shop).len(), 5);
}

#[test]
fn the_tab_that_was_shown_in_another_profile_was_used_too() {
    let mut rusterm = Rusterm::new(vec![workspace(1)]);
    rusterm.note_use(NOW);
    rusterm.profiles.push(ProfileState {
        workspaces: vec![Workspace::new("work", vec![tab("work", Status::Idle)])],
        ..Default::default()
    });
    rusterm.select_profile(1);
    assert!(rusterm.shows_another_tab());
    rusterm.note_use(NOW + 60);
    assert_eq!(used(&rusterm, "shown"), Some(NOW + 60));
    assert_eq!(used(&rusterm, "work"), Some(NOW + 60));
}

#[test]
fn what_a_program_does_is_no_use_by_the_user() {
    let mut rusterm = Rusterm::new(vec![workspace(6)]);
    rusterm.workspaces[0].sessions[2].live = Some(7);
    rusterm.note_use(NOW);
    let order = rusterm.workspaces[0].sessions[2].last_active_seq;
    for state in [State::Working, State::Done] {
        let report = ProgramStatus {
            state,
            app: Some("claude-code".to_owned()),
            kind: None,
            title: None,
            message: None,
            progress: None,
            subtasks: 0,
        };
        rusterm.session_changed(7, None, Some(&report), None, false);
    }
    let tab = &rusterm.workspaces[0].sessions[2];
    assert!(tab.last_active_seq > order, "the sorting Recent sees it");
    assert_eq!(tab.last_used, Some(LONG_AGO));
    assert!(tab.is_quiet(false, NOW));
}

/// A window that shows `rusterm` without shells, and its state.
pub(super) fn window(rusterm: Rusterm) -> (Harness, Shared) {
    let (window, state, _) = show_window(1280., |_| (rusterm, None));
    (window, state)
}

#[test]
fn the_window_notes_each_change_of_the_tab_and_lets_a_busy_tab_out() {
    quiet::set_now(Some(NOW));
    let (mut window, (state, set_state)) = window(Rusterm::new(vec![workspace(7)]));
    assert_eq!(state.with(|h| used(h, "shown")), Some(NOW));
    assert_eq!(state.with(|h| folded(&h.workspaces[0]).len()), 7);

    quiet::set_now(Some(NOW + 60));
    set_state.update(|h| h.select_session(2));
    window.draw();
    assert_eq!(state.with(|h| used(h, "shown")), Some(NOW + 60));
    assert_eq!(state.with(|h| used(h, "quiet-1")), Some(NOW + 60));
    assert_eq!(state.with(|h| folded(&h.workspaces[0]).len()), 6);

    // Another tab starts to work: nobody has changed the tab.
    quiet::set_now(Some(NOW + 120));
    set_state.update(|h| h.workspaces[0].sessions[4].status = Status::Running);
    window.draw();
    assert_eq!(state.with(|h| folded(&h.workspaces[0]).len()), 5);
    assert_eq!(state.with(|h| used(h, "quiet-1")), Some(NOW + 60));
    assert_eq!(state.with(|h| used(h, "quiet-3")), Some(LONG_AGO));
    quiet::set_now(None);
}

#[test]
fn a_command_for_a_tab_of_another_profile_is_no_use_by_the_user() {
    quiet::set_now(Some(NOW));
    let (mut window, shared, ui) = show_window(1280., |cx| {
        let (mut rusterm, ui) = shells(cx);
        let mut quiet = workspace(6);
        quiet.selected = 1;
        rusterm.profiles[1].workspaces.push(quiet);
        rusterm.profiles[1].selected = 1;
        (rusterm, ui)
    });
    let (state, set_state) = shared;
    let sessions = ui.expect("sessions");
    let seen = |h: &Rusterm| {
        let tabs = h.profiles.iter().flat_map(|desk| &desk.workspaces);
        let tabs = tabs.flat_map(|workspace| &workspace.sessions);
        let times: Vec<_> = tabs.map(|tab| (tab.last_used, tab.folded)).collect();
        (h.used_tab.clone(), times)
    };
    let before = state.with(seen);

    quiet::set_now(Some(NOW + 100));
    later::in_profile(shared, &sessions, 1, || {
        assert_eq!(state.with(|h| h.profile_index), 1);
        set_state.update(|h| h.workspaces[1].sessions[3].status = Status::Idle);
    });
    window.draw();
    assert_eq!(state.with(seen), before, "in_profile");

    let owned = state.with(|h| h.profiles[1].workspaces[0].sessions[0].live);
    set_state.update(|h| {
        h.in_owner(owned.expect("a shell"), |h| {
            assert_eq!(h.profile_index, 1);
            h.workspaces[1].sessions[3].status = Status::Done;
        });
    });
    window.draw();
    assert_eq!(state.with(seen), before, "in_owner");
    quiet::set_now(None);
}

// The strip and the keys.

pub(super) fn click(window: &mut Harness, id: &str) {
    let (x, y) = middle(window, id);
    move_to(window, x, y);
    for phase in [PointerPhase::Down, PointerPhase::Up] {
        pointer(window, phase, x, y);
    }
    window.draw();
}

fn pointer(window: &mut Harness, phase: PointerPhase, x: f32, y: f32) {
    let button = (phase != PointerPhase::Move).then_some(PointerButton::Primary);
    let input = PointerInput {
        phase,
        button,
        position: (x, y),
        bounds: Rect::default(),
        modifiers: Modifiers::default(),
        click_count: u8::from(phase == PointerPhase::Down),
    };
    let runtime = window.runtime_mut();
    runtime.dispatch_pointer_input(input).expect("the pointer");
}

/// A change that does not come from the window, as a report of a program.
pub(super) fn change(
    window: &mut Harness,
    set_state: WriteSignal<Rusterm>,
    apply: impl FnOnce(&mut Rusterm),
) {
    set_state.update(apply);
    window.runtime_mut().wake().expect("a wake");
    window.draw();
}

pub(super) fn move_to(window: &mut Harness, x: f32, y: f32) {
    pointer(window, PointerPhase::Move, x, y);
    window.draw();
}

pub(super) fn bounds(window: &Harness, id: &str) -> Rect {
    let runtime = window.runtime();
    let node = runtime.dom().by_id(id).unwrap_or_else(|| panic!("no {id}"));
    runtime.computed().expect("a layout").nodes[node.index()].bounds
}

pub(super) fn middle(window: &Harness, id: &str) -> (f32, f32) {
    let bounds = bounds(window, id);
    (bounds.x + bounds.width / 2., bounds.y + bounds.height / 2.)
}

pub(super) fn has(window: &Harness, id: &str) -> bool {
    window.runtime().dom().by_id(id).is_some()
}

pub(super) fn said(window: &Harness, id: &str) -> String {
    let dom = window.runtime().dom();
    let node = dom.by_id(id).unwrap_or_else(|| panic!("no {id}"));
    dom.get(node).unwrap().name().to_owned()
}

/// The names of the tabs in the strip, from left to right.
pub(super) fn strip(window: &Harness, state: ReadSignal<Rusterm>) -> Vec<String> {
    let names = state.with(|h| {
        let tabs = h.current().expect("a workspace").sessions.iter();
        tabs.map(|tab| tab.name().to_owned()).collect::<Vec<_>>()
    });
    let mut shown: Vec<_> = names
        .into_iter()
        .enumerate()
        .filter(|(index, _)| has(window, &format!("session-{index}")))
        .map(|(index, name)| (bounds(window, &format!("session-{index}")).x, name))
        .collect();
    shown.sort_by(|a, b| a.0.total_cmp(&b.0));
    shown.into_iter().map(|(_, name)| name).collect()
}

pub(super) fn command(window: &mut Harness, key: Key, shift: bool) {
    let modifiers = Modifiers {
        meta: true,
        shift,
        ..Modifiers::default()
    };
    let press = KeyPress::new(key, modifiers);
    let runtime = window.runtime_mut();
    if !runtime.key(&press).unwrap() {
        runtime.shortcut(&press).unwrap();
    }
    window.draw();
}

/// `left`, three quiet tabs, `shown`, three quiet tabs, `right`.
pub(super) fn between() -> Workspace {
    let mut tabs = vec![tab("left", Status::Waiting)];
    tabs.extend((0..3).map(|n| tab(&format!("quiet-{n}"), Status::Done)));
    tabs.push(tab("shown", Status::Idle));
    tabs.extend((3..6).map(|n| tab(&format!("quiet-{n}"), Status::Idle)));
    tabs.push(tab("right", Status::Running));
    let mut shop = Workspace::new("shop", tabs);
    shop.selected = 4;
    shop
}

pub(super) fn shown(state: ReadSignal<Rusterm>) -> String {
    state.with(|h| h.current().unwrap().current().unwrap().name().to_owned())
}

#[test]
fn the_strip_has_the_tabs_in_use_and_the_number_of_the_quiet_ones() {
    quiet::set_now(Some(NOW));
    let (window, (state, _)) = window(Rusterm::new(vec![between()]));
    assert_eq!(strip(&window, state), ["left", "shown", "right"]);
    assert_eq!(said(&window, "quiet-count"), "6 quiet");
    assert_eq!(said(&window, "tab-count"), "All tabs, 9");
    let (chip, count) = (bounds(&window, "quiet-count"), bounds(&window, "tab-count"));
    let last = bounds(&window, "session-8");
    assert!(last.x + last.width < chip.x && chip.x + chip.width < count.x);
}

#[test]
fn with_four_quiet_tabs_the_strip_has_all_tabs_and_no_number() {
    quiet::set_now(Some(NOW));
    let (window, (state, _)) = window(Rusterm::new(vec![workspace(4)]));
    assert_eq!(
        strip(&window, state),
        ["shown", "quiet-0", "quiet-1", "quiet-2", "quiet-3"]
    );
    assert!(!has(&window, "quiet-count"));
}

#[test]
fn the_number_of_the_quiet_tabs_opens_the_list() {
    quiet::set_now(Some(NOW));
    let (mut window, _) = window(Rusterm::new(vec![between()]));
    assert!(!has(&window, "tab-list"));
    click(&mut window, "quiet-count");
    assert!(has(&window, "tab-list"));
}

#[test]
fn the_arrows_go_through_the_tabs_of_the_strip_around_the_ends() {
    quiet::set_now(Some(NOW));
    let (mut window, (state, _)) = window(Rusterm::new(vec![between()]));
    for next in ["right", "left", "shown", "right"] {
        command(&mut window, Key::ArrowRight, false);
        assert_eq!(shown(state), next);
    }
    for next in ["shown", "left", "right"] {
        command(&mut window, Key::ArrowLeft, false);
        assert_eq!(shown(state), next);
    }
    assert_eq!(state.with(|h| used(h, "quiet-1")), Some(LONG_AGO));
}

#[test]
fn shift_and_an_arrow_move_the_tab_past_the_next_one_of_the_strip() {
    quiet::set_now(Some(NOW));
    let (mut window, (state, _)) = window(Rusterm::new(vec![between()]));
    command(&mut window, Key::ArrowRight, true);
    assert_eq!(strip(&window, state), ["left", "right", "shown"]);
    command(&mut window, Key::ArrowRight, true);
    assert_eq!(strip(&window, state), ["left", "right", "shown"], "the end");
    command(&mut window, Key::ArrowLeft, true);
    command(&mut window, Key::ArrowLeft, true);
    assert_eq!(strip(&window, state), ["shown", "left", "right"]);
    assert_eq!(shown(state), "shown");
    let quiet: Vec<_> = (0..6).map(|n| format!("quiet-{n}")).collect();
    assert_eq!(
        state.with(|h| folded(&h.workspaces[0]).join(" ")),
        quiet.join(" ")
    );
}

#[test]
fn a_tab_is_not_moved_when_only_folded_tabs_are_on_that_side() {
    let mut shop = workspace(FEWEST);
    shop.fold_quiet(NOW);
    assert_eq!(shop.move_in_strip(0, true), None);
    let mut shop = between();
    shop.fold_quiet(NOW);
    assert_eq!(shop.move_in_strip(4, true), Some(4));
    assert_eq!(shop.move_in_strip(4, false), Some(-4));
    // A pinned tab stays among the pinned ones, and the others behind them.
    shop.sessions[0].pinned = true;
    assert_eq!(shop.move_in_strip(0, true), None);
    assert_eq!(shop.move_in_strip(4, false), None);
}

#[test]
fn closing_the_shown_tab_shows_the_nearest_one_of_the_strip() {
    quiet::set_now(Some(NOW));
    let (mut window, (state, _)) = window(Rusterm::new(vec![between()]));
    let close = |window: &mut Harness| command(window, Key::Character("w".into()), false);
    close(&mut window);
    assert_eq!(shown(state), "right");
    close(&mut window);
    assert_eq!(shown(state), "left");
    assert_eq!(state.with(|h| used(h, "quiet-5")), Some(LONG_AGO));
    // Only folded tabs are left.
    close(&mut window);
    assert_eq!(shown(state), "quiet-0");
    assert!(strip(&window, state).contains(&"quiet-0".to_owned()));
}

#[test]
fn nothing_in_the_strip_moves_while_the_pointer_is_over_it() {
    quiet::set_now(Some(NOW));
    let (mut window, (state, set_state)) = window(Rusterm::new(vec![between()]));
    let (x, y) = middle(&window, "session-4");
    move_to(&mut window, x, y);
    let places = |window: &Harness| {
        [
            "session-0",
            "session-4",
            "session-8",
            "tab-count",
            "new-session",
        ]
        .map(|id| bounds(window, id))
    };
    let before = places(&window);
    change(&mut window, set_state, |h| {
        h.workspaces[0].sessions[2].status = Status::Waiting
    });
    assert_eq!(strip(&window, state), ["left", "shown", "right"]);
    assert_eq!(places(&window), before);
    assert_eq!(said(&window, "quiet-count"), "6 quiet, 1 needs you");

    move_to(&mut window, 700., 500.);
    assert_eq!(strip(&window, state), ["left", "quiet-1", "shown", "right"]);
    assert_eq!(said(&window, "quiet-count"), "5 quiet");
}

#[test]
fn the_pointer_that_leaves_the_window_lets_a_busy_tab_out_too() {
    quiet::set_now(Some(NOW));
    let (mut window, (state, set_state)) = window(Rusterm::new(vec![between()]));
    let (x, y) = middle(&window, "session-4");
    move_to(&mut window, x, y);
    change(&mut window, set_state, |h| {
        h.workspaces[0].sessions[2].status = Status::Running
    });
    assert_eq!(strip(&window, state), ["left", "shown", "right"]);
    window.runtime_mut().dispatch(Event::PointerLeave).unwrap();
    window.draw();
    assert_eq!(strip(&window, state), ["left", "quiet-1", "shown", "right"]);
}

#[test]
fn a_click_in_the_strip_folds_nothing_until_the_pointer_has_left() {
    quiet::set_now(Some(NOW));
    let mut shop = between();
    for tab in &mut shop.sessions {
        tab.last_used = Some(NOW);
    }
    let (mut window, (state, _)) = window(Rusterm::new(vec![shop]));
    assert_eq!(strip(&window, state).len(), 9);
    quiet::set_now(Some(NOW + QUIET_AFTER));
    click(&mut window, "session-1");
    assert_eq!(shown(state), "quiet-0");
    assert_eq!(
        strip(&window, state).len(),
        9,
        "the pointer is over the strip"
    );
    move_to(&mut window, 700., 500.);
    assert_eq!(
        strip(&window, state),
        ["left", "quiet-0", "shown", "right"],
        "shown was left just now"
    );
}

#[test]
fn a_folded_tab_that_the_user_goes_to_is_in_the_strip_at_once() {
    quiet::set_now(Some(NOW));
    let (mut window, (state, set_state)) = window(Rusterm::new(vec![between()]));
    let (x, y) = middle(&window, "session-4");
    move_to(&mut window, x, y);
    change(&mut window, set_state, |h| h.select_session(2));
    assert_eq!(strip(&window, state), ["left", "quiet-1", "shown", "right"]);
}

#[test]
fn another_workspace_is_folded_at_once_also_with_the_pointer_over_the_strip() {
    quiet::set_now(Some(NOW));
    let (mut window, (state, set_state)) = window(Rusterm::new(vec![between(), workspace(FEWEST)]));
    let (x, y) = middle(&window, "session-4");
    move_to(&mut window, x, y);
    change(&mut window, set_state, |h| h.select_workspace(1));
    assert_eq!(strip(&window, state), ["shown"]);
}

#[test]
fn an_open_menu_of_a_tab_holds_the_strip() {
    quiet::set_now(Some(NOW));
    let (mut window, (state, set_state)) = window(Rusterm::new(vec![between()]));
    change(&mut window, set_state, |h| {
        h.tab_menu = Some(TabContextMenu {
            index: 4,
            position: (300., 60.),
        });
        h.workspaces[0].sessions[2].status = Status::Waiting;
    });
    assert_eq!(strip(&window, state), ["left", "shown", "right"]);
    change(&mut window, set_state, |h| h.tab_menu = None);
    assert_eq!(strip(&window, state), ["left", "quiet-1", "shown", "right"]);
}

#[test]
fn a_strip_that_is_scrolled_stays_where_it_is_under_the_pointer() {
    quiet::set_now(Some(NOW));
    let mut shop = workspace(6);
    let busy = (0..12).map(|n| tab(&format!("busy-{n}"), Status::Running));
    shop.sessions.extend(busy);
    let (mut window, (state, set_state)) = window(Rusterm::new(vec![shop]));
    // The shown tab is scrolled out of the view.
    let (x, y) = middle(&window, "tabs");
    let (delta_x, delta_y) = (100_000., 0.);
    let wheel = Event::Scroll {
        x,
        y,
        delta_x,
        delta_y,
    };
    window.runtime_mut().dispatch(wheel).unwrap();
    window.draw();
    move_to(&mut window, x, y);
    let start = bounds(&window, "tabs").x;
    assert!(bounds(&window, "session-0").x < start);
    let before = bounds(&window, "session-18").x;
    let width = bounds(&window, "tabs").width;
    change(&mut window, set_state, |h| {
        h.workspaces[0].sessions[2].status = Status::Waiting
    });
    window.draw();
    assert!(bounds(&window, "tabs").width < width, "the text is longer");
    assert_eq!(bounds(&window, "session-18").x, before);
    assert_eq!(state.with(|h| folded(&h.workspaces[0]).len()), 6);
}

/// Eight tabs that were all used, and then nobody was here for an hour.
fn after_a_break() -> Workspace {
    let mut shop = workspace(7);
    for tab in &mut shop.sessions {
        tab.last_used = Some(NOW);
    }
    shop
}

#[test]
fn a_step_with_the_arrows_folds_nothing_and_the_next_other_change_does() {
    quiet::set_now(Some(NOW));
    let shops = vec![after_a_break(), workspace(0)];
    let (mut window, (state, set_state)) = window(Rusterm::new(shops));
    quiet::set_now(Some(NOW + 2 * QUIET_AFTER));
    for next in ["quiet-0", "quiet-1", "quiet-2"] {
        command(&mut window, Key::ArrowRight, false);
        assert_eq!(shown(state), next);
        assert_eq!(strip(&window, state).len(), 8, "at {next}");
    }
    command(&mut window, Key::ArrowLeft, false);
    assert_eq!(shown(state), "quiet-1");
    assert_eq!(strip(&window, state).len(), 8);

    // The way through the strip is over: four tabs were used on it.
    change(&mut window, set_state, |h| {
        let more = tab("more", Status::Idle);
        h.workspaces[0].sessions.push(more);
    });
    assert_eq!(strip(&window, state).len(), 9, "no change of the tab");
    change(&mut window, set_state, |h| h.select_session(1));
    assert_eq!(
        strip(&window, state),
        ["shown", "quiet-0", "quiet-1", "quiet-2"]
    );
}

#[test]
fn a_step_that_goes_nowhere_does_not_keep_the_next_change_from_folding() {
    let mut rusterm = Rusterm::new(vec![workspace(0), workspace(6)]);
    rusterm.note_use(NOW);
    rusterm.next_tab();
    assert!(!rusterm.shows_another_tab(), "there is only one tab");
    rusterm.select_workspace(1);
    rusterm.note_use(NOW + 1);
    assert_eq!(folded(&rusterm.workspaces[1]).len(), 6);
}

#[test]
fn a_step_after_a_click_in_the_strip_takes_the_folding_back() {
    quiet::set_now(Some(NOW));
    let (mut window, (state, _)) = window(Rusterm::new(vec![after_a_break()]));
    quiet::set_now(Some(NOW + 2 * QUIET_AFTER));
    click(&mut window, "session-1");
    command(&mut window, Key::ArrowRight, false);
    move_to(&mut window, 700., 500.);
    assert_eq!(shown(state), "quiet-1");
    assert_eq!(strip(&window, state).len(), 8);
}

#[test]
fn the_next_waiting_tab_is_no_step_through_the_strip() {
    let mut rusterm = Rusterm::new(vec![workspace(7)]);
    rusterm.workspaces[0].keep_quiet_tabs = true;
    rusterm.note_use(NOW);
    rusterm.workspaces[0].keep_quiet_tabs = false;
    rusterm.workspaces[0].sessions[3].status = Status::Waiting;
    rusterm.select_next_waiting();
    rusterm.note_use(NOW + 1);
    assert_eq!(folded(&rusterm.workspaces[0]).len(), 6);
}

#[test]
fn the_report_of_the_move_ends_the_hold_of_the_strip() {
    quiet::set_now(Some(NOW));
    let (mut window, (state, set_state)) = window(Rusterm::new(vec![between()]));
    let over = middle(&window, "session-4");
    move_to(&mut window, over.0, over.1);
    assert!(state.with(Rusterm::pointer_on_strip));
    change(&mut window, set_state, |h| {
        h.show_report(Some(move_view::Arrived::default()));
        h.workspaces[0].sessions[2].status = Status::Waiting;
    });
    assert!(!has(&window, "tabs"), "the report is instead of the window");
    assert!(!state.with(Rusterm::pointer_on_strip));

    // Also when the pointer was noted while the report was coming or going.
    set_state.update(|h| h.strip_hold.pointer = true);
    change(&mut window, set_state, |h| h.show_report(None));
    assert!(!state.with(Rusterm::pointer_on_strip));
    assert_eq!(strip(&window, state), ["left", "quiet-1", "shown", "right"]);
}

/// Shows the last of 12 tabs that work, after one tab and `quiet` quiet ones.
fn long_strip(quiet: usize) -> Rusterm {
    let mut shop = workspace(quiet);
    let busy = (0..12).map(|n| tab(&format!("busy-{n}"), Status::Running));
    shop.sessions.extend(busy);
    shop.selected = shop.sessions.len() - 1;
    Rusterm::new(vec![shop])
}

fn is_in_view(window: &Harness, id: &str) -> bool {
    let (tab, tabs) = (bounds(window, id), bounds(window, "tabs"));
    tab.x >= tabs.x - 0.5 && tab.x + tab.width <= tabs.x + tabs.width + 0.5
}

/// The window gets narrower by a key, with the pointer over the strip.
fn narrower(window: &mut Harness) {
    let (x, y) = middle(window, "tabs");
    move_to(window, x, y);
    window.resize(1000., 800.);
    window.draw();
    window.draw();
}

#[test]
fn without_folded_tabs_the_shown_tab_stays_in_view_when_the_window_gets_narrower() {
    quiet::set_now(Some(NOW));
    let (mut window, _) = window(long_strip(0));
    assert!(is_in_view(&window, "session-12"));
    narrower(&mut window);
    assert!(is_in_view(&window, "session-12"));
}

#[test]
fn with_folded_tabs_the_shown_tab_comes_into_view_when_the_pointer_leaves() {
    quiet::set_now(Some(NOW));
    let (mut window, (state, _)) = window(long_strip(6));
    assert_eq!(state.with(|h| folded(&h.workspaces[0]).len()), 7);
    assert!(is_in_view(&window, "session-18"));
    narrower(&mut window);
    assert!(!is_in_view(&window, "session-18"), "the strip is held");
    move_to(&mut window, 700., 500.);
    window.draw();
    assert!(is_in_view(&window, "session-18"));
}

#[test]
fn a_strip_that_the_user_scrolls_does_not_go_back_when_the_pointer_leaves() {
    quiet::set_now(Some(NOW));
    let (mut window, _) = window(long_strip(6));
    narrower(&mut window);
    let (x, y) = middle(&window, "tabs");
    let wheel = Event::Scroll {
        x,
        y,
        delta_x: -100_000.,
        delta_y: 0.,
    };
    window.runtime_mut().dispatch(wheel).unwrap();
    window.draw();
    assert!(is_in_view(&window, "session-7"), "the start of the strip");
    move_to(&mut window, 700., 500.);
    window.draw();
    assert!(is_in_view(&window, "session-7"));
}

#[test]
fn a_closed_tab_comes_back_into_the_strip() {
    let mut rusterm = Rusterm::new(vec![workspace(6)]);
    rusterm.note_use(NOW);
    assert!(rusterm.workspaces[0].sessions[2].folded);
    let session = rusterm.workspaces[0].sessions.remove(2);
    rusterm.push_closed_tab(ClosedTab {
        workspace_name: "shop".to_owned(),
        workspace_folder: None,
        tab_index: 2,
        session,
        closed_at: Instant::now(),
    });
    assert!(!rusterm.closed_tabs[0].session.folded);
}
