//! The list of all tabs with its groups and the fold (docs/quiet-tabs.md, #279).

use super::*;
use crate::quiet_tests::{
    between, bounds, change, click, command, folded, has, middle, move_to, not_started, said,
    shown, tab, window, workspace, LONG_AGO, NOW,
};
use surface_app::{EditKey, Event, KeyPress};
use weave_desktop::testing::Harness;

/// The tabs of the canvas: 6 in use and 44 quiet, with a shell each, so that
/// a program can report. The number of the shell is that of the tab.
fn fifty() -> Workspace {
    let mut tabs = vec![
        tab("docs-site", Status::Idle),
        tab("api-gateway", Status::Waiting),
        tab("webhooks", Status::Running),
        tab("refunds", Status::Done),
        tab("jwt-keys", Status::Waiting),
        tab("tax-rates", Status::Failed),
    ];
    tabs[0].pinned = true;
    tabs.extend((0..44).map(|n| match n % 3 {
        0 => not_started(&format!("quiet-{n}")),
        1 => tab(&format!("quiet-{n}"), Status::Done),
        _ => tab(&format!("quiet-{n}"), Status::Idle),
    }));
    for (index, tab) in tabs.iter_mut().enumerate() {
        if !tab.not_started() {
            tab.live = Some(index as SessionId);
        }
    }
    let mut shop = Workspace::new("shop", tabs);
    shop.selected = 3;
    shop
}

fn open(shop: Workspace) -> (Harness, Shared) {
    quiet::set_now(Some(NOW));
    let (mut window, state) = window(Rusterm::new(vec![shop]));
    window.resize(1280., 700.);
    window.draw();
    (window, state)
}

fn press(window: &mut Harness, id: &str) {
    window.runtime_mut().activate(id).unwrap();
    window.draw();
}

/// A key without a modifier. True when something took it.
fn key(window: &mut Harness, key: Key) {
    let press = KeyPress::new(key, Modifiers::default());
    window.runtime_mut().key(&press).unwrap();
    window.draw();
}

/// An arrow up or down, as the platform sends it.
fn arrow(window: &mut Harness, key: EditKey) {
    let step = Event::Edit {
        key,
        extend: false,
        by_word: false,
    };
    window.runtime_mut().dispatch(step).unwrap();
    window.draw();
}

fn focused(window: &Harness) -> &str {
    window.runtime().focused().unwrap_or_default()
}

/// The rows of the list that are there, by the number of their tab, from the
/// top to the bottom.
fn rows(window: &Harness) -> Vec<usize> {
    let row = |index: &usize| format!("tab-row-{index}");
    let mut rows: Vec<usize> = (0..60).filter(|i| has(window, &row(i))).collect();
    rows.sort_by(|a, b| {
        let y = |index| bounds(window, &row(index)).y;
        y(a).total_cmp(&y(b))
    });
    rows
}

fn expanded(window: &Harness) -> Option<bool> {
    let dom = window.runtime().dom();
    let fold = dom.by_id("tab-fold").expect("the line of the fold");
    dom.get(fold).unwrap().expanded_state()
}

fn report(h: &mut Rusterm, id: SessionId, state: State) {
    let report = ProgramStatus {
        state,
        app: Some("claude-code".to_owned()),
        kind: None,
        title: None,
        message: None,
        progress: None,
        subtasks: 0,
    };
    h.session_changed(id, None, Some(&report), None, false);
}

const GROUPS: [&str; 4] = ["pinned", "needs-you", "working", "just-used"];

#[test]
fn the_list_has_the_tabs_in_groups_and_the_quiet_ones_folded() {
    let (mut window, _) = open(fifty());
    press(&mut window, "tab-count");
    assert_eq!(
        GROUPS.map(|group| said(&window, &format!("tab-group-{group}"))),
        [
            "Pinned, 1 tab",
            "Needs you, 3 tabs",
            "Working, 1 tab",
            "Just used, 1 tab"
        ]
    );
    assert_eq!(rows(&window), [0, 1, 4, 5, 2, 3]);
    assert_eq!(said(&window, "tab-fold"), "Quiet, 44 tabs");
    assert_eq!(expanded(&window), Some(false));
    let tops: Vec<f32> = GROUPS
        .iter()
        .map(|group| bounds(&window, &format!("tab-group-{group}")).y)
        .collect();
    assert!(tops.is_sorted(), "{tops:?}");
    // All of it is in view at 700 px without scrolling.
    let list = bounds(&window, "tab-list-rows");
    let fold = bounds(&window, "tab-fold");
    assert!(tops[0] >= list.y && fold.y + fold.height <= list.y + list.height);
    assert!(list.y + list.height <= 700.);
    assert!(bounds(&window, "tab-row-3").y + 36. <= fold.y);
}

