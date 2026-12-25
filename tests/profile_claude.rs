//! The Claude Code sessions of two profiles: each tab keeps and resumes its own,
//! from its own Claude folder. No `claude` is started: the shells are scripts
//! that write the session file as it does, and echo what is typed.

#[path = "support/home.rs"]
mod home;

use std::path::Path;
use std::time::{Duration, Instant};

use rusterm::daemon::DaemonServer;
use serde_json::{json, Value};
use weave_desktop::testing::Harness;

#[path = "profile_claude_common/mod.rs"]
mod common;
use common::*;

#[test]
fn each_profile_keeps_the_claude_session_of_its_own_tab() {
    let (folder, file, socket) = scratch("keep");
    std::fs::write(&file, saved(&folder, "keep", false, false).to_string()).unwrap();
    let server = DaemonServer::start(&socket).unwrap();
    let mut window = open(&file, &socket, &agent("keep"));
    select_work(&mut window);
    let both = both("keep");
    wait(&mut window, "both session ids in the file", |_| {
        claude_ids(&file) == both
    });
    // Later passes of the scan must not take either of them away.
    let until = Instant::now() + Duration::from_millis(3000);
    while Instant::now() < until {
        window.draw();
        let _ = window.take_wake(Duration::from_millis(100));
    }
    press(&mut window, "profile-menu-button");
    press(&mut window, "profile-pick-0");
    wait(&mut window, "both ids still", |_| claude_ids(&file) == both);
    drop(window);
    server.state().shutdown();
}

#[test]
fn each_profile_resumes_its_own_claude_session() {
    let (folder, file, socket) = scratch("resume");
    std::fs::write(&file, saved(&folder, "resume", true, false).to_string()).unwrap();
    let (default, work) = conversations("resume");
    let server = DaemonServer::start(&socket).unwrap();
    // Claude writes its file once it was asked for. A file from before says that
    // the conversation runs in the tab already, and then no line is typed (#217).
    let script = format!("read line; echo \"got:$line\"\n{}", agent("resume"));
    let mut window = open(&file, &socket, &script);
    let line = format!("got:claude --resume {default}");
    wait(&mut window, "the Default resume", |w| {
        texts(w).contains(&line)
    });
    select_work(&mut window);
    let line = format!("got:\"$RUSTERM_CLAUDE\" --resume {work}");
    wait(&mut window, "the Work resume", |w| texts(w).contains(&line));
    drop(window);
    server.state().shutdown();
}

#[test]
fn the_inspector_lists_and_starts_from_the_profiles_own_claude_folder() {
    let (folder, file, socket) = scratch("recent");
    let project: String = folder
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    for (profile, id, title) in [
        ("default", "aaa-1", "default-title"),
        (WORK, "bbb-2", "work-title"),
    ] {
        let dir = config(profile).join("projects").join(&project);
        std::fs::create_dir_all(&dir).unwrap();
        let lines = format!(
            "{}\n{}\n",
            json!({ "type": "user", "cwd": folder }),
            json!({ "type": "custom-title", "customTitle": title })
        );
        std::fs::write(dir.join(format!("{id}.jsonl")), lines).unwrap();
    }
    std::fs::write(&file, saved(&folder, "recent", false, true).to_string()).unwrap();
    let server = DaemonServer::start(&socket).unwrap();
    // A shell that marks its prompt, so that the buttons work.
    let mut window = open(
        &file,
        &socket,
        r"printf '$ \033]133;B\007'; while read line; do :; done",
    );
    wait(&mut window, "the Default session", |w| {
        name_of(w, "inspector-resume-0").contains("default-title")
    });
    select_work(&mut window);
    wait(&mut window, "the Work session", |w| {
        name_of(w, "inspector-resume-0").contains("work-title")
    });
    assert!(!window.runtime().dom().by_id("inspector-resume-1").is_some());
    let command = name_of(&window, "inspector-start-command");
    assert!(command.starts_with("\"$RUSTERM_CLAUDE\""), "{command}");
    drop(window);
    server.state().shutdown();
}

#[test]
fn a_reattach_keeps_the_tab_ids_of_every_profile() {
    let (folder, file, socket) = scratch("ids");
    let mut start = saved(&folder, "ids", false, false);
    start["workspaces"][0]["tabs"][0]["tab_id"] = json!("11111111-1111-4111-8111-111111111111");
    start["inactive"][0]["workspaces"][0]["tabs"][0]["tab_id"] =
        json!("22222222-2222-4222-8222-222222222222");
    std::fs::write(&file, start.to_string()).unwrap();
    let server = DaemonServer::start(&socket).unwrap();
    let both = both("ids");
    let mut window = open(&file, &socket, &agent("ids"));
    select_work(&mut window);
    wait(&mut window, "both sessions", |_| claude_ids(&file) == both);
    drop(window);
    let mut window = open(&file, &socket, &agent("ids"));
    wait(&mut window, "the Work tab again", |w| {
        texts(w).contains("ready")
    });
    press(&mut window, "profile-menu-button");
    press(&mut window, "profile-pick-0");
    wait(&mut window, "the Default tab again", |w| {
        texts(w).contains("ready")
    });
    let read = || -> Value { serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap() };
    wait(&mut window, "Default saved as selected", |_| {
        read()["profile"]["id"] == "default"
    });
    let tabs = |value: &Value| value["workspaces"][0]["tabs"].clone();
    let value = read();
    assert_eq!(value["profile"]["id"], "default");
    assert_eq!(tabs(&value).as_array().unwrap().len(), 1);
    assert_eq!(
        tabs(&value)[0]["tab_id"],
        "11111111-1111-4111-8111-111111111111"
    );
    let work = tabs(&value["inactive"][0]);
    assert_eq!(work.as_array().unwrap().len(), 1);
    assert_eq!(work[0]["tab_id"], "22222222-2222-4222-8222-222222222222");
    assert_eq!(server.state().hello_info().session_count, 2);
    drop(window);
    server.state().shutdown();
}

