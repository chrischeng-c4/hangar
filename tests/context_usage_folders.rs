//! A window that no program gave the folders of the context usage (#209)
//! leaves those of the user alone (#183). Every other window test is one.

mod support;

use std::fs;
use std::time::{Duration, SystemTime};

use support::{Scratch, Window};

#[test]
fn a_window_without_the_folders_reads_and_removes_nothing() {
    let home = Scratch::new("context-folders");
    // The only test of this program, so nothing else reads it meanwhile.
    std::env::set_var("HOME", &home.0);
    std::env::remove_var("RUSTERM_CLAUDE_SETTINGS");
    let claude = home.folder(".claude");
    fs::write(
        claude.join("settings.json"),
        r#"{"statusLine":{"type":"command","command":"mine","padding":3}}"#,
    )
    .unwrap();
    let records = home.0.join("Library/Application Support/rusterm/context");
    fs::create_dir_all(&records).unwrap();
    let record = records.join("00000000-0000-4000-8000-000000000001.json");
    fs::write(&record, r#"{"session_id":"s"}"#).unwrap();
    let old = SystemTime::now() - Duration::from_secs(60 * 24 * 60 * 60);
    fs::File::options()
        .write(true)
        .open(&record)
        .unwrap()
        .set_modified(old)
        .unwrap();

    let mut window = Window::sh("echo \"settings=[$RUSTERM_CLAUDE_SETTINGS]\"; read x");
    window.see("settings=[]");
    window.wakes_within(Duration::from_millis(500));
    assert!(record.is_file(), "the record of a tab of the user is gone");
}
