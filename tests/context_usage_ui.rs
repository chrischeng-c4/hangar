//! The context usage of Claude in the Inspector and the tab list (#209), in the
//! window. A script stands in for `claude`: it writes its session file as
//! Claude Code does and reports itself over OSC 7501. The records are made-up
//! files in a made-up home; nothing reads the real `~/.claude` (#183).

mod support;

use std::path::PathBuf;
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
        rusterm::use_context_folders(&home);
        home
    })
}

fn tab_id(n: u8) -> String {
    format!("00000000-0000-4000-8000-0000000000{n:02x}")
}

/// A record of the tab `n`, as the wrapper writes it.
fn record(n: u8, session: &str, percentage: Option<f64>, tokens: Option<u64>, cost: Option<f64>) {
    let dir = records();
    std::fs::create_dir_all(&dir).unwrap();
    let body = json!({
        "session_id": session, "used_percentage": percentage, "tokens": tokens,
        "model": "Opus 5.5", "effort": "medium", "cost_usd": cost, "written_at": 1,
    });
    let temp = dir.join(format!(".{n}.tmp"));
    std::fs::write(&temp, body.to_string()).unwrap();
    std::fs::rename(temp, dir.join(format!("{}.json", tab_id(n)))).unwrap();
}

fn records() -> PathBuf {
    home().join("Library/Application Support/rusterm/context")
}

/// The conversation file of `session`: two answers, 148k tokens in the context
/// at the end, 142k input and 38k output in all. Written after the start, as
/// Claude does: a file written just before it counts as open somewhere else.
fn conversation(session: &str) {
    let answer = |id: &str, write: u64, read: u64, output: u64| {
        json!({
            "type": "assistant", "isSidechain": false, "effort": "low",
            "message": { "id": id, "model": "claude-sonnet-5-5", "usage": {
                "input_tokens": 1000, "cache_creation_input_tokens": write,
                "cache_read_input_tokens": read, "output_tokens": output } },
        })
        .to_string()
    };
    let dir = home().join(".claude/projects/-work");
    std::fs::create_dir_all(&dir).unwrap();
    let lines = [
        answer("m1", 99_000, 0, 20_000),
        answer("m1", 99_000, 0, 20_000),
        answer("m2", 41_000, 106_000, 18_000),
    ];
    std::fs::write(
        dir.join(format!("{session}.jsonl")),
        lines.join("\n") + "\n",
    )
    .unwrap();
}

/// A window with one tab that claims to be Claude and has the conversation `session`.
fn claude(n: u8, session: &str) -> Window {
    claude_with(n, session, None)
}