/// Sends one request of an external client, and keeps the window drawing
/// while it waits for the answer.
fn rpc(window: &mut Harness, socket: &Path, method: &str, params: Value) -> Result<Value, String> {
    let control = home().join(format!(
        "c-{}.sock",
        socket.file_stem().unwrap().to_string_lossy()
    ));
    let method = method.to_owned();
    let client =
        std::thread::spawn(move || rusterm::control::send_request(&control, &method, params));
    while !client.is_finished() {
        window.draw();
        let _ = window.take_wake(Duration::from_millis(20));
    }
    window.draw();
    client.join().unwrap()
}

#[test]
fn an_external_client_reaches_a_tab_of_another_profile_by_its_id() {
    const TAB: &str = "33333333-3333-4333-8333-333333333333";
    let (folder, file, socket) = scratch("control");
    let mut start = saved(&folder, "control", false, false);
    start["inactive"][0]["workspaces"][0]["tabs"][0]["tab_id"] = json!(TAB);
    std::fs::write(&file, start.to_string()).unwrap();
    let server = DaemonServer::start(&socket).unwrap();
    let mut window = open(&file, &socket, &agent("control"));
    wait(&mut window, "the Default tab", |w| {
        texts(w).contains("ready")
    });

    // The Work tab has no shell yet. It gets one of its own profile.
    rpc(
        &mut window,
        &socket,
        "tab.send",
        json!({"target": TAB, "text": "one"}),
    )
    .unwrap();
    let status = rpc(
        &mut window,
        &socket,
        "tab.status",
        json!({"session_id": TAB}),
    )
    .unwrap();
    assert_eq!(status["profile_id"], WORK, "{status}");
    assert_eq!(status["auth_source"], "oauth", "{status}");
    let number = status["session_id"].as_u64().expect("a shell");
    wait(&mut window, "its session file", |_| {
        std::fs::read_dir(config(WORK).join("sessions")).is_ok_and(|mut dir| dir.next().is_some())
    });
    let deadline = Instant::now() + PATIENCE;
    loop {
        let read = rpc(&mut window, &socket, "tab.read", json!({"session_id": TAB})).unwrap();
        if read["text"].as_str().unwrap().contains("got:one") {
            break;
        }
        assert!(Instant::now() < deadline, "{read}");
    }
    // A number stays in the selected profile.
    assert!(rpc(
        &mut window,
        &socket,
        "tab.read",
        json!({"session_id": number})
    )
    .is_err());
    let current = rpc(&mut window, &socket, "profile.current", json!({})).unwrap();
    assert_eq!(current["profile_id"], "default", "the window stays");
    rpc(
        &mut window,
        &socket,
        "tab.focus",
        json!({"session_id": TAB}),
    )
    .unwrap();
    let current = rpc(&mut window, &socket, "profile.current", json!({})).unwrap();
    assert_eq!(current["profile_id"], WORK, "focus shows the tab");
    drop(window);
    server.state().shutdown();
}

#[test]
fn output_right_after_a_reattach_takes_no_saved_id_away() {
    let (folder, file, socket) = scratch("noisy");
    std::fs::write(&file, saved(&folder, "noisy", false, false).to_string()).unwrap();
    let server = DaemonServer::start(&socket).unwrap();
    let both = both("noisy");
    // A Claude that goes on printing.
    let noisy = agent("noisy").replace(
        "while read line; do echo \"got:$line\"; done",
        "while :; do echo tick; sleep 0.1; done",
    );
    assert!(noisy.contains("echo tick"));
    let mut window = open(&file, &socket, &noisy);
    select_work(&mut window);
    wait(&mut window, "both sessions", |_| claude_ids(&file) == both);
    drop(window);

    // Attaching asks for the two shells one after the other, and the scan of
    // the second comes up to a second later. Their output does not wait.
    let mut window = open(&file, &socket, &noisy);
    let until = Instant::now() + Duration::from_secs(3);
    while Instant::now() < until {
        window.draw();
        assert_eq!(claude_ids(&file), both, "a saved id was taken away");
        let _ = window.take_wake(Duration::from_millis(20));
    }
    drop(window);
    server.state().shutdown();
}
