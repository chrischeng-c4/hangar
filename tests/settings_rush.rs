//! The line "Rush" of the App settings, in a window. The Rush that is asked is
//! a stand-in. The tests of the line "Rush daemon" are in `src/build_info.rs`.

mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use support::slow_app::{command, empty_home, wait, App};
use support::Scratch;
use weave_desktop::testing::Harness;

fn answers(program: &Path, script: &str) {
    // A complete file takes its place, so none is run half written.
    let new = program.with_extension("new");
    fs::write(&new, format!("#!/bin/sh\n{script}\n")).expect("a program");
    fs::set_permissions(&new, fs::Permissions::from_mode(0o755)).expect("a mode");
    fs::rename(&new, program).expect("a program");
}

fn versions(harness: &Harness) -> String {
    let nodes = harness.runtime().snapshot().dom.nodes;
    format!("{nodes:?}")
}

#[test]
fn a_rush_that_is_late_is_unavailable_and_the_next_look_has_its_version() {
    empty_home();
    let scratch = Scratch::new("settings-rush");
    let program = scratch.folder("bin").join("rush");
    // This is the only test of this file, so nothing reads the variable now.
    std::env::set_var("RUSTERM_SHELL", &program);
    answers(&program, "exec sleep 5");

    let mut app = App::open("settings-rush");
    command(&mut app.harness, ",", false);
    assert!(versions(&app.harness).contains("Checking…"));
    wait(&mut app.harness, "the late answer", |h| {
        let shown = versions(h);
        !shown.contains("Checking…") && shown.contains("unavailable")
    });

    // On a busy machine this one can be late too, so it is asked again.
    answers(&program, "echo rush 7.8.9");
    for _ in 0..20 {
        let runtime = app.harness.runtime_mut();
        runtime.activate("app-settings-close").expect("a press");
        app.harness.draw();
        command(&mut app.harness, ",", false);
        wait(&mut app.harness, "an answer", |h| {
            !versions(h).contains("Checking…")
        });
        if versions(&app.harness).contains("7.8.9") {
            return;
        }
    }
    panic!("no version: {}", versions(&app.harness));
}