#[test]
fn an_empty_group_is_left_out() {
    let (mut window, _) = open(workspace(6));
    press(&mut window, "tab-count");
    let there = GROUPS.map(|group| has(&window, &format!("tab-group-{group}")));
    assert_eq!(there, [false, false, false, true]);
}

#[test]
fn without_a_fold_the_list_has_no_groups() {
    let mut shop = workspace(4);
    shop.sessions[1].new_result = true;
    let (mut window, _) = open(shop);
    press(&mut window, "tab-count");
    assert_eq!(rows(&window), [0, 1, 2, 3, 4]);
    assert!(!has(&window, "tab-fold") && !has(&window, "tab-row-1-new"));
    for group in GROUPS {
        assert!(!has(&window, &format!("tab-group-{group}")), "{group}");
    }
}

#[test]
fn the_keys_reach_the_fold_open_it_and_close_it() {
    let (mut window, (state, _)) = open(fifty());
    press(&mut window, "tab-count");
    assert_eq!(focused(&window), "tab-row-3", "the shown tab");
    arrow(&mut window, EditKey::Down);
    assert_eq!(focused(&window), "tab-fold");

    key(&mut window, Key::ArrowLeft);
    assert_eq!(expanded(&window), Some(false), "it is closed already");
    key(&mut window, Key::ArrowRight);
    assert_eq!(expanded(&window), Some(true));
    assert_eq!(rows(&window).len(), 50);
    assert_eq!(rows(&window)[5..8], [3, 6, 7]);
    assert_eq!(focused(&window), "tab-fold", "the keyboard stays");
    assert_eq!(said(&window, "tab-fold-said"), "Quiet tabs open");

    arrow(&mut window, EditKey::Down);
    assert_eq!(focused(&window), "tab-row-6");
    arrow(&mut window, EditKey::Up);
    key(&mut window, Key::ArrowLeft);
    assert_eq!(expanded(&window), Some(false));
    assert_eq!(rows(&window).len(), 6);
    assert_eq!(said(&window, "tab-fold-said"), "Quiet tabs closed");

    // Enter does either.
    for open in [true, false] {
        window.runtime_mut().dispatch(Event::Activate).unwrap();
        window.draw();
        assert_eq!(expanded(&window), Some(open));
        assert_eq!(focused(&window), "tab-fold");
    }
    arrow(&mut window, EditKey::Up);
    assert_eq!(focused(&window), "tab-row-3");
    window.runtime_mut().dispatch(Event::Cancel).unwrap();
    window.draw();
    assert!(!has(&window, "tab-list"));
    assert_eq!(shown(state), "refunds");
}

#[test]
fn the_line_of_the_fold_stays_where_it_is_when_it_opens() {
    let (mut window, _) = open(fifty());
    press(&mut window, "tab-count");
    let places = |window: &Harness| ["tab-fold", "tab-row-3"].map(|id| bounds(window, id));
    let before = places(&window);
    press(&mut window, "tab-fold");
    assert_eq!(places(&window), before);
    // The list is longer than its room, and all of its frame is in the window.
    let (list, switch) = (
        bounds(&window, "tab-list-rows"),
        bounds(&window, "fold-quiet-tabs"),
    );
    assert!(list.height > before[0].y - list.y + 3. * 36.);
    assert!(switch.y + switch.height <= 700.);
    press(&mut window, "fold-quiet-tabs");
    assert_eq!(bounds(&window, "tab-list-rows").x, list.x);
    assert_eq!(bounds(&window, "tab-list-rows").y, list.y);
}

