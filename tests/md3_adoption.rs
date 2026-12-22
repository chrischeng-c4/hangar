//! Integration tests verifying Rusterm's Phase 3E Material Design 3 adoption
//! (`weave_surface::desktop` at `Density::Compact`, `TargetMode::Auto`,
//! `MotionScheme::Expressive`):
//! 1. Compact `SegmentedControl` (32px face height, roving keyboard arrows, checked state)
//! 2. `context_menu` viewport edge flip near right & bottom window edges + typeahead + Escape
//! 4. Real-font (`surface_wgpu::TextSystem` + `rusterm::fonts()`) single-line layout guarantees
//!    across App/Workspace/Tab Settings and `#tab-sort-bar`
//! 5. Live multi-character 500ms typeahead (`"move r"` -> `tab-menu-move-right`)
//! 6. Live terminal Escape focus restoration + Rusterm dark-amber Warning banner palette

mod support;

use rusterm::auto_nudge::AutoNudgeNotice;
use rusterm::{Launch, Program, Rusterm, Session, Status, Workspace};
use surface::{Color, Rect, Role};
use surface_app::{EditKey, Event, Key, KeyPress, Modifiers, Runtime};
use surface_wgpu::TextSystem;
use weave_desktop::testing::Harness;
use weave_desktop::WeaveApp;

fn bounds_of(h: &Harness, id: &str) -> Rect {
    let dom = h.runtime().dom();
    let node = dom
        .by_id(id)
        .unwrap_or_else(|| panic!("missing DOM node `{id}`"));
    h.runtime().computed().expect("computed layout").nodes[node.index()].bounds
}

fn role_of(h: &Harness, id: &str) -> Role {
    let dom = h.runtime().dom();
    let node = dom
        .by_id(id)
        .unwrap_or_else(|| panic!("missing DOM node `{id}`"));
    dom.get(node).unwrap().role()
}

fn is_checked(h: &Harness, id: &str) -> bool {
    let dom = h.runtime().dom();
    let node = dom
        .by_id(id)
        .unwrap_or_else(|| panic!("missing DOM node `{id}`"));
    dom.get(node).unwrap().is_checked() == Some(true)
}

fn edit_key(h: &mut Harness, key: EditKey) {
    h.runtime_mut()
        .dispatch(Event::Edit {
            key,
            extend: false,
            by_word: false,
        })
        .unwrap();
    h.draw();
}

fn tab_focus_until(h: &mut Harness, target: &str) {
    for _ in 0..16 {
        if h.runtime().focused() == Some(target) {
            return;
        }
        h.runtime_mut()
            .dispatch(Event::FocusNext { reverse: false })
            .unwrap();
        h.draw();
    }
    panic!(
        "never reached focus target `{target}`; focused is {:?}",
        h.runtime().focused()
    );
}

