//! Where a menu is drawn: near each edge of the window, with more entries than
//! fit, and after scrolling (issue 133). Surface places the menus.

#[path = "support/home.rs"]
mod home;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use rusterm::{Program, Rusterm, Session, Status, Workspace};
use surface::Rect;
use surface_app::{Event, Modifiers, PointerButton, PointerInput, PointerPhase, View};
use surface_material::{MenuAtOptions, Theme};
use weave_desktop::testing::Harness;
use weave_desktop::{action, Action, WeaveApp};
use weave_surface::desktop::{context_menu, menu_item};

fn bounds(h: &Harness, id: &str) -> Rect {
    let node = h
        .runtime()
        .dom()
        .by_id(id)
        .unwrap_or_else(|| panic!("no node {id} is shown"));
    h.runtime().computed().expect("a layout").nodes[node.index()].bounds
}

fn assert_inside(menu: Rect, (width, height): (f32, f32), what: &str) {
    assert!(
        menu.x >= 0.
            && menu.y >= 0.
            && menu.width > 0.
            && menu.height > 0.
            && menu.x + menu.width <= width
            && menu.y + menu.height <= height,
        "{what}: {menu:?} is not inside {width} by {height}"
    );
}

/// Right-clicks the node at a point given as fractions of its box.
fn right_click(h: &mut Harness, id: &str, fx: f32, fy: f32) -> (f32, f32) {
    let b = bounds(h, id);
    let position = (b.x + b.width * fx, b.y + b.height * fy);
    for phase in [PointerPhase::Down, PointerPhase::Up] {
        h.runtime_mut()
            .dispatch_pointer_input(PointerInput {
                phase,
                button: Some(PointerButton::Secondary),
                position,
                bounds: Rect::default(),
                modifiers: Modifiers::default(),
                click_count: 1,
            })
            .unwrap();
    }
    h.draw();
    position
}

fn sample(workspaces: usize, tabs: usize) -> Rusterm {
    Rusterm::new(
        (0..workspaces)
            .map(|w| {
                let tabs = (0..tabs)
                    .map(|t| {
                        Session::new(&format!("/tmp/p{t}"), None, Program::Claude, Status::Idle)
                    })
                    .collect();
                Workspace::new(&format!("workspace-{w}"), tabs)
            })
            .collect(),
    )
}

fn window(size: (f32, f32), rusterm: Rusterm) -> Harness {
    let mut h = Harness::open(size.0, size.1, move |wake| {
        rusterm::app(move || wake.wake(), rusterm)
    });
    // Reports the size to the app, as the host does.
    h.resize(size.0, size.1);
    h
}

#[test]
fn a_tab_menu_near_the_top_and_right_edges_stays_in_the_window() {
    let size = (900., 600.);
    let mut h = window(size, sample(1, 12));
    right_click(&mut h, "session-0", 0.5, 0.05);
    assert_inside(bounds(&h, "tab-context-menu"), size, "top");

    // The last tab that the strip shows, at its right end.
    let mut h = window(size, sample(1, 12));
    let strip = bounds(&h, "tabs");
    let last = (0..12)
        .rev()
        .find(|i| {
            let id = format!("session-{i}");
            h.runtime().dom().by_id(&id).is_some() && {
                let tab = bounds(&h, &id);
                tab.x + tab.width <= strip.x + strip.width
            }
        })
        .expect("a tab in view");
    right_click(&mut h, &format!("session-{last}"), 0.99, 0.5);
    assert_inside(bounds(&h, "tab-context-menu"), size, "right");
}

#[test]
fn a_workspace_menu_near_the_left_and_bottom_edges_stays_in_the_window() {
    let size = (900., 520.);
    let mut h = window(size, sample(8, 1));
    right_click(&mut h, "workspace-0", 0.01, 0.5);
    assert_inside(bounds(&h, "workspace-menu"), size, "left");

    let mut h = window(size, sample(8, 1));
    // The list ends above the settings button; rows below it are clipped.
    let end = bounds(&h, "app-settings-button").y;
    let lowest = (0..8)
        .rev()
        .find(|i| {
            let row = bounds(&h, &format!("workspace-{i}"));
            row.height > 0. && row.y + row.height <= end
        })
        .expect("a row in view");
    let at = right_click(&mut h, &format!("workspace-{lowest}"), 0.5, 0.9);
    let menu = bounds(&h, "workspace-menu");
    assert_inside(menu, size, "bottom");
    assert!(menu.y < at.1, "the menu opens upwards: {menu:?} at {at:?}");
}

