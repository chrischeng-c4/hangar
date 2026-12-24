//! The "New workspace" dialog and the workspaces it makes, through the window.

mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use rusterm::Reading;
use support::*;
use surface_app::{EditKey, Event, Key, Modifiers};
use surface_platform::Clipboard;
use weave_desktop::testing::Harness;

const FOLDER: &str = "workspace-folder";
const BROWSE: &str = "browse-workspace-folder";
const NAME: &str = "workspace-name";
const DIALOG: &str = "new-workspace-dialog";
const SETTINGS_DIALOG: &str = "workspace-settings-dialog";

/// What each shell says of its folder: its last part, which is empty for "/".
const WHERE: &str = "echo \"in:${PWD##*/};\"; read x";

fn scratch_tree(test: &str) -> Scratch {
    let scratch = Scratch::new(test);
    for name in [
        "checkout-platform",
        "checkout-docs",
        "check-tools",
        ".check-hidden",
        "other",
    ] {
        scratch.folder(name);
    }
    // A clone has a `.git` folder, a worktree a `.git` file.
    std::fs::create_dir(scratch.0.join("checkout-platform/.git")).unwrap();
    std::fs::write(scratch.0.join("check-tools/.git"), "gitdir: elsewhere\n").unwrap();
    std::fs::write(scratch.0.join("check-file.txt"), "not a folder").unwrap();
    scratch
}

fn at(scratch: &Scratch, rest: &str) -> String {
    format!("{}/{rest}", scratch.0.display())
}

/// The window with one shell, on its screen.
fn started() -> Window {
    let mut window = Window::tabs(&[WHERE]);
    window.see("in:;");
    window
}

fn open_dialog() -> Window {
    let mut window = started();
    window.press("new-workspace");
    assert!(window.has(DIALOG));
    window
}

fn value(window: &Window, id: &str) -> String {
    let dom = window.runtime().dom();
    let node = dom.by_id(id).unwrap_or_else(|| panic!("no node {id}"));
    dom.get(node).unwrap().text_value().unwrap_or("").to_owned()
}

fn focused(window: &Window) -> Option<&str> {
    window.runtime().focused()
}

/// Replaces the text of the focused field.
fn retype(window: &mut Window, text: &str) {
    window
        .runtime_mut()
        .dispatch(Event::Edit {
            key: EditKey::SelectAll,
            extend: false,
            by_word: false,
        })
        .unwrap();
    window
        .runtime_mut()
        .dispatch(Event::Edit {
            key: EditKey::Backspace,
            extend: false,
            by_word: false,
        })
        .unwrap();
    if !text.is_empty() {
        window.type_text(text);
    }
    window.draw();
}

fn rows(window: &Window) -> Vec<String> {
    (0..)
        .map(|index| format!("folder-row-{index}"))
        .take_while(|id| window.has(id))
        .map(|id| window.name(&id))
        .collect()
}

fn wait_for_rows(window: &mut Window, expected: &[String]) {
    window.wait("the folders", |w| rows(w) == expected);
}

/// Whether a text below the node `id` is `text`.
fn says(window: &Window, id: &str, text: &str) -> bool {
    let dom = window.runtime().dom();
    let mut left = vec![dom.by_id(id).unwrap_or_else(|| panic!("no node {id}"))];
    while let Some(node) = left.pop() {
        if dom.get(node).unwrap().name() == text {
            return true;
        }
        left.extend(dom.children(node));
    }
    false
}

fn workspaces(window: &Window) -> usize {
    (0..)
        .take_while(|i| window.has(&format!("workspace-{i}")))
        .count()
}

/// Presses and releases the pointer in the middle of a node.
fn click(window: &mut Window, id: &str) {
    window.draw();
    let runtime = window.runtime();
    let node = runtime.dom().by_id(id).unwrap_or_else(|| panic!("no {id}"));
    let bounds = runtime.computed().expect("a layout").nodes[node.index()].bounds;
    let (x, y) = (bounds.x + bounds.width / 2., bounds.y + bounds.height / 2.);
    for event in [down(x, y), up(x, y)] {
        window.runtime_mut().dispatch(event).unwrap();
        window.draw();
    }
}

/// Escape, as the host routes it.
fn escape(window: &mut Window) {
    if window.key(Key::Escape, Modifiers::default()) == Routed::Field {
        window.runtime_mut().dispatch(Event::Cancel).unwrap();
    }
    window.draw();
    window.draw();
}

/// Creates a workspace for `folder` and waits until it is there.
fn create(window: &mut Window, folder: &str) {
    let before = workspaces(window);
    window.press("new-workspace");
    window.type_text(folder);
    window.enter();
    window.wait("the workspace", |w| workspaces(w) == before + 1);
    window.draw();
}

fn error(window: &Window) -> Option<String> {
    let id = format!("{FOLDER}-description");
    window.has(&id).then(|| value(window, &id))
}

#[test]
fn the_button_opens_the_dialog_with_the_keyboard_in_folder() {
    let mut window = open_dialog();
    assert_eq!(focused(&window), Some(FOLDER));
    assert_eq!(value(&window, FOLDER), "");
    assert_eq!(value(&window, NAME), "");
    let texts = window.texts();
    assert!(texts.contains("New workspace"), "{texts}");
    assert!(texts.contains("New tabs in this workspace start in its folder."));
    assert!(window.has(BROWSE), "Browse button is shown beside Folder");
    // Opening the dialog immediately lists selectable home subfolders without typing.
    window.wait("initial home folders", |w| !rows(w).is_empty());
    assert!(
        rows(&window).iter().all(|row| row.starts_with("~/")),
        "initial rows are home subfolders: {:?}",
        rows(&window)
    );
    // Browse button aligns beside the Folder field with matching height.
    window.draw();
    let runtime = window.runtime();
    let bounds_of = |id: &str| {
        let node = runtime.dom().by_id(id).unwrap_or_else(|| panic!("no {id}"));
        runtime.computed().expect("a layout").nodes[node.index()].bounds
    };
    let folder = bounds_of(FOLDER);
    let browse = bounds_of(BROWSE);
    let dialog = bounds_of(DIALOG);
    assert!(
        browse.x >= folder.x + folder.width - 1.,
        "{folder:?} {browse:?}"
    );
    assert!(
        (browse.height - folder.height).abs() <= 1.,
        "{folder:?} {browse:?}"
    );
    assert!(
        browse.x + browse.width <= dialog.x + dialog.width + 1.,
        "{browse:?} {dialog:?}"
    );
}

#[test]
fn cancel_and_escape_change_nothing_and_give_the_keyboard_back() {
    let mut window = started();
    assert_eq!(focused(&window), Some("terminal-input-0"));
    for by_escape in [false, true] {
        click(&mut window, "new-workspace");
        assert_eq!(
            value(&window, FOLDER),
            "",
            "nothing is left of the last one"
        );
        window.type_text("/tmp");
        window.draw();
        if by_escape {
            escape(&mut window);
        } else {
            click(&mut window, &format!("{DIALOG}-cancel"));
        }
        assert!(!window.has(DIALOG), "by_escape {by_escape}");
        assert_eq!(workspaces(&window), 1);
        assert_eq!(focused(&window), Some("terminal-input-0"));
    }
}

#[test]
fn the_keyboard_returns_to_the_filter_when_it_was_there() {
    let mut window = started();
    click(&mut window, "workspace-filter");
    assert_eq!(focused(&window), Some("workspace-filter"));
    click(&mut window, "new-workspace");
    escape(&mut window);
    assert_eq!(focused(&window), Some("workspace-filter"));

    // Clicking back into the terminal clears the filter focus, so a later
    // dialog Escape returns focus to the terminal instead of the filter.
    click(&mut window, "terminal-screen-0");
    assert_eq!(focused(&window), Some("terminal-input-0"));
    click(&mut window, "new-workspace");
    escape(&mut window);
    assert_eq!(focused(&window), Some("terminal-input-0"));
}

#[test]
fn the_folders_that_match_are_listed_with_their_git_mark() {
    let scratch = scratch_tree("matching");
    let mut window = open_dialog();
    window.type_text(&at(&scratch, "check"));
    let expected = ["check-tools", "checkout-docs", "checkout-platform"].map(|n| at(&scratch, n));
    wait_for_rows(&mut window, &expected);
    assert!(says(&window, "folder-row-0", "git"), "a worktree");
    assert!(!says(&window, "folder-row-1", "git"));
    assert!(says(&window, "folder-row-2", "git"), "a clone");
}

#[test]
fn hidden_folders_are_listed_only_for_a_typed_dot() {
    let scratch = scratch_tree("hidden");
    let mut window = open_dialog();
    window.type_text(&at(&scratch, ""));
    let all = ["check-tools", "checkout-docs", "checkout-platform", "other"];
    wait_for_rows(&mut window, &all.map(|n| at(&scratch, n)));
    window.type_text(".");
    wait_for_rows(&mut window, &[at(&scratch, ".check-hidden")]);
}

#[test]
fn a_tilde_is_the_home_folder() {
    let home = std::env::var("HOME").expect("a home folder");
    let mut names: Vec<String> = std::fs::read_dir(&home)
        .unwrap()
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.') && !name.contains(char::is_control))
        .collect();
    names.sort_by_key(|name| name.to_lowercase());
    let first = names.first().expect("a folder in the home folder");

    let mut window = open_dialog();
    window.type_text("~/");
    window.wait("the folders", |w| w.has("folder-row-0"));
    assert_eq!(window.name("folder-row-0"), format!("~/{first}"));
}

