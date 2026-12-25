//! The recordings of Hangar 0.6.2 and of the background program 0.3.0 can be
//! read, and say what the table "Why the old file is set aside" of
//! `docs/rename.md` says. A change of the table or a new recording that says
//! something else fails here.

#[path = "support/home.rs"]
mod home;

use std::fs;
use std::path::Path;

use serde_json::Value;

const VERSIONS: [&str; 2] = ["0.3.0", "0.6.2"];

fn repo() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn read(version: &str, name: &str) -> Value {
    let path = repo()
        .join("tests/fixtures/rename/recorded")
        .join(version)
        .join(format!("{name}.json"));
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn field(version: &str, runs: &str, file: &str) -> Value {
    read(version, &format!("{version}-daemon-{runs}-file-{file}"))
}

fn after(record: &Value, name: &str) -> u64 {
    record["file_after"][name].as_u64().unwrap()
}

#[test]
fn every_recording_can_be_read() {
    for version in VERSIONS {
        let folder = repo().join("tests/fixtures/rename/recorded").join(version);
        let mut found = 0;
        for entry in fs::read_dir(folder).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            read(version, name.strip_suffix(".json").unwrap());
            found += 1;
        }
        assert!(found >= 20, "{version}: only {found} recordings");
    }
}

#[test]
fn the_table_of_the_design_still_says_this() {
    let design = fs::read_to_string(repo().join("docs/rename.md")).unwrap();
    for words in [
        "| Hangar 0.6.2 is opened | Old file in its place | Old file set aside |",
        "| Old hangard runs with tabs | Attaches to the running tabs |",
        "Types no `--resume`",
        "Pins and tab settings are missing",
        "types `claude --resume` in **each** tab with a saved id",
        "One empty tab, and it writes a new default `workspaces.json`",
    ] {
        assert!(
            design.contains(words),
            "docs/rename.md no longer says {words}"
        );
    }
}

#[test]
fn with_the_old_program_running_the_window_types_no_resume() {
    for version in VERSIONS {
        let whole = field(version, "runs", "in-place");
        assert_eq!(whole["resume_typed"], 0, "{version}");
        for name in ["tabs", "pinned_tabs", "claude_ids", "tab_settings"] {
            assert_eq!(
                whole["file_after"][name], whole["file_before"][name],
                "{version} {name}"
            );
        }
        for file in ["set-aside", "missing"] {
            let record = field(version, "runs", file);
            assert_eq!(record["resume_typed"], 0, "{version} {file}");
            // Incomplete: the tabs and ids are there, pins and settings not.
            assert_eq!(after(&record, "tabs"), 40, "{version} {file}");
            assert_eq!(after(&record, "claude_ids"), 30, "{version} {file}");
            for name in ["pinned_tabs", "pinned_workspaces", "tab_settings"] {
                assert_eq!(after(&record, name), 0, "{version} {file} {name}");
            }
        }
    }
}

#[test]
fn without_the_old_program_each_saved_id_is_resumed_or_the_window_is_empty() {
    for version in VERSIONS {
        let record = field(version, "stopped", "in-place");
        assert_eq!(record["resume_typed"], 30, "{version}");
        assert_eq!(record["resume_typed_for_saved_ids"], 30, "{version}");
        assert_eq!(record["resume_typed_twice"], 0, "{version}");
        for file in ["set-aside", "missing"] {
            let record = field(version, "stopped", file);
            assert_eq!(record["resume_typed"], 0, "{version} {file}");
            assert_eq!(after(&record, "tabs"), 1, "{version} {file}");
            assert_eq!(after(&record, "claude_ids"), 0, "{version} {file}");
        }
    }
}
