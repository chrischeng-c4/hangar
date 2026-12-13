//! What hangar keeps after it ends. Every test names its own file; there is
//! no default place in the library.

mod support;

use std::cell::Cell;
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use hangar::Launch;
use serde_json::{json, Value};
use support::{sh, Scratch, Window, PATIENCE};
use surface_app::{Key, Modifiers};

/// A shell that says where it is, goes where its first line says, and then
/// waits.
const SHELL: &str =
    "echo \"at:$PWD\"; read to; cd \"$to\" && echo \"now:$PWD\"; read rest; read rest";

/// A window that keeps its state in `file`, and the shells it started.
struct Kept {
    window: Window,
    started: Rc<Cell<usize>>,
}

fn open(file: &Path) -> Kept {
    let started = Rc::new(Cell::new(0));
    let count = Rc::clone(&started);
    let window = Window::keeping(
        move || {
            count.set(count.get() + 1);
            Ok(Launch {
                options: sh(SHELL),
                fallback: false,
            })
        },
        file.to_path_buf(),
    );
    Kept { window, started }
}

/// A scratch folder with its links resolved, as a shell reports it.
fn scratch(test: &str) -> (Scratch, PathBuf) {
    let scratch = Scratch::new(test);
    let path = std::fs::canonicalize(&scratch.0).unwrap();
    (scratch, path)
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn read(file: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

/// Waits until the file says what `done` asks for.
#[track_caller]
fn saved(file: &Path, what: &str, done: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + PATIENCE;
    loop {
        if let Some(value) = read(file).filter(|value| done(value)) {
            return value;
        }
        assert!(
            Instant::now() < deadline,
            "not saved: {what}: {:?}",
            read(file)
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Waits for the screen of the tab with the shell number `shell`, counted in
/// the order they started, to say `text`. A long path wraps, and a space at
/// the end of a row is not in the text of the screen, so spaces do not count.
#[track_caller]
fn see(window: &mut Window, shell: u64, text: &str) {
    let grid = format!("terminal-grid-{shell}");
    window.wait(text, |w| {
        let bare = |text: &str| text.split_whitespace().collect::<String>();
        w.has(&grid) && bare(&w.grid_of(shell).text()).contains(&bare(text))
    });
}

/// Two workspaces: `home` with one tab, and one with three.
fn two(root: &Path) -> Value {
    for name in ["api", "中文 資料夾 🚀", "web"] {
        std::fs::create_dir_all(root.join(name)).unwrap();
    }
    let tab = |name: &str| json!({ "folder": text(&root.join(name)) });
    json!({
        "version": 1,
        "selected": 1,
        "workspaces": [
            { "name": "home", "folder": null, "selected": 0, "tabs": [tab("web")] },
            {
                "name": "退款 流程 🚀",
                "folder": text(&root.join("api")),
                "selected": 1,
                "tabs": [tab("api"), tab("中文 資料夾 🚀"), tab("web")],
            },
        ],
    })
}

fn put(file: &Path, value: &Value) {
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, serde_json::to_vec(value).unwrap()).unwrap();
}

#[test]
fn a_missing_file_gives_the_default_window_and_is_then_written() {
    let (_scratch, root) = scratch("missing");
    let file = root.join("hangar/workspaces.json");
    let mut kept = open(&file);
    assert_eq!(kept.started.get(), 1);
    assert_eq!(kept.window.name("workspace-0"), "home");
    assert!(!kept.window.has("workspace-1") && !kept.window.has("session-1"));
    kept.window.see("at:");
    let value = saved(&file, "the default window", |v| {
        v["workspaces"][0]["tabs"][0]["folder"] == "/"
    });
    assert_eq!(value["version"], 1);
    assert_eq!(value["selected"], 0);
    assert_eq!(value["workspaces"][0]["name"], "home");
    assert_eq!(value["workspaces"][0]["folder"], Value::Null);
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&file), 0o600);
    assert_eq!(mode(file.parent().unwrap()), 0o700);
}

#[test]
fn a_restart_brings_back_workspaces_tabs_folders_and_selections() {
    let (_scratch, root) = scratch("restart");
    let file = root.join("workspaces.json");
    let before = two(&root);
    put(&file, &before);
    let mut kept = open(&file);
    assert_eq!(kept.window.name("workspace-0"), "home");
    assert_eq!(kept.window.name("workspace-1"), "退款 流程 🚀");
    assert!(kept.window.has("session-2") && !kept.window.has("session-3"));
    // The selected tab of the selected workspace, in its folder.
    let shown = format!("at:{}", text(&root.join("中文 資料夾 🚀")));
    see(&mut kept.window, 0, &shown);
    // A tab that was not shown has its folder name and no state.
    assert_eq!(kept.window.name("session-0"), "api");
    assert_eq!(kept.window.name("session-2"), "web");
    drop(kept);
    assert_eq!(read(&file), Some(before.clone()), "nothing was lost");

    // A new tab starts in the folder of its workspace.
    let mut kept = open(&file);
    kept.window.chord("t");
    see(
        &mut kept.window,
        1,
        &format!("at:{}", text(&root.join("api"))),
    );
    drop(kept);
    let after = read(&file).unwrap();
    let workspace = &after["workspaces"][1];
    assert_eq!(workspace["selected"], 3);
    assert_eq!(workspace["tabs"].as_array().unwrap().len(), 4);
    assert_eq!(workspace["tabs"][3]["folder"], text(&root.join("api")));
}

#[test]
fn a_shell_starts_when_its_tab_is_first_shown_and_only_then() {
    let (_scratch, root) = scratch("first-shown");
    let file = root.join("workspaces.json");
    let tab = json!({ "folder": text(&root) });
    let workspace = |name: &str| json!({ "name": name, "folder": null, "selected": 0, "tabs": vec![tab.clone(); 6] });
    put(
        &file,
        &json!({
            "version": 1,
            "selected": 0,
            "workspaces": [workspace("one"), workspace("two"), workspace("three")],
        }),
    );
    let mut kept = open(&file);
    let started = Rc::clone(&kept.started);
    let window = &mut kept.window;
    assert_eq!(started.get(), 1, "only the shown tab");
    let mut expected = 1;
    let mut step = |what: &str, new: usize| {
        expected += new;
        assert_eq!(started.get(), expected, "{what}");
    };

    let command = Modifiers {
        meta: true,
        ..Modifiers::default()
    };
    window.press("session-1");
    step("a click on a tab", 1);
    window.press("session-0");
    step("a tab that ran already", 0);
    let command_shift = Modifiers {
        shift: true,
        ..command
    };
    window.key(Key::Character("]".into()), command_shift);
    window.draw();
    step("command and shift and a bracket, to a running tab", 0);
    window.key(Key::ArrowRight, command);
    window.draw();
    step("command and an arrow", 1);
    window.press("tab-count");
    window.press("tab-row-4");
    step("the list of all tabs", 1);
    window.press("workspace-1");
    step("a click on a workspace", 1);
    window.chord("3");
    step("command and a digit", 1);
    window.key(Key::ArrowUp, command);
    window.draw();
    step("back to a workspace that was shown", 0);
    window.chord("w");
    step("closing shows the next tab", 1);
    window.press("close-0");
    step("closing the shown tab by its button", 1);
    window.chord("t");
    step("a new tab", 1);
}

#[test]
fn a_change_is_saved_while_the_app_runs() {
    let (_scratch, root) = scratch("saved");
    let file = root.join("workspaces.json");
    std::fs::create_dir_all(root.join("there")).unwrap();
    let mut kept = open(&file);
    kept.window.see("at:");
    kept.window.type_text(text(&root.join("there")));
    kept.window.enter();
    kept.window.see("now:");
    // The window reads the folder of a shell when it is woken.
    kept.window.settle(Duration::from_millis(300));
    saved(&file, "cd", |v| {
        v["workspaces"][0]["tabs"][0]["folder"] == text(&root.join("there"))
    });
    let tabs = |v: &Value| v["workspaces"][0]["tabs"].as_array().unwrap().len();
    kept.window.chord("t");
    saved(&file, "a new tab", |v| {
        tabs(v) == 2 && v["workspaces"][0]["selected"] == 1
    });
    kept.window.press("session-0");
    saved(&file, "a selected tab", |v| {
        v["workspaces"][0]["selected"] == 0
    });
    kept.window.chord("w");
    saved(&file, "a closed tab", |v| tabs(v) == 1);

    kept.window.press("new-workspace");
    kept.window.type_text(text(&root.join("there")));
    kept.window.enter();
    kept.window
        .wait("the new workspace", |w| w.has("workspace-1"));
    saved(&file, "a new workspace", |v| {
        v["workspaces"][1]["name"] == "there"
            && v["workspaces"][1]["folder"] == text(&root.join("there"))
            && v["selected"] == 1
    });
    kept.window.press("workspace-0");
    saved(&file, "a selected workspace", |v| v["selected"] == 0);
}

#[test]
fn the_last_change_is_written_at_the_end() {
    let (_scratch, root) = scratch("end");
    let file = root.join("workspaces.json");
    let mut kept = open(&file);
    for _ in 0..5 {
        kept.window.chord("t");
    }
    drop(kept);
    let value = read(&file).expect("written before the end");
    assert_eq!(value["workspaces"][0]["tabs"].as_array().unwrap().len(), 6);
    assert_eq!(value["workspaces"][0]["selected"], 5);
}

#[test]
fn a_damaged_file_is_kept_under_another_name() {
    for (case, damaged) in [
        ("cut", &b"{\"version\":1,\"selected\":0,\"work"[..]),
        ("not-json", b"\x00\xff garbage"),
        ("wrong-shape", b"{\"version\":1,\"workspaces\":7}"),
        ("no-version", b"{}"),
        (
            "no-workspaces",
            b"{\"version\":1,\"selected\":0,\"workspaces\":[]}",
        ),
    ] {
        let (_scratch, root) = scratch(&format!("damaged-{case}"));
        let file = root.join("workspaces.json");
        std::fs::write(&file, damaged).unwrap();
        let kept = open(&file);
        assert_eq!(kept.window.name("workspace-0"), "home", "{case}");
        drop(kept);
        assert_eq!(read(&file).expect(case)["version"], 1);
        let others: Vec<Vec<u8>> = std::fs::read_dir(&root)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| *path != file)
            .map(|path| std::fs::read(path).unwrap())
            .collect();
        assert_eq!(others, [damaged.to_vec()], "{case}");
    }
}

#[test]
fn a_file_of_a_newer_version_is_not_touched() {
    let (_scratch, root) = scratch("newer");
    let file = root.join("workspaces.json");
    let newer = br#"{"version":2,"something":"else"}"#;
    std::fs::write(&file, newer).unwrap();
    let mut kept = open(&file);
    assert_eq!(kept.window.name("workspace-0"), "home");
    kept.window.chord("t");
    drop(kept);
    assert_eq!(std::fs::read(&file).unwrap(), newer);
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
}

#[test]
fn a_file_that_cannot_be_read_is_not_replaced() {
    let (_scratch, root) = scratch("unreadable");
    let file = root.join("workspaces.json");
    let good = serde_json::to_vec(&two(&root)).unwrap();
    std::fs::write(&file, &good).unwrap();
    let mode = |mode| {
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    mode(0o000);
    let mut kept = open(&file);
    assert_eq!(kept.window.name("workspace-0"), "home");
    kept.window.chord("t");
    drop(kept);
    mode(0o600);
    assert_eq!(std::fs::read(&file).unwrap(), good);
}

#[test]
fn a_write_that_fails_stops_nothing_and_keeps_the_last_good_file() {
    let (_scratch, root) = scratch("no-write");
    let folder = root.join("kept");
    let file = folder.join("workspaces.json");
    put(&file, &two(&root));
    let good = std::fs::read(&file).unwrap();
    let mode = |mode| {
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    mode(0o500);
    let mut kept = open(&file);
    kept.window.chord("t");
    kept.window.chord("t");
    assert!(kept.window.has("session-4"), "no tab is lost");
    drop(kept);
    mode(0o700);
    assert_eq!(std::fs::read(&file).unwrap(), good);
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
}

#[test]
fn a_folder_that_is_gone_keeps_its_tab_and_can_be_tried_again() {
    let (_scratch, root) = scratch("gone");
    let file = root.join("workspaces.json");
    let gone = root.join("gone");
    let tabs = json!([{ "folder": text(&gone) }, { "folder": text(&root) }]);
    put(
        &file,
        &json!({
            "version": 1,
            "selected": 0,
            "workspaces": [
                { "name": "old", "folder": text(&gone), "selected": 0, "tabs": tabs },
            ],
        }),
    );
    let mut kept = open(&file);
    assert!(kept.window.has("try-again"));
    assert!(kept.window.texts().contains(text(&gone)));
    kept.window.press("session-1");
    see(&mut kept.window, 1, &format!("at:{}", text(&root)));
    drop(kept);
    let value = read(&file).unwrap();
    assert_eq!(value["workspaces"][0]["folder"], text(&gone));
    assert_eq!(value["workspaces"][0]["tabs"], tabs);

    // The folder comes back: the tab starts in it, not in that of another.
    let other = json!([{ "folder": text(&gone) }]);
    put(
        &file,
        &json!({
            "version": 1,
            "selected": 0,
            "workspaces": [
                { "name": "old", "folder": null, "selected": 0, "tabs": other },
            ],
        }),
    );
    let mut kept = open(&file);
    assert!(kept.window.has("try-again"));
    std::fs::create_dir(&gone).unwrap();
    kept.window.press("try-again");
    see(&mut kept.window, 1, &format!("at:{}", text(&gone)));
}

#[test]
fn a_folder_name_that_is_not_utf8_comes_back_unchanged() {
    let (_scratch, root) = scratch("bytes");
    let file = root.join("workspaces.json");
    // macOS refuses to make such a folder, but a file may name one.
    let mut bytes = root.as_os_str().as_bytes().to_vec();
    bytes.extend_from_slice(b"/\xff\xfe");
    let odd = PathBuf::from(OsString::from_vec(bytes.clone()));
    let tabs = json!([{ "folder": { "bytes": bytes } }]);
    let value = json!({
        "version": 1,
        "selected": 0,
        "workspaces": [
            { "name": "odd", "folder": { "bytes": bytes }, "selected": 0, "tabs": tabs },
        ],
    });
    put(&file, &value);
    let mut kept = open(&file);
    assert!(kept.window.has("try-again"), "{odd:?} is not there");
    kept.window.chord("t");
    kept.window.chord("w");
    drop(kept);
    assert_eq!(read(&file), Some(value));
}

#[test]
fn a_tab_without_a_start_comes_back_in_the_folder_of_the_launch() {
    let (_scratch, root) = scratch("no-folder");
    let file = root.join("workspaces.json");
    put(
        &file,
        &json!({
            "version": 1,
            "selected": 7,
            "workspaces": [
                { "name": "a", "folder": null, "selected": 9, "tabs": [{ "folder": null }] },
                { "name": "b", "folder": null, "selected": 0, "tabs": [] },
            ],
        }),
    );
    let mut kept = open(&file);
    // Places out of range end at the last one, and a workspace has a tab.
    assert_eq!(kept.window.name("workspace-1"), "b");
    kept.window.see("at:/");
    kept.window.press("workspace-0");
    see(&mut kept.window, 1, "at:/");
    assert_eq!(kept.started.get(), 2);
}