#[test]
fn a_tab_of_the_fold_is_shown_by_its_row() {
    let (mut window, (state, _)) = open(fifty());
    press(&mut window, "tab-count");
    press(&mut window, "tab-fold");
    press(&mut window, "tab-row-7");
    assert!(!has(&window, "tab-list"));
    assert_eq!(shown(state), "quiet-1");
    assert!(has(&window, "session-7") && has(&window, "session-3"));
}

#[test]
fn the_fold_is_open_again_when_the_user_left_it_open() {
    let (mut window, _) = open(fifty());
    for open in [true, false] {
        press(&mut window, "tab-count");
        press(&mut window, "tab-fold");
        window.runtime_mut().dispatch(Event::Cancel).unwrap();
        window.draw();
        press(&mut window, "tab-count");
        assert_eq!(expanded(&window), Some(open));
        assert_eq!(said(&window, "tab-fold-said"), "", "nothing has changed");
        window.runtime_mut().dispatch(Event::Cancel).unwrap();
        window.draw();
    }
}

#[test]
fn the_number_in_the_strip_opens_the_fold_for_this_time_only() {
    let (mut window, _) = open(fifty());
    click(&mut window, "quiet-count");
    assert_eq!(expanded(&window), Some(true));
    assert_eq!(focused(&window), "tab-fold");
    window.runtime_mut().dispatch(Event::Cancel).unwrap();
    window.draw();
    press(&mut window, "tab-count");
    assert_eq!(expanded(&window), Some(false));
}

#[test]
fn no_row_moves_while_the_list_is_open() {
    for sort in [SortOrder::Manual, SortOrder::Status, SortOrder::Recent] {
        let mut shop = fifty();
        shop.tab_sort = sort;
        shop.apply_tab_sort();
        let (mut window, (state, set_state)) = open(shop);
        press(&mut window, "tab-count");
        // By the name, because the number of a row is its place in the strip.
        let places = |window: &Harness| -> Vec<(String, f32)> {
            let row = |index| format!("tab-row-{index}");
            // A new result may be said after the name.
            let name = |index| {
                said(window, &row(index))
                    .split(", ")
                    .next()
                    .map(str::to_owned)
            };
            let place = |index| (name(index).unwrap(), bounds(window, &row(index)).y);
            rows(window).into_iter().map(place).collect()
        };
        let before = places(&window);
        assert_eq!(before.len(), 6);
        change(&mut window, set_state, |h| {
            report(h, 1, State::Working);
            report(h, 2, State::Done);
            report(h, 7, State::Blocked);
        });
        assert_eq!(places(&window), before, "{sort:?}");
        assert_eq!(said(&window, "tab-group-needs-you"), "Needs you, 3 tabs");
        assert_eq!(said(&window, "tab-fold"), "Quiet, 44 tabs, 1 needs you");
        assert_eq!(state.with(|h| folded(h.current().unwrap()).len()), 43);
        window.runtime_mut().dispatch(Event::Cancel).unwrap();
        window.draw();
        press(&mut window, "tab-count");
        assert_eq!(said(&window, "tab-fold"), "Quiet, 43 tabs", "{sort:?}");
    }
}

#[test]
fn another_sorting_changes_the_order_inside_the_groups() {
    let (mut window, _) = open(fifty());
    press(&mut window, "tab-count");
    press(&mut window, "tab-sort-name");
    let names: Vec<_> = rows(&window)
        .iter()
        .map(|index| said(&window, &format!("tab-row-{index}")))
        .collect();
    assert_eq!(
        names,
        [
            "docs-site, claude",
            "api-gateway, claude",
            "jwt-keys, claude",
            "tax-rates, claude",
            "webhooks, claude",
            "refunds, claude"
        ]
    );
}

#[test]
fn a_tab_that_is_closed_or_opened_by_a_command_is_followed_by_the_open_list() {
    let (mut window, (_, set_state)) = open(fifty());
    press(&mut window, "tab-count");
    change(&mut window, set_state, |h| {
        h.workspaces[0].sessions.truncate(48);
        h.workspaces[0].sessions.push(tab("new", Status::Idle));
    });
    assert_eq!(said(&window, "tab-fold"), "Quiet, 42 tabs");
    assert_eq!(said(&window, "tab-group-just-used"), "Just used, 2 tabs");
    assert_eq!(rows(&window), [0, 1, 4, 5, 2, 3, 48]);
}

