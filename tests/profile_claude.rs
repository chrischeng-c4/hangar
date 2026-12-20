//! The Claude Code sessions of two profiles: each tab keeps and resumes its own,
//! from its own Claude folder. No `claude` is started: the shells are scripts
//! that write the session file as it does, and echo what is typed.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use hangar::daemon::DaemonServer;
use hangar::terminal::SpawnOptions;
use hangar::Launch;
use serde_json::{json, Value};
use surface_app::Event;
use surface_platform::Clipboard;
use weave_desktop::testing::Harness;

const WORK: &str = "cccccccccccccccccccccccccccccccc";
const PATIENCE: Duration = Duration::from_secs(20);

/// One home for the whole test program, so that nothing reads or writes the
/// real one.
fn home() -> &'static PathBuf {
    static HOME: OnceLock<PathBuf> = OnceLock::new();
    HOME.get_or_init(|| {
        let home = PathBuf::from(format!("/tmp/hg-pc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let home = home.canonicalize().unwrap();
        std::env::set_var("HOME", &home);
        std::env::set_var("HANGAR_SOCKET", home.join("ctl.sock"));
        std::env::remove_var("CLAUDE_CONFIG_DIR");
        home
    })
}

fn config(profile: &str) -> PathBuf {
    if profile == "default" {
        home().join(".claude")
    } else {
        home().join(".hangar/profiles").join(profile).join("claude")
    }
}

/// A saved file with one tab in `Default` and one in `Work`.
fn saved(folder: &Path, ids: bool, inspector: bool) -> Value {
    let tab = |auth: Option<&str>, id: &str| {
        let mut tab = json!({ "folder": folder });
        if let Some(auth) = auth {
            tab["auth_source"] = json!(auth);
        }
        if ids {
            tab["claude_session_id"] = json!(id);
        }
        tab
    };
    let desk = |tab: Value| {
        json!({
            "selected": 0,
            "workspaces": [{ "name": "home", "folder": folder, "selected": 0, "tabs": [tab] }],
        })
    };
    let mut file = desk(tab(None, "sess-default"));
    let mut work = desk(tab(Some("oauth"), &format!("sess-{WORK}")));
    work["profile"] = json!({ "id": WORK, "name": "Work", "source": "oauth", "configured": true });
    file["version"] = json!(2);
    file["inactive"] = json!([work]);
    file["profile_index"] = json!(0);
    file["inspector_open"] = json!(inspector);
    file
}

fn open(file: &Path, socket: &Path, script: &str) -> Harness {
    let (file, socket, script) = (file.to_owned(), socket.to_owned(), script.to_owned());
    let control = home().join(format!(
        "c-{}.sock",
        socket.file_stem().unwrap().to_string_lossy()
    ));
    let mut window = Harness::open(1280., 800., move |wake| {
        hangar::live_app_with_daemon_and_control(
            move || wake.wake(),
            move || {
                Ok(Launch {
                    options: SpawnOptions::new("/bin/sh", "/")
                        .args(["-c", script.as_str()])
                        .env("PATH", "/usr/bin:/bin"),
                    fallback: false,
                })
            },
            Clipboard::memory(),
            Some(file.clone()),
            Arc::new(hangar::notify::NoopNotifier),
            socket.clone(),
            Some(control.clone()),
        )
    });
    window.draw();
    window.draw();
    window
}

fn wait(window: &mut Harness, what: &str, done: impl Fn(&Harness) -> bool) {
    let deadline = Instant::now() + PATIENCE;
    loop {
        window.draw();
        if done(window) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "no {what}; texts:\n{}",
            texts(window)
        );
        let _ = window.take_wake(Duration::from_millis(50));
    }
}

fn texts(window: &Harness) -> String {
    let dom = window.runtime().dom();
    let mut stack = vec![dom.by_id("window").expect("window node")];
    let mut out = String::new();
    while let Some(node) = stack.pop() {
        let data = dom.get(node).unwrap();
        out.push_str(data.name());
        out.push('\n');
        if let Some(grid) = data.cell_grid_value() {
            out.push_str(&grid.text());
        }
        stack.extend(dom.children(node));
    }
    out
}

fn name_of(window: &Harness, id: &str) -> String {
    let dom = window.runtime().dom();
    dom.by_id(id)
        .map(|node| dom.get(node).unwrap().name().to_owned())
        .unwrap_or_default()
}

fn press(window: &mut Harness, id: &str) {
    wait(window, id, |w| w.runtime().dom().by_id(id).is_some());
    let node = window.runtime().dom().by_id(id).unwrap();
    let area = window.runtime().computed().unwrap().nodes[node.index()].bounds;
    let (x, y) = (area.x + area.width / 2., area.y + area.height / 2.);
    window
        .runtime_mut()
        .dispatch(Event::PointerDown { x, y })
        .unwrap();
    window.draw();
    window
        .runtime_mut()
        .dispatch(Event::PointerUp { x, y })
        .unwrap();
    window.draw();
}

fn select_work(window: &mut Harness) {
    press(window, "profile-menu-button");
    press(window, "profile-pick-1");
}