#[test]
fn settings_segmented_controls_use_compact_md3_with_roving_keyboard_and_checked_state() {
    let session = Session::new("~/dev/rusterm", Some("main"), Program::Claude, Status::Idle);
    let rusterm = Rusterm::new(vec![Workspace::new("devops", vec![session])]);
    let mut h = Harness::open(1024., 680., move |wake| {
        rusterm::app(move || wake.wake(), rusterm)
    });
    h.draw();
    h.draw();

    // 1. App Settings: 2-state Compact SegmentedControl (Off | On)
    h.runtime_mut().activate("app-settings-button").unwrap();
    h.draw();
    h.draw();
    assert!(h.runtime().dom().by_id("app-settings-dialog").is_some());
    assert_eq!(role_of(&h, "app-auto-nudge-segments"), Role::RadioGroup);
    assert_eq!(role_of(&h, "app-auto-nudge-off"), Role::Radio);
    assert_eq!(role_of(&h, "app-auto-nudge-on"), Role::Radio);

    let on_face = bounds_of(&h, "app-auto-nudge-on-face");
    assert!(
        (on_face.height - 32.0).abs() <= 0.5,
        "expected 32px MD3 Compact face height on app-auto-nudge-on, got {}",
        on_face.height
    );

    // Default is On (true); activating Off toggles checked state cleanly.
    let initial_on = is_checked(&h, "app-auto-nudge-on");
    let target = if initial_on {
        "app-auto-nudge-off"
    } else {
        "app-auto-nudge-on"
    };
    h.runtime_mut().activate(target).unwrap();
    h.draw();
    assert!(is_checked(&h, target));
    assert!(!is_checked(
        &h,
        if initial_on {
            "app-auto-nudge-on"
        } else {
            "app-auto-nudge-off"
        }
    ));

    // Tab into the roving segmented group (enters at first segment `app-auto-nudge-off`),
    // then move with ArrowRight / ArrowLeft.
    tab_focus_until(&mut h, "app-auto-nudge-off");
    edit_key(&mut h, EditKey::Right);
    assert_eq!(h.runtime().focused(), Some("app-auto-nudge-on"));
    edit_key(&mut h, EditKey::Left);
    assert_eq!(h.runtime().focused(), Some("app-auto-nudge-off"));

    h.runtime_mut().activate("app-settings-close").unwrap();
    h.draw();
    assert!(h.runtime().dom().by_id("app-settings-dialog").is_none());

    // 2. Tab Settings: 3-state Compact SegmentedControl (Inherit | On | Off)
    h.resize(1280., 680.);
    h.runtime_mut().activate("inspector-toggle-btn").unwrap();
    h.draw();
    h.runtime_mut().activate("info-auto-nudge").unwrap();
    h.draw();
    h.draw();
    assert!(h.runtime().dom().by_id("tab-settings-dialog").is_some());
    assert_eq!(role_of(&h, "tab-auto-nudge-segments"), Role::RadioGroup);
    assert!(is_checked(&h, "tab-auto-nudge-inherit"));
    let tab_face = bounds_of(&h, "tab-auto-nudge-inherit-face");
    assert!(
        (tab_face.height - 32.0).abs() <= 0.5,
        "expected 32px MD3 Compact face height on tab-auto-nudge-inherit, got {}",
        tab_face.height
    );

    // Tab into the roving group (enters at `tab-auto-nudge-inherit`), step Inherit -> On -> Off,
    // and activate Off via Event::Activate.
    tab_focus_until(&mut h, "tab-auto-nudge-inherit");
    edit_key(&mut h, EditKey::Right);
    assert_eq!(h.runtime().focused(), Some("tab-auto-nudge-on"));
    edit_key(&mut h, EditKey::Right);
    assert_eq!(h.runtime().focused(), Some("tab-auto-nudge-off"));
    h.runtime_mut().dispatch(Event::Activate).unwrap();
    h.draw();
    assert!(is_checked(&h, "tab-auto-nudge-off"));
    assert!(!is_checked(&h, "tab-auto-nudge-inherit"));
}