#[test]
fn a_click_on_a_row_takes_its_folder() {
    let scratch = scratch_tree("click");
    let mut window = open_dialog();
    window.type_text(&at(&scratch, "checkout-d"));
    wait_for_rows(&mut window, &[at(&scratch, "checkout-docs")]);
    window.type_text("x");
    wait_for_rows(&mut window, &[]);
    retype(&mut window, &at(&scratch, "checkout"));
    wait_for_rows(
        &mut window,
        &["checkout-docs", "checkout-platform"].map(|n| at(&scratch, n)),
    );
    click(&mut window, "folder-row-1");
    assert!(!window.has("workspace-folder-taken"));
    assert_eq!(value(&window, FOLDER), at(&scratch, "checkout-platform"));
    assert_eq!(value(&window, NAME), "checkout-platform");
    assert_eq!(focused(&window), Some(FOLDER), "typing goes on in Folder");
    window.type_text("/");
    let longer = at(&scratch, "checkout-platform/");
    assert_eq!(value(&window, FOLDER), longer, "at the end of the text");
    // A second folder, taken after the first one.
    retype(&mut window, &at(&scratch, "o"));
    wait_for_rows(&mut window, &[at(&scratch, "other")]);
    click(&mut window, "folder-row-0");
    assert!(!window.has("workspace-folder-taken"));
    window.type_text("/");
    assert_eq!(value(&window, FOLDER), at(&scratch, "other/"));
}

#[test]
fn arrows_choose_and_tab_completes_folder_with_caret_at_end() {
    let scratch = scratch_tree("autocomplete");
    let mut window = open_dialog();
    let expected = ["check-tools", "checkout-docs", "checkout-platform"].map(|n| at(&scratch, n));
    window.type_text(&at(&scratch, "check"));
    wait_for_rows(&mut window, &expected);

    let none = Modifiers::default();
    // ArrowDown twice selects `checkout-docs`, and Tab completes it with caret at end.
    assert_eq!(window.key(Key::ArrowDown, none), Routed::Handler);
    window.draw();
    assert_eq!(window.key(Key::ArrowDown, none), Routed::Handler);
    window.draw();
    assert_eq!(window.key(Key::Tab, none), Routed::Handler);
    window.draw();
    assert_eq!(focused(&window), Some(FOLDER));
    assert_eq!(value(&window, FOLDER), at(&scratch, "checkout-docs"));
    assert_eq!(value(&window, NAME), "checkout-docs");
    window.type_text("/");
    assert_eq!(value(&window, FOLDER), at(&scratch, "checkout-docs/"));

    // ArrowUp from no selection wraps to the last row (`checkout-platform`).
    retype(&mut window, &at(&scratch, "check"));
    wait_for_rows(&mut window, &expected);
    assert_eq!(window.key(Key::ArrowUp, none), Routed::Handler);
    window.draw();
    assert_eq!(window.key(Key::Tab, none), Routed::Handler);
    window.draw();
    assert_eq!(value(&window, FOLDER), at(&scratch, "checkout-platform"));

    // Tab with no row chosen completes the first matching row (`check-tools`).
    retype(&mut window, &at(&scratch, "check"));
    wait_for_rows(&mut window, &expected);
    assert_eq!(window.key(Key::Tab, none), Routed::Handler);
    window.draw();
    assert_eq!(value(&window, FOLDER), at(&scratch, "check-tools"));

    // Once the field already matches the completion exactly, Tab is not intercepted.
    wait_for_rows(&mut window, &[at(&scratch, "check-tools")]);
    assert_eq!(window.key(Key::Tab, none), Routed::Field);
}

#[test]
fn the_name_follows_the_folder_until_it_is_edited() {
    let scratch = scratch_tree("name");
    let mut window = open_dialog();
    window.type_text(&at(&scratch, "checkout-docs"));
    window.draw();
    assert_eq!(value(&window, NAME), "checkout-docs");
    window.type_text("/");
    window.draw();
    assert_eq!(value(&window, NAME), "checkout-docs");

    click(&mut window, NAME);
    retype(&mut window, "mine");
    click(&mut window, FOLDER);
    retype(&mut window, &at(&scratch, "other"));
    assert_eq!(value(&window, NAME), "mine");
    window.enter();
    window.wait("the workspace", |w| w.has("workspace-1"));
    assert_eq!(window.name("workspace-1"), "mine");
}

#[test]
fn an_empty_name_is_the_folder_name() {
    let scratch = scratch_tree("empty-name");
    let mut window = open_dialog();
    window.type_text(&at(&scratch, "other"));
    window.draw();
    click(&mut window, NAME);
    retype(&mut window, "");
    assert_eq!(value(&window, NAME), "", "the field stays empty");
    // Enter in Name creates too.
    window.enter();
    window.wait("the workspace", |w| w.has("workspace-1"));
    assert_eq!(window.name("workspace-1"), "other");
}

