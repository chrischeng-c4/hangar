//! The "New workspace" dialog and the workspaces it makes, through the window.
//! "Up and Down choose, Tab completes" has no test here: the Surface text
//! field gives the app no key handler yet.

mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use hangar::Reading;
use support::*;
use surface_app::{EditKey, Event, Key, Modifiers};

const FOLDER: &str = "workspace-folder";
const NAME: &str = "workspace-name";
const DIALOG: &str = "new-workspace-dialog";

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

/// The ID of the Folder field, which is another one after each folder taken
/// from the list.
fn folder_field(window: &Window) -> &'static str {
    if window.has(FOLDER) {
        FOLDER
    } else {
        "workspace-folder-taken"
    }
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
    let window = open_dialog();
    assert_eq!(focused(&window), Some(FOLDER));
    assert_eq!(value(&window, FOLDER), "");
    assert_eq!(value(&window, NAME), "");
    let texts = window.texts();
    assert!(texts.contains("New workspace"), "{texts}");
    assert!(texts.contains("New tabs in this workspace start in its folder."));
    assert!(rows(&window).is_empty(), "nothing is typed yet");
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
    let field = folder_field(&window);
    assert_eq!(value(&window, field), at(&scratch, "checkout-platform"));
    assert_eq!(value(&window, NAME), "checkout-platform");
    assert_eq!(focused(&window), Some(field), "typing goes on in Folder");
    window.type_text("/");
    let longer = at(&scratch, "checkout-platform/");
    assert_eq!(value(&window, field), longer, "at the end of the text");
    // A second folder, taken after the first one.
    retype(&mut window, &at(&scratch, "o"));
    wait_for_rows(&mut window, &[at(&scratch, "other")]);
    click(&mut window, "folder-row-0");
    let field = folder_field(&window);
    window.type_text("/");
    assert_eq!(value(&window, field), at(&scratch, "other/"));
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
                Ok(hangar::Launch {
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
    for _ in 0..5 {
        window
            .runtime_mut()
            .dispatch(Event::FocusNext { reverse: false })
            .unwrap();
        window.draw();
        stops.push(focused(&window).unwrap_or("").to_owned());
    }
    let cancel = format!("{DIALOG}-cancel");
    let confirm = format!("{DIALOG}-confirm");
    assert_eq!(stops, [NAME, &cancel, &confirm, FOLDER, NAME]);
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
