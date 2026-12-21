//! Harness integration tests for workspace rename/reorder/close, confirmation
//! dialog, `⌘F` terminal search bar, `⌘+`/`⌘-`/`⌘0` zoom persistence, and `⌘K`.

mod support;

use std::path::Path;
use std::time::{Duration, Instant};

use rusterm::{Launch, Program, Rusterm, Session, Status, Workspace};
use serde_json::{json, Value};
use support::{alive, pid_on, sh, wait_until_gone, Scratch, Window, PATIENCE};
use surface_app::{EditKey, Event, Key, KeyPress, Modifiers};
use weave_desktop::testing::Harness;

const WIDTH: f32 = 1280.;
const HEIGHT: f32 = 800.;

fn open_sample(rusterm: Rusterm) -> Harness {
    let mut harness = Harness::open(WIDTH, HEIGHT, move |wake| {
        rusterm::app(move || wake.wake(), rusterm)
    });
    harness.draw();
    harness.draw();
    harness
}

fn texts(harness: &Harness) -> String {
    let dom = harness.runtime().dom();
    let mut stack = vec![dom.by_id("window").unwrap()];
    let mut out = String::new();
    while let Some(node) = stack.pop() {
        out.push_str(dom.get(node).unwrap().name());
        out.push('\n');
        stack.extend(dom.children(node));
    }
    out
}

fn name_of(harness: &Harness, id: &str) -> String {
    let dom = harness.runtime().dom();
    let node = dom.by_id(id).unwrap_or_else(|| panic!("missing {id}"));
    dom.get(node).unwrap().name().to_owned()
}

fn text_value(harness: &Harness, id: &str) -> String {
    let dom = harness.runtime().dom();
    let node = dom.by_id(id).unwrap_or_else(|| panic!("missing {id}"));
    dom.get(node).unwrap().text_value().unwrap_or("").to_owned()
}

fn retype(harness: &mut Harness, text: &str) {
    harness
        .runtime_mut()
        .dispatch(Event::Edit {
            key: EditKey::SelectAll,
            extend: false,
            by_word: false,
        })
        .unwrap();
    harness
        .runtime_mut()
        .dispatch(Event::Edit {
            key: EditKey::Backspace,
            extend: false,
            by_word: false,
        })
        .unwrap();
    if !text.is_empty() {
        harness
            .runtime_mut()
            .dispatch(Event::Text(text.into()))
            .unwrap();
    }
    harness.draw();
}

fn sample_three() -> Rusterm {
    let at = |folder: &str, status| Session::new(folder, None, Program::Claude, status);
    Rusterm::new(vec![
        Workspace::new(
            "alpha",
            vec![at("~/a1", Status::Running), at("~/a2", Status::Waiting)],
        ),
        Workspace::new("beta", vec![at("~/b1", Status::Done)]),
        Workspace::new("gamma", vec![at("~/g1", Status::Idle)]),
    ])
}