#[test]
fn a_folder_that_cannot_be_opened_is_an_error_and_makes_nothing() {
    let scratch = scratch_tree("errors");
    let locked = scratch.folder("locked");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let mut window = open_dialog();
    let cases = [
        (String::new(), "Enter a folder."),
        (
            "dev".to_owned(),
            "Use a full path, or one that starts with ~.",
        ),
        (at(&scratch, "missing"), "There is no such folder."),
        (at(&scratch, "check-file.txt"), "This is not a folder."),
        (at(&scratch, "locked"), "This folder cannot be opened."),
        (
            at(&scratch, "locked/inside"),
            "This folder cannot be opened.",
        ),
    ];
    for (folder, reason) in cases {
        retype(&mut window, &folder);
        assert_eq!(error(&window), None, "a new text is not judged yet");
        click(&mut window, &format!("{DIALOG}-confirm"));
        window.wait(reason, |w| error(w).as_deref() == Some(reason));
        let dom = window.runtime().dom();
        let field = dom.by_id(FOLDER).unwrap();
        assert!(dom.get(field).unwrap().is_invalid(), "{reason}");
        assert_eq!(workspaces(&window), 1);
        assert!(window.has(DIALOG));
        click(&mut window, FOLDER);
    }
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn create_adds_a_selected_workspace_with_a_shell_in_the_folder() {
    let scratch = scratch_tree("create");
    let mut window = started();
    window.press("new-workspace");
    window.type_text(&at(&scratch, "checkout-docs"));
    window.draw();
    click(&mut window, &format!("{DIALOG}-confirm"));
    window.wait("the workspace", |w| w.has("workspace-1"));
    window.draw();
    assert!(!window.has(DIALOG));
    assert_eq!(window.name("workspace-1"), "checkout-docs");
    assert!(
        says(&window, "title-bar", "checkout-docs"),
        "it is selected"
    );
    assert!(window.has("session-0") && !window.has("session-1"));
    assert_eq!(focused(&window), Some("terminal-input-1"));
    window.wait("its folder", |w| {
        w.grid_of(1).text().contains("in:checkout-docs;")
    });
}

#[test]
fn a_tilde_alone_makes_a_workspace_for_the_home_folder() {
    let mut window = started();
    create(&mut window, "~");
    assert_eq!(window.name("session-0"), "~");
}

#[test]
fn new_tabs_start_in_the_folder_of_their_workspace() {
    let scratch = scratch_tree("tabs");
    // Each shell says where it started and then leaves that folder.
    let mut window = Window::tabs(&["echo \"in:${PWD##*/};\"; cd /; read x"]);
    window.see("in:;");
    create(&mut window, &at(&scratch, "other"));
    let in_folder = |w: &mut Window, session: u64| {
        w.wait("its folder", |w| {
            w.grid_of(session).text().contains("in:other;")
        });
    };
    in_folder(&mut window, 1);
    window.chord("t");
    in_folder(&mut window, 2);
    window.press("new-session");
    in_folder(&mut window, 3);
    // The tab that replaces the last one, too.
    for _ in 0..3 {
        window.chord("w");
    }
    in_folder(&mut window, 4);
    // "home" keeps what it did: the folder of the launch, here "/".
    window.chord("1");
    window.chord("t");
    window.wait("its folder", |w| w.grid_of(5).text().contains("in:;"));
}

#[test]
fn start_again_starts_in_the_folder_of_the_workspace() {
    let scratch = scratch_tree("again");
    let mut window = Window::tabs(&["echo \"in:${PWD##*/};\""]);
    window.see("in:;");
    create(&mut window, &at(&scratch, "other"));
    window.wait("the end", |w| w.has("start-again"));
    window.press("start-again");
    window.wait("its folder", |w| w.grid_of(2).text().contains("in:other;"));
}

#[test]
fn an_open_dialog_keeps_the_keys_from_the_window() {
    let mut window = Window::tabs(&["sleep 1; echo later; stty -echo -icanon; head -c 1 | od -c"]);
    window.press("new-workspace");
    for letter in ["t", "w", "1", "2", "j"] {
        window.chord(letter);
    }
    for key in [
        Key::ArrowLeft,
        Key::ArrowRight,
        Key::ArrowUp,
        Key::ArrowDown,
    ] {
        let meta = Modifiers {
            meta: true,
            ..Modifiers::default()
        };
        window.key(key, meta);
    }
    window.type_text("q");
    window.enter();
    window.draw();
    assert!(window.has(DIALOG));
    assert_eq!(value(&window, FOLDER), "q");
    assert_eq!(workspaces(&window), 1);
    assert!(window.has("session-0") && !window.has("session-1"));
    // Output still arrives, and the q did not.
    window.see("later");
    window.settle(Duration::from_millis(300));
    assert!(!window.grid().text().contains('q'));
}

#[test]
fn a_report_is_counted_while_the_dialog_is_open() {
    let mut window = Window::tabs(&["sleep 1; printf '\\033]7501;state=blocked\\033\\\\'; read x"]);
    window.press("new-workspace");
    window.wait("the report", |w| w.texts().contains("1 waiting"));
    assert!(window.has(DIALOG));
    assert_eq!(focused(&window), Some(FOLDER));
}

#[test]
fn enter_that_commits_a_composition_does_not_create() {
    let scratch = scratch_tree("ime");
    let mut window = open_dialog();
    window.type_text(&at(&scratch, ""));
    for field in [FOLDER, NAME] {
        click(&mut window, field);
        window
            .runtime_mut()
            .dispatch(Event::Edit {
                key: EditKey::End,
                extend: false,
                by_word: false,
            })
            .unwrap();
        window.preedit("ㄓㄨ");
        assert_eq!(
            window.key(Key::Enter, Modifiers::default()),
            Routed::Composing
        );
        window.preedit("");
        window.ime(surface_app::ImeEvent::Commit("注".to_owned()));
        assert!(value(&window, field).ends_with('注'), "{field}");
        window.settle(Duration::from_millis(200));
        assert_eq!(workspaces(&window), 1);
        assert!(window.has(DIALOG));
        assert_eq!(error(&window), None);
    }
}

#[test]
fn a_large_folder_gives_a_limited_list_that_scrolls() {
    let scratch = Scratch::new("large");
    for index in 0..60 {
        scratch.folder(&format!("folder-{index:02}"));
    }
    let mut window = open_dialog();
    window.type_text(&at(&scratch, ""));
    window.wait("the folders", |w| w.has("folder-row-49"));
    assert!(!window.has("folder-row-50"), "the rows are limited");
    let top = |window: &Window, id: &str| {
        let runtime = window.runtime();
        let node = runtime.dom().by_id(id).unwrap();
        runtime.computed().unwrap().nodes[node.index()].bounds
    };
    let list = top(&window, "folder-list");
    assert!(list.height < 600. / 2., "the list is not the whole window");
    let before = top(&window, "folder-row-0").y;
    window
        .runtime_mut()
        .dispatch(Event::Scroll {
            x: list.x + list.width / 2.,
            y: list.y + list.height / 2.,
            delta_x: 0.,
            delta_y: 120.,
        })
        .unwrap();
    window.draw();
    assert_ne!(top(&window, "folder-row-0").y, before, "the list scrolls");
}

#[test]
fn keys_over_real_workspaces_put_the_keyboard_in_the_terminal() {
    let scratch = scratch_tree("keys");
    let mut window = Window::tabs(&[
        "read x",
        "printf '\\033]7501;state=blocked\\033\\\\'; read x",
        "read x",
    ]);
    create(&mut window, &at(&scratch, "other"));
    window.wait("the report", |w| w.texts().contains("1 waiting"));
    create(&mut window, &at(&scratch, "checkout-docs"));
    let meta = Modifiers {
        meta: true,
        ..Modifiers::default()
    };
    for (letter, session) in [("1", 0), ("3", 2), ("2", 1), ("1", 0), ("j", 1)] {
        window.chord(letter);
        let input = format!("terminal-input-{session}");
        assert_eq!(focused(&window), Some(input.as_str()), "{letter}");
    }
    for (key, session) in [(Key::ArrowDown, 2), (Key::ArrowUp, 1)] {
        assert_eq!(window.key(key.clone(), meta), Routed::Shortcut);
        window.draw();
        window.draw();
        let input = format!("terminal-input-{session}");
        assert_eq!(focused(&window), Some(input.as_str()), "{key:?}");
    }
}

#[test]
fn the_dialog_stays_inside_a_small_window() {
    let mut window = open_dialog();
    window.draw_at(720., 420.);
    let runtime = window.runtime();
    let node = runtime.dom().by_id(DIALOG).unwrap();
    let bounds = runtime.computed().unwrap().nodes[node.index()].bounds;
    assert!(bounds.x >= 0. && bounds.y >= 0., "{bounds:?}");
    assert!(bounds.x + bounds.width <= 720., "{bounds:?}");
    assert!(bounds.y + bounds.height <= 420., "{bounds:?}");
}

#[test]
fn a_folder_that_is_gone_later_leaves_a_tab_that_says_so() {
    let scratch = scratch_tree("gone");
    let mut window = started();
    let folder = at(&scratch, "other");
    create(&mut window, &folder);
    std::fs::remove_dir(Path::new(&folder)).unwrap();
    window.chord("t");
    window.wait("the failure", |w| w.has("try-again"));
}

/// Holds reads of the dialog back, as a disk that does not answer would.
#[derive(Clone, Default)]
struct Gate(Arc<(Mutex<Reads>, Condvar)>);

#[derive(Default)]
struct Reads {
    /// What was about to be read, and on which thread.
    started: Vec<(Reading, String, ThreadId)>,
    /// How many more reads of a kind may go on. A kind without a number is
    /// not held.
    allowed: Vec<(Reading, usize)>,
}

impl Gate {
    fn holding(kind: Reading) -> Self {
        let gate = Self::default();
        gate.0 .0.lock().unwrap().allowed.push((kind, 0));
        gate
    }

    fn window(&self) -> Window {
        let gate = self.clone();
        let mut window = Window::reading(
            || {
                Ok(rusterm::Launch {
                    options: sh(WHERE),
                    fallback: false,
                })
            },
            move |kind, text| gate.pass(kind, text),
        );
        window.see("in:;");
        window.press("new-workspace");
        window
    }

    fn pass(&self, kind: Reading, text: &str) {
        let (reads, changed) = &*self.0;
        let mut reads = reads.lock().unwrap();
        reads
            .started
            .push((kind, text.to_owned(), std::thread::current().id()));
        changed.notify_all();
        let deadline = Instant::now() + PATIENCE;
        while let Some(held) = reads.allowed.iter_mut().find(|held| held.0 == kind) {
            if held.1 > 0 {
                held.1 -= 1;
                break;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            reads = changed.wait_timeout(reads, left).unwrap().0;
        }
    }

    /// Lets one held read of this kind go on.
    fn step(&self, kind: Reading) {
        let (reads, changed) = &*self.0;
        for held in &mut reads.lock().unwrap().allowed {
            if held.0 == kind {
                held.1 += 1;
            }
        }
        changed.notify_all();
    }

    fn open(&self, kind: Reading) {
        let (reads, changed) = &*self.0;
        reads.lock().unwrap().allowed.retain(|held| held.0 != kind);
        changed.notify_all();
    }

    fn started(&self, kind: Reading) -> Vec<(String, ThreadId)> {
        let reads = self.0 .0.lock().unwrap();
        reads
            .started
            .iter()
            .filter(|read| read.0 == kind)
            .map(|read| (read.1.clone(), read.2))
            .collect()
    }

    /// Waits until `count` reads of this kind were about to start.
    fn wait_for(&self, kind: Reading, count: usize) {
        let deadline = Instant::now() + PATIENCE;
        while self.started(kind).len() < count {
            assert!(Instant::now() < deadline, "no {count} reads of {kind:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// Long enough for a read that should not start to do so.
const A_WHILE: Duration = Duration::from_millis(200);

#[test]
fn folders_are_read_off_the_ui_thread_and_old_answers_are_dropped() {
    let scratch = scratch_tree("stale");
    let gate = Gate::holding(Reading::List);
    let mut window = gate.window();
    window.type_text(&at(&scratch, "check"));
    gate.wait_for(Reading::List, 1);
    let thread = gate.started(Reading::List)[0].1;
    assert_ne!(thread, std::thread::current().id(), "read on the UI thread");
    window.type_text("out-p");
    // The first read ends; its answer is about a text that is gone.
    gate.step(Reading::List);
    gate.wait_for(Reading::List, 2);
    window.settle(A_WHILE);
    assert!(rows(&window).is_empty(), "{:?}", rows(&window));
    gate.open(Reading::List);
    wait_for_rows(&mut window, &[at(&scratch, "checkout-platform")]);
}

#[test]
fn one_list_is_read_at_a_time_and_only_the_newest_waits() {
    let scratch = scratch_tree("newest");
    let gate = Gate::holding(Reading::List);
    let mut window = gate.window();
    let text = at(&scratch, "checkout-p");
    assert!(text.len() > 30);
    for letter in text.chars() {
        window.type_text(&letter.to_string());
    }
    gate.wait_for(Reading::List, 1);
    std::thread::sleep(A_WHILE);
    assert_eq!(gate.started(Reading::List).len(), 1, "one at a time");
    gate.open(Reading::List);
    wait_for_rows(&mut window, &[at(&scratch, "checkout-platform")]);
    let read = gate.started(Reading::List);
    assert_eq!(read.len(), 2, "the texts between are not read");
    assert_eq!(read[1].0, text);
}

#[test]
fn create_is_answered_while_a_list_does_not_end() {
    let scratch = scratch_tree("hung-list");
    let gate = Gate::holding(Reading::List);
    let mut window = gate.window();
    window.type_text(&at(&scratch, "other"));
    gate.wait_for(Reading::List, 1);
    window.enter();
    window.wait("the workspace", |w| w.has("workspace-1"));
    gate.open(Reading::List);
}

#[test]
fn create_does_not_look_twice_while_it_looks() {
    let scratch = scratch_tree("twice");
    let gate = Gate::holding(Reading::Create);
    let mut window = gate.window();
    window.type_text(&at(&scratch, "other"));
    window.enter();
    gate.wait_for(Reading::Create, 1);
    window.enter();
    click(&mut window, &format!("{DIALOG}-confirm"));
    std::thread::sleep(A_WHILE);
    gate.open(Reading::Create);
    window.wait("the workspace", |w| w.has("workspace-1"));
    window.settle(A_WHILE);
    assert_eq!(gate.started(Reading::Create).len(), 1);
    assert_eq!(workspaces(&window), 2);
}

#[test]
fn an_answer_about_a_text_that_is_gone_makes_nothing() {
    let scratch = scratch_tree("late");
    let gate = Gate::holding(Reading::Create);
    let mut window = gate.window();
    window.type_text(&at(&scratch, "other"));
    window.enter();
    gate.wait_for(Reading::Create, 1);
    // The text changes, and Create asks about the new one.
    window.type_text("x");
    window.enter();
    std::thread::sleep(A_WHILE);
    assert_eq!(gate.started(Reading::Create).len(), 1, "one at a time");
    gate.open(Reading::Create);
    // The second answer comes after the first one, so the first was taken
    // and made nothing.
    window.wait("the answer", |w| {
        error(w).as_deref() == Some("There is no such folder.")
    });
    assert_eq!(workspaces(&window), 1);
    assert!(window.has(DIALOG));
}

#[test]
fn the_rows_are_not_tab_stops() {
    let scratch = scratch_tree("tab");
    let mut window = open_dialog();
    window.type_text(&at(&scratch, "check"));
    window.wait("the folders", |w| w.has("folder-row-2"));
    let mut stops = Vec::new();
    for _ in 0..6 {
        window
            .runtime_mut()
            .dispatch(Event::FocusNext { reverse: false })
            .unwrap();
        window.draw();
        stops.push(focused(&window).unwrap_or("").to_owned());
    }
    let cancel = format!("{DIALOG}-cancel");
    let confirm = format!("{DIALOG}-confirm");
    assert_eq!(
        stops,
        [BROWSE, NAME, "ws-grouped", &cancel, &confirm, FOLDER]
    );
}

#[test]
fn create_clears_the_filter_so_the_new_workspace_is_seen() {
    let scratch = scratch_tree("filter");
    let mut window = started();
    click(&mut window, "workspace-filter");
    window.type_text("zzz");
    window.draw();
    assert_eq!(workspaces(&window), 0);
    window.press("new-workspace");
    window.type_text(&at(&scratch, "other"));
    window.enter();
    window.wait("the workspace", |w| w.has("workspace-1"));
    assert_eq!(value(&window, "workspace-filter"), "");
    assert!(window.has("workspace-0"));
}

#[test]
fn spaces_around_a_path_do_not_count() {
    let scratch = scratch_tree("spaces");
    let mut window = started();
    create(&mut window, &format!("  {}  ", at(&scratch, "other")));
    assert_eq!(window.name("workspace-1"), "other");
    window.wait("its folder", |w| w.grid_of(1).text().contains("in:other;"));
}

#[test]
fn a_path_that_ends_in_two_dots_is_named_after_the_folder_it_is() {
    let scratch = scratch_tree("dots");
    let deeper = scratch.folder("outer").join("inner");
    std::fs::create_dir(&deeper).unwrap();
    // The parent of the folder a link leads to is not the link's parent.
    std::os::unix::fs::symlink(&deeper, scratch.0.join("link")).unwrap();
    let mut window = started();
    create(&mut window, &at(&scratch, "link/.."));
    assert_eq!(window.name("workspace-1"), "outer");
    window.wait("its folder", |w| w.grid_of(1).text().contains("in:outer;"));
    window.press("new-workspace");
    window.type_text(&at(&scratch, "other/.."));
    window.draw();
    let name = scratch.0.file_name().unwrap().to_str().unwrap();
    assert_eq!(value(&window, NAME), name);
}

#[test]
fn clicking_a_parent_folder_row_drills_into_subfolders_and_creates() {
    let scratch = Scratch::new("drill-down");
    let repos = scratch.folder("repos");
    std::fs::create_dir(repos.join("billing-web")).unwrap();
    std::fs::create_dir(repos.join("rusterm")).unwrap();

    let mut window = open_dialog();
    window.type_text(&at(&scratch, ""));
    wait_for_rows(&mut window, &[at(&scratch, "repos")]);

    // Clicking `repos` selects it AND immediately lists its child folders.
    click(&mut window, "folder-row-0");
    assert_eq!(value(&window, FOLDER), at(&scratch, "repos"));
    assert_eq!(value(&window, NAME), "repos");
    assert_eq!(focused(&window), Some(FOLDER));
    wait_for_rows(
        &mut window,
        &[
            at(&scratch, "repos/billing-web"),
            at(&scratch, "repos/rusterm"),
        ],
    );

    // Clicking a child folder drills down further, and Create works immediately.
    click(&mut window, "folder-row-0");
    assert_eq!(value(&window, FOLDER), at(&scratch, "repos/billing-web"));
    assert_eq!(value(&window, NAME), "billing-web");
    assert_eq!(focused(&window), Some(FOLDER));
    click(&mut window, &format!("{DIALOG}-confirm"));
    window.wait("the workspace", |w| w.has("workspace-1"));
    assert_eq!(window.name("workspace-1"), "billing-web");
    window.wait("its folder", |w| {
        w.grid_of(1).text().contains("in:billing-web;")
    });
}

/// Drives a live app with an injectable folder picker via `Harness`.
struct PickingHarness {
    harness: Harness,
}

impl PickingHarness {
    fn open(
        pick_folder: impl Fn(Option<PathBuf>) -> Option<PathBuf> + Send + Sync + 'static,
    ) -> Self {
        let clipboard = Clipboard::memory();
        let harness = Harness::open(1000., 600., move |wake| {
            rusterm::live_app_picking(
                move || wake.wake(),
                || {
                    Ok(rusterm::Launch {
                        options: sh(WHERE),
                        fallback: false,
                    })
                },
                clipboard,
                pick_folder,
            )
        });
        let mut this = Self { harness };
        this.wait("initial shell", |h| {
            let dom = h.harness.runtime().dom();
            dom.by_id("terminal-grid-0")
                .and_then(|id| dom.get(id).ok())
                .and_then(|n| n.cell_grid_value())
                .is_some_and(|grid| grid.text().contains("in:;"))
        });
        this.press("new-workspace");
        this
    }

    fn press(&mut self, id: &str) {
        self.harness.runtime_mut().activate(id).unwrap();
        self.harness.draw();
        self.harness.draw();
    }

    fn value(&self, id: &str) -> String {
        let dom = self.harness.runtime().dom();
        let node = dom.by_id(id).unwrap_or_else(|| panic!("no node {id}"));
        dom.get(node).unwrap().text_value().unwrap_or("").to_owned()
    }

    fn focused(&self) -> Option<&str> {
        self.harness.runtime().focused()
    }

    fn has(&self, id: &str) -> bool {
        self.harness.runtime().dom().by_id(id).is_some()
    }

    fn name(&self, id: &str) -> String {
        let dom = self.harness.runtime().dom();
        let node = dom.by_id(id).unwrap_or_else(|| panic!("no node {id}"));
        dom.get(node).unwrap().name().to_owned()
    }

    fn rows(&self) -> Vec<String> {
        (0..)
            .map(|i| format!("folder-row-{i}"))
            .take_while(|id| self.has(id))
            .map(|id| self.name(&id))
            .collect()
    }

    fn wait(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !done(self) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(self.harness.take_wake(left), "timed out waiting for {what}");
        }
    }
}

#[test]
fn browse_button_picks_a_folder_updates_fields_lists_children_and_creates() {
    let scratch = Scratch::new("browse-pick");
    let picked = scratch.folder("picked-project");
    std::fs::create_dir(picked.join("crates")).unwrap();
    std::fs::create_dir(picked.join("docs")).unwrap();

    type PickCall = (Option<PathBuf>, ThreadId);
    let picked_for_cb = picked.clone();
    let seen_calls: Arc<Mutex<Vec<PickCall>>> = Arc::default();
    let seen_clone = Arc::clone(&seen_calls);
    let mut app = PickingHarness::open(move |initial_dir| {
        seen_clone
            .lock()
            .unwrap()
            .push((initial_dir, std::thread::current().id()));
        Some(picked_for_cb.clone())
    });

    app.press(BROWSE);
    let expected_folder = picked.to_string_lossy().into_owned();
    app.wait("picked folder applied", |h| {
        h.value(FOLDER) == expected_folder
    });
    assert_eq!(app.value(NAME), "picked-project");
    assert_eq!(app.focused(), Some(FOLDER));

    // Picker ran off the UI thread with a resolved initial directory.
    let calls = seen_calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_ne!(calls[0].1, std::thread::current().id());
    assert!(calls[0].0.is_some());
    drop(calls);

    // Child folders of the picked folder are immediately listed.
    let expected_rows = vec![
        format!("{expected_folder}/crates"),
        format!("{expected_folder}/docs"),
    ];
    app.wait("picked folder children", |h| h.rows() == expected_rows);

    // Caret is at the end of Folder, and Create opens a workspace in the picked folder.
    app.harness
        .runtime_mut()
        .dispatch(Event::Text("/".into()))
        .unwrap();
    app.harness.draw();
    assert_eq!(app.value(FOLDER), format!("{expected_folder}/"));
    app.press(&format!("{DIALOG}-confirm"));
    app.wait("workspace created", |h| h.has("workspace-1"));
    assert_eq!(app.name("workspace-1"), "picked-project");
}

#[test]
fn browse_button_formats_home_path_with_tilde_and_respects_edited_name() {
    let home = std::fs::canonicalize(std::env::var_os("HOME").expect("HOME")).unwrap();
    // Use an existing subfolder of HOME (no filesystem mutations inside HOME).
    let sub = std::fs::read_dir(&home)
        .unwrap()
        .flatten()
        .find(|entry| {
            entry.file_type().is_ok_and(|kind| kind.is_dir())
                && entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| !name.starts_with('.'))
        })
        .expect("a subfolder in HOME");
    let sub_path = sub.path();
    let sub_name = sub.file_name().into_string().unwrap();

    let picked = sub_path.clone();
    let mut app = PickingHarness::open(move |_| Some(picked.clone()));

    // Edit Name first so picking a folder must preserve the user's custom name.
    app.harness.runtime_mut().activate(NAME).unwrap();
    app.harness
        .runtime_mut()
        .dispatch(Event::Text("custom-name".into()))
        .unwrap();
    app.harness.draw();
    assert_eq!(app.value(NAME), "custom-name");

    app.press(BROWSE);
    let expected_tilde = format!("~/{sub_name}");
    app.wait("tilde folder", |h| h.value(FOLDER) == expected_tilde);
    assert_eq!(app.value(NAME), "custom-name");
    assert_eq!(app.focused(), Some(FOLDER));
}

#[test]
fn browse_button_cancel_preserves_existing_form_state() {
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_cb = Arc::clone(&calls);
    let mut app = PickingHarness::open(move |_| {
        calls_cb.fetch_add(1, Ordering::SeqCst);
        None
    });

    app.harness
        .runtime_mut()
        .dispatch(Event::Text("/tmp".into()))
        .unwrap();
    app.harness.draw();
    assert_eq!(app.value(FOLDER), "/tmp");

    app.press(BROWSE);
    let deadline = Instant::now() + PATIENCE;
    while calls.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < deadline, "picker was never invoked");
        std::thread::sleep(Duration::from_millis(5));
    }
    app.harness.settle(Duration::from_millis(150), PATIENCE);
    assert!(app.has(DIALOG));
    assert_eq!(app.value(FOLDER), "/tmp");
    assert_eq!(app.value(NAME), "tmp");
}

#[test]
fn browse_button_double_click_prevents_concurrent_pickers() {
    let scratch = Scratch::new("browse-guard");
    let first = scratch.folder("first");
    let second = scratch.folder("second");
    let state = Arc::new((Mutex::new((0usize, false)), Condvar::new()));
    let cb_state = Arc::clone(&state);
    let first_cb = first.clone();
    let second_cb = second.clone();

    let mut app = PickingHarness::open(move |_| {
        let (lock, cv) = &*cb_state;
        let mut guard = lock.lock().unwrap();
        guard.0 += 1;
        let call = guard.0;
        cv.notify_all();
        while !guard.1 {
            guard = cv.wait(guard).unwrap();
        }
        Some(if call == 1 {
            first_cb.clone()
        } else {
            second_cb.clone()
        })
    });

    // Click Browse twice while the first picker is blocked: only one panel starts.
    app.press(BROWSE);
    {
        let (lock, cv) = &*state;
        let mut guard = lock.lock().unwrap();
        while guard.0 == 0 {
            guard = cv.wait(guard).unwrap();
        }
    }
    app.press(BROWSE);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        state.0.lock().unwrap().0,
        1,
        "second click is ignored while picking"
    );

    // Release the first picker -> dialog receives `first`.
    {
        let (lock, cv) = &*state;
        lock.lock().unwrap().1 = true;
        cv.notify_all();
    }
    let first_str = first.to_string_lossy().into_owned();
    app.wait("first pick", |h| h.value(FOLDER) == first_str);

    // After the first picker finishes, clicking Browse again works normally.
    app.press(BROWSE);
    let second_str = second.to_string_lossy().into_owned();
    app.wait("second pick", |h| h.value(FOLDER) == second_str);
    assert_eq!(state.0.lock().unwrap().0, 2);
}

fn init_git_repo(dir: &Path, branch: &str) {
    std::fs::create_dir_all(dir).expect("mkdir repo");
    let run = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git runs");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&["init", "-b", branch]);
    std::fs::write(dir.join("README.md"), "hello\n").expect("write README");
    run(&["add", "README.md"]);
    run(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.com",
        "commit",
        "-m",
        "init",
    ]);
}

