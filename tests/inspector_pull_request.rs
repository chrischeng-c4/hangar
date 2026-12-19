//! The pull request line of the Tab Inspector in the window (issue 65). A
//! stub `gh` on `PATH` answers, and no test makes a network request.

mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use hangar::Launch;
use serde_json::{json, Value};
use support::{sh, Scratch, Window};

const WIDE: (f32, f32) = (1280., 800.);

const GH_FOUND: &str = r#"[{"number":65,"title":"Inspector: show the pull request","url":"https://github.com/owner/repo/pull/65","reviewDecision":"APPROVED","statusCheckRollup":[{"__typename":"CheckRun","status":"COMPLETED","conclusion":"SUCCESS"}]}]"#;

fn report(body: &str) -> String {
    format!("printf '\\033]7501;{body}\\033\\\\'")
}

fn saved(folder: &Path) -> Value {
    json!({
        "version": 1,
        "selected": 0,
        "workspaces": [{
            "name": "home",
            "folder": null,
            "selected": 0,
            "tabs": [{ "folder": folder.to_str().unwrap() }],
        }],
    })
}

fn keeping(file: &Path, script: &str) -> Window {
    let script = script.to_owned();
    let mut window = Window::keeping(
        move || {
            Ok(Launch {
                options: sh(&script),
                fallback: false,
            })
        },
        file.to_path_buf(),
    );
    window.resize(WIDE.0, WIDE.1);
    window
}

/// A folder that git reads as a checkout of `main` on GitHub. No git program runs.
fn checkout(folder: &Path) {
    let git = folder.join(".git");
    std::fs::create_dir_all(&git).unwrap();
    std::fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(
        git.join("config"),
        "[remote \"origin\"]\n\turl = https://github.com/owner/repo.git\n",
    )
    .unwrap();
}

#[test]
fn an_agent_tab_shows_the_pull_request_from_gh() {
    let scratch = Scratch::new("pr-line");
    let root: PathBuf = std::fs::canonicalize(&scratch.0).unwrap();

    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let gh = bin.join("gh");
    std::fs::write(&gh, format!("#!/bin/sh\nprintf '%s' '{GH_FOUND}'\n")).unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var("PATH").unwrap_or_default();
    std::env::set_var("PATH", format!("{}:{path}", bin.display()));

    let repo = root.join("repo");
    checkout(&repo);
    let file = root.join("workspaces.json");
    std::fs::write(&file, serde_json::to_vec(&saved(&repo)).unwrap()).unwrap();

    let agent = report("state=working:app=claude-code");
    let mut window = keeping(&file, &format!("stty -echo; {agent}; read a"));
    window.press("inspector-toggle-btn");
    window.wait("the pull request line", |w| w.has("inspector-pr-line"));

    let name = window.name("inspector-pr-line");
    assert!(name.contains("#65"), "{name}");
    assert!(name.contains("open in the browser"), "{name}");
    let texts = window.texts();
    assert!(texts.contains("PULL REQUEST"), "{texts}");
    assert!(texts.contains("Checks passing · Approved"), "{texts}");
}
