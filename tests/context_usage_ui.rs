//! The context usage of Claude in the Inspector and the tab list (#209), in the
//! window. A script stands in for `claude`: it writes its session file as
//! Claude Code does and reports itself over OSC 7501. The records are made-up
//! files in a made-up home; nothing reads the real `~/.claude` (#183).

mod support;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use rusterm::Launch;
use serde_json::json;
use support::{sh, Window};

const WIDE: (f32, f32) = (1280., 800.);

/// One home for the whole program.
fn home() -> &'static PathBuf {
    static HOME: OnceLock<PathBuf> = OnceLock::new();
    HOME.get_or_init(|| {
        let home = std::env::temp_dir().join(format!("rusterm-context-ui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let home = std::fs::canonicalize(home).unwrap();
        std::env::set_var("HOME", &home);
        std::env::remove_var("CLAUDE_CONFIG_DIR");
        home
    })
}

fn tab_id(n: u8) -> String {
    format!("00000000-0000-4000-8000-0000000000{n:02x}")
}

/// A record of the tab `n`, as the wrapper writes it.
fn record(n: u8, session: &str, percentage: Option<f64>, tokens: Option<u64>) {
    let dir = home().join("Library/Application Support/rusterm/context");
    std::fs::create_dir_all(&dir).unwrap();
    let body = json!({
        "session_id": session, "used_percentage": percentage, "tokens": tokens,
        "model": "Opus 5.5", "written_at": 1,
    });
    std::fs::write(dir.join(format!("{}.json", tab_id(n))), body.to_string()).unwrap();
}

/// A window with one tab that claims to be Claude and has the conversation `session`.
fn claude(n: u8, session: &str) -> Window {
    let home = home();
    let folder = home.join(format!("work-{n}"));
    std::fs::create_dir_all(&folder).unwrap();
    let file = home.join(format!("workspaces-{n}.json"));
    std::fs::write(
        &file,
        json!({
            "version": 1, "selected": 0, "inspector_open": true,
            "workspaces": [{ "name": "home", "folder": null, "selected": 0,
                "tabs": [{ "folder": folder, "tab_id": tab_id(n), "claude_session_id": session }] }],
        })
        .to_string(),
    )
    .unwrap();
    let sessions = home.join(".claude/sessions");
    let script = format!(
        r#"mkdir -p {s}; printf '{{"sessionId":"{session}"}}' > {s}/$$.tmp; mv {s}/$$.tmp {s}/$$.json
printf '\033]7501;state=working:app=claude-code\033\\'; read x"#,
        s = sessions.display()
    );
    let mut window = Window::keeping(
        move || {
            Ok(Launch {
                options: sh(&script),
                fallback: false,
            })
        },
        file,
    );
    window.resize(WIDE.0, WIDE.1);
    window
}

fn ready(window: &mut Window) {
    window.wait("the Claude tab", |w| w.has("inspector-pane"));
}

#[test]
fn context_row_percentage() {
    record(1, "sess-1", Some(42.), Some(10));
    let mut window = claude(1, "sess-1");
    ready(&mut window);
    window.wait("the row", |w| w.has("inspector-context"));
    let row = window.name("inspector-context");
    assert_eq!(row, "Context 42%, Opus 5.5");
    let texts = window.texts();
    assert!(
        texts.contains("CONTEXT") && texts.contains("42%") && texts.contains("Opus 5.5"),
        "{texts}"
    );
    assert!(!texts.contains("Nearly full"));
    assert!(!window.has("session-0-context"), "no chip below the limit");
}

#[test]
fn nearly_full_marks_the_inspector_and_the_tab() {
    record(2, "sess-2", Some(86.), Some(10));
    let mut window = claude(2, "sess-2");
    ready(&mut window);
    window.wait("the row", |w| w.has("inspector-context"));
    let texts = window.texts();
    assert!(
        texts.contains("Nearly full") && texts.contains("86%"),
        "{texts}"
    );
    assert_eq!(
        window.name("inspector-context"),
        "Context 86%, nearly full, Opus 5.5"
    );
    assert!(window.has("session-0-context"));
    assert_eq!(window.name("session-0-context"), "Context 86% full");
}

#[test]
fn context_row_tokens_only() {
    record(3, "sess-3", None, Some(148_000));
    let mut window = claude(3, "sess-3");
    ready(&mut window);
    window.wait("the row", |w| w.has("inspector-context"));
    assert_eq!(
        window.name("inspector-context"),
        "Context 148k tokens, Opus 5.5"
    );
    assert!(window.texts().contains("148k tokens"));
    assert!(!window.has("session-0-context"), "tokens never mark a tab");
}

#[test]
fn context_row_absent_without_data() {
    let mut window = claude(4, "sess-4");
    ready(&mut window);
    window.settle(std::time::Duration::from_millis(600));
    assert!(!window.has("inspector-context"));
    assert!(!window.has("session-0-context"));
    assert!(!window.texts().contains("CONTEXT"));
}

#[test]
fn record_of_other_session_ignored() {
    record(5, "sess-older", Some(95.), None);
    let mut window = claude(5, "sess-5");
    ready(&mut window);
    window.settle(std::time::Duration::from_millis(600));
    assert!(!window.has("inspector-context"));
    assert!(!window.has("session-0-context"));
}

#[test]
fn a_changed_record_changes_the_row() {
    record(6, "sess-6", Some(50.), None);
    let mut window = claude(6, "sess-6");
    ready(&mut window);
    window.wait("50", |w| {
        w.has("inspector-context") && w.name("inspector-context").starts_with("Context 50%")
    });
    record(6, "sess-6", Some(91.), None);
    window.wait("91", |w| {
        w.has("inspector-context") && w.name("inspector-context").starts_with("Context 91%")
    });
    assert!(window.has("session-0-context"));
    // A null percentage (after /compact) clears the percentage and the mark.
    record(6, "sess-6", None, None);
    window.wait("cleared", |w| {
        !w.has("inspector-context") && !w.has("session-0-context")
    });
}

#[allow(dead_code)]
fn unused(_: &Path) {}