#[test]
fn quick_tab_picker_lists_group_repos_opens_tab_and_dismisses_with_escape() {
    let scratch = Scratch::new("quick-tab-group");
    let group_dir = scratch.folder("platform-group");
    init_git_repo(&group_dir.join("api"), "main");
    init_git_repo(&group_dir.join("web"), "develop");

    let mut window = started();
    create(&mut window, &group_dir.to_string_lossy());
    window.wait("platform-group shell", |w| {
        w.grid_of(1).text().contains("in:platform-group;")
    });

    // Open via Cmd+Option+T shortcut.
    let cmd_alt = Modifiers {
        meta: true,
        alt: true,
        ..Modifiers::default()
    };
    window.key(Key::Character("t".into()), cmd_alt);
    window.draw();
    assert!(window.has("quick-tab-picker-dialog"));

    // Lists Root + discovered child git repos with branch badges and `open` on root.
    window.wait("the repositories", |w| w.has("quick-tab-row-2"));
    assert_eq!(window.name("quick-tab-row-0"), "Root (platform-group)");
    assert!(says(&window, "quick-tab-row-0", "open"));
    assert_eq!(window.name("quick-tab-row-1"), "api");
    assert!(says(&window, "quick-tab-row-1", "main"));
    assert_eq!(window.name("quick-tab-row-2"), "web");
    assert!(says(&window, "quick-tab-row-2", "develop"));

    // Pressing Esc closes the picker without opening a new tab.
    escape(&mut window);
    assert!(!window.has("quick-tab-picker-dialog"));

    // Re-open via the `#quick-open-tab` button next to `+` and click `api`.
    assert!(window.has("quick-open-tab"));
    window.press("quick-open-tab");
    assert!(window.has("quick-tab-picker-dialog"));
    window.press("quick-tab-row-1");
    assert!(!window.has("quick-tab-picker-dialog"));
    window.wait("api shell", |w| w.grid_of(2).text().contains("in:api;"));

    // Re-opening now marks `api` as `open` and clicking `web` opens a third tab.
    window.press("quick-open-tab");
    assert!(says(&window, "quick-tab-row-1", "open"));
    window.press("quick-tab-row-2");
    window.wait("web shell", |w| w.grid_of(3).text().contains("in:web;"));
    assert!(window.has("session-2"));
}