fn claude_ids(file: &Path) -> (Value, Value) {
    let value: Value = std::fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let id = |desk: &Value| desk["workspaces"][0]["tabs"][0]["claude_session_id"].clone();
    let shown = id(&value);
    let other = id(&value["inactive"][0]);
    if value["profile"]["id"] == WORK {
        (other, shown)
    } else {
        (shown, other)
    }
}

fn scratch(name: &str) -> (PathBuf, PathBuf, PathBuf) {
    let root = home().join(name);
    let folder = root.join("project");
    std::fs::create_dir_all(&folder).unwrap();
    let socket = home().join(format!("{name}.sock"));
    (folder, root.join("workspaces.json"), socket)
}

/// Writes its session file as Claude Code does, then echoes its input.
const AGENT: &str = r#"d="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/sessions"
mkdir -p "$d"
printf '{"sessionId":"sess-%s"}' "$HANGAR_PROFILE_ID" > "$d/$$.json"
echo ready
while read line; do echo "got:$line"; done"#;

#[test]
fn each_profile_keeps_the_claude_session_of_its_own_tab() {
    let (folder, file, socket) = scratch("keep");
    std::fs::write(&file, saved(&folder, false, false).to_string()).unwrap();
    let server = DaemonServer::start(&socket).unwrap();
    let mut window = open(&file, &socket, AGENT);
    select_work(&mut window);
    let both = (json!("sess-default"), json!(format!("sess-{WORK}")));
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
    std::fs::write(&file, saved(&folder, true, false).to_string()).unwrap();
    let server = DaemonServer::start(&socket).unwrap();
    let mut window = open(&file, &socket, AGENT);
    wait(&mut window, "the Default resume", |w| {
        texts(w).contains("got:claude --resume sess-default")
    });
    select_work(&mut window);
    let line = format!("got:\"$HANGAR_CLAUDE\" --resume sess-{WORK}");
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
    std::fs::write(&file, saved(&folder, false, true).to_string()).unwrap();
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
    assert!(command.starts_with("\"$HANGAR_CLAUDE\""), "{command}");
    drop(window);
    server.state().shutdown();
}

#[test]
fn a_reattach_keeps_the_tab_ids_of_every_profile() {
    let (folder, file, socket) = scratch("ids");
    let mut start = saved(&folder, false, false);
    start["workspaces"][0]["tabs"][0]["tab_id"] = json!("11111111-1111-4111-8111-111111111111");
    start["inactive"][0]["workspaces"][0]["tabs"][0]["tab_id"] =
        json!("22222222-2222-4222-8222-222222222222");
    std::fs::write(&file, start.to_string()).unwrap();
    let server = DaemonServer::start(&socket).unwrap();
    let both = (json!("sess-default"), json!(format!("sess-{WORK}")));
    let mut window = open(&file, &socket, AGENT);
    select_work(&mut window);
    wait(&mut window, "both sessions", |_| claude_ids(&file) == both);
    drop(window);
    let mut window = open(&file, &socket, AGENT);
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
        std::thread::spawn(move || hangar::control::send_request(&control, &method, params));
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
    let mut start = saved(&folder, false, false);
    start["inactive"][0]["workspaces"][0]["tabs"][0]["tab_id"] = json!(TAB);
    std::fs::write(&file, start.to_string()).unwrap();
    let server = DaemonServer::start(&socket).unwrap();
    let mut window = open(&file, &socket, AGENT);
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
fn a_reattach_over_a_half_written_session_file_takes_no_saved_id_away() {
    let (folder, file, socket) = scratch("half");
    std::fs::write(&file, saved(&folder, false, false).to_string()).unwrap();
    let server = DaemonServer::start(&socket).unwrap();
    let both = (json!("sess-default"), json!(format!("sess-{WORK}")));
    let noisy = AGENT.replace(
        "while read line; do echo \"got:$line\"; done",
        "while :; do echo tick; sleep 0.1; done",
    );
    let mut window = open(&file, &socket, &noisy);
    select_work(&mut window);
    wait(&mut window, "both sessions", |_| claude_ids(&file) == both);
    drop(window);

    // Claude is writing its file at the moment the window attaches.
    let status = hangar::daemon_client::DaemonClient::connect(&socket)
        .and_then(|client| client.status())
        .unwrap();
    for pid in status.sessions.iter().filter_map(|s| s.pid) {
        for profile in ["default", WORK] {
            let path = config(profile).join("sessions").join(format!("{pid}.json"));
            if path.exists() {
                std::fs::write(path, "{").unwrap();
            }
        }
    }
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

#[test]
fn output_right_after_a_reattach_takes_no_saved_id_away() {
    let (folder, file, socket) = scratch("noisy");
    std::fs::write(&file, saved(&folder, false, false).to_string()).unwrap();
    let server = DaemonServer::start(&socket).unwrap();
    let both = (json!("sess-default"), json!(format!("sess-{WORK}")));
    // A Claude that goes on printing.
    let noisy = AGENT.replace(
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
