//! "Go to tab" (`⌘P`) modal across all workspaces, tested through the window.

mod support;

use std::time::Duration;

use rusterm::{Program, Rusterm, Session, Status, Workspace};
use support::*;
use surface_app::{Event, ImeEvent, Key, KeyPress, Modifiers, Runtime};
use weave_desktop::WeaveApp;

const DIALOG: &str = "go-to-tab-dialog";
const INPUT: &str = "go-to-tab-input";
const EMPTY: &str = "go-to-tab-empty";

fn focused(window: &Window) -> Option<&str> {
    window.runtime().focused()
}

fn value(window: &Window, id: &str) -> String {
    let dom = window.runtime().dom();
    let node = dom
        .by_id(id)
        .unwrap_or_else(|| panic!("no node {id} is shown"));
    dom.get(node)
        .unwrap()
        .text_value()
        .unwrap_or_default()
        .to_owned()
}

fn row_texts(runtime: &Runtime<WeaveApp>, id: &str) -> Vec<String> {
    let dom = runtime.dom();
    let Some(root) = dom.by_id(id) else {
        return Vec::new();
    };
    let mut stack = vec![root];
    let mut out = Vec::new();
    while let Some(node) = stack.pop() {
        let item = dom.get(node).unwrap();
        if node != root && !item.name().is_empty() {
            out.push(item.name().to_owned());
        }
        let children: Vec<_> = dom.children(node).collect();
        stack.extend(children.into_iter().rev());
    }
    out
}

fn rows(runtime: &Runtime<WeaveApp>) -> Vec<String> {
    let dom = runtime.dom();
    (0..50)
        .map_while(|i| dom.by_id(&format!("go-to-tab-row-{i}")))
        .map(|node| dom.get(node).unwrap().name().to_owned())
        .collect()
}

fn shown_sample(runtime: &Runtime<WeaveApp>) -> String {
    let dom = runtime.dom();
    let terminal = dom.by_id("terminal").expect("a session is shown");
    let command = dom.children(terminal).next().expect("the command line");
    dom.get(command).unwrap().name().to_owned()
}

fn chord(runtime: &mut Runtime<WeaveApp>, letter: &str) {
    let press = KeyPress::new(
        Key::Character(letter.to_owned()),
        Modifiers {
            meta: true,
            ..Modifiers::default()
        },
    );
    if !runtime.key(&press).unwrap() {
        runtime.shortcut(&press).unwrap();
    }
}

fn key(runtime: &mut Runtime<WeaveApp>, key: Key) {
    let press = KeyPress::new(key, Modifiers::default());
    let _ = runtime.key(&press).unwrap();
}

fn multi_workspace_sample() -> Rusterm {
    Rusterm::new(vec![
        Workspace::new(
            "Backend",
            vec![
                Session::new(
                    "~/dev/my-api",
                    Some("main"),
                    Program::Claude,
                    Status::Running,
                ),
                Session::new(
                    "~/dev/api-gateway",
                    Some("feat/auth"),
                    Program::Codex,
                    Status::Waiting,
                ),
            ],
        ),
        Workspace::new(
            "Frontend",
            vec![
                Session::new("~/work/web-app", Some("main"), Program::Agy, Status::Done),
                Session::new("~/work/design-api", None, Program::Shell, Status::Idle),
            ],
        ),
    ])
}

fn create_workspace(window: &mut Window, path: &str) {
    let count = (0..10)
        .take_while(|i| window.has(&format!("workspace-{i}")))
        .count();
    window.press("new-workspace");
    window.type_text(path);
    window.enter();
    window.wait("new workspace", |w| {
        !w.has("new-workspace-dialog") && w.has(&format!("workspace-{count}"))
    });
}

#[test]
fn command_p_opens_focused_and_esc_or_command_p_closes_returning_to_terminal() {
    let mut window = Window::tabs(&["echo ready; read x"]);
    window.see("ready");
    assert_eq!(focused(&window), Some("terminal-input-0"));

    // ⌘P opens the panel with focus in the search field.
    window.chord("p");
    assert!(window.has(DIALOG), "⌘P opens Go to tab panel");
    assert_eq!(focused(&window), Some(INPUT));

    // Esc closes it and returns focus to the terminal.
    window.key(Key::Escape, Modifiers::default());
    assert!(!window.has(DIALOG), "Esc closes Go to tab panel");
    assert_eq!(focused(&window), Some("terminal-input-0"));

    // ⌘P again opens it, and a second ⌘P closes it and returns focus to the terminal.
    window.chord("p");
    assert!(window.has(DIALOG));
    assert_eq!(focused(&window), Some(INPUT));
    let meta = Modifiers {
        meta: true,
        ..Modifiers::default()
    };
    assert_eq!(
        window.key(Key::Character("p".into()), meta),
        Routed::Handler
    );
    window.draw();
    assert!(!window.has(DIALOG), "second ⌘P closes Go to tab panel");
    assert_eq!(focused(&window), Some("terminal-input-0"));
}