#[test]
fn context_menus_flip_within_viewport_near_right_and_bottom_edges_and_support_typeahead() {
    let tab = |name: &str| {
        Session::new(
            &format!("~/dev/{name}"),
            None,
            Program::Claude,
            Status::Idle,
        )
    };
    // 8 workspaces so the bottom rows sit near the bottom edge of a 720x420 window,
    // and 4 tabs in workspace 0 so the rightmost tab sits near the right edge.
    let mut workspaces = vec![Workspace::new(
        "ws-0",
        vec![tab("alpha"), tab("beta"), tab("gamma"), tab("delta")],
    )];
    for i in 1..8 {
        workspaces.push(Workspace::new(
            &format!("ws-{i}"),
            vec![tab(&format!("t-{i}"))],
        ));
    }
    let rusterm = Rusterm::new(workspaces);
    let (win_w, win_h) = (720., 420.);
    let mut h = Harness::open(win_w, win_h, move |wake| {
        rusterm::app(move || wake.wake(), rusterm)
    });
    h.draw();
    h.draw();

    // 1. Right-click near the right visible edge of the tab strip ->
    //    `#tab-context-menu` must flip/stay inside the 8dp right viewport inset.
    let strip = bounds_of(&h, "tabs");
    let (_, tab_bounds) = (0..4)
        .filter_map(|i| {
            let id = format!("session-{i}");
            let b = bounds_of(&h, &id);
            let vis_x = b.x.max(strip.x);
            let vis_r = (b.x + b.width).min(strip.x + strip.width);
            (vis_r - vis_x > 16.).then_some((id, Rect::new(vis_x, b.y, vis_r - vis_x, b.height)))
        })
        .last()
        .expect("a visible tab near the right edge of #tabs");
    let right_click_x = tab_bounds.x + tab_bounds.width - 4.;
    let right_click_y = tab_bounds.y + tab_bounds.height * 0.5;
    h.runtime_mut()
        .dispatch(Event::SecondaryDown {
            x: right_click_x,
            y: right_click_y,
        })
        .unwrap();
    h.draw();
    h.draw();
    assert!(h.runtime().dom().by_id("tab-context-menu").is_some());
    let tab_menu = bounds_of(&h, "tab-context-menu");
    assert!(
        tab_menu.x >= 8. - 0.5 && tab_menu.x + tab_menu.width <= win_w - 8. + 0.5,
        "tab context menu must stay inside horizontal safe inset: {tab_menu:?}"
    );
    assert!(
        tab_menu.y >= 8. - 0.5 && tab_menu.y + tab_menu.height <= win_h - 8. + 0.5,
        "tab context menu must stay inside vertical safe inset: {tab_menu:?}"
    );

    // Typeahead: typing 'c' moves focus to "Close tab" (`#tab-menu-close`).
    h.runtime_mut()
        .key(&KeyPress::new(
            Key::Character("c".into()),
            Modifiers::default(),
        ))
        .unwrap();
    h.draw();
    assert_eq!(h.runtime().focused(), Some("tab-menu-close"));

    // Escape dismisses cleanly.
    h.runtime_mut().dispatch(Event::Cancel).unwrap();
    h.draw();
    assert!(h.runtime().dom().by_id("tab-context-menu").is_none());

    // 2. Right-click a workspace row near the bottom edge of the window ->
    //    `#workspace-menu` must flip ABOVE the pointer within the 8dp safe inset!
    let viewport = bounds_of(&h, "workspace-list");
    let bottom_ws = (0..8)
        .filter_map(|i| {
            let id = format!("workspace-{i}");
            let b = bounds_of(&h, &id);
            (b.y + b.height * 0.5 < viewport.y + viewport.height
                && b.y + b.height * 0.5 >= viewport.y)
                .then_some((id, b))
        })
        .last()
        .expect("a visible workspace near bottom edge");
    let click_x = bottom_ws.1.x + bottom_ws.1.width * 0.5;
    let click_y = bottom_ws.1.y + bottom_ws.1.height * 0.5;
    assert!(
        click_y > viewport.y + viewport.height * 0.65,
        "expected chosen workspace row near bottom edge, got y={click_y} in {win_h}"
    );
    h.runtime_mut()
        .dispatch(Event::SecondaryDown {
            x: click_x,
            y: click_y,
        })
        .unwrap();
    h.draw();
    h.draw();
    assert!(h.runtime().dom().by_id("workspace-menu").is_some());
    let ws_menu = bounds_of(&h, "workspace-menu");
    assert!(
        ws_menu.y >= 8. - 0.5 && ws_menu.y + ws_menu.height <= win_h - 8. + 0.5,
        "workspace context menu must fit within viewport: {ws_menu:?}"
    );
    assert!(
        ws_menu.y + ws_menu.height <= click_y + 1.,
        "expected bottom-edge workspace menu to flip above click y={click_y}, got {ws_menu:?}"
    );

    // Escape closes workspace menu.
    h.runtime_mut().dispatch(Event::Cancel).unwrap();
    h.draw();
    assert!(h.runtime().dom().by_id("workspace-menu").is_none());

    // 3. `#tab-list` uses MD3 `SegmentedControl` for `#tab-sort-bar` and viewport-safe placement.
    h.runtime_mut().activate("tab-count").unwrap();
    h.draw();
    h.draw();
    assert_eq!(role_of(&h, "tab-sort-bar"), Role::RadioGroup);
    assert_eq!(role_of(&h, "tab-sort-name"), Role::Radio);
    let tab_list_bounds = bounds_of(&h, "tab-list");
    assert!(
        tab_list_bounds.x >= 0. && tab_list_bounds.x + tab_list_bounds.width <= win_w + 0.5,
        "tab-list must stay within window horizontally: {tab_list_bounds:?}"
    );
    assert!(
        tab_list_bounds.y >= 0. && tab_list_bounds.y + tab_list_bounds.height <= win_h + 0.5,
        "tab-list must stay within window vertically: {tab_list_bounds:?}"
    );
}

