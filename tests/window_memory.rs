//! What the window keeps on its heap for each conversation that was looked at
//! in the Inspector (#321). It counts bytes, not time. A script stands in for
//! `claude`, and nothing reads the real `~/.claude`.

#[path = "support/heap.rs"]
mod heap;
mod support;

use std::path::Path;

use rusterm::Launch;
use serde_json::json;
use support::{sh, Scratch, Window};

#[global_allocator]
static HEAP: heap::Counting = heap::Counting;

const TABS: usize = 2;
/// The size of each conversation file.
const FILE: usize = 6 << 20;
/// What one more conversation may keep: its numbers, and what the view needs for
/// them. The file is several times as large.
const MOST: usize = 1 << 20;

/// A conversation with answers and, between them, what the tools said.
fn conversation() -> String {
    let said = "word ".repeat(1600);
    let (mut text, mut n) = (String::with_capacity(FILE + (16 << 10)), 0);
    while text.len() < FILE {
        let answer = json!({
            "type": "assistant", "isSidechain": false,
            "message": { "id": format!("msg_{n:024}"), "model": "claude-sonnet-5-5",
                "usage": { "input_tokens": 1000, "cache_creation_input_tokens": 0,
                    "cache_read_input_tokens": 0, "output_tokens": 1000 } },
        });
        let result = json!({ "type": "user", "content": said });
        text.push_str(&format!("{answer}\n{result}\n"));
        n += 1;
    }
    text
}

/// A window with the Inspector open and tabs that claim to be Claude. The
/// conversation of a tab has the name of its folder.
fn window(home: &Path) -> Window {
    let tabs: Vec<_> = (0..TABS)
        .map(|n| {
            let folder = home.join(format!("talk-{n}"));
            std::fs::create_dir_all(&folder).unwrap();
            json!({
                "folder": folder,
                "tab_id": format!("00000000-0000-4000-8000-0000000000{n:02x}"),
                "claude_session_id": format!("talk-{n}"),
            })
        })
        .collect();
    let file = home.join("workspaces.json");
    let saved = json!({
        "version": 1, "selected": 0, "inspector_open": true,
        "workspaces": [{ "name": "home", "folder": null, "selected": 0, "tabs": tabs }],
    });
    std::fs::write(&file, saved.to_string()).unwrap();
    let script = format!(
        r#"mkdir -p {s}; printf '{{"sessionId":"%s"}}' "$(basename "$PWD")" > {s}/$$.tmp
mv {s}/$$.tmp {s}/$$.json; printf '\033]7501;state=working:app=claude-code\033\\'
while read x; do [ "$x" = end ] && break; done"#,
        s = home.join(".claude/sessions").display()
    );
    let launch = move || {
        Ok(Launch {
            options: sh(&script),
            fallback: false,
        })
    };
    let mut window = Window::keeping(launch, file);
    window.resize(1280., 800.);
    window
}

#[test]
fn a_conversation_that_was_looked_at_keeps_only_its_numbers() {
    let scratch = Scratch::new("window-memory");
    let home = scratch.0.clone();
    std::env::set_var("HOME", &home);
    std::env::remove_var("CLAUDE_CONFIG_DIR");
    rusterm::use_context_folders(&home);
    let talks = home.join(".claude/projects/-work");
    std::fs::create_dir_all(&talks).unwrap();
    let mut window = window(&home);
    // Both tabs run before anything is counted: a terminal has memory of its own.
    for n in 0..TABS {
        window.press(&format!("session-{n}"));
        window.wait("Claude in the tab", |w| w.has("inspector-status"));
    }
    let mut held = Vec::new();
    for n in 0..TABS {
        window.press(&format!("session-{n}"));
        // After the start, as Claude writes it.
        std::fs::write(talks.join(format!("talk-{n}.jsonl")), conversation()).unwrap();
        window.wait("the tokens of the conversation", |w| {
            w.has("inspector-tokens")
        });
        held.push(heap::held());
    }
    // The first one also has what the window makes once.
    let more = held[1].saturating_sub(held[0]);
    assert!(
        more < MOST,
        "one more conversation of {FILE} bytes keeps {more} bytes: {held:?}"
    );
}
