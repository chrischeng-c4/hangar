//! What the tests of the two profiles share. Each test file is a program of
//! its own, with a home of its own.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use rusterm::terminal::SpawnOptions;
use rusterm::Launch;
use serde_json::{json, Value};
use surface_app::Event;
use surface_platform::Clipboard;
use weave_desktop::testing::Harness;

pub const WORK: &str = "cccccccccccccccccccccccccccccccc";
pub const PATIENCE: Duration = Duration::from_secs(20);

/// One home for the whole test program, so that nothing reads or writes the
/// real one.
pub fn home() -> &'static PathBuf {
    static HOME: OnceLock<PathBuf> = OnceLock::new();
    HOME.get_or_init(|| {
        let home = PathBuf::from(format!("/tmp/hg-pc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let home = home.canonicalize().unwrap();
        std::env::set_var("HOME", &home);
        std::env::set_var("RUSTERM_SOCKET", home.join("ctl.sock"));
        std::env::remove_var("CLAUDE_CONFIG_DIR");
        home
    })
}

pub fn config(profile: &str) -> PathBuf {
    if profile == "default" {
        home().join(".claude")
    } else {
        home()
            .join(".rusterm/profiles")
            .join(profile)
            .join("claude")
    }
}

/// A saved file with one tab in `Default` and one in `Work`.
pub fn saved(folder: &Path, name: &str, ids: bool, inspector: bool) -> Value {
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
    let (default, work) = conversations(name);
    let mut file = desk(tab(None, &default));
    let mut work = desk(tab(Some("oauth"), &work));
    work["profile"] = json!({ "id": WORK, "name": "Work", "source": "oauth", "configured": true });
    file["version"] = json!(2);
    file["inactive"] = json!([work]);
    file["profile_index"] = json!(0);
    file["inspector_open"] = json!(inspector);
    file
}

pub fn open(file: &Path, socket: &Path, script: &str) -> Harness {
    let (file, socket, script) = (file.to_owned(), socket.to_owned(), script.to_owned());
    let control = home().join(format!(
        "c-{}.sock",
        socket.file_stem().unwrap().to_string_lossy()
    ));
    let mut window = Harness::open(1280., 800., move |wake| {
        rusterm::live_app_with_daemon_and_control(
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
            Arc::new(rusterm::notify::NoopNotifier),
            socket.clone(),
            Some(control.clone()),
        )
    });
    window.draw();
    window.draw();
    window
}

pub fn wait(window: &mut Harness, what: &str, done: impl Fn(&Harness) -> bool) {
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

pub fn texts(window: &Harness) -> String {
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

pub fn name_of(window: &Harness, id: &str) -> String {
    let dom = window.runtime().dom();
    dom.by_id(id)
        .map(|node| dom.get(node).unwrap().name().to_owned())
        .unwrap_or_default()
}

pub fn press(window: &mut Harness, id: &str) {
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

pub fn select_work(window: &mut Harness) {
    press(window, "profile-menu-button");
    press(window, "profile-pick-1");
}

pub fn claude_ids(file: &Path) -> (Value, Value) {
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

pub fn scratch(name: &str) -> (PathBuf, PathBuf, PathBuf) {
    let root = home().join(name);
    let folder = root.join("project");
    std::fs::create_dir_all(&folder).unwrap();
    let socket = home().join(format!("{name}.sock"));
    (folder, root.join("workspaces.json"), socket)
}

/// The conversations of the two tabs of the test `name`. Each test has its
/// own: they share one home, and no conversation is resumed while another
/// test's shell has it.
pub fn conversations(name: &str) -> (String, String) {
    (
        format!("sess-{name}-default"),
        format!("sess-{name}-{WORK}"),
    )
}

/// [`conversations`] as [`claude_ids`] reads them.
pub fn both(name: &str) -> (Value, Value) {
    let (default, work) = conversations(name);
    (json!(default), json!(work))
}

/// Writes its session file as Claude Code does, in one step, then echoes its
/// input.
pub fn agent(name: &str) -> String {
    r#"d="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/sessions"
mkdir -p "$d"
printf '{"sessionId":"sess-NAME-%s"}' "$RUSTERM_PROFILE_ID" > "$d/$$.tmp"
mv "$d/$$.tmp" "$d/$$.json"
echo ready
while read line; do echo "got:$line"; done"#
        .replace("NAME", name)
}