#[test]
fn md3_banners_render_auto_nudge_and_dismiss_cleanly() {
    let mut session = Session::new("~/dev/rusterm", Some("main"), Program::Claude, Status::Done);
    session.auto_nudge_notice = Some(AutoNudgeNotice {
        reason: "explicit_choice_prompt".into(),
        debounce_ms: 1500,
    });

    let rusterm = Rusterm::new(vec![Workspace::new("devops", vec![session])]);
    let mut h = Harness::open(1024., 680., move |wake| {
        rusterm::app(move || wake.wake(), rusterm)
    });
    h.draw();
    h.draw();

    // Auto-nudge MD3 Compact BannerView renders inside `#auto-nudge-strip` with `#auto-nudge-dismiss`.
    assert!(h.runtime().dom().by_id("auto-nudge-strip").is_some());
    assert!(h.runtime().dom().by_id("auto-nudge").is_some());
    assert!(h.runtime().dom().by_id("auto-nudge-icon").is_some());
    assert_eq!(role_of(&h, "auto-nudge-message"), Role::Status);
    assert_eq!(role_of(&h, "auto-nudge-dismiss"), Role::Button);

    let banner_bounds = bounds_of(&h, "auto-nudge");
    assert!(
        banner_bounds.height >= 36. && banner_bounds.height <= 64.,
        "expected Compact MD3 banner height, got {:?}",
        banner_bounds
    );

    // Dismissing `#auto-nudge-dismiss` removes the banner cleanly.
    h.runtime_mut().activate("auto-nudge-dismiss").unwrap();
    h.draw();
    assert!(h.runtime().dom().by_id("auto-nudge-strip").is_none());
    assert!(h.runtime().dom().by_id("auto-nudge").is_none());
}

fn real_text_system() -> TextSystem {
    let mut ts = TextSystem::default();
    for font in rusterm::fonts() {
        ts.add_font(font);
    }
    ts
}

fn render_with_fonts(
    runtime: &mut Runtime<WeaveApp>,
    width: f32,
    height: f32,
    ts: &mut TextSystem,
) {
    for _ in 0..4 {
        runtime
            .render_extended(width, height, ts)
            .expect("real-font render");
    }
}

fn runtime_bounds(runtime: &Runtime<WeaveApp>, id: &str) -> Rect {
    let node = runtime
        .dom()
        .by_id(id)
        .unwrap_or_else(|| panic!("missing DOM node `{id}`"));
    runtime.computed().expect("computed layout").nodes[node.index()].bounds
}

fn assert_single_line_segments(
    runtime: &Runtime<WeaveApp>,
    ts: &mut TextSystem,
    segment_ids: &[&str],
    expected_icon_on: Option<&str>,
    max_face_h: f32,
    max_label_h: f32,
    context: &str,
) {
    use surface::TextMeasurer as _;
    for id in segment_ids {
        let face_id = format!("{id}-face");
        let label_id = format!("{id}-label");
        let face = runtime_bounds(runtime, &face_id);
        let label = runtime_bounds(runtime, &label_id);
        assert!(
            face.height <= max_face_h,
            "{context}: `{face_id}` height {:.1} exceeded single-line limit {max_face_h:.1} (face={face:?}, label={label:?})",
            face.height
        );
        assert!(
            label.height <= max_label_h,
            "{context}: `{label_id}` wrapped to height {:.1} > {max_label_h:.1} (face={face:?}, label={label:?})",
            label.height
        );
        assert!(
            label.x >= face.x - 0.5 && label.x + label.width <= face.x + face.width + 0.5,
            "{context}: `{label_id}` ({label:?}) overflows `{face_id}` ({face:?})"
        );
        let label_node_id = runtime.dom().by_id(&label_id).unwrap();
        let label_node = runtime.dom().get(label_node_id).unwrap();
        if let Some(text) = label_node.text_value() {
            let (natural_w, _) = ts.measure_text(text, &label_node.style().text_style(), None);
            assert!(
                label.width + 0.5 >= natural_w,
                "{context}: `{label_id}` width {:.1} < natural width {:.1} for {text:?}",
                label.width,
                natural_w
            );
        }
        let icon_id = format!("{id}-icon");
        if expected_icon_on == Some(*id) {
            assert!(
                runtime.dom().by_id(&icon_id).is_some(),
                "{context}: expected active checkmark node `{icon_id}`"
            );
            let icon = runtime_bounds(runtime, &icon_id);
            assert!(
                icon.x >= face.x - 0.5 && icon.x + icon.width <= label.x + 0.5,
                "{context}: `{icon_id}` ({icon:?}) overlaps `{label_id}` ({label:?}) or overflows `{face_id}` ({face:?})"
            );
        } else {
            assert!(
                runtime.dom().by_id(&icon_id).is_none(),
                "{context}: unexpected checkmark node `{icon_id}`"
            );
        }
    }
}

