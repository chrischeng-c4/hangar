//! `tests/fixtures/rename/compare.py` says what a move changed: tabs, pins,
//! order, workspaces, settings and conversation ids of the saved file, and
//! each conversation that was resumed twice or while it was still open.

#[path = "support/home.rs"]
mod home;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{json, Value};

fn before() -> Value {
    json!({
        "version": 1,
        "selected": 1,
        "font_size": 14.0,
        "workspaces": [
            {"name": "atlas", "folder": "/w/atlas", "selected": 0, "pinned": true, "tabs": [
                {"tab_id": "t1", "folder": "/w/a", "pinned": true,
                 "claude_session_id": "x1", "session_name": "one",
                 "features": {"auto_nudge": "on"}},
                {"tab_id": "t2", "folder": "/w/b", "claude_session_id": "x2"},
                {"tab_id": "t3", "folder": "/w/c"}
            ]},
            {"name": "beacon", "folder": "/w/beacon", "selected": 0, "tabs": [
                {"tab_id": "t4", "folder": "/w/d"}
            ]}
        ]
    })
}

fn moved() -> Value {
    let mut after = before();
    after["version"] = json!(2);
    // The profile that the app has when the file names none.
    after["profile"] = serde_json::to_value(rusterm::profiles::Profile::default()).unwrap();
    // The move writes each saved id as waiting id too.
    after["workspaces"][0]["tabs"][0]["waiting_claude_session_id"] = json!("x1");
    after
}

struct Run {
    code: Option<i32>,
    status: bool,
    said: String,
}