#[test]
fn a_tab_that_finished_since_it_was_shown_has_a_mark() {
    let (mut window, (state, set_state)) = open(fifty());
    // The user is in another tab while three of them work and finish.
    change(&mut window, set_state, |h| {
        for id in [3, 7, 8] {
            report(h, id, State::Working);
            report(h, id, State::Done);
        }
        // This one was stopped and has no result.
        report(h, 10, State::Working);
        report(h, 10, State::Idle);
    });
    let new = |h: &Rusterm| -> Vec<usize> {
        let tabs = h.workspaces[0].sessions.iter().enumerate();
        tabs.filter(|(_, tab)| tab.new_result)
            .map(|(index, _)| index)
            .collect()
    };
    assert_eq!(state.with(new), [7, 8], "the shown tab has none");

    // They go into the fold with the next change of the tab.
    command(&mut window, Key::ArrowRight, false);
    command(&mut window, Key::ArrowLeft, false);
    assert_eq!(said(&window, "quiet-count"), "44 quiet, 2 with new results");
    assert!(has(&window, "quiet-count-new"));
    press(&mut window, "tab-count");
    assert_eq!(
        said(&window, "tab-fold"),
        "Quiet, 44 tabs, 2 with new results"
    );
    press(&mut window, "tab-fold");
    assert!(has(&window, "tab-row-7-new") && !has(&window, "tab-row-9-new"));
    assert_eq!(said(&window, "tab-row-7"), "quiet-1, claude, new result");

    press(&mut window, "tab-row-7");
    assert_eq!(state.with(new), [8], "it was shown");
}

#[test]
fn a_mark_does_not_hide_that_a_folded_tab_needs_the_user() {
    let (mut window, (_, set_state)) = open(between());
    let (x, y) = middle(&window, "session-4");
    move_to(&mut window, x, y);
    change(&mut window, set_state, |h| {
        h.workspaces[0].sessions[2].status = Status::Waiting;
        h.workspaces[0].sessions[3].new_result = true;
    });
    assert_eq!(
        said(&window, "quiet-count"),
        "6 quiet, 1 needs you, 1 with new results"
    );
    // In the list it stands with the others that need the user.
    click(&mut window, "quiet-count");
    assert_eq!(said(&window, "tab-group-needs-you"), "Needs you, 2 tabs");
    assert_eq!(
        said(&window, "tab-fold"),
        "Quiet, 5 tabs, 1 with new results"
    );
}

fn checked(window: &Harness) -> Option<bool> {
    let dom = window.runtime().dom();
    let node = dom.by_id("fold-quiet-tabs").expect("the switch");
    dom.get(node).unwrap().is_checked()
}

#[test]
fn the_switch_in_the_list_lets_all_tabs_out_in_their_order_and_folds_them_again() {
    let (mut window, (state, _)) = open(fifty());
    let order = state.with(|h| h.workspaces[0].sessions.clone());
    let same = move |h: &Rusterm| {
        let ids = |tabs: &[Session]| tabs.iter().map(|t| t.tab_id.clone()).collect::<Vec<_>>();
        ids(&h.workspaces[0].sessions) == ids(&order)
    };
    press(&mut window, "tab-count");
    assert_eq!(said(&window, "fold-quiet-tabs"), "Fold quiet tabs");
    assert_eq!(checked(&window), Some(true));
    // It is below the rows, and all of it is in the window.
    let (list, switch) = (
        bounds(&window, "tab-list-rows"),
        bounds(&window, "fold-quiet-tabs"),
    );
    assert!(switch.y >= list.y + list.height && switch.y + switch.height <= 700.);

    press(&mut window, "fold-quiet-tabs");
    assert_eq!(checked(&window), Some(false));
    assert_eq!(rows(&window), (0..50).collect::<Vec<_>>());
    assert!(!has(&window, "tab-fold") && !has(&window, "quiet-count"));
    assert!((0..50).all(|index| has(&window, &format!("session-{index}"))));
    assert!(state.with(&same));

    // It is there with the next list too, else nobody could fold them again.
    window.runtime_mut().dispatch(Event::Cancel).unwrap();
    window.draw();
    command(&mut window, Key::ArrowRight, false);
    assert!(!has(&window, "quiet-count"), "nothing is folded");
    press(&mut window, "tab-count");
    press(&mut window, "fold-quiet-tabs");
    assert_eq!(checked(&window), Some(true));
    assert_eq!(said(&window, "tab-fold"), "Quiet, 44 tabs");
    assert_eq!(said(&window, "quiet-count"), "44 quiet");
    assert!(state.with(&same));
}