#[test]
fn real_font_segmented_controls_stay_single_line_across_all_dialogs_and_sort_bar() {
    let session = Session::new("~/dev/rusterm", Some("main"), Program::Claude, Status::Idle);
    let rusterm = Rusterm::new(vec![Workspace::new("devops", vec![session])]);
    let mut ts = real_text_system();
    let mut runtime = Runtime::new(rusterm::app(|| {}, rusterm)).expect("runtime builds");
    render_with_fonts(&mut runtime, 1024., 680., &mut ts);

    // 1. App Settings dialog (Off | On) — both states single-line <= 34px face, <= 22px label.
    runtime.activate("app-settings-button").unwrap();
    render_with_fonts(&mut runtime, 1024., 680., &mut ts);
    for state_id in ["app-auto-nudge-off", "app-auto-nudge-on"] {
        runtime.activate(state_id).unwrap();
        render_with_fonts(&mut runtime, 1024., 680., &mut ts);
        assert_single_line_segments(
            &runtime,
            &mut ts,
            &["app-auto-nudge-off", "app-auto-nudge-on"],
            Some(state_id),
            34.0,
            22.0,
            &format!("app_settings ({state_id} selected)"),
        );
    }
    runtime.activate("app-settings-close").unwrap();
    render_with_fonts(&mut runtime, 1024., 680., &mut ts);

    // 2. Workspace Settings dialog (Inherit | On | Off) — all 3 states single-line.
    let ws0 = runtime_bounds(&runtime, "workspace-0");
    runtime
        .dispatch(Event::SecondaryDown {
            x: ws0.x + ws0.width * 0.5,
            y: ws0.y + ws0.height * 0.5,
        })
        .unwrap();
    render_with_fonts(&mut runtime, 1024., 680., &mut ts);
    runtime.activate("workspace-menu-settings").unwrap();
    render_with_fonts(&mut runtime, 1024., 680., &mut ts);
    for state_id in [
        "ws-auto-nudge-inherit",
        "ws-auto-nudge-on",
        "ws-auto-nudge-off",
    ] {
        runtime.activate(state_id).unwrap();
        render_with_fonts(&mut runtime, 1024., 680., &mut ts);
        assert_single_line_segments(
            &runtime,
            &mut ts,
            &[
                "ws-auto-nudge-inherit",
                "ws-auto-nudge-on",
                "ws-auto-nudge-off",
            ],
            Some(state_id),
            34.0,
            22.0,
            &format!("workspace_settings ({state_id} selected)"),
        );
    }
    runtime.dispatch(Event::Cancel).unwrap();
    render_with_fonts(&mut runtime, 1024., 680., &mut ts);

    // 3. Tab Settings dialog (Inherit | On | Off) at both desktop 1024px and narrow 400px
    //    (hits 360dp minimum dialog width).
    runtime.set_viewport(1280., 800.).unwrap();
    runtime.activate("inspector-toggle-btn").unwrap();
    runtime.activate("info-auto-nudge").unwrap();
    for (win_w, label) in [(1024., "desktop-1024"), (400., "narrow-400")] {
        render_with_fonts(&mut runtime, win_w, 680., &mut ts);
        for state_id in [
            "tab-auto-nudge-inherit",
            "tab-auto-nudge-on",
            "tab-auto-nudge-off",
        ] {
            runtime.activate(state_id).unwrap();
            render_with_fonts(&mut runtime, win_w, 680., &mut ts);
            assert_single_line_segments(
                &runtime,
                &mut ts,
                &[
                    "tab-auto-nudge-inherit",
                    "tab-auto-nudge-on",
                    "tab-auto-nudge-off",
                ],
                Some(state_id),
                34.0,
                22.0,
                &format!("tab_settings {label} ({state_id} selected)"),
            );
        }
    }
    runtime.activate("tab-settings-close").unwrap();
    render_with_fonts(&mut runtime, 1024., 680., &mut ts);

    // 4. `#tab-sort-bar` (Dense 4-segment Manual|Status|Name|Recent, show_selected_icon=false):
    //    every face <= 30.0 (28px Dense) and every label single-line regardless of active sort!
    runtime.activate("tab-count").unwrap();
    render_with_fonts(&mut runtime, 1024., 680., &mut ts);
    let sort_ids = [
        "tab-sort-manual",
        "tab-sort-status",
        "tab-sort-name",
        "tab-sort-recent",
    ];
    for active_id in sort_ids {
        runtime.activate(active_id).unwrap();
        render_with_fonts(&mut runtime, 1024., 680., &mut ts);
        assert_single_line_segments(
            &runtime,
            &mut ts,
            &sort_ids,
            None,
            30.0,
            20.0,
            &format!("tab-sort-bar ({active_id} selected)"),
        );
        assert!(
            runtime.dom().by_id(&format!("{active_id}-icon")).is_none(),
            "H2: #tab-sort-bar must hide active check icon so all 4 Dense labels stay single-line"
        );
    }
    let sort_bar = runtime_bounds(&runtime, "tab-sort-bar");
    assert!(
        sort_bar.height <= 40.0,
        "L5: #tab-sort-bar total height {:.1} should match ~38px Dense + focus outset",
        sort_bar.height
    );
}