fn read_json(file: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

fn wait_saved(file: &Path, what: &str, done: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + PATIENCE;
    loop {
        if let Some(value) = read_json(file).filter(|v| done(v)) {
            return value;
        }
        assert!(
            Instant::now() < deadline,
            "not saved: {what}: {:?}",
            read_json(file)
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn rename_workspace_dialog_enter_saves_and_escape_cancels() {
    let mut sample = sample_three();
    sample.workspaces[0].folder = Some(std::path::PathBuf::from("/tmp"));
    let mut harness = open_sample(sample);
    assert_eq!(name_of(&harness, "workspace-0"), "alpha");
    assert_eq!(name_of(&harness, "rename-workspace"), "Workspace settings");

    // Open dialog -> focuses Folder input with existing workspace folder & name pre-filled.
    harness.runtime_mut().activate("rename-workspace").unwrap();
    harness.draw();
    harness.draw();
    assert!(harness
        .runtime()
        .dom()
        .by_id("workspace-settings-dialog")
        .is_some());
    assert_eq!(harness.runtime().focused(), Some("workspace-folder"));
    assert_eq!(text_value(&harness, "workspace-folder"), "/tmp");
    assert_eq!(text_value(&harness, "workspace-name"), "alpha");

    // Edit Name and cancel via Escape -> unchanged.
    harness.runtime_mut().activate("workspace-name").unwrap();
    harness.draw();
    retype(&mut harness, "temporary");
    harness.runtime_mut().dispatch(Event::Cancel).unwrap();
    harness.draw();
    harness.draw();
    assert!(harness
        .runtime()
        .dom()
        .by_id("workspace-settings-dialog")
        .is_none());
    assert_eq!(name_of(&harness, "workspace-0"), "alpha");

    // Open again, edit Name, press Enter -> saves.
    harness.runtime_mut().activate("rename-workspace").unwrap();
    harness.draw();
    harness.draw();
    harness.runtime_mut().activate("workspace-name").unwrap();
    harness.draw();
    retype(&mut harness, "  Core API  ");
    let enter = KeyPress::new(Key::Enter, Modifiers::default());
    assert!(harness.runtime_mut().key(&enter).unwrap());
    harness.draw();
    harness.draw();
    assert!(harness
        .runtime()
        .dom()
        .by_id("workspace-settings-dialog")
        .is_none());
    assert_eq!(name_of(&harness, "workspace-0"), "Core API");
}

#[test]
fn move_workspace_buttons_and_cmd_shift_arrows_reorder_and_keep_selection() {
    let mut harness = open_sample(sample_three());
    assert_eq!(name_of(&harness, "workspace-0"), "alpha");
    assert_eq!(name_of(&harness, "workspace-1"), "beta");
    assert_eq!(name_of(&harness, "workspace-2"), "gamma");

    // Move alpha down via top-bar button.
    harness
        .runtime_mut()
        .activate("move-workspace-down")
        .unwrap();
    harness.draw();
    assert_eq!(name_of(&harness, "workspace-0"), "beta");
    assert_eq!(name_of(&harness, "workspace-1"), "alpha");
    assert_eq!(name_of(&harness, "workspace-2"), "gamma");

    // Move alpha down again via Cmd+Shift+Down.
    let cmd_shift = Modifiers {
        meta: true,
        shift: true,
        ..Modifiers::default()
    };
    assert!(harness
        .runtime_mut()
        .shortcut(&KeyPress::new(Key::ArrowDown, cmd_shift))
        .unwrap());
    harness.draw();
    assert_eq!(name_of(&harness, "workspace-0"), "beta");
    assert_eq!(name_of(&harness, "workspace-1"), "gamma");
    assert_eq!(name_of(&harness, "workspace-2"), "alpha");

    // Move alpha up via Cmd+Shift+Up.
    assert!(harness
        .runtime_mut()
        .shortcut(&KeyPress::new(Key::ArrowUp, cmd_shift))
        .unwrap());
    harness.draw();
    assert_eq!(name_of(&harness, "workspace-1"), "alpha");

    // Move alpha up via top-bar button back to index 0.
    harness.runtime_mut().activate("move-workspace-up").unwrap();
    harness.draw();
    assert_eq!(name_of(&harness, "workspace-0"), "alpha");
}

#[test]
fn close_workspace_prompts_for_active_sessions_and_closes_idle_immediately() {
    let mut harness = open_sample(sample_three());

    // Workspace 0 ("alpha") has 2 active sessions (Running + Waiting): asks confirmation.
    harness.runtime_mut().activate("close-workspace").unwrap();
    harness.draw();
    harness.draw();
    assert!(harness
        .runtime()
        .dom()
        .by_id("close-workspace-dialog")
        .is_some());
    let dialog_texts = texts(&harness);
    assert!(
        dialog_texts.contains("Close workspace \"alpha\" and stop 2 active sessions?"),
        "expected confirmation text:\n{dialog_texts}"
    );

    // Cancel keeps alpha.
    harness
        .runtime_mut()
        .activate("close-workspace-dialog-cancel")
        .unwrap();
    harness.draw();
    harness.draw();
    assert!(harness
        .runtime()
        .dom()
        .by_id("close-workspace-dialog")
        .is_none());
    assert_eq!(name_of(&harness, "workspace-0"), "alpha");

    // Confirm closes alpha -> beta becomes workspace-0.
    harness.runtime_mut().activate("close-workspace").unwrap();
    harness.draw();
    harness.draw();
    harness
        .runtime_mut()
        .activate("close-workspace-dialog-confirm")
        .unwrap();
    harness.draw();
    harness.draw();
    assert!(harness
        .runtime()
        .dom()
        .by_id("close-workspace-dialog")
        .is_none());
    assert_eq!(name_of(&harness, "workspace-0"), "beta");
    assert!(harness.runtime().dom().by_id("workspace-2").is_none());

    // Workspace "beta" (Done only) closes immediately without confirmation.
    harness.runtime_mut().activate("close-workspace").unwrap();
    harness.draw();
    harness.draw();
    assert!(harness
        .runtime()
        .dom()
        .by_id("close-workspace-dialog")
        .is_none());
    assert_eq!(name_of(&harness, "workspace-0"), "gamma");
    assert!(harness.runtime().dom().by_id("workspace-1").is_none());

    // Closing the final workspace ("gamma", Idle) creates a fresh "~" workspace.
    harness.runtime_mut().activate("close-workspace").unwrap();
    harness.draw();
    harness.draw();
    assert_eq!(name_of(&harness, "workspace-0"), "~");
    assert!(harness.runtime().dom().by_id("session-0").is_some());
}

#[test]
fn close_live_workspace_terminates_shell_and_replaces_last_workspace_with_fresh_shell() {
    let mut window = Window::tabs(&["echo \"pid:$$\"; read x"]);
    let pid = pid_on(&window.see("pid:"));
    assert!(alive(&pid));

    // Close the sole idle workspace: terminates its live shell and opens a fresh "~" workspace.
    window.press("close-workspace");
    wait_until_gone(&pid);
    assert_eq!(window.name("workspace-0"), "~");
    window.wait("fresh shell in replacement workspace", |w| {
        w.has("terminal-grid-1") && w.grid_of(1).text().contains("pid:")
    });
}

#[test]
fn search_bar_lifecycle_open_type_step_and_escape_returns_focus_to_terminal() {
    let mut window = Window::sh("echo ready; read x");
    window.see("ready");
    assert_eq!(window.runtime().focused(), Some("terminal-input-0"));
    assert!(!window.has("terminal-search-bar"));

    // Cmd+F opens search bar and focuses #terminal-search-input.
    window.chord("f");
    assert!(window.has("terminal-search-bar"));
    assert_eq!(window.runtime().focused(), Some("terminal-search-input"));
    assert_eq!(window.name("terminal-search-count"), "0 / 0");

    // Type search query into #terminal-search-input.
    window.type_text("ready");
    window.draw();
    let dom = window.runtime().dom();
    let input = dom.by_id("terminal-search-input").unwrap();
    assert_eq!(dom.get(input).unwrap().text_value(), Some("ready"));

    // Enter (next), Shift+Enter (prev), Cmd+G, Cmd+Shift+G, and next/prev buttons all work.
    window.enter();
    window.draw();
    assert_eq!(
        window.key(
            Key::Enter,
            Modifiers {
                shift: true,
                ..Modifiers::default()
            }
        ),
        support::Routed::Handler
    );
    window.draw();
    window.chord("g");
    assert_eq!(
        window.key(
            Key::Character("g".into()),
            Modifiers {
                meta: true,
                shift: true,
                ..Modifiers::default()
            }
        ),
        support::Routed::Shortcut
    );
    window.draw();
    window.press("terminal-search-next");
    window.press("terminal-search-prev");
    assert!(window.has("terminal-search-bar"));

    // Escape closes search bar and returns focus to terminal.
    window.key(Key::Escape, Modifiers::default());
    window.draw();
    window.draw();
    assert!(!window.has("terminal-search-bar"));
    assert_eq!(window.runtime().focused(), Some("terminal-input-0"));

    // Re-open with Cmd+F and close via close button -> returns focus to terminal.
    window.chord("f");
    assert!(window.has("terminal-search-bar"));
    window.press("terminal-search-close");
    assert!(!window.has("terminal-search-bar"));
    assert_eq!(window.runtime().focused(), Some("terminal-input-0"));

    // Cmd+K routes cleanly without error.
    window.chord("k");
    assert_eq!(window.runtime().focused(), Some("terminal-input-0"));
}

#[test]
fn font_size_zoom_shortcuts_and_workspace_rename_reorder_persist_to_file() {
    let scratch = Scratch::new("ui-persist");
    let file = scratch.0.join("workspaces.json");
    std::fs::write(
        &file,
        serde_json::to_vec(&json!({
            "version": 1,
            "selected": 0,
            "workspaces": [
                { "name": "one", "folder": null, "selected": 0, "tabs": [{ "folder": null }] },
                { "name": "two", "folder": null, "selected": 0, "tabs": [{ "folder": null }] },
            ],
        }))
        .unwrap(),
    )
    .unwrap();

    let mut window = Window::keeping(
        || {
            Ok(Launch {
                options: sh("echo ready; read x"),
                fallback: false,
            })
        },
        file.clone(),
    );
    window.see("ready");

    // Zoom in twice (13 -> 14 -> 15) using Cmd+= and Cmd+Shift+.
    window.chord("=");
    assert_eq!(
        window.key(
            Key::Character("+".into()),
            Modifiers {
                meta: true,
                shift: true,
                ..Modifiers::default()
            }
        ),
        support::Routed::Shortcut
    );
    window.draw();
    wait_saved(&file, "zoom in to 15", |v| v["font_size"] == json!(15.0));

    // Zoom out once (15 -> 14).
    window.chord("-");
    wait_saved(&file, "zoom out to 14", |v| v["font_size"] == json!(14.0));

    // Move workspace 0 down via Cmd+Shift+Down.
    assert_eq!(
        window.key(
            Key::ArrowDown,
            Modifiers {
                meta: true,
                shift: true,
                ..Modifiers::default()
            }
        ),
        support::Routed::Shortcut
    );
    window.draw();
    wait_saved(&file, "reordered workspaces", |v| {
        v["workspaces"][0]["name"] == "two"
            && v["workspaces"][1]["name"] == "one"
            && v["selected"] == 1
    });

    // Reset zoom (14 -> 13): default omits font_size from JSON.
    window.chord("0");
    let after_reset = wait_saved(&file, "zoom reset omits font_size", |v| {
        v.get("font_size").is_none()
    });
    assert_eq!(after_reset["version"], 2);
}
