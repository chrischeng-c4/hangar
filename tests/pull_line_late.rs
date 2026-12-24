//! The pull request line of the Inspector while the disk is late (#298,
//! `docs/pull-request-lookup.md`, "The window does not read the checkout
//! itself"). A named pipe in the place of `.git/config` stands in for a disk
//! that does not answer, and a stub `gh` on `PATH` answers for the network.

mod support;

use std::fs::File;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rusterm::pull_request::checkouts_read_by_this_thread;
use rusterm::Launch;
use serde_json::json;
use support::{sh, Scratch, Window, PATIENCE};

/// The window waits for no file. Far less than [`HELD`], and enough for a busy
/// computer.
const AT_ONCE: Duration = Duration::from_secs(4);
/// How long a file is late when the test does not let it go: a window that
/// waits for it fails and does not hang.
const HELD: Duration = Duration::from_secs(8);

const AGENT: &str =
    "stty -echo; printf '\\033]7501;state=working:app=claude-code\\033\\\\'; echo ready; read a; echo got-$a; read b";

/// A `gh` that finds pull request 7 for `owner/repo-7`. All tests share it, as
/// they share `PATH`.
fn stub_gh() {
    static BIN: OnceLock<Scratch> = OnceLock::new();
    BIN.get_or_init(|| {
        let bin = Scratch::new("pr-late-bin");
        let gh = bin.0.join("gh");
        let script = r#"#!/bin/sh
n=$(printf '%s' "$*" | sed 's/.*owner\/repo-\([0-9]*\).*/\1/')
printf '[{"number":%s,"title":"Title %s","url":"https://github.com/owner/repo-%s/pull/%s","reviewDecision":"APPROVED","statusCheckRollup":[]}]' "$n" "$n" "$n" "$n"
"#;
        std::fs::write(&gh, script).unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", format!("{}:{path}", bin.0.display()));
        bin
    });
}

/// A folder that is a checkout of `owner/repo-<number>` on `main`.
struct Checkout {
    folder: PathBuf,
    text: String,
    late: Arc<Mutex<Late>>,
}

/// The file that does not answer.
#[derive(Default)]
struct Late {
    /// The end that writes, once somebody reads. While it is open, the read
    /// waits.
    pipe: Option<File>,
    released: bool,
}

/// The end of the pipe that writes. It opens only while somebody reads.
fn writer(pipe: &Path) -> Option<File> {
    let mut open = std::fs::OpenOptions::new();
    open.write(true).custom_flags(libc::O_NONBLOCK);
    open.open(pipe).ok()
}