fn compare(before: &Value, after: &Value, more: &[(&str, Value)]) -> Run {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let folder = std::env::temp_dir().join(format!(
        "rt-compare-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&folder).unwrap();
    let write = |name: &str, value: &Value| -> PathBuf {
        let path = folder.join(name);
        fs::write(&path, value.to_string()).unwrap();
        path
    };
    let mut command = Command::new("/usr/bin/python3");
    command
        .args(["-I", "-B"])
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rename/compare.py"))
        .arg(write("before.json", before))
        .arg(write("after.json", after));
    for (option, value) in more {
        command.arg(option).arg(write(&option[2..], value));
    }
    let output = command.output().unwrap();
    fs::remove_dir_all(&folder).unwrap();
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !said.contains("Traceback") && !said.contains("can't open"),
        "{said}"
    );
    Run {
        code: output.status.code(),
        status: output.status.success(),
        said,
    }
}

fn differs(change: impl FnOnce(&mut Value), words: &[&str]) {
    let mut after = moved();
    change(&mut after);
    let run = compare(&before(), &after, &[]);
    assert!(!run.status, "not seen: {words:?}");
    for word in words {
        assert!(run.said.contains(word), "{word} is not in:\n{}", run.said);
    }
}

#[test]
fn a_moved_file_with_the_same_content_is_the_same() {
    let run = compare(&before(), &moved(), &[]);
    assert!(run.status, "{}", run.said);
}

#[test]
fn a_lost_tab_a_pin_and_an_order_are_differences() {
    differs(
        |a| {
            a["workspaces"][0]["tabs"].as_array_mut().unwrap().remove(2);
        },
        &["atlas", "t3"],
    );
    differs(
        |a| a["workspaces"][0]["tabs"][0]["pinned"] = json!(false),
        &["t1", "pinned"],
    );
    differs(
        |a| {
            a["workspaces"][0]["tabs"]
                .as_array_mut()
                .unwrap()
                .swap(1, 2)
        },
        &["atlas", "order"],
    );
    differs(
        |a| a["workspaces"].as_array_mut().unwrap().swap(0, 1),
        &["workspaces", "order"],
    );
    differs(
        |a| a["workspaces"][0]["pinned"] = json!(false),
        &["atlas", "pinned"],
    );
}

#[test]
fn a_setting_a_name_and_a_folder_are_differences() {
    differs(
        |a| {
            a["workspaces"][0]["tabs"][0]
                .as_object_mut()
                .unwrap()
                .remove("features");
        },
        &["t1", "features"],
    );
    differs(
        |a| a["workspaces"][0]["tabs"][0]["session_name"] = json!("other"),
        &["t1", "session_name"],
    );
    differs(
        |a| a["workspaces"][0]["tabs"][1]["folder"] = json!("/w/z"),
        &["t2", "folder"],
    );
    differs(|a| a["font_size"] = json!(12.0), &["font_size"]);
    differs(
        |a| a["workspaces"][1]["folder"] = json!("/w/z"),
        &["beacon", "folder"],
    );
}

#[test]
fn an_id_has_to_be_kept() {
    differs(
        |a| {
            a["workspaces"][0]["tabs"][1]
                .as_object_mut()
                .unwrap()
                .remove("claude_session_id");
        },
        &["t2", "x2"],
    );
    let mut waiting = moved();
    let tab = waiting["workspaces"][0]["tabs"][1].as_object_mut().unwrap();
    tab.remove("claude_session_id");
    tab.insert("waiting_claude_session_id".into(), json!("x2"));
    let run = compare(&before(), &waiting, &[]);
    assert!(run.status, "a waiting id keeps it: {}", run.said);
}

#[test]
fn the_end_of_a_chain_keeps_the_conversation() {
    let mut after = moved();
    after["workspaces"][0]["tabs"][1]["claude_session_id"] = json!("y2");
    assert!(!compare(&before(), &after, &[]).status);
    let run = compare(&before(), &after, &[("--chains", json!({"x2": "y2"}))]);
    assert!(run.status, "{}", run.said);
}

#[test]
fn a_tab_without_an_id_of_its_own_is_matched_by_its_place() {
    let (mut old, mut new) = (before(), moved());
    for file in [&mut old, &mut new] {
        for workspace in file["workspaces"].as_array_mut().unwrap() {
            for tab in workspace["tabs"].as_array_mut().unwrap() {
                tab.as_object_mut().unwrap().remove("tab_id");
            }
        }
    }
    new["workspaces"][0]["tabs"][2]["tab_id"] = json!("made-by-the-new-app");
    let run = compare(&old, &new, &[]);
    assert!(run.status, "{}", run.said);
}

#[test]
fn a_waiting_id_has_to_be_kept() {
    let mut old = before();
    old["workspaces"][0]["tabs"][2]["waiting_claude_session_id"] = json!("w3");
    let mut new = moved();
    new["workspaces"][0]["tabs"][2]["waiting_claude_session_id"] = json!("w3");
    assert!(compare(&old, &new, &[]).status);
    for other in [json!(null), json!("another")] {
        new["workspaces"][0]["tabs"][2]["waiting_claude_session_id"] = other;
        let run = compare(&old, &new, &[]);
        assert!(!run.status && run.said.contains("w3"), "{}", run.said);
    }
    // A waiting id that no saved id explains.
    differs(
        |a| a["workspaces"][0]["tabs"][2]["waiting_claude_session_id"] = json!("z9"),
        &["t3", "z9"],
    );
}

#[test]
fn a_field_that_nobody_listed_is_a_difference() {
    differs(|a| a["window_width"] = json!(900), &["window_width"]);
    differs(
        |a| a["workspaces"][0]["color"] = json!("red"),
        &["atlas", "color"],
    );
    differs(
        |a| a["workspaces"][0]["tabs"][1]["zoomed"] = json!(false),
        &["t2", "zoomed"],
    );
    differs(
        |a| a["profile"]["compact"] = json!(true),
        &["profile", "compact"],
    );
    let mut new = moved();
    new["workspaces"][0]["tabs"][1]["last_status"] = json!("idle");
    new["workspaces"][0]["tabs"][1]["resume_pending"] = json!(true);
    let run = compare(&before(), &new, &[]);
    assert!(run.status, "state of the run may differ: {}", run.said);
}

#[test]
fn two_tabs_with_one_id_are_a_difference() {
    differs(
        |a| a["workspaces"][1]["tabs"][0]["tab_id"] = json!("t1"),
        &["duplicate", "t1"],
    );
}

#[test]
fn tabs_without_ids_that_changed_places_are_seen_by_any_field() {
    let (mut old, mut new) = (before(), moved());
    for file in [&mut old, &mut new] {
        let tabs = file["workspaces"][0]["tabs"].as_array_mut().unwrap();
        for tab in tabs.iter_mut() {
            tab.as_object_mut().unwrap().remove("tab_id");
        }
        tabs[1] = json!({"folder": "/w/s", "zoomed": 1});
        tabs[2] = json!({"folder": "/w/s", "zoomed": 2});
    }
    new["workspaces"][0]["tabs"]
        .as_array_mut()
        .unwrap()
        .swap(1, 2);
    let run = compare(&old, &new, &[]);
    assert!(!run.status && run.said.contains("zoomed"), "{}", run.said);
}

#[test]
fn a_log_that_says_nothing_is_an_error_and_no_difference() {
    let run = |log: Value| compare(&before(), &moved(), &[("--starts", log)]);
    for log in [
        json!([{"pid": 9, "session": "x1", "open": []}]),
        json!([{"pid": 9, "resume": "x1", "session": "x1"}]),
        json!([]),
    ] {
        let said = run(log.clone());
        assert_eq!(said.code, Some(2), "{log}: {}", said.said);
    }
    let folder = std::env::temp_dir();
    let missing = Command::new("/usr/bin/python3")
        .args(["-I", "-B"])
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rename/compare.py"))
        .args([folder.join("rt-none-a.json"), folder.join("rt-none-b.json")])
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(2), "{missing:?}");
    assert!(!String::from_utf8_lossy(&missing.stderr).contains("Traceback"));
}

fn start(resume: &str, open: &[u32]) -> Value {
    json!({"pid": 9, "resume": resume, "session": resume, "open": open})
}

#[test]
fn each_conversation_is_resumed_once_and_never_while_it_is_open() {
    let starts = |list: Vec<Value>| [("--starts", Value::Array(list))];
    let run = compare(
        &before(),
        &moved(),
        &starts(vec![start("x1", &[]), start("x2", &[])]),
    );
    assert!(run.status, "{}", run.said);
    let twice = compare(
        &before(),
        &moved(),
        &starts(vec![start("x1", &[]), start("x1", &[])]),
    );
    assert!(!twice.status && twice.said.contains("x1"), "{}", twice.said);
    let open = compare(&before(), &moved(), &starts(vec![start("x2", &[41])]));
    assert!(!open.status && open.said.contains("x2"), "{}", open.said);
}

#[test]
fn every_conversation_that_must_be_resumed_was() {
    let resumed = [
        ("--starts", json!([start("x1", &[])])),
        ("--resumed", json!(["x1", "x2"])),
    ];
    let run = compare(&before(), &moved(), &resumed);
    assert!(!run.status && run.said.contains("x2"), "{}", run.said);
}