#[test]
fn the_switch_is_reached_by_the_arrows_and_keeps_the_keyboard() {
    let (mut window, _) = open(fifty());
    press(&mut window, "tab-count");
    arrow(&mut window, EditKey::Down);
    arrow(&mut window, EditKey::Down);
    assert_eq!(focused(&window), "fold-quiet-tabs");
    for on in [false, true] {
        window.runtime_mut().dispatch(Event::Activate).unwrap();
        window.draw();
        assert_eq!(checked(&window), Some(on));
        assert_eq!(focused(&window), "fold-quiet-tabs");
    }
}

#[test]
fn without_a_fold_the_list_has_no_switch() {
    let (mut window, _) = open(workspace(4));
    press(&mut window, "tab-count");
    assert!(!has(&window, "fold-quiet-tabs"));
}

// What is saved.

/// `rusterm` after a restart with the file that it wrote.
fn restarted(rusterm: &Rusterm) -> Rusterm {
    let file = serde_json::to_string(&rusterm.saved()).unwrap();
    let saved: Saved = serde_json::from_str(&file).unwrap();
    Rusterm::restored(&saved, |path| path.display().to_string())
}

fn times(rusterm: &Rusterm) -> Vec<Option<u64>> {
    let tabs = rusterm.workspaces.iter().flat_map(|w| &w.sessions);
    tabs.map(|tab| tab.last_used).collect()
}

#[test]
fn a_restart_keeps_the_times_the_fold_and_the_switch() {
    quiet::set_now(Some(NOW));
    let mut rusterm = Rusterm::new(vec![workspace(6), workspace(6), workspace(1)]);
    rusterm.note_use(NOW);
    rusterm.workspaces[0].quiet_open = true;
    rusterm.workspaces[1].keep_quiet_tabs = true;
    rusterm.workspaces[1].sessions[2].last_used = None;
    quiet::set_now(Some(NOW + 60));
    let mut again = restarted(&rusterm);
    assert_eq!(times(&again), times(&rusterm));
    let flags = |w: &Workspace| (w.quiet_open, w.keep_quiet_tabs);
    assert_eq!(
        again.workspaces.iter().map(flags).collect::<Vec<_>>(),
        [(true, false), (false, true), (false, false)]
    );
    // The first look at the window folds what was folded before.
    again.note_use(NOW + 60);
    let ids = |rusterm: &Rusterm| -> Vec<String> {
        let tabs = rusterm.workspaces[0].sessions.iter();
        let folded = tabs.filter(|tab| tab.folded);
        folded.map(|tab| tab.tab_id.clone()).collect()
    };
    assert_eq!(ids(&again).len(), 6);
    assert_eq!(ids(&again), ids(&rusterm));
    again.select_workspace(1);
    again.note_use(NOW + 60);
    assert_eq!(folded(&again.workspaces[1]), [""; 0]);
    quiet::set_now(None);
}

#[test]
fn a_file_of_an_older_version_loads_and_its_tabs_count_as_not_used() {
    quiet::set_now(Some(NOW));
    let mut rusterm = Rusterm::new(vec![workspace(6)]);
    rusterm.workspaces[0].quiet_open = true;
    rusterm.workspaces[0].keep_quiet_tabs = true;
    let mut file = serde_json::to_value(rusterm.saved()).unwrap();
    // An older app reads the file, does not know the fields and writes it
    // without them.
    let space = file["workspaces"][0].as_object_mut().unwrap();
    assert!(space.remove("quiet_open").is_some());
    assert!(space.remove("keep_quiet_tabs").is_some());
    for tab in space["tabs"].as_array_mut().unwrap() {
        assert!(tab.as_object_mut().unwrap().remove("last_used").is_some());
    }
    let saved: Saved = serde_json::from_value(file).unwrap();
    let mut again = Rusterm::restored(&saved, |path| path.display().to_string());
    assert_eq!(times(&again), [None; 7]);
    again.note_use(NOW);
    assert_eq!(folded(&again.workspaces[0]).len(), 6);
    quiet::set_now(None);
}

