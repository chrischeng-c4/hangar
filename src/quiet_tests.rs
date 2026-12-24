//! Which tabs are quiet and folded (docs/quiet-tabs.md, #279).

use super::*;
use crate::quiet::{FEWEST, QUIET_AFTER};
use std::cell::RefCell;
use weave_desktop::testing::Harness;

const NOW: u64 = 1_800_000_000;
const LONG_AGO: u64 = NOW - 2 * QUIET_AFTER;

/// A tab that the user has not used for an hour.
fn tab(name: &str, status: Status) -> Session {
    let mut tab = Session::new(&format!("~/dev/{name}"), None, Program::Claude, status);
    tab.last_used = Some(LONG_AGO);
    tab
}

/// A tab that has a conversation and no shell yet.
fn not_started(name: &str) -> Session {
    let mut tab = tab(name, Status::Idle);
    tab.claude_session_id = Some("11111111-2222-4333-8444-555555555555".to_owned());
    assert!(tab.not_started());
    tab
}

/// A workspace that shows `shown` and has `quiet` quiet tabs after it.
fn workspace(quiet: usize) -> Workspace {
    let mut tabs = vec![tab("shown", Status::Idle)];
    tabs.extend((0..quiet).map(|n| tab(&format!("quiet-{n}"), Status::Done)));
    Workspace::new("shop", tabs)
}

fn names(workspace: &Workspace) -> Vec<&str> {
    workspace.sessions.iter().map(Session::name).collect()
}

fn folded(workspace: &Workspace) -> Vec<&str> {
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
fn a_tab_without_a_time_was_not_used_and_one_from_the_future_was() {
    let mut old = tab("old", Status::Idle);
    old.last_used = None;
    assert!(
        old.is_quiet(false, NOW),
        "from the file of an older version"
    );
    // The clock of the computer was set back.
    old.last_used = Some(NOW + 60 * 60);
    assert!(!old.is_quiet(false, NOW));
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
fn when_fewer_than_five_would_stay_folded_all_come_out() {
    let mut shop = workspace(FEWEST);
    shop.fold_quiet(NOW);
    assert_eq!(folded(&shop).len(), FEWEST);
    shop.sessions[1].status = Status::Running;
    shop.unfold();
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

/// A window that shows `rusterm`, and its state.
fn window(rusterm: Rusterm) -> (Harness, Shared) {
    let kept: Rc<RefCell<Option<Shared>>> = Rc::default();
    let out = Rc::clone(&kept);
    let mut window = Harness::open(1280., 800., move |wake| {
        WeaveApp::new(
            move || wake.wake(),
            move |cx| {
                let state = signal(rusterm);
                *out.borrow_mut() = Some(state);
                view_of(cx, state, None, None)
            },
        )
    });
    window.draw();
    let state = kept.borrow().expect("the window was made");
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