#[test]
fn lists_tabs_across_all_workspaces_with_metadata_and_marks_matching_name() {
    let mut ui = Runtime::new(rusterm::app(|| {}, multi_workspace_sample())).unwrap();
    chord(&mut ui, "p");
    assert!(ui.dom().by_id(DIALOG).is_some());

    // All 4 tabs across both workspaces appear in order.
    assert_eq!(
        rows(&ui),
        ["my-api", "api-gateway", "web-app", "design-api"]
    );

    // Each row includes name, workspace, folder, and program.
    let row1 = row_texts(&ui, "go-to-tab-row-1");
    assert!(row1.iter().any(|t| t.contains("api-gateway")), "{row1:?}");
    assert!(row1.iter().any(|t| t == "Backend"), "{row1:?}");
    assert!(row1.iter().any(|t| t == "~/dev/api-gateway"), "{row1:?}");
    assert!(row1.iter().any(|t| t == "codex"), "{row1:?}");

    // Typing "API" marks the matching substring inside the tab name.
    ui.dispatch(Event::Text("API".into())).unwrap();
    let match_node = ui
        .dom()
        .by_id("go-to-tab-match-0")
        .expect("matching part of the name is marked");
    assert_eq!(ui.dom().get(match_node).unwrap().name(), "api");
}

#[test]
fn search_is_case_insensitive_matches_name_workspace_folder_and_ranks_prefix_first() {
    let mut ui = Runtime::new(rusterm::app(|| {}, multi_workspace_sample())).unwrap();
    chord(&mut ui, "p");

    // "API" matches tab names case-insensitively; start-of-name ("api-gateway") comes first.
    ui.dispatch(Event::Text("API".into())).unwrap();
    assert_eq!(rows(&ui), ["api-gateway", "my-api", "design-api"]);

    // Clear and match by workspace name ("front").
    chord(&mut ui, "p");
    chord(&mut ui, "p");
    ui.dispatch(Event::Text("FRONT".into())).unwrap();
    assert_eq!(rows(&ui), ["web-app", "design-api"]);

    // Clear and match by folder path ("~/dev").
    chord(&mut ui, "p");
    chord(&mut ui, "p");
    ui.dispatch(Event::Text("~/DEV".into())).unwrap();
    assert_eq!(rows(&ui), ["my-api", "api-gateway"]);
}

#[test]
fn arrows_and_enter_or_click_switch_to_tab_in_its_workspace_with_terminal_focus() {
    // 1. Sample runtime: Up/Down + Enter and Click across workspaces.
    let mut ui = Runtime::new(rusterm::app(|| {}, multi_workspace_sample())).unwrap();
    assert_eq!(shown_sample(&ui), "claude in ~/dev/my-api");

    chord(&mut ui, "p");
    key(&mut ui, Key::ArrowDown);
    key(&mut ui, Key::ArrowDown);
    key(&mut ui, Key::Enter);
    assert!(ui.dom().by_id(DIALOG).is_none());
    assert_eq!(shown_sample(&ui), "agy in ~/work/web-app");

    // Click selects a row directly.
    chord(&mut ui, "p");
    ui.activate("go-to-tab-row-1").unwrap();
    assert!(ui.dom().by_id(DIALOG).is_none());
    assert_eq!(shown_sample(&ui), "codex in ~/dev/api-gateway");

    // 2. Live runtime: selecting a tab in another workspace puts keyboard focus in its terminal.
    let scratch = Scratch::new("picker-focus");
    scratch.folder("alpha-dir");
    scratch.folder("beta-dir");
    let alpha = scratch.0.join("alpha-dir").display().to_string();
    let beta = scratch.0.join("beta-dir").display().to_string();

    let mut window = Window::tabs(&["echo one; read x", "echo two; read x", "echo three; read x"]);
    window.see("one");
    create_workspace(&mut window, &alpha);
    create_workspace(&mut window, &beta);
    // Currently on workspace 2 ("beta-dir", terminal-input-2). Jump back to "alpha-dir" (terminal-input-1).
    window.chord("p");
    window.type_text("alpha");
    window.enter();
    assert!(!window.has(DIALOG));
    assert_eq!(focused(&window), Some("terminal-input-1"));
}