#[test]
fn a_profile_menu_with_many_profiles_stays_in_the_window_and_scrolls_to_its_end() {
    let size = (900., 500.);
    let mut rusterm = sample(1, 1);
    for i in 0..30 {
        rusterm.add_profile(&format!("Profile {i}")).unwrap();
    }
    rusterm.select_profile(0);
    let mut h = window(size, rusterm);
    h.runtime_mut().activate("profile-menu-button").unwrap();
    h.draw();
    let menu = bounds(&h, "profile-menu");
    assert_inside(menu, size, "profile menu");
    scroll_to_end(&mut h, menu);
    let last = bounds(&h, "profile-manage");
    assert!(
        last.y >= menu.y && last.y + last.height <= menu.y + menu.height,
        "the last entry is in view after scrolling: {last:?} in {menu:?}"
    );
    assert_eq!(bounds(&h, "profile-menu"), menu, "scrolling keeps the menu");
}

fn scroll_to_end(h: &mut Harness, menu: Rect) {
    h.runtime_mut()
        .dispatch(Event::Scroll {
            x: menu.x + menu.width / 2.,
            y: menu.y + menu.height / 2.,
            delta_x: 0.,
            delta_y: 100_000.,
        })
        .unwrap();
    h.draw();
}

const MANY: usize = 40;

/// A window with one menu of [`MANY`] entries at `position`. The last entry
/// counts its presses.
fn long_menu(size: (f32, f32), position: (f32, f32), pressed: Arc<AtomicUsize>) -> Harness {
    Harness::open(size.0, size.1, move |wake| {
        WeaveApp::new(
            move || wake.wake(),
            move |_| {
                move || -> View<Action> {
                    let ids: Vec<String> = (0..MANY).map(|i| format!("entry-{i}")).collect();
                    let entries = ids.iter().enumerate().map(|(i, id)| {
                        let pressed = Arc::clone(&pressed);
                        menu_item(
                            id,
                            id,
                            action(move || {
                                if i == MANY - 1 {
                                    pressed.fetch_add(1, Ordering::SeqCst);
                                }
                            }),
                        )
                    });
                    context_menu(
                        &Theme::dark(),
                        MenuAtOptions::new("long-menu", "Many entries", position)
                            .with_viewport(size.0, size.1),
                        entries,
                        action(|| {}),
                    )
                }
            },
        )
    })
}

#[test]
fn a_long_menu_near_each_edge_stays_in_the_window_and_scrolls_to_its_end() {
    let size = (640., 400.);
    for (what, position) in [
        ("left", (0., 200.)),
        ("top", (320., 0.)),
        ("right", (640., 200.)),
        ("bottom", (320., 400.)),
        ("top left", (0., 0.)),
        ("bottom right", (640., 400.)),
    ] {
        let pressed = Arc::new(AtomicUsize::new(0));
        let mut h = long_menu(size, position, Arc::clone(&pressed));
        let menu = bounds(&h, "long-menu");
        assert_inside(menu, size, what);
        scroll_to_end(&mut h, menu);
        let id = format!("entry-{}", MANY - 1);
        let last = bounds(&h, &id);
        assert!(
            last.y >= menu.y && last.y + last.height <= menu.y + menu.height,
            "{what}: {last:?} is not in view in {menu:?}"
        );
        h.runtime_mut().activate(&id).unwrap();
        assert_eq!(pressed.load(Ordering::SeqCst), 1, "{what}");
    }
}

/// The design has a space at both sides of the list of all tabs. The menu of
/// Surface has none since v0.23.0, so the list has its own (#388).
#[test]
fn the_tab_list_keeps_its_space_at_the_sides() {
    let mut h = window((900., 600.), sample(1, 3));
    right_click(&mut h, "session-2", 0.5, 0.5);
    h.runtime_mut().activate("tab-menu-close").unwrap();
    h.draw();
    h.runtime_mut().activate("tab-count").unwrap();
    h.draw();
    let menu = bounds(&h, "tab-list");
    for id in ["tab-sort-bar", "tab-row-0", "reopen-closed-tab"] {
        let at = bounds(&h, id);
        let left = at.x - menu.x;
        let right = menu.x + menu.width - (at.x + at.width);
        assert_eq!((left, right), (4., 4.), "{id}: {at:?} in {menu:?}");
    }
}

/// The background of the node `id`.
fn background(h: &Harness, id: &str) -> surface::Color {
    let dom = h.runtime().dom();
    let node = dom.by_id(id).unwrap_or_else(|| panic!("no node {id}"));
    dom.get(node).unwrap().style().background
}

/// The list of all tabs and the menu of the profiles have the color of the
/// menus that open at a row, as the design shows them (#388).
#[test]
fn every_menu_has_the_same_color() {
    let mut h = window((900., 600.), sample(1, 3));
    right_click(&mut h, "session-0", 0.5, 0.5);
    let color = background(&h, "tab-context-menu");
    for (control, menu) in [
        ("tab-count", "tab-list"),
        ("profile-menu-button", "profile-menu"),
    ] {
        let mut h = window((900., 600.), sample(1, 3));
        h.runtime_mut().activate(control).unwrap();
        h.draw();
        assert_eq!(background(&h, menu), color, "{menu}");
    }
}