#[test]
fn tab_context_menu_live_multichar_typeahead_moves_to_move_right() {
    let tab = |name: &str| {
        Session::new(
            &format!("~/dev/{name}"),
            None,
            Program::Claude,
            Status::Idle,
        )
    };
    let rusterm = Rusterm::new(vec![Workspace::new(
        "ws-0",
        vec![tab("alpha"), tab("beta"), tab("gamma")],
    )]);
    let mut h = Harness::open(900., 560., move |wake| {
        rusterm::app(move || wake.wake(), rusterm)
    });
    h.draw();
    h.draw();

    // Right-click the middle tab (`session-1`) so both `Move left` and `Move right` are enabled.
    let mid_tab = bounds_of(&h, "session-1");
    h.runtime_mut()
        .dispatch(Event::SecondaryDown {
            x: mid_tab.x + mid_tab.width * 0.5,
            y: mid_tab.y + mid_tab.height * 0.5,
        })
        .unwrap();
    h.draw();
    h.draw();
    assert!(h.runtime().dom().by_id("tab-context-menu").is_some());

    // Type "m", "o", "v", "e", " ", "r" within 500ms -> lands on `tab-menu-move-right`!
    let sequence = [
        (100.0, Key::Character("m".into())),
        (160.0, Key::Character("o".into())),
        (220.0, Key::Character("v".into())),
        (280.0, Key::Character("e".into())),
        (340.0, Key::Space),
        (400.0, Key::Character("r".into())),
    ];
    for (time_ms, key) in sequence {
        h.runtime_mut().set_time(time_ms);
        h.runtime_mut()
            .key(&KeyPress::new(key, Modifiers::default()))
            .unwrap();
        h.draw();
    }
    assert_eq!(
        h.runtime().focused(),
        Some("tab-menu-move-right"),
        "H4: typing 'move r' in #tab-context-menu must focus tab-menu-move-right"
    );

    // Wait > 500ms -> buffer resets so 'c' jumps to `tab-menu-close`.
    h.runtime_mut().set_time(1200.0);
    h.runtime_mut()
        .key(&KeyPress::new(
            Key::Character("c".into()),
            Modifiers::default(),
        ))
        .unwrap();
    h.draw();
    assert_eq!(h.runtime().focused(), Some("tab-menu-close"));
}