impl Checkout {
    fn new(root: &Path, number: usize) -> Self {
        let folder = root.join(format!("repo-{number}"));
        std::fs::create_dir_all(folder.join(".git")).unwrap();
        std::fs::write(folder.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let text =
            format!("[remote \"origin\"]\n\turl = https://github.com/owner/repo-{number}.git\n");
        std::fs::write(folder.join(".git/config"), &text).unwrap();
        Self {
            folder,
            text,
            late: Arc::default(),
        }
    }

    /// From now on a read of its configuration waits.
    fn hold(&self) {
        let config = self.folder.join(".git/config");
        std::fs::remove_file(&config).unwrap();
        let made = std::process::Command::new("/usr/bin/mkfifo")
            .arg(&config)
            .status();
        assert!(made.expect("mkfifo").success());
        let (folder, text) = (self.folder.clone(), self.text.clone());
        let late = Arc::clone(&self.late);
        std::thread::spawn(move || {
            std::thread::sleep(HELD);
            let_go(&folder, &text, &late);
        });
    }

    fn release(&self) {
        let_go(&self.folder, &self.text, &self.late);
    }

    /// Lets the window go on until somebody reads the configuration. The read
    /// goes on waiting.
    fn wait_for_reader(&self, window: &mut Window) {
        let end = Instant::now() + PATIENCE;
        let config = self.folder.join(".git/config");
        loop {
            let mut late = self.late.lock().unwrap();
            assert!(!late.released, "it was let go");
            late.pipe = late.pipe.take().or_else(|| writer(&config));
            if late.pipe.is_some() {
                return;
            }
            drop(late);
            assert!(Instant::now() < end, "nobody reads the folder");
            // The window learns from a wake which program is in the tab.
            window.wakes_within(Duration::from_millis(10));
        }
    }
}

/// The disk answers: those who wait for the file get its text, and the file is
/// a plain one from now on.
fn let_go(folder: &Path, text: &str, late: &Mutex<Late>) {
    let mut late = late.lock().unwrap();
    if std::mem::replace(&mut late.released, true) {
        return;
    }
    let (config, pipe) = (folder.join(".git/config"), folder.join(".git/late"));
    let fresh = folder.join(".git/fresh");
    // The folder can be gone with its test.
    if std::fs::rename(&config, &pipe).is_err() || std::fs::write(&fresh, text).is_err() {
        return;
    }
    let _ = std::fs::rename(&fresh, &config);
    // Without a reader it does not open, and nobody waits.
    if let Some(mut pipe) = late.pipe.take().or_else(|| writer(&pipe)) {
        let _ = pipe.write_all(text.as_bytes());
    }
}

/// A window with an agent in a tab of each folder. The first one is shown.
fn window(root: &Path, folders: &[&Checkout]) -> Window {
    stub_gh();
    let tabs: Vec<_> = folders
        .iter()
        .map(|checkout| json!({ "folder": checkout.folder.to_str().unwrap() }))
        .collect();
    let saved = json!({
        "version": 1,
        "selected": 0,
        "workspaces": [{ "name": "home", "folder": null, "selected": 0, "tabs": tabs }],
    });
    let file = root.join("workspaces.json");
    std::fs::write(&file, serde_json::to_vec(&saved).unwrap()).unwrap();
    let mut window = Window::keeping(
        || {
            Ok(Launch {
                options: sh(AGENT),
                fallback: false,
            })
        },
        file,
    );
    window.resize(1280., 800.);
    window
}

fn at_once<T>(what: &str, act: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let done = act();
    let took = start.elapsed();
    assert!(took < AT_ONCE, "{what} waited for the disk: {took:?}");
    done
}

fn shows(window: &Window, number: usize) -> bool {
    window.has("inspector-pr-line")
        && window
            .name("inspector-pr-line")
            .contains(&format!("#{number},"))
}

fn root_of(scratch: &Scratch) -> PathBuf {
    std::fs::canonicalize(&scratch.0).unwrap()
}

#[test]
fn a_folder_that_answers_late_does_not_hold_the_window() {
    let scratch = Scratch::new("pr-late");
    let root = root_of(&scratch);
    let late = Checkout::new(&root, 1);
    late.hold();
    let mut window = window(&root, &[&late]);
    let reads = checkouts_read_by_this_thread();

    // The line is asked for when the agent is there, so in one of these.
    at_once("the Inspector and a key", || {
        window.press("inspector-toggle-btn");
        window.see("ready");
        window.type_text("key");
        window.enter();
        window.see("got-key");
    });
    assert!(!window.has("inspector-pr-line"), "nothing is known yet");

    late.release();
    window.wait("the line", |w| shows(w, 1));
    assert_eq!(
        checkouts_read_by_this_thread(),
        reads,
        "the window read the checkout itself"
    );
}

#[test]
fn a_tab_that_was_left_does_not_put_its_line_into_another() {
    let scratch = Scratch::new("pr-left");
    let root = root_of(&scratch);
    let (late, other) = (Checkout::new(&root, 2), Checkout::new(&root, 3));
    late.hold();
    let mut window = window(&root, &[&late, &other]);
    at_once("two tabs", || {
        window.press("inspector-toggle-btn");
        window.see("ready");
        late.wait_for_reader(&mut window);
        window.press("session-1");
        window.wait("the other agent", |w| {
            w.has("terminal-grid-1") && w.grid_of(1).text().contains("ready")
        });
    });
    assert!(!window.has("inspector-pr-line"));

    late.release();
    window.wait("a line", |w| w.has("inspector-pr-line"));
    assert!(shows(&window, 3), "{}", window.name("inspector-pr-line"));
}

/// A line that goes away and comes back at each change of tab would move what
/// is below it.
#[test]
fn a_tab_that_is_shown_again_has_its_line_in_the_first_frame() {
    let scratch = Scratch::new("pr-again");
    let root = root_of(&scratch);
    let (one, two) = (Checkout::new(&root, 4), Checkout::new(&root, 5));
    let mut window = window(&root, &[&one, &two]);
    window.press("inspector-toggle-btn");
    window.wait("the first line", |w| shows(w, 4));
    window.press("session-1");
    window.wait("the second line", |w| shows(w, 5));

    // Also when its folder does not answer now.
    one.hold();
    let reads = checkouts_read_by_this_thread();
    at_once("the first tab", || window.press("session-0"));
    assert!(shows(&window, 4), "{}", window.texts());
    assert_eq!(checkouts_read_by_this_thread(), reads);
}

#[test]
fn a_window_that_closes_does_not_wait_for_the_folder() {
    let scratch = Scratch::new("pr-close");
    let root = root_of(&scratch);
    let late = Checkout::new(&root, 6);
    let mut window = window(&root, &[&late]);
    window.see("ready");
    late.hold();
    at_once("the Inspector", || {
        window.press("inspector-toggle-btn");
        late.wait_for_reader(&mut window);
    });
    at_once("the end of the window", || drop(window));
}
