//! What rusterm keeps after it ends. Every test names its own file; there is
//! no default place in the library.

mod support;

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rusterm::Launch;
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
    started: Arc<AtomicUsize>,
}

fn open(file: &Path) -> Kept {
    let started = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&started);
    let window = Window::keeping(
        move || {
            count.fetch_add(1, Ordering::Relaxed);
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

/// `value` without what a file of an older version gets when it is loaded: the
/// tab ids, which every tab must have, and when a tab was last used, which only
/// a tab has that was shown.
#[track_caller]
fn without_ids(mut value: Value) -> Value {
    for workspace in value["workspaces"].as_array_mut().unwrap() {
        for tab in workspace["tabs"].as_array_mut().unwrap() {
            let id = tab.as_object_mut().unwrap().remove("tab_id");
            assert!(id.is_some(), "a tab without an id: {tab}");
            if let Some(used) = tab.as_object_mut().unwrap().remove("last_used") {
                assert!(used.is_u64(), "not a time: {used}");
            }
        }
    }
    value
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
    let file = root.join("rusterm/workspaces.json");
    let mut kept = open(&file);
    assert_eq!(kept.started.load(Ordering::Relaxed), 1);
    assert_eq!(kept.window.name("workspace-0"), "home");
    assert!(!kept.window.has("workspace-1") && !kept.window.has("session-1"));
    kept.window.see("at:");
    let value = saved(&file, "the default window", |v| {
        v["workspaces"][0]["tabs"][0]["folder"] == "/"
    });
    assert_eq!(value["version"], 2);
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
    assert_migrated(&file, &before);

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
fn a_file_with_view_state_from_an_older_version_still_loads_the_same_windows_and_tabs() {
    // Older versions could keep the Chat, Diff and Review view of a tab in the
    // file. Such a file must still load, with the same workspaces and tabs.
    let (_scratch, root) = scratch("older-views");
    let file = root.join("workspaces.json");
    let mut older = two(&root);
    older["workspaces"][1]["view"] = json!("review");
    for workspace in older["workspaces"].as_array_mut().unwrap() {
        for tab in workspace["tabs"].as_array_mut().unwrap() {
            tab["view"] = json!("diff");
            tab["diff_base"] = json!("merge-base");
            tab["review_agent"] = json!("codex");
        }
    }
    put(&file, &older);

    let kept = open(&file);
    assert_eq!(kept.window.name("workspace-0"), "home");
    assert_eq!(kept.window.name("workspace-1"), "退款 流程 🚀");
    assert_eq!(kept.window.name("session-0"), "api");
    assert_eq!(kept.window.name("session-2"), "web");
    assert!(kept.window.has("session-2") && !kept.window.has("session-3"));
    // The tabs show their terminal, not a view that was saved.
    assert!(!kept.window.has("worktree-diff-pane"));
    assert!(!kept.window.has("worktree-review-pane"));
    drop(kept);
    let after = read(&file).unwrap();
    assert_eq!(after["workspaces"][0]["tabs"].as_array().unwrap().len(), 1);
    assert_eq!(after["workspaces"][1]["tabs"].as_array().unwrap().len(), 3);
    assert_eq!(after["workspaces"][1]["name"], "退款 流程 🚀");
}

#[test]
fn a_shell_starts_when_its_tab_is_first_shown_and_only_then() {
    let (_scratch, root) = scratch("first-shown");
    let file = root.join("workspaces.json");
    let tab = json!({ "folder": text(&root) });
    // All tabs are in the strip: here a click on each of them counts.
    let workspace = |name: &str| {
        json!({
            "name": name, "folder": null, "selected": 0, "tabs": vec![tab.clone(); 6],
            "keep_quiet_tabs": true,
        })
    };
    put(
        &file,
        &json!({
            "version": 1,
            "selected": 0,
            "workspaces": [workspace("one"), workspace("two"), workspace("three")],
        }),
    );
    let mut kept = open(&file);
    let started = Arc::clone(&kept.started);
    let window = &mut kept.window;
    assert_eq!(started.load(Ordering::Relaxed), 1, "only the shown tab");
    let mut expected = 1;
    let mut step = |what: &str, new: usize| {
        expected += new;
        assert_eq!(started.load(Ordering::Relaxed), expected, "{what}");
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
        assert_eq!(read(&file).expect(case)["version"], 2);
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
    let newer = br#"{"version":3,"something":"else"}"#;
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
    let value = without_ids(read(&file).unwrap());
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
    assert_migrated(&file, &value);
}

fn assert_migrated(file: &Path, legacy: &Value) {
    let v2 = read(file).map(without_ids).unwrap();
    assert_eq!(v2["version"], 2);
    assert_eq!(v2["profile"]["id"], "default");
    assert_eq!(v2["selected"], legacy["selected"]);
    let mut expected = legacy["workspaces"].clone();
    for ws in expected.as_array_mut().unwrap() {
        ws["worktree_layout"] = json!("grouped");
    }
    assert_eq!(v2["workspaces"], expected);
    for key in ["font_size", "features", "inspector_open", "workspace_sort"] {
        assert_eq!(v2[key], legacy[key], "{key}");
    }
    assert_eq!(
        read(&file.with_extension("json.v1.bak")).as_ref(),
        Some(legacy)
    );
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
    assert_eq!(kept.started.load(Ordering::Relaxed), 2);
}

#[test]
fn pinned_tab_persists_across_restart_and_survives_lazy_shell_start() {
    let (_scratch, root) = scratch("pinned-restore");
    let file = root.join("workspaces.json");
    let a = root.join("alpha");
    let b = root.join("beta");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();

    // Workspace saved with tab 0 pinned (lazy/unstarted) and tab 1 selected.
    put(
        &file,
        &json!({
            "version": 1,
            "selected": 0,
            "workspaces": [
                {
                    "name": "proj",
                    "folder": text(&a),
                    "selected": 1,
                    "tabs": [
                        { "folder": text(&a), "pinned": true },
                        { "folder": text(&b) }
                    ]
                }
            ]
        }),
    );

    let mut kept = open(&file);
    assert!(kept.window.has("pinned-tabs"));
    assert!(kept.window.has("session-0-pin"));
    assert_eq!(
        kept.started.load(Ordering::Relaxed),
        1,
        "only selected unpinned tab started"
    );

    // Click the lazy pinned tab -> starts its shell and must preserve pinned state.
    kept.window.press("session-0");
    see(&mut kept.window, 1, &format!("at:{}", text(&a)));
    assert_eq!(kept.started.load(Ordering::Relaxed), 2);
    assert!(
        kept.window.has("pinned-tabs"),
        "pinned strip remains after lazy shell start"
    );
    assert!(kept.window.has("session-0-pin"));
    assert!(!kept.window.has("close-0"));

    // Save on drop must still record pinned: true on tab 0.
    drop(kept);
    let saved_json = read(&file).expect("saved on exit");
    assert_eq!(saved_json["workspaces"][0]["tabs"][0]["pinned"], true);
    assert!(saved_json["workspaces"][0]["tabs"][1]
        .get("pinned")
        .is_none());
}

#[test]
fn a_claude_tab_resumes_and_restores_its_status_when_it_is_first_shown() {
    let (_scratch, root) = scratch("claude-resume");
    let file = root.join("workspaces.json");
    let vis_dir = root.join("visible-claude");
    let bg_dir = root.join("hidden-claude");
    let lazy_dir = root.join("plain-shell");
    for dir in [&vis_dir, &bg_dir, &lazy_dir] {
        std::fs::create_dir_all(dir).unwrap();
    }

    let vis_id = "11111111-2222-3333-4444-555555555555";
    let bg_id = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";

    put(
        &file,
        &json!({
            "version": 1,
            "selected": 0,
            "workspaces": [
                {
                    "name": "agents",
                    "folder": text(&vis_dir),
                    "selected": 0,
                    "tabs": [
                        {
                            "folder": text(&vis_dir),
                            "claude_session_id": vis_id,
                            "session_name": "qa:console",
                            "last_status": "waiting",
                            "task_summary": "Approve schema change"
                        },
                        {
                            "folder": text(&bg_dir),
                            "claude_session_id": bg_id,
                            "session_name": "qa:indexer",
                            "last_status": "running",
                            "task_summary": "Indexing files"
                        },
                        {
                            "folder": text(&lazy_dir),
                            "last_status": "done",
                            "task_summary": "Build passed"
                        }
                    ]
                }
            ]
        }),
    );

    let script = r#"echo "ready:$PWD"; read line; printf '%s\n' "$line" > "$PWD/.received"; echo "got:$line"; read rest"#;
    let started = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&started);
    let mut window = Window::keeping(
        move || {
            count.fetch_add(1, Ordering::Relaxed);
            Ok(Launch {
                options: sh(script),
                fallback: false,
            })
        },
        file.clone(),
    );

    // Only the visible tab starts (#217).
    assert_eq!(
        started.load(Ordering::Relaxed),
        1,
        "only the visible tab starts on launch"
    );

    // Visible Claude tab received `claude --resume <vis_id>` and shows restored status/summary/session_name.
    see(&mut window, 0, &format!("got:claude --resume {vis_id}"));
    window.inspect();
    let visible_texts = window.texts();
    // Without a report the Inspector shows no state; the tab keeps its own.
    assert!(!window.has("inspector-status"), "{visible_texts}");
    assert!(
        visible_texts.contains("Approve schema change"),
        "restored task_summary shown before OSC 7501:\n{visible_texts}"
    );
    assert_eq!(window.name("session-0"), "qa:console");
    assert_eq!(window.name("info-session-name"), "qa:console");

    // Neither hidden tab has a shell yet.
    for dir in [&bg_dir, &lazy_dir] {
        assert!(!dir.join(".received").exists(), "{}", dir.display());
    }

    // The hidden Claude tab starts, resumes and shows its last status now.
    window.press("session-1");
    assert_eq!(
        started.load(Ordering::Relaxed),
        2,
        "the Claude tab starts when it is shown"
    );
    see(&mut window, 1, &format!("got:claude --resume {bg_id}"));
    let bg_texts = window.texts();
    assert!(
        bg_texts.contains("Indexing files"),
        "background tab kept restored task_summary:\n{bg_texts}"
    );
    assert_eq!(window.name("session-1"), "qa:indexer");
    assert_eq!(window.name("info-session-name"), "qa:indexer");

    // Switching to the plain hidden shell tab starts it lazily now.
    window.press("session-2");
    assert_eq!(
        started.load(Ordering::Relaxed),
        3,
        "plain shell tab starts lazily on click"
    );
    see(&mut window, 2, &format!("ready:{}", text(&lazy_dir)));

    // Dropping writes back workspaces.json with claude_session_id, session_name, last_status, and task_summary intact.
    drop(window);
    let after = read(&file).expect("saved on exit");
    let tabs = &after["workspaces"][0]["tabs"];
    assert_eq!(tabs[0]["claude_session_id"], vis_id);
    assert_eq!(tabs[0]["session_name"], "qa:console");
    assert_eq!(tabs[0]["last_status"], "waiting");
    assert_eq!(tabs[0]["task_summary"], "Approve schema change");
    assert_eq!(tabs[1]["claude_session_id"], bg_id);
    assert_eq!(tabs[1]["session_name"], "qa:indexer");
    assert_eq!(tabs[1]["last_status"], "running");
    assert_eq!(tabs[1]["task_summary"], "Indexing files");
    assert!(tabs[2].get("claude_session_id").is_none());
    assert!(tabs[2].get("session_name").is_none());
    assert_eq!(tabs[2]["last_status"], "done");
    assert_eq!(tabs[2]["task_summary"], "Build passed");
}

#[test]
fn live_status_and_task_summary_persist_and_restore_across_restart() {
    let (_scratch, root) = scratch("status-roundtrip");
    let file = root.join("workspaces.json");
    let dir = root.join("repo");
    std::fs::create_dir_all(&dir).unwrap();

    // Pre-seed a workspace pointing at `dir`, then emit an OSC 7501 blocked report.
    put(
        &file,
        &json!({
            "version": 1,
            "selected": 0,
            "workspaces": [
                {
                    "name": "repo",
                    "folder": text(&dir),
                    "selected": 0,
                    "tabs": [{ "folder": text(&dir) }]
                }
            ]
        }),
    );

    use base64::Engine;
    let title_b64 = base64::engine::general_purpose::STANDARD.encode("Need review");
    let report_script = format!(
        "printf '\\033]7501;state=blocked:app=claude-code:title={title_b64}\\033\\\\'; echo emitted; read rest"
    );
    let mut window = Window::keeping(
        move || {
            Ok(Launch {
                options: sh(&report_script),
                fallback: false,
            })
        },
        file.clone(),
    );
    window.inspect();
    window.see("emitted");
    window.wait("waiting status", |w| {
        w.texts().contains("Waiting for reply")
    });
    saved(&file, "last_status persisted", |v| {
        v["workspaces"][0]["tabs"][0]["last_status"] == "waiting"
            && v["workspaces"][0]["tabs"][0]["task_summary"] == "Need review"
    });
    drop(window);

    // Reopen with a quiet shell (no OSC 7501 yet): UI immediately restores Waiting + Need review.
    let mut reopened = open(&file);
    reopened.window.see("at:");
    reopened.window.resize(1280., 800.);
    let texts = reopened.window.texts();
    // Without a report there is no state line; the task is kept.
    assert!(!reopened.window.has("inspector-status"), "{texts}");
    assert!(texts.contains("Need review"), "{texts}");
}

#[test]
fn workspace_pin_workspace_sort_and_tab_sort_persist_and_restore() {
    let (_scratch, root) = scratch("sort-pin-restore");
    let file = root.join("workspaces.json");
    for name in ["qa-10", "qa-2", "qa-1", "devops"] {
        std::fs::create_dir_all(root.join(name)).unwrap();
    }
    let tab = |name: &str, pinned: bool| {
        if pinned {
            json!({ "folder": text(&root.join(name)), "pinned": true })
        } else {
            json!({ "folder": text(&root.join(name)) })
        }
    };
    put(
        &file,
        &json!({
            "version": 1,
            "selected": 0,
            "workspace_sort": "name",
            "workspaces": [
                {
                    "name": "qa-10",
                    "folder": text(&root.join("qa-10")),
                    "selected": 0,
                    "tab_sort": "name",
                    "tabs": [
                        tab("qa-10", false),
                        tab("devops", true),
                        tab("qa-2", false),
                        tab("qa-1", false)
                    ]
                },
                {
                    "name": "devops",
                    "folder": text(&root.join("devops")),
                    "selected": 0,
                    "pinned": true,
                    "tabs": [tab("devops", false)]
                },
                {
                    "name": "qa-2",
                    "folder": text(&root.join("qa-2")),
                    "selected": 0,
                    "tabs": [tab("qa-2", false)]
                }
            ]
        }),
    );

    let mut kept = open(&file);
    // Restored workspaces normalize pinned "devops" to index 0, and sort unpinned by Name ("qa-2", "qa-10").
    assert_eq!(kept.window.name("workspace-0"), "devops");
    assert_eq!(kept.window.name("workspace-1"), "qa-2");
    assert_eq!(kept.window.name("workspace-2"), "qa-10");
    assert!(kept.window.has("workspace-0-pin"));
    assert!(kept.window.has("pinned-workspaces-divider"));
    // Selected workspace followed "qa-10" to index 2, whose tabs normalized pinned "devops" to 0
    // and sorted unpinned tabs naturally: "qa-1", "qa-2", "qa-10".
    assert_eq!(kept.window.name("session-0"), "devops");
    assert_eq!(kept.window.name("session-1"), "qa-1");
    assert_eq!(kept.window.name("session-2"), "qa-2");
    assert_eq!(kept.window.name("session-3"), "qa-10");
    assert!(kept.window.has("tab-count-sort"));

    // Wait for save and verify JSON retains workspace_sort, pinned, and tab_sort.
    kept.window.see("at:");
    let after = saved(&file, "pin and sort persisted", |v| {
        v["workspace_sort"] == "name"
            && v["workspaces"][0]["name"] == "devops"
            && v["workspaces"][0]["pinned"] == true
            && v["workspaces"][2]["tab_sort"] == "name"
    });
    assert_eq!(after["version"], 2);
    assert_eq!(after["workspaces"][1].get("pinned"), None);
    assert_eq!(after["workspaces"][1].get("tab_sort"), None);
}

/// Workspaces on a folder named `main` from before there was a rule for them.
#[test]
fn saved_workspaces_on_a_folder_named_main_keep_their_name_and_layout() {
    let (_scratch, root) = scratch("named-main");
    let folder = root.join("shop/main");
    std::fs::create_dir_all(folder.join(".git")).unwrap();
    let file = root.join("workspaces.json");
    let workspace = |name: &str| {
        json!({ "name": name, "folder": text(&folder), "selected": 0,
                "tabs": [{ "folder": text(&folder) }] })
    };
    let mut beside = workspace("beside");
    beside["worktree_layout"] = json!("alongside");
    let mut below = workspace("below");
    below["worktree_layout"] = json!("grouped");
    put(
        &file,
        &json!({
            "version": 1,
            "selected": 0,
            "workspaces": [workspace("main"), beside, below],
        }),
    );
    let mut kept = open(&file);
    for (index, name) in ["main", "beside", "below"].iter().enumerate() {
        assert_eq!(kept.window.name(&format!("workspace-{index}")), *name);
    }
    kept.window.chord("t");
    let value = saved(&file, "the new tab", |v| {
        v["workspaces"][0]["tabs"].as_array().map(Vec::len) == Some(2)
    });
    let found: Vec<_> = value["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|ws| (ws["name"].clone(), ws["worktree_layout"].clone()))
        .collect();
    assert_eq!(
        found,
        [
            (json!("main"), json!("grouped")),
            (json!("beside"), json!("alongside")),
            (json!("below"), json!("grouped")),
        ]
    );
}