#[test]
fn menu_escape_dismissal_restores_focus_to_live_terminal_and_warning_banner_is_amber() {
    let mut window = support::Window::launching(|| {
        Ok(Launch {
            options: support::sh("echo ready; exec cat"),
            fallback: true,
        })
    });
    window.see("ready");
    assert_eq!(window.runtime().focused(), Some("terminal-input-0"));

    // M2: `#shell-fallback` Warning banner uses Rusterm's dark amber container, not mauve.
    let dom = window.runtime().dom();
    let fallback_id = dom
        .by_id("shell-fallback")
        .expect("shell-fallback warning banner visible");
    let fallback_bg = dom.get(fallback_id).unwrap().style().background;
    assert_eq!(
        fallback_bg,
        Color::rgb(0x3a, 0x2a, 0x12),
        "M2: Warning banner must use Rusterm dark amber container, got {fallback_bg:?}"
    );

    // L1: Opening all 4 menus and dismissing via Escape (`Event::Cancel`) restores keyboard focus
    // directly back to the live terminal (`terminal-input-0`).
    let tab0 = runtime_bounds(window.runtime(), "session-0");
    window
        .runtime_mut()
        .dispatch(Event::SecondaryDown {
            x: tab0.x + tab0.width * 0.5,
            y: tab0.y + tab0.height * 0.5,
        })
        .unwrap();
    window.draw();
    assert!(window.runtime().dom().by_id("tab-context-menu").is_some());
    window.runtime_mut().dispatch(Event::Cancel).unwrap();
    window.draw();
    assert!(window.runtime().dom().by_id("tab-context-menu").is_none());
    assert_eq!(window.runtime().focused(), Some("terminal-input-0"));

    let ws0 = runtime_bounds(window.runtime(), "workspace-0");
    window
        .runtime_mut()
        .dispatch(Event::SecondaryDown {
            x: ws0.x + ws0.width * 0.5,
            y: ws0.y + ws0.height * 0.5,
        })
        .unwrap();
    window.draw();
    assert!(window.runtime().dom().by_id("workspace-menu").is_some());
    window.runtime_mut().dispatch(Event::Cancel).unwrap();
    window.draw();
    assert!(window.runtime().dom().by_id("workspace-menu").is_none());
    assert_eq!(window.runtime().focused(), Some("terminal-input-0"));

    window.runtime_mut().activate("workspace-sort").unwrap();
    window.draw();
    assert!(window
        .runtime()
        .dom()
        .by_id("workspace-sort-menu")
        .is_some());
    window.runtime_mut().dispatch(Event::Cancel).unwrap();
    window.draw();
    assert!(window
        .runtime()
        .dom()
        .by_id("workspace-sort-menu")
        .is_none());
    assert_eq!(window.runtime().focused(), Some("terminal-input-0"));

    window.runtime_mut().activate("tab-count").unwrap();
    window.draw();
    assert!(window.runtime().dom().by_id("tab-list").is_some());
    window.runtime_mut().dispatch(Event::Cancel).unwrap();
    window.draw();
    assert!(window.runtime().dom().by_id("tab-list").is_none());
    assert_eq!(window.runtime().focused(), Some("terminal-input-0"));
}