#[test]
fn quick_tab_picker_lists_worktrees_and_creates_sibling_worktree() {
    let scratch = Scratch::new("quick-tab-repo");
    let repo_dir = scratch.folder("my-service");
    init_git_repo(&repo_dir, "main");

    let mut window = started();
    create(&mut window, &repo_dir.to_string_lossy());
    window.wait("my-service shell", |w| {
        w.grid_of(1).text().contains("in:my-service;")
    });

    // Open picker via `#quick-open-tab` button.
    window.press("quick-open-tab");
    assert!(window.has("quick-tab-picker-dialog"));
    window.wait("the worktrees", |w| {
        w.name("quick-tab-row-0") == "Main checkout (my-service)"
    });
    assert_eq!(window.name("quick-tab-row-0"), "Main checkout (my-service)");
    assert!(says(&window, "quick-tab-row-0", "main"));
    assert!(says(&window, "quick-tab-row-0", "open"));
    assert!(window.has("quick-tab-worktree-input"));
    assert!(window.has("quick-tab-worktree-create"));

    // Type a new worktree name and click Create.
    window.type_text("feat-picker");
    window.press("quick-tab-worktree-create");
    window.wait("closed picker", |w| !w.has("quick-tab-picker-dialog"));
    window.wait("feat-picker shell", |w| {
        w.grid_of(2).text().contains("in:feat-picker;")
    });
    assert!(
        scratch.0.join("my-service-wt/feat-picker/.git").exists(),
        "sibling worktree should be created"
    );

    // Re-opening now shows both Main checkout and the new linked worktree.
    window.press("quick-open-tab");
    assert_eq!(window.name("quick-tab-row-1"), "feat-picker");
    assert!(says(&window, "quick-tab-row-1", "feat-picker"));
    assert!(says(&window, "quick-tab-row-1", "open"));
}