#[test]
fn what_is_not_set_is_not_in_the_file() {
    let mut rusterm = Rusterm::new(vec![workspace(1)]);
    for tab in &mut rusterm.workspaces[0].sessions {
        tab.last_used = None;
    }
    let file = serde_json::to_string(&rusterm.saved()).unwrap();
    for field in ["last_used", "quiet_open", "keep_quiet_tabs"] {
        assert!(!file.contains(field), "{field}");
    }
}

#[test]
fn a_field_of_a_newer_version_does_not_keep_the_file_from_loading() {
    let rusterm = Rusterm::new(vec![workspace(1)]);
    let mut file = serde_json::to_value(rusterm.saved()).unwrap();
    file["workspaces"][0]["of_tomorrow"] = true.into();
    file["workspaces"][0]["tabs"][0]["of_tomorrow"] = 7.into();
    assert!(serde_json::from_value::<Saved>(file).is_ok());
}

#[test]
fn a_tab_that_gets_its_running_shell_back_keeps_its_time() {
    quiet::set_now(Some(NOW));
    let (window, state, ui) = crate::profile_keys_tests::show_window(1280., |cx| {
        let (_, ui) = crate::profile_keys_tests::shells(cx);
        (Rusterm::new(vec![workspace(6)]), ui)
    });
    let sessions = ui.expect("sessions");
    let mut rusterm = state.0.with(restarted);
    rusterm.note_use(NOW);
    let tab = rusterm.workspaces[0].sessions[2].clone();
    assert!(tab.folded);
    let info = daemon::SessionInfo {
        binding: Default::default(),
        id: 70,
        tab_id: Some(tab.tab_id.clone()),
        workspace: "shop".to_owned(),
        folder: "/".into(),
        branch: None,
        fallback: None,
        pid: None,
        exit: None,
        status: None,
        user_input_seq: 0,
    };
    quiet::set_now(Some(NOW + 60));
    let mut by_id = [(70, &info)].into_iter().collect();
    rusterm.attach_listed(&sessions, None, &mut by_id);
    assert!(by_id.is_empty(), "the shell was attached");
    let attached = &rusterm.workspaces[0].sessions[2];
    assert_eq!(attached.tab_id, tab.tab_id);
    assert_eq!(attached.last_used, tab.last_used);
    assert!(attached.folded, "it does not jump into the strip");

    // A daemon that keeps no tab ids: the tab is found by its folder.
    rusterm.workspaces[0].sessions[3].path = Some("/".into());
    let info = daemon::SessionInfo {
        id: 71,
        tab_id: None,
        ..info
    };
    let by_id = [(71, &info)].into_iter().collect();
    rusterm.attach_unlisted(&sessions, by_id, None, true);
    assert_eq!(rusterm.workspaces[0].sessions.len(), 7);
    let attached = &rusterm.workspaces[0].sessions[3];
    assert_eq!(attached.last_used, Some(LONG_AGO));
    assert!(attached.folded);
    drop(window);
    quiet::set_now(None);
}

#[test]
fn a_workspace_that_is_copied_to_another_profile_keeps_the_switch() {
    let mut rusterm = Rusterm::new(vec![workspace(1)]);
    rusterm.workspaces[0].folder = Some("/shop".into());
    rusterm.workspaces[0].keep_quiet_tabs = true;
    let work = rusterm.add_profile("Work").unwrap();
    rusterm.select_profile(work);
    rusterm.workspaces.clear();
    assert_eq!(rusterm.copy_workspaces(0, &[0]), 1);
    assert!(rusterm.workspaces[0].keep_quiet_tabs);
}