#[test]
fn no_match_shows_message_and_status_change_updates_in_place_without_jumping_order() {
    // 1. No match message.
    let mut ui = Runtime::new(rusterm::app(|| {}, multi_workspace_sample())).unwrap();
    chord(&mut ui, "p");
    ui.dispatch(Event::Text("zzzz-no-such-tab".into())).unwrap();
    assert!(rows(&ui).is_empty());
    assert!(ui.dom().by_id(EMPTY).is_some(), "no-match message is shown");

    // 2. Live status update updates in place without jumping order.
    let scratch = Scratch::new("picker-order");
    scratch.folder("first-tab");
    scratch.folder("second-tab");
    let first = scratch.0.join("first-tab").display().to_string();
    let second = scratch.0.join("second-tab").display().to_string();

    let mut window = Window::tabs(&[
        "read x",
        "read x",
        "sleep 1; printf '\\033]7501;state=blocked:app=codex\\033\\\\'; read x",
    ]);
    create_workspace(&mut window, &first);
    create_workspace(&mut window, &second);

    window.chord("p");
    let before = rows(window.runtime());
    window.key(Key::ArrowDown, Modifiers::default());
    window.wait("status report while picker open", |w| {
        w.texts().contains("1 waiting")
    });
    assert!(window.has(DIALOG), "picker stays open");
    assert_eq!(
        rows(window.runtime()),
        before,
        "row order must not jump when a tab status changes"
    );
}

#[test]
fn while_open_other_shortcuts_do_nothing_and_no_key_reaches_terminal() {
    let mut window = Window::tabs(&["echo ready; cat"]);
    window.see("ready");
    window.chord("p");
    assert!(window.has(DIALOG));

    let meta = Modifiers {
        meta: true,
        ..Modifiers::default()
    };
    for key_code in [
        Key::Character("t".into()),
        Key::Character("w".into()),
        Key::Character("j".into()),
        Key::Character("1".into()),
        Key::ArrowLeft,
        Key::ArrowRight,
        Key::ArrowUp,
        Key::ArrowDown,
    ] {
        window.key(key_code, meta);
    }
    window.type_text("z");
    window.draw();
    assert!(window.has(DIALOG));
    assert_eq!(value(&window, INPUT), "z");
    assert!(window.has("session-0") && !window.has("session-1"));
    window.settle(Duration::from_millis(200));
    assert!(
        !window.grid().text().contains('z'),
        "typed keys must not reach the terminal while Go to tab is open"
    );
}

#[test]
fn ime_composition_works_and_enter_committing_composition_does_not_select() {
    let mut window = Window::tabs(&["echo ready; read x"]);
    window.see("ready");
    window.chord("p");
    assert_eq!(focused(&window), Some(INPUT));

    window.preedit("ㄓㄨ");
    assert_eq!(
        window.key(Key::Enter, Modifiers::default()),
        Routed::Composing
    );
    window.preedit("");
    window.ime(ImeEvent::Commit("注".to_owned()));
    assert_eq!(value(&window, INPUT), "注");
    assert!(
        window.has(DIALOG),
        "Enter that commits an IME composition must not select or close"
    );
}

#[test]
fn searches_and_displays_session_name_alongside_folder_and_branch() {
    let mut named = Session::new(
        "~/dev/test-platform",
        Some("feat/console"),
        Program::Claude,
        Status::Running,
    );
    named.session_name = Some("qa:console".to_owned());
    let other = Session::new("~/dev/billing", Some("main"), Program::Codex, Status::Idle);

    let rusterm = Rusterm::new(vec![Workspace::new("Platform", vec![named, other])]);
    let mut ui = Runtime::new(rusterm::app(|| {}, rusterm)).unwrap();
    chord(&mut ui, "p");

    assert_eq!(rows(&ui), ["qa:console", "billing"]);
    let row0 = row_texts(&ui, "go-to-tab-row-0");
    assert!(row0.iter().any(|t| t == "qa:console"), "{row0:?}");
    assert!(row0.iter().any(|t| t == "~/dev/test-platform"), "{row0:?}");
    assert!(row0.iter().any(|t| t == "feat/console"), "{row0:?}");
    assert!(row0.iter().any(|t| t == "claude"), "{row0:?}");

    // Search by session_name highlights the matched range.
    ui.dispatch(Event::Text("QA:CON".into())).unwrap();
    assert_eq!(rows(&ui), ["qa:console"]);
    let match_node = ui
        .dom()
        .by_id("go-to-tab-match-0")
        .expect("session_name match is highlighted");
    assert_eq!(ui.dom().get(match_node).unwrap().name(), "qa:con");

    // Search by folder basename still finds the named tab.
    chord(&mut ui, "p");
    chord(&mut ui, "p");
    ui.dispatch(Event::Text("test-platform".into())).unwrap();
    assert_eq!(rows(&ui), ["qa:console"]);

    // Search by branch still finds the named tab.
    chord(&mut ui, "p");
    chord(&mut ui, "p");
    ui.dispatch(Event::Text("feat/console".into())).unwrap();
    assert_eq!(rows(&ui), ["qa:console"]);
}