fn read_json_file(file: &Path) -> Option<serde_json::Value> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

fn wait_saved_json(
    file: &Path,
    what: &str,
    done: impl Fn(&serde_json::Value) -> bool,
) -> serde_json::Value {
    let deadline = Instant::now() + PATIENCE;
    loop {
        if let Some(val) = read_json_file(file).filter(|v| done(v)) {
            return val;
        }
        assert!(
            Instant::now() < deadline,
            "not saved: {what}: {:?}",
            read_json_file(file)
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn workspace_settings_edits_folder_and_name_via_typing_persists_and_preserves_running_tabs() {
    let scratch = Scratch::new("ws-settings-type");
    let dir_a = scratch.folder("alpha-dir");
    let dir_b = scratch.folder("beta-group");
    init_git_repo(&dir_b.join("svc-one"), "main");
    let file = scratch.0.join("workspaces.json");

    let mut window = Window::keeping(
        || {
            Ok(rusterm::Launch {
                options: sh(WHERE),
                fallback: false,
            })
        },
        file.clone(),
    );
    window.see("in:;");

    // Create a workspace pointing at dir_a with a custom name.
    window.press("new-workspace");
    window.type_text(&dir_a.to_string_lossy());
    window.draw();
    click(&mut window, NAME);
    retype(&mut window, "Custom WS");
    window.enter();
    window.wait("workspace-1 created", |w| w.has("workspace-1"));
    window.wait("initial tab in alpha-dir", |w| {
        w.grid_of(1).text().contains("in:alpha-dir;")
    });

    // Open Workspace settings via the top-bar edit button (#rename-workspace).
    assert_eq!(window.name("rename-workspace"), "Workspace settings");
    window.press("rename-workspace");
    assert!(window.has(SETTINGS_DIALOG));
    assert_eq!(focused(&window), Some(FOLDER));
    assert_eq!(value(&window, FOLDER), dir_a.to_string_lossy());
    assert_eq!(value(&window, NAME), "Custom WS");
    assert!(window.has(BROWSE));
    let texts = window.texts();
    assert!(texts.contains("Workspace settings"), "{texts}");
    assert!(
        texts.contains(
            "Update workspace folder and name. New tabs and ⌘⌥T discovery use this folder."
        ),
        "{texts}"
    );
    // Matching folders for the pre-filled path appear immediately.
    wait_for_rows(&mut window, &[dir_a.to_string_lossy().into_owned()]);

    // Invalid folder shows inline error without closing.
    retype(&mut window, &at(&scratch, "does-not-exist"));
    click(&mut window, &format!("{SETTINGS_DIALOG}-confirm"));
    window.wait("invalid folder error", |w| {
        error(w).as_deref() == Some("There is no such folder.")
    });
    assert!(window.has(SETTINGS_DIALOG));

    // Change folder to dir_b: custom name is preserved (not wiped by folder edits).
    click(&mut window, FOLDER);
    retype(&mut window, &dir_b.to_string_lossy());
    assert_eq!(value(&window, NAME), "Custom WS");
    window.press("ws-alongside");
    click(&mut window, &format!("{SETTINGS_DIALOG}-confirm"));
    window.wait("settings dialog closes", |w| !w.has(SETTINGS_DIALOG));
    assert_eq!(window.name("workspace-1"), "Custom WS");

    // Existing running tab (session 1) is NOT disturbed.
    assert!(window.has("session-0") && !window.has("session-1"));
    assert!(window.grid_of(1).text().contains("in:alpha-dir;"));
    assert_eq!(focused(&window), Some("terminal-input-1"));

    // Persisted to workspaces.json with updated folder and preserved name.
    let dir_b_str = dir_b.to_string_lossy().into_owned();
    wait_saved_json(&file, "folder updated in workspaces.json", |v| {
        v["workspaces"][1]["name"] == "Custom WS"
            && v["workspaces"][1]["folder"] == dir_b_str
            && v["workspaces"][1]["worktree_layout"] == "alongside"
    });

    // New tabs start in the updated folder (beta-group).
    window.chord("t");
    window.wait("new tab in beta-group", |w| {
        w.grid_of(2).text().contains("in:beta-group;")
    });

    // Quick Tab Picker (⌘⌥T) discovers repos from the updated folder. A thread
    // reads it after the folder changed. A picker that opens before that keeps
    // its first rows where they are, so it is opened again until it was read.
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        window.press("quick-open-tab");
        assert!(window.has("quick-tab-picker-dialog"));
        let read = window.has("quick-tab-row-1") && window.name("quick-tab-row-1") == "svc-one";
        escape(&mut window);
        assert!(!window.has("quick-tab-picker-dialog"));
        if read {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "svc-one is not the second row:\n{}",
            window.texts()
        );
        window.settle(Duration::from_millis(100));
    }

    // Clearing Name on Save falls back to the folder's basename ("beta-group").
    window.press("rename-workspace");
    assert!(window.has(SETTINGS_DIALOG));
    click(&mut window, NAME);
    retype(&mut window, "");
    window.enter();
    window.wait("settings saved fallback name", |w| {
        !w.has(SETTINGS_DIALOG) && w.name("workspace-1") == "beta-group"
    });
    wait_saved_json(&file, "fallback name persisted", |v| {
        v["workspaces"][1]["name"] == "beta-group"
            && v["workspaces"][1]["folder"] == dir_b_str
            && v["workspaces"][1]["worktree_layout"] == "alongside"
    });
}

#[test]
fn workspace_settings_browse_picker_updates_folder_and_persists() {
    let scratch = Scratch::new("ws-settings-browse");
    let initial_dir = scratch.folder("start-dir");
    let picked_dir = scratch.folder("picked-target");
    std::fs::create_dir(picked_dir.join("sub-a")).unwrap();
    let file = scratch.0.join("workspaces.json");
    std::fs::write(
        &file,
        serde_json::to_vec(&serde_json::json!({
            "version": 1,
            "selected": 0,
            "workspaces": [
                {
                    "name": "My Project",
                    "folder": initial_dir.to_string_lossy(),
                    "selected": 0,
                    "tabs": [{ "folder": initial_dir.to_string_lossy() }]
                }
            ]
        }))
        .unwrap(),
    )
    .unwrap();

    let seen_starts: Arc<Mutex<Vec<Option<PathBuf>>>> = Arc::default();
    let seen_cb = Arc::clone(&seen_starts);
    let picked_cb = picked_dir.clone();
    let file_for_app = file.clone();

    let clipboard = Clipboard::memory();
    let harness = Harness::open(1000., 600., move |wake| {
        rusterm::live_app_picking_at(
            move || wake.wake(),
            || {
                Ok(rusterm::Launch {
                    options: sh(WHERE),
                    fallback: false,
                })
            },
            clipboard,
            file_for_app,
            move |start| {
                seen_cb.lock().unwrap().push(start);
                Some(picked_cb.clone())
            },
        )
    });
    let mut app = PickingHarness { harness };
    app.wait("initial shell in start-dir", |h| {
        let dom = h.harness.runtime().dom();
        dom.by_id("terminal-grid-0")
            .and_then(|id| dom.get(id).ok())
            .and_then(|n| n.cell_grid_value())
            .is_some_and(|grid| grid.text().contains("in:start-dir;"))
    });

    // Open Workspace settings and click Browse…
    app.press("rename-workspace");
    assert!(app.has(SETTINGS_DIALOG));
    assert_eq!(app.value(FOLDER), initial_dir.to_string_lossy());
    assert_eq!(app.value(NAME), "My Project");

    app.press(BROWSE);
    let picked_str = picked_dir.to_string_lossy().into_owned();
    app.wait("picked folder applied in settings", |h| {
        h.value(FOLDER) == picked_str
    });
    // Picker started in the workspace's existing folder, custom name stayed intact,
    // and subfolders of the picked folder are listed for drill-down.
    assert_eq!(
        *seen_starts.lock().unwrap(),
        vec![Some(initial_dir.clone())]
    );
    assert_eq!(app.value(NAME), "My Project");
    app.wait("picked children listed", |h| {
        h.rows() == vec![format!("{picked_str}/sub-a")]
    });

    // Click Save -> closes dialog, preserves custom name and running tab, persists folder.
    app.press(&format!("{SETTINGS_DIALOG}-confirm"));
    app.wait("settings dialog closed", |h| !h.has(SETTINGS_DIALOG));
    assert_eq!(app.name("workspace-0"), "My Project");
    assert!(app.has("terminal-grid-0") && !app.has("terminal-grid-1"));

    wait_saved_json(&file, "browsed folder persisted", |v| {
        v["workspaces"][0]["name"] == "My Project" && v["workspaces"][0]["folder"] == picked_str
    });
}

#[test]
fn down_up_and_tab_navigate_and_complete_folder_rows() {
    let scratch = scratch_tree("dialog-keys");
    let mut window = open_dialog();
    // Key hint of the design is visible.
    assert!(window.has("workspace-dialog-hint"));

    window.type_text(&at(&scratch, "check"));
    let expected = ["check-tools", "checkout-docs", "checkout-platform"].map(|n| at(&scratch, n));
    wait_for_rows(&mut window, &expected);

    // Down twice chooses row 1 ("checkout-docs"); Up wraps back to row 0 then row 2.
    assert_eq!(
        window.key(Key::ArrowDown, Modifiers::default()),
        Routed::Handler
    );
    window.draw();
    assert_eq!(
        window.key(Key::ArrowDown, Modifiers::default()),
        Routed::Handler
    );
    window.draw();
    // Tab completes the Folder field with the chosen row and leaves caret at end.
    assert_eq!(window.key(Key::Tab, Modifiers::default()), Routed::Handler);
    window.draw();
    assert_eq!(value(&window, FOLDER), expected[1]);
    assert_eq!(focused(&window), Some(FOLDER));
    window.type_text("/sub");
    assert_eq!(value(&window, FOLDER), format!("{}/sub", expected[1]));

    // When no rows match, the key handler does not consume Tab so focus can
    // move to the next field.
    let mut window = open_dialog();
    window.type_text(&at(&scratch, "no-such-folder-xyz"));
    window.settle(A_WHILE);
    assert!(rows(&window).is_empty());
    assert_eq!(window.key(Key::Tab, Modifiers::default()), Routed::Field);
}

#[test]
fn workspace_pin_context_menu_and_sidebar_sort_enforce_strict_partition() {
    use rusterm::{Program, Rusterm, Session, Status, Workspace};
    use surface_app::KeyPress;

    let tab = |name: &str, status: Status| {
        Session::new(&format!("~/ws/{name}"), None, Program::Claude, status)
    };
    let rusterm = Rusterm::new(vec![
        Workspace::new("qa-10", vec![tab("a", Status::Idle)]),
        Workspace::new("devops", vec![tab("b", Status::Done)]),
        Workspace::new("qa-2", vec![tab("c", Status::Waiting)]),
        Workspace::new("qa-1", vec![tab("d", Status::Failed)]),
    ]);

    let mut harness = Harness::open(1000., 640., move |wake| {
        rusterm::app(move || wake.wake(), rusterm)
    });
    harness.draw();
    harness.draw();

    let has = |h: &Harness, id: &str| h.runtime().dom().by_id(id).is_some();
    let name_of = |h: &Harness, id: &str| {
        let dom = h.runtime().dom();
        let node = dom.by_id(id).unwrap_or_else(|| panic!("no node {id}"));
        dom.get(node).unwrap().name().to_owned()
    };
    let ws_names = |h: &Harness| -> Vec<String> {
        (0..4)
            .map(|i| name_of(h, &format!("workspace-{i}")))
            .collect()
    };
    let right_click = |h: &mut Harness, id: &str| {
        let bounds = {
            let dom = h.runtime().dom();
            let node = dom.by_id(id).unwrap();
            h.runtime().computed().unwrap().nodes[node.index()].bounds
        };
        h.runtime_mut()
            .dispatch(Event::SecondaryDown {
                x: bounds.x + bounds.width / 2.,
                y: bounds.y + bounds.height / 2.,
            })
            .unwrap();
        h.draw();
        h.draw();
    };
    let press = |h: &mut Harness, id: &str| {
        h.runtime_mut().activate(id).unwrap();
        h.draw();
        h.draw();
    };

    assert_eq!(ws_names(&harness), ["qa-10", "devops", "qa-2", "qa-1"]);
    assert!(!has(&harness, "pinned-workspaces-divider"));
    assert!(has(&harness, "workspace-sort"));

    // Right-click "devops" (workspace-1) -> opens #workspace-menu, Esc dismisses cleanly.
    right_click(&mut harness, "workspace-1");
    assert!(has(&harness, "workspace-menu"));
    assert!(has(&harness, "workspace-menu-pin"));
    assert!(has(&harness, "workspace-menu-settings"));
    assert!(has(&harness, "workspace-menu-move-up"));
    assert!(has(&harness, "workspace-menu-move-down"));
    assert!(has(&harness, "workspace-menu-close"));
    harness.runtime_mut().dispatch(Event::Cancel).unwrap();
    harness.draw();
    assert!(!has(&harness, "workspace-menu"));

    // Right-click "devops" and pin it -> moves to index 0 with pin icon and divider.
    right_click(&mut harness, "workspace-1");
    press(&mut harness, "workspace-menu-pin");
    assert!(!has(&harness, "workspace-menu"));
    assert_eq!(ws_names(&harness), ["devops", "qa-10", "qa-2", "qa-1"]);
    assert!(has(&harness, "workspace-0-pin"));
    assert!(has(&harness, "pinned-workspaces-divider"));

    // Right-click pinned "devops": Close workspace is omitted; selecting it also hides top-bar close.
    right_click(&mut harness, "workspace-0");
    assert!(!has(&harness, "workspace-menu-close"));
    harness.runtime_mut().dispatch(Event::Cancel).unwrap();
    harness.draw();

    press(&mut harness, "workspace-0");
    assert!(!has(&harness, "close-workspace"));

    // Switch back to "qa-10" (index 1) and test ⌘⇧↑ cannot cross into pinned zone.
    press(&mut harness, "workspace-1");
    assert!(has(&harness, "close-workspace"));
    let cmd_shift = Modifiers {
        meta: true,
        shift: true,
        ..Modifiers::default()
    };
    let up_press = KeyPress::new(Key::ArrowUp, cmd_shift);
    harness.runtime_mut().shortcut(&up_press).unwrap();
    harness.draw();
    assert_eq!(ws_names(&harness), ["devops", "qa-10", "qa-2", "qa-1"]);

    // Open #workspace-sort-menu, verify Esc closes it, then pick Status sort.
    press(&mut harness, "workspace-sort");
    assert!(has(&harness, "workspace-sort-menu"));
    harness.runtime_mut().dispatch(Event::Cancel).unwrap();
    harness.draw();
    assert!(!has(&harness, "workspace-sort-menu"));

    press(&mut harness, "workspace-sort");
    press(&mut harness, "workspace-sort-status");
    assert!(!has(&harness, "workspace-sort-menu"));
    // Pinned "devops" stays at 0; unpinned sorted Failed ("qa-1") > Waiting ("qa-2") > Idle ("qa-10").
    assert_eq!(ws_names(&harness), ["devops", "qa-1", "qa-2", "qa-10"]);

    // Switch to Name sort -> natural numeric order in unpinned zone.
    press(&mut harness, "workspace-sort");
    press(&mut harness, "workspace-sort-name");
    assert_eq!(ws_names(&harness), ["devops", "qa-1", "qa-2", "qa-10"]);

    // Switch to Recent sort: "qa-10" was selected most recently so it rises to index 1;
    // selecting "qa-2" (now at index 3) bumps it to index 1 right below pinned "devops".
    press(&mut harness, "workspace-sort");
    press(&mut harness, "workspace-sort-recent");
    assert_eq!(ws_names(&harness), ["devops", "qa-10", "qa-1", "qa-2"]);
    press(&mut harness, "workspace-3");
    assert_eq!(ws_names(&harness), ["devops", "qa-2", "qa-10", "qa-1"]);

    // Manual ⌘⇧↓ on "qa-2" (index 1 -> 2) works within unpinned zone.
    let down_press = KeyPress::new(Key::ArrowDown, cmd_shift);
    harness.runtime_mut().shortcut(&down_press).unwrap();
    harness.draw();
    assert_eq!(ws_names(&harness), ["devops", "qa-10", "qa-2", "qa-1"]);
}

#[test]
fn quick_tab_picker_covers_plain_folder_existing_row_and_worktree_errors() {
    let scratch = Scratch::new("qtp-cov");
    let plain = scratch.folder("plain-only");
    let repo = scratch.folder("git-repo");
    init_git_repo(&repo, "main");
    let file = scratch.0.join("workspaces.json");

    let mut window = Window::keeping(
        || {
            Ok(rusterm::Launch {
                options: sh(WHERE),
                fallback: false,
            })
        },
        file,
    );
    window.see("in:;");

    // Create a plain-folder workspace and open the Quick Tab Picker on it.
    window.press("new-workspace");
    window.type_text(&plain.to_string_lossy());
    window.enter();
    window.wait("plain workspace created", |w| w.has("workspace-1"));

    window.press("quick-open-tab");
    assert!(window.has("quick-tab-picker-dialog"));
    assert!(window.has("quick-tab-row-0"));
    window.press("quick-tab-row-0");
    assert!(!window.has("quick-tab-picker-dialog"));

    // Create a git-repo workspace and open Quick Tab Picker on it.
    window.press("new-workspace");
    window.type_text(&repo.to_string_lossy());
    window.enter();
    window.wait("repo workspace created", |w| w.has("workspace-2"));

    window.press("quick-open-tab");
    assert!(window.has("quick-tab-worktree-input"));

    // Empty worktree submit shows validation error.
    window.press("quick-tab-worktree-create");
    assert!(window.has("quick-tab-picker-dialog"));

    // Invalid worktree name ("-bad") shows error from `ensure_sibling_worktree`.
    click(&mut window, "quick-tab-worktree-input");
    window.type_text("-bad");
    window.press("quick-tab-worktree-create");
    assert!(window.has("quick-tab-picker-dialog"));

    // Clicking row 0 (already open main worktree) switches to existing tab and closes dialog.
    window.press("quick-tab-row-0");
    assert!(!window.has("quick-tab-picker-dialog"));
}

/// The choice of "Worktree location" that is on.
fn layout(window: &Window) -> &'static str {
    let dom = window.runtime().dom();
    let on = |id: &str| {
        let node = dom.by_id(id).unwrap_or_else(|| panic!("no node {id}"));
        dom.get(node).unwrap().is_checked() == Some(true)
    };
    match (on("ws-grouped"), on("ws-alongside")) {
        (true, false) => "grouped",
        (false, true) => "alongside",
        both => panic!("not one choice: {both:?}"),
    }
}

/// `<scratch>/shop/main`, a repository, with the linked worktree
/// `<scratch>/shop/linked`, and the repository `<scratch>/plain`.
fn shop(test: &str) -> Scratch {
    let scratch = Scratch::new(test);
    let main = scratch.0.join("shop/main");
    init_git_repo(&main, "main");
    let added = std::process::Command::new("git")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .arg("-C")
        .arg(&main)
        .args(["worktree", "add", "-q", "-b", "linked", "../linked"])
        .status()
        .unwrap();
    assert!(added.success());
    init_git_repo(&scratch.0.join("plain"), "main");
    scratch
}

/// The window with the dialog, which keeps its workspaces in `file`.
fn keeping_dialog(file: &Path) -> Window {
    let mut window = Window::keeping(
        || {
            Ok(rusterm::Launch {
                options: sh(WHERE),
                fallback: false,
            })
        },
        file.to_path_buf(),
    );
    window.see("in:;");
    window.press("new-workspace");
    window
}

#[test]
fn a_folder_named_main_gives_the_repo_name_and_alongside() {
    let scratch = shop("main-shown");
    let file = scratch.0.join("workspaces.json");
    let mut window = keeping_dialog(&file);
    assert_eq!(layout(&window), "grouped");
    window.type_text(&at(&scratch, "shop/main"));
    window.draw();
    assert_eq!(value(&window, NAME), "shop");
    window.wait("Alongside", |w| layout(w) == "alongside");

    // It follows the folder until the user chooses.
    retype(&mut window, &at(&scratch, "plain"));
    assert_eq!(value(&window, NAME), "plain");
    window.wait("Grouped", |w| layout(w) == "grouped");
    retype(&mut window, &at(&scratch, "shop/linked"));
    assert_eq!(value(&window, NAME), "linked");
    window.wait("Alongside for a linked worktree", |w| {
        layout(w) == "alongside"
    });

    retype(&mut window, &at(&scratch, "shop/main"));
    window.enter();
    window.wait("the workspace", |w| w.has("workspace-1"));
    assert_eq!(window.name("workspace-1"), "shop");
    wait_saved_json(&file, "the name and the layout", |v| {
        v["workspaces"][1]["name"] == "shop" && v["workspaces"][1]["worktree_layout"] == "alongside"
    });
}

#[test]
fn a_layout_that_the_user_chose_stays_when_the_folder_changes() {
    let scratch = shop("main-chosen");
    let file = scratch.0.join("workspaces.json");
    let mut window = keeping_dialog(&file);
    window.type_text(&at(&scratch, "shop/linked"));
    window.wait("Alongside", |w| layout(w) == "alongside");
    window.press("ws-grouped");
    click(&mut window, FOLDER);
    retype(&mut window, &at(&scratch, "shop/main"));
    wait_for_rows(&mut window, &[at(&scratch, "shop/main")]);
    assert_eq!(layout(&window), "grouped");
    window.enter();
    window.wait("the workspace", |w| w.has("workspace-1"));
    assert_eq!(window.name("workspace-1"), "shop");
    wait_saved_json(&file, "the chosen layout", |v| {
        v["workspaces"][1]["name"] == "shop" && v["workspaces"][1]["worktree_layout"] == "grouped"
    });
}

#[test]
fn create_gives_the_right_layout_before_the_folders_are_listed() {
    let scratch = shop("main-fast");
    let gate = Gate::holding(Reading::List);
    let mut window = gate.window();
    window.type_text(&at(&scratch, "shop/linked"));
    window.enter();
    window.wait("the workspace", |w| w.has("workspace-1"));
    window.press("rename-workspace");
    assert!(window.has(SETTINGS_DIALOG));
    assert_eq!(layout(&window), "alongside");
    gate.open(Reading::List);
}

/// [`shop`] with the link `<scratch>/link` to `<scratch>/shop/main`.
fn linked_shop(test: &str) -> Scratch {
    let scratch = shop(test);
    std::os::unix::fs::symlink(scratch.0.join("shop/main"), scratch.0.join("link")).unwrap();
    scratch
}

#[test]
fn a_link_to_a_folder_named_main_gives_the_repo_name() {
    let scratch = linked_shop("link-shown");
    let file = scratch.0.join("workspaces.json");
    let link = at(&scratch, "link");
    let mut window = keeping_dialog(&file);
    window.type_text(&link);
    window.wait("the name of the repository", |w| value(w, NAME) == "shop");
    assert_eq!(layout(&window), "alongside");
    window.enter();
    window.wait("the workspace", |w| w.has("workspace-1"));
    assert_eq!(window.name("workspace-1"), "shop");
    // The folder stays the one that was typed.
    wait_saved_json(&file, "the name and the link", |v| {
        v["workspaces"][1]["name"] == "shop" && v["workspaces"][1]["folder"] == link.as_str()
    });
}

#[test]
fn create_gives_the_name_behind_a_link_before_the_folders_are_listed() {
    let scratch = linked_shop("link-fast");
    let gate = Gate::holding(Reading::List);
    let mut window = gate.window();
    window.type_text(&at(&scratch, "link"));
    window.enter();
    window.wait("the workspace", |w| w.has("workspace-1"));
    assert_eq!(window.name("workspace-1"), "shop");
    gate.open(Reading::List);
}

#[test]
fn a_name_cleared_in_the_settings_is_the_one_behind_the_link() {
    let scratch = linked_shop("link-settings");
    let mut window = open_dialog();
    window.type_text(&at(&scratch, "link"));
    click(&mut window, NAME);
    retype(&mut window, "mine");
    window.enter();
    window.wait("the workspace", |w| w.has("workspace-1"));
    assert_eq!(window.name("workspace-1"), "mine");
    window.press("rename-workspace");
    click(&mut window, NAME);
    retype(&mut window, "");
    window.enter();
    window.wait("the settings close", |w| !w.has(SETTINGS_DIALOG));
    assert_eq!(window.name("workspace-1"), "shop");
}

#[test]
fn a_press_on_the_layout_that_is_on_wins_over_a_later_list() {
    let scratch = shop("early-press");
    // Create before the folders are listed, and after.
    for listed in [false, true] {
        let gate = Gate::holding(Reading::List);
        let mut window = gate.window();
        window.type_text(&at(&scratch, "shop/main"));
        assert_eq!(layout(&window), "grouped", "no list came yet");
        click(&mut window, "ws-grouped");
        assert_eq!(layout(&window), "grouped");
        if listed {
            gate.open(Reading::List);
            wait_for_rows(&mut window, &[at(&scratch, "shop/main")]);
            assert_eq!(layout(&window), "grouped", "what was pressed is shown");
        }
        click(&mut window, &format!("{DIALOG}-confirm"));
        window.wait("the workspace", |w| w.has("workspace-1"));
        window.press("rename-workspace");
        assert!(window.has(SETTINGS_DIALOG));
        assert_eq!(layout(&window), "grouped", "listed: {listed}");
        gate.open(Reading::List);
    }
}

#[test]
fn settings_keep_the_layout_and_a_cleared_name_takes_the_repo_name() {
    let scratch = shop("main-settings");
    let file = scratch.0.join("workspaces.json");
    let mut window = keeping_dialog(&file);
    window.type_text(&at(&scratch, "plain"));
    window.enter();
    window.wait("the workspace", |w| w.has("workspace-1"));

    window.press("rename-workspace");
    retype(&mut window, &at(&scratch, "shop/main"));
    wait_for_rows(&mut window, &[at(&scratch, "shop/main")]);
    assert_eq!(value(&window, NAME), "plain");
    assert_eq!(layout(&window), "grouped");
    click(&mut window, NAME);
    retype(&mut window, "");
    window.enter();
    window.wait("the settings close", |w| !w.has(SETTINGS_DIALOG));
    assert_eq!(window.name("workspace-1"), "shop");
    wait_saved_json(&file, "the name, and the same layout", |v| {
        v["workspaces"][1]["name"] == "shop" && v["workspaces"][1]["worktree_layout"] == "grouped"
    });
}

#[test]
fn the_picker_puts_a_worktree_where_the_command_does() {
    for (choice, place) in [("grouped", "shop/main-wt"), ("alongside", "shop")] {
        for start in ["shop/main", "shop/linked"] {
            let scratch = shop("main-picker");
            let mut window = open_dialog();
            window.type_text(&at(&scratch, start));
            wait_for_rows(&mut window, &[at(&scratch, start)]);
            if layout(&window) != choice {
                window.press(&format!("ws-{choice}"));
            }
            click(&mut window, &format!("{DIALOG}-confirm"));
            window.wait("the workspace", |w| w.has("workspace-1"));
            window.press("quick-open-tab");
            click(&mut window, "quick-tab-worktree-input");
            window.type_text("picked");
            window.press("quick-tab-worktree-create");
            window.wait("its shell", |w| w.has("session-1"));
            let made = scratch.0.join(place).join("picked/.git");
            assert!(made.exists(), "{choice} from {start}");
        }
    }
}