#[test]
fn app_settings_show_the_same_build_as_the_cli_even_in_a_narrow_window() {
    let mut output = Vec::new();
    let args = ["rusterm".to_owned(), "--version".to_owned()];
    assert_eq!(
        rusterm::cli::run_with_io(
            &args,
            std::path::Path::new("/unused"),
            None,
            &mut output,
            &mut Vec::new()
        ),
        Some(0)
    );
    let versions = String::from_utf8(output).unwrap();
    assert!(versions.lines().nth(1).unwrap().starts_with("Rush "));
    let mut ts = real_text_system();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut runtime = Runtime::new(rusterm::live_app_with_undo_grace(
        move || {
            let _ = tx.send(());
        },
        || Err("no PTY for the settings test".to_owned()),
        surface_platform::Clipboard::memory(),
        None,
        None,
        rusterm::DEFAULT_UNDO_GRACE,
    ))
    .unwrap();
    render_with_fonts(&mut runtime, 1024., 680., &mut ts);
    runtime.activate("app-settings-button").unwrap();
    render_with_fonts(&mut runtime, 1024., 680., &mut ts);
    let deadline = std::time::Instant::now() + support::PATIENCE;
    let checking = |runtime: &Runtime<WeaveApp>| {
        let dom = runtime.dom();
        let key = dom.by_id("app-build-versions").unwrap();
        let row = dom.children(key).nth(1).unwrap();
        let value = dom.children(row).last().unwrap();
        dom.get(value).unwrap().text_value() == Some("Checking…")
    };
    while checking(&runtime) {
        rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            .unwrap();
        runtime.wake().unwrap();
        render_with_fonts(&mut runtime, 1024., 680., &mut ts);
    }
    let initial_focus = runtime
        .focused()
        .expect("an interactive settings control")
        .to_owned();
    assert!(matches!(
        initial_focus.as_str(),
        "app-auto-nudge-off" | "app-auto-nudge-on" | "app-settings-close"
    ));
    for (width, height) in [(1024., 680.), (400., 480.), (360., 400.)] {
        render_with_fonts(&mut runtime, width, height, &mut ts);
        // The versions are the last thing of the body; a short window
        // scrolls to them. The wheel is beside the segmented controls,
        // which take it for themselves.
        let body = runtime_bounds(&runtime, "app-settings-body");
        runtime
            .dispatch(Event::Scroll {
                x: body.x + body.width - 4.,
                y: body.y + body.height - 4.,
                delta_x: 0.,
                delta_y: 1000.,
            })
            .unwrap();
        render_with_fonts(&mut runtime, width, height, &mut ts);
        let card = runtime_bounds(&runtime, "app-build-versions");
        let panel = runtime_bounds(&runtime, "app-settings-dialog");
        let close = runtime_bounds(&runtime, "app-settings-close");
        assert!(
            panel.x >= 0.
                && panel.x + panel.width <= width
                && panel.y >= 0.
                && panel.y + panel.height <= height,
            "{width} x {height} {panel:?}"
        );
        assert!(
            card.y + card.height <= close.y && close.y + close.height <= height,
            "{card:?} {close:?}"
        );
        let dom = runtime.dom();
        let rows = dom
            .children(dom.by_id("app-build-versions").unwrap())
            .collect::<Vec<_>>();
        // Four executable/library versions plus a live daemon status. This
        // fixture starts no PTY, so the daemon must remain unavailable.
        assert_eq!(versions.lines().count(), 4);
        assert_eq!(rows.len(), 5);
        let expected = versions
            .lines()
            .map(|line| line.split_once(' ').unwrap())
            .chain([("Rush daemon", "Unavailable")]);
        for (row, (label, value)) in rows.into_iter().zip(expected) {
            let texts = dom
                .children(row)
                .filter_map(|id| {
                    let node = dom.get(id).ok()?;
                    let text = node.text_value()?;
                    let bounds = runtime.computed().unwrap().nodes[id.index()].bounds;
                    assert!(
                        bounds.x >= card.x
                            && bounds.x + bounds.width <= card.x + card.width + 0.5
                            && bounds.height <= 20.5,
                        "{text} {bounds:?} {card:?}"
                    );
                    Some(text)
                })
                .collect::<Vec<_>>();
            assert_eq!(texts.len(), 2);
            assert!(texts[0].eq_ignore_ascii_case(label));
            assert_eq!(texts[1], value);
        }
        assert_eq!(runtime.focused(), Some(initial_focus.as_str()));
    }
}

#[test]
fn a_short_settings_window_keeps_close_visible_while_versions_scroll() {
    let mut ts = real_text_system();
    let mut runtime = Runtime::new(rusterm::app(|| {}, Rusterm::default())).unwrap();
    let (w, h) = (360., 280.);
    render_with_fonts(&mut runtime, w, h, &mut ts);
    let cmd = Modifiers {
        meta: true,
        ..Modifiers::default()
    };
    assert!(runtime
        .shortcut(&KeyPress::new(Key::Character(",".into()), cmd))
        .unwrap());
    render_with_fonts(&mut runtime, w, h, &mut ts);
    let body = runtime_bounds(&runtime, "app-settings-body");
    let close = runtime_bounds(&runtime, "app-settings-close");
    let card = runtime_bounds(&runtime, "app-build-versions");
    assert!(
        close.y + close.height <= h && close.y >= body.y + body.height,
        "{close:?} {body:?}"
    );
    assert!(
        card.y + card.height > body.y + body.height,
        "{card:?} {body:?}"
    );
    runtime
        .dispatch(Event::Scroll {
            x: body.x + body.width / 2.,
            y: body.y + body.height / 2.,
            delta_x: 0.,
            delta_y: 500.,
        })
        .unwrap();
    render_with_fonts(&mut runtime, w, h, &mut ts);
    let moved = runtime_bounds(&runtime, "app-build-versions");
    assert!(
        moved.y < card.y && moved.y + moved.height <= body.y + body.height + 0.5,
        "{moved:?} {body:?}"
    );
    assert_eq!(runtime_bounds(&runtime, "app-settings-close"), close);
    runtime.activate("app-settings-close").unwrap();
    assert!(runtime.dom().by_id("app-build-versions").is_none());
}