/// The same, with the effort that the file has for the conversation.
fn claude_with(n: u8, session: &str, effort: Option<&str>) -> Window {
    let home = home();
    let folder = home.join(format!("work-{n}"));
    std::fs::create_dir_all(&folder).unwrap();
    let file = home.join(format!("workspaces-{n}.json"));
    std::fs::write(
        &file,
        json!({
            "version": 1, "selected": 0, "inspector_open": true,
            "workspaces": [{ "name": "home", "folder": null, "selected": 0,
                "tabs": [{ "folder": folder, "tab_id": tab_id(n), "claude_session_id": session,
                    "claude_efforts": effort.map_or(json!({}), |e| json!({ session: e })) }] }],
        })
        .to_string(),
    )
    .unwrap();
    let sessions = home.join(".claude/sessions");
    let script = format!(
        r#"mkdir -p {s}; printf '{{"sessionId":"{session}"}}' > {s}/$$.tmp; mv {s}/$$.tmp {s}/$$.json
printf '\033]7501;state=working:app=claude-code\033\\'
# The window types `claude --resume` into a restored tab: only `end` ends this.
while read x; do [ "$x" = end ] && break; done"#,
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
    // The stand-in reported itself, so its shell is the one that runs now.
    window.wait("the Claude tab", |w| w.has("inspector-status"));
}

const ROWS: [&str; 4] = [
    "inspector-model",
    "inspector-context",
    "inspector-cost",
    "inspector-tokens",
];

/// What the Inspector reads is kept with the tab, so that a resume can say it
/// again (#384). The answers of [`conversation`] have the effort `low`.
#[test]
fn the_effort_of_the_last_answer_is_saved_with_the_tab() {
    let mut window = claude(20, "sess-20");
    ready(&mut window);
    conversation("sess-20");
    let file = home().join("workspaces-20.json");
    window.wait("the effort in the saved file", |_| {
        std::fs::read_to_string(&file).is_ok_and(|text| {
            let saved: serde_json::Value = serde_json::from_str(&text).unwrap();
            saved["workspaces"][0]["tabs"][0]["claude_efforts"] == json!({"sess-20": "low"})
        })
    });
}

/// The conversation file can be older than the level that is kept: it has the
/// answer from before `/effort`.
#[test]
fn an_old_answer_leaves_the_kept_effort_and_a_new_one_replaces_it() {
    let home = home();
    conversation("sess-21");
    let mut window = claude_with(21, "sess-21", Some("medium"));
    ready(&mut window);
    window.wait("the answer in the Inspector", |w| w.has("inspector-model"));
    let file = home.join("workspaces-21.json");
    let saved = || -> serde_json::Value {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        serde_json::from_str(&text).unwrap_or_default()
    };
    let efforts = || saved()["workspaces"][0]["tabs"][0]["claude_efforts"].clone();
    // The file is written after a change: one that is made now, so that what
    // is read was saved after the answer was shown.
    window.press("inspector-toggle-btn");
    window.wait("the file without the Inspector", |_| {
        saved()["inspector_open"] != true
    });
    assert_eq!(efforts(), json!({"sess-21": "medium"}));
    window.press("inspector-toggle-btn");
    let talk = home.join(".claude/projects/-work/sess-21.jsonl");
    let mut text = std::fs::read_to_string(&talk).unwrap();
    let last = text.lines().last().unwrap().to_owned();
    text.push_str(
        &last
            .replace("\"m2\"", "\"m3\"")
            .replace("\"low\"", "\"high\""),
    );
    text.push('\n');
    std::fs::write(&talk, text).unwrap();
    window.wait("the new level", |_| efforts() == json!({"sess-21": "high"}));
}

#[test]
fn context_row_percentage() {
    let mut window = claude(1, "sess-1");
    ready(&mut window);
    conversation("sess-1");
    record(1, "sess-1", Some(42.), Some(84_000), Some(4.8));
    window.wait("the rows", |w| {
        w.has("inspector-cost") && w.name("inspector-cost").contains("output")
    });
    assert_eq!(window.name("inspector-model"), "Opus 5.5 · medium effort");
    assert_eq!(
        window.name("inspector-context"),
        "Context 42%, 84k tokens in the context"
    );
    assert_eq!(
        window.name("inspector-cost"),
        "About $4.80, 142k input, 38k output tokens"
    );
    let texts = window.texts();
    for text in [
        "MODEL",
        "CONTEXT",
        "42%",
        "84k tokens in the context",
        "COST",
        "About $4.80",
        "142k input, 38k output tokens",
    ] {
        assert!(texts.contains(text), "no {text}: {texts}");
    }
    assert!(!texts.contains("Nearly full") && !texts.contains("TOKENS USED"));
    assert!(!window.has("session-0-context"), "no chip below the limit");
}

#[test]
fn nearly_full_marks_the_inspector_and_the_tab() {
    let mut window = claude(2, "sess-2");
    ready(&mut window);
    record(2, "sess-2", Some(86.), Some(172_000), Some(13.2));
    window.wait("the row", |w| w.has("inspector-context"));
    let texts = window.texts();
    assert!(
        texts.contains("Nearly full") && texts.contains("86%"),
        "{texts}"
    );
    assert_eq!(
        window.name("inspector-context"),
        "Context 86%, nearly full, 172k tokens in the context"
    );
    // Without the totals of the conversation the cost stands alone.
    assert_eq!(window.name("inspector-cost"), "About $13.20");
    assert!(window.has("session-0-context"));
    assert_eq!(window.name("session-0-context"), "Context 86% full");
}

#[test]
fn cost_and_token_rows_without_the_status_line() {
    let mut window = claude(3, "sess-3");
    ready(&mut window);
    conversation("sess-3");
    window.wait("the rows", |w| w.has("inspector-tokens"));
    assert_eq!(window.name("inspector-model"), "Sonnet 5.5 · low effort");
    assert_eq!(window.name("inspector-context"), "Context 148k tokens");
    assert_eq!(window.name("inspector-tokens"), "142k input, 38k output");
    assert!(window.texts().contains("TOKENS USED"));
    assert!(!window.has("inspector-cost") && !window.texts().contains("COST"));
    assert!(!window.has("session-0-context"), "tokens never mark a tab");
}

#[test]
fn context_row_absent_without_data() {
    let mut window = claude(4, "sess-4");
    ready(&mut window);
    window.settle(std::time::Duration::from_millis(600));
    for row in ROWS {
        assert!(!window.has(row), "{row}");
    }
    assert!(!window.has("session-0-context"));
    assert!(!window.texts().contains("CONTEXT"));
}

#[test]
fn record_of_other_session_ignored() {
    let mut window = claude(5, "sess-5");
    ready(&mut window);
    record(5, "sess-older", Some(95.), None, Some(9.));
    // Longer than the time between two looks.
    window.wakes_within(std::time::Duration::from_millis(3000));
    for row in ROWS {
        assert!(!window.has(row), "{row}");
    }
    assert!(!window.has("session-0-context"));
}

#[test]
fn a_changed_record_changes_the_row() {
    let mut window = claude(6, "sess-6");
    ready(&mut window);
    let starts = |w: &Window, words: &str| {
        w.has("inspector-context") && w.name("inspector-context").starts_with(words)
    };
    record(6, "sess-6", Some(50.), None, None);
    window.wait("50", |w| starts(w, "Context 50%"));
    record(6, "sess-6", Some(91.), None, None);
    window.wait("91", |w| starts(w, "Context 91%"));
    assert!(window.has("session-0-context"));
    // A null percentage (after /compact) clears the percentage and the mark.
    record(6, "sess-6", None, None, None);
    window.wait("cleared", |w| {
        !w.has("inspector-context") && !w.has("session-0-context")
    });
}

/// A tab with the switch off gets no new record, so an old one must be gone.
#[test]
fn a_new_shell_drops_the_record_of_the_last_one() {
    record(7, "sess-7", Some(95.), Some(5), Some(9.));
    let mut window = claude(7, "sess-7");
    ready(&mut window);
    window.wakes_within(std::time::Duration::from_millis(3000));
    assert!(!records().join(format!("{}.json", tab_id(7))).exists());
    assert!(!window.has("inspector-context") && !window.has("session-0-context"));
}

#[test]
fn the_end_of_claude_removes_the_rows_and_the_record() {
    let mut window = claude(8, "sess-8");
    ready(&mut window);
    record(8, "sess-8", Some(95.), Some(5), Some(9.));
    window.wait("the row", |w| w.has("inspector-context"));
    window.type_text("end");
    window.enter();
    window.wait("no row", |w| {
        ROWS.iter().all(|row| !w.has(row)) && !w.has("session-0-context")
    });
    let file = records().join(format!("{}.json", tab_id(8)));
    let start = std::time::Instant::now();
    while file.exists() && start.elapsed().as_secs() < 10 {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(!file.exists());
}
