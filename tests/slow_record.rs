//! The record of slow moments, with a stand-in for each stage that is late.
//! See `docs/slow-record.md`.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use rusterm::daemon::SpawnSessionRequest;
use rusterm::daemon_client::DaemonClient;
use serde_json::Value;
use surface_app::{Event, Key, KeyPress, Modifiers};
use surface_platform::Clipboard;

mod support;

use support::slow_app::{command, empty_home, grid, wait, App, LAUNCH_TAKES, LOCKED};
use support::{sh, PATIENCE};

const LATE: Duration = Duration::from_millis(300);
/// Timers can end a little early.
const AT_LEAST: u64 = 290;

struct Recorded {
    app: App,
    file: PathBuf,
}

impl Recorded {
    fn open(tag: &str) -> Self {
        Self::with(tag, |_| {})
    }

    /// `before` finds the `rustermd` that the window is going to attach to.
    fn with(tag: &str, before: impl FnOnce(&DaemonClient)) -> Self {
        empty_home();
        let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("slow-record-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("a folder");
        let kept = Some(folder.join("workspaces.json"));
        let mut app = App::keeping(tag, Clipboard::memory(), kept, before);
        app.settle();
        let file = folder.join("slow.jsonl");
        // The start of the window can be late too.
        let recorded = Self { app, file };
        recorded.forget();
        recorded
    }

    fn forget(&self) {
        let _ = std::fs::remove_file(&self.file);
    }

    fn text(&self) -> String {
        std::fs::read_to_string(&self.file).unwrap_or_default()
    }

    fn lines(&self, stage: &str) -> Vec<Value> {
        let text = self.text();
        let whole = text.rsplit_once('\n').map_or("", |(whole, _)| whole);
        whole
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).expect("a line"))
            .filter(|line| line["stage"] == stage)
            .collect()
    }

    /// Serves the window until there is a line of this stage for the tab.
    fn line(&mut self, stage: &str, tab: u64) -> Value {
        let end = Instant::now() + PATIENCE;
        loop {
            let found = self.lines(stage);
            if let Some(line) = found.into_iter().find(|line| line["tab"] == tab) {
                return line;
            }
            assert!(Instant::now() < end, "no {stage}: {}", self.text());
            self.app.serve(Duration::from_millis(10));
        }
    }

    fn turn(&self) -> Value {
        let end = Instant::now() + PATIENCE;
        loop {
            if let Some(line) = self.lines("turn").pop() {
                return line;
            }
            assert!(Instant::now() < end, "no turn");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn types(&mut self, text: &str) {
        let runtime = self.app.harness.runtime_mut();
        runtime.dispatch(Event::Text(text.into())).expect("a text");
    }

    fn enter(&mut self) {
        let press = KeyPress::new(Key::Enter, Modifiers::default());
        let runtime = self.app.harness.runtime_mut();
        assert!(runtime.key(&press).expect("the key"));
    }
}

fn ms(line: &Value, name: &str) -> u64 {
    line[name]
        .as_u64()
        .unwrap_or_else(|| panic!("{name}: {line}"))
}

#[test]
fn a_key_that_rustermd_takes_late_is_recorded_twice() {
    let mut window = Recorded::open("write");
    window.app.daemon.hold(&["write_user"], LATE);
    window.enter();
    let line = window.line("key to rustermd", 0);
    assert!(ms(&line, "rustermd") >= AT_LEAST, "{line}");
    assert!(ms(&line, "ms") >= ms(&line, "rustermd"), "{line}");
    let line = window.line("key to picture", 0);
    assert!(ms(&line, "rustermd") >= AT_LEAST, "{line}");
}

#[test]
fn a_key_behind_a_late_one_waits_in_the_queue() {
    let mut window = Recorded::open("queue");
    window.app.daemon.hold(&["resize"], LATE);
    window.app.harness.resize(700., 500.);
    window.app.harness.draw();
    window.enter();
    let line = window.line("key to rustermd", 0);
    assert!(ms(&line, "queue") >= 200, "{line}");
}

#[test]
fn a_screen_that_is_read_late_names_the_reader() {
    let mut window = Recorded::open("reader");
    window.app.daemon.hold(&["snapshot"], LATE);
    window.enter();
    let line = window.line("key to picture", 0);
    assert!(ms(&line, "reader") >= AT_LEAST, "{line}");
}

#[test]
fn a_program_that_prints_late_is_named() {
    let slow = "stty -echo; echo ready; while read x; do sleep 0.3; echo late; done";
    let mut window = Recorded::with("program", |client| {
        let request = SpawnSessionRequest::from_options("w".into(), sh(slow), false);
        client.spawn_session(request).expect("a tab");
    });
    window.enter();
    let line = window.line("key to picture", 0);
    assert!(ms(&line, "program") >= 250, "{line}");
}

#[test]
fn a_window_that_draws_late_is_named() {
    let mut window = Recorded::open("window");
    window.enter();
    // As a window whose thread does something else.
    let end = Instant::now() + PATIENCE;
    while window.app.direct.tail_lines(0, 5).expect("tail").len() < 2 {
        assert!(Instant::now() < end, "no echo");
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(LATE * 2);
    let line = window.line("key to picture", 0);
    assert!(ms(&line, "window") >= AT_LEAST, "{line}");
}

#[test]
fn a_key_without_a_picture_has_no_line() {
    let mut window = Recorded::open("silent");
    window.types("x");
    window.app.serve(Duration::from_millis(2300));
    // Much later, and not because of the key.
    window.app.direct.write_user(0, b"y\r").expect("write");
    wait(&mut window.app.harness, "the text", |h| {
        grid(h, 0).contains("got-xy")
    });
    window.app.settle();
    assert_eq!(window.lines("key to picture"), Vec::<Value>::new());
    // The next key is measured again.
    window.app.daemon.hold(&["snapshot"], LATE);
    window.enter();
    window.line("key to picture", 0);
}

#[test]
fn a_change_to_a_tab_whose_screen_comes_late_is_recorded() {
    let mut window = Recorded::open("change");
    window.app.second_tab();
    window.app.settle();
    window.app.print(0, "unseen");
    window.app.settle();
    window.forget();
    window.app.daemon.hold(&["snapshot"], LATE);
    command(&mut window.app.harness, "[", true);
    let line = window.line("tab to picture", 0);
    assert!(ms(&line, "reader") >= AT_LEAST, "{line}");
    assert!(ms(&line, "ms") >= ms(&line, "reader"), "{line}");
    assert!(grid(&window.app.harness, 0).contains("got-unseen"));
}

#[test]
fn a_command_that_takes_long_is_named() {
    let mut window = Recorded::open("command");
    let folder = serde_json::json!({ "path": "/" });
    let asked = window.app.begin("tab.open", folder);
    LAUNCH_TAKES.set(LATE);
    rusterm::slow_record::turn(|| window.app.end(&asked)).expect("a tab");
    LAUNCH_TAKES.set(Duration::ZERO);
    let line = window.turn();
    let parts = line["parts"].as_object().expect("parts");
    let command = parts.iter().find(|(name, time)| {
        let control = *name == "control tab.open" || *name == "back from a thread";
        control && time.as_u64() >= Some(AT_LEAST)
    });
    assert!(command.is_some(), "{line}");
}

/// What the window asks about the lock comes from outside, so the other tests
/// do not depend on the screen of the Mac.
#[test]
fn a_window_behind_a_locked_screen_has_no_line() {
    LOCKED.set(|| true);
    let mut window = Recorded::open("locked");
    window.app.daemon.hold(&["write_user"], LATE);
    window.enter();
    wait(&mut window.app.harness, "the echo", |h| {
        grid(h, 0).contains("got-")
    });
    window.app.settle();
    assert_eq!(window.text(), "");
}

/// Every stage is late once, with texts that would be found.
#[test]
fn no_text_gets_into_the_file() {
    let mut window = Recorded::open("private");
    window.app.daemon.hold(&["snapshot", "write_user"], LATE);
    window.types("SECRET-TEXT");
    window.enter();
    window.line("key to rustermd", 0);
    window.line("key to picture", 0);
    let asked = window
        .app
        .begin("secret.method", serde_json::json!({"text": "SECRET"}));
    std::thread::sleep(Duration::from_millis(100));
    rusterm::slow_record::turn(|| {
        std::thread::sleep(LATE);
        window.app.serve(Duration::from_millis(100));
    });
    assert!(window.app.end(&asked).is_err());
    window.turn();
    let text = window.text();
    let names = [
        "at", "stage", "ms", "cpu", "waited", "ready", "looks", "load", "tab", "parts", "rest",
        "lost", "before", "queue", "rustermd", "program", "reader", "window",
    ];
    assert!(!text.to_lowercase().contains("secret"), "{text}");
    for line in text.lines() {
        let line: Value = serde_json::from_str(line).expect("a line");
        for (name, value) in line.as_object().expect("an object") {
            assert!(names.contains(&name.as_str()), "{line}");
            let text = value.is_string();
            assert!(!text || name == "at" || name == "stage", "{line}");
        }
    }
}

/// Run it by name, with `--ignored --nocapture`. A release build says more.
#[test]
#[ignore = "prints numbers, checks nothing"]
fn the_cost_of_a_frame() {
    // Without a file there is no record. Each window has its own thread, as a
    // turn belongs to one, and they take turns, so that a busy moment hits both.
    let turns = std::sync::Barrier::new(2);
    let rounds = |name: &str, first: bool, mut app: App| {
        for _ in 0..4 {
            for mine in [first, !first] {
                turns.wait();
                if !mine {
                    continue;
                }
                let mut times: Vec<Duration> = (0..2000)
                    .map(|_| {
                        let start = Instant::now();
                        rusterm::slow_record::turn(|| {
                            app.harness.runtime_mut().wake().expect("a wake");
                            app.harness.draw();
                        });
                        start.elapsed()
                    })
                    .collect();
                times.sort_unstable();
                println!("{name}: median {:?}, 99 % {:?}", times[1000], times[1980]);
            }
        }
    };
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut app = App::open("cost-plain");
            app.settle();
            rounds("plain   ", true, app);
        });
        scope.spawn(|| rounds("measured", false, Recorded::open("cost").app));
    });
}
