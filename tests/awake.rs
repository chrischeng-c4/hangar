//! A whole window, with a real `rustermd`, tells macOS when there is work
//! (#318, `docs/app-nap.md`). A stand-in hears what macOS would hear.

mod support;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rusterm::awake::{hold_with, Activity};
use rusterm::Launch;
use serde_json::json;
use support::slow_app::{empty_home, wait, App};
use support::{sh, PATIENCE};
use surface_platform::Clipboard;

/// How long the activity is held after the last work, in these tests.
const SHORT: Duration = Duration::from_millis(400);

/// Reports its state as an agent does, and ends when it is told to.
const AGENT: &str = "stty -echo; echo ready; while read x; do case $x in \
     work) printf '\\033]7501;state=working:app=claude-code\\007';; \
     rest) printf '\\033]7501;state=done:app=claude-code\\007';; \
     ask) printf '\\033]7501;state=blocked:app=claude-code\\007';; \
     bye) exit 0;; esac; echo \"got-$x\"; done";

#[derive(Clone, Default)]
struct Told(Arc<Mutex<Vec<&'static str>>>);

struct StandIn(Told, Duration);

impl Activity for StandIn {
    fn begin(&mut self) {
        std::thread::sleep(self.1);
        self.0 .0.lock().unwrap().push("begin");
    }

    fn end(&mut self) {
        self.0 .0.lock().unwrap().push("end");
    }
}

impl Told {
    fn all(&self) -> Vec<&'static str> {
        self.0.lock().unwrap().clone()
    }

    /// Serves the window until macOS has heard this.
    fn wait(&self, app: &mut App, want: &[&str]) {
        wait(&mut app.harness, &format!("{want:?}"), |_| {
            self.all() == want
        });
    }

    fn stays(&self, app: &mut App, want: &[&str]) {
        app.serve(SHORT * 3);
        assert_eq!(self.all(), want);
    }
}

fn open(tag: &str, late: Duration) -> (App, Told) {
    open_for(tag, late, SHORT)
}

fn open_for(tag: &str, late: Duration, after: Duration) -> (App, Told) {
    empty_home();
    let told = Told::default();
    hold_with(StandIn(told.clone(), late), after);
    let launch = || {
        Ok(Launch {
            options: sh(AGENT),
            fallback: false,
        })
    };
    let mut app = App::launching(tag, Clipboard::memory(), None, launch, |_| {});
    app.settle();
    (app, told)
}

fn say(app: &App, tab: u64, text: &str) {
    app.direct
        .write_user(tab, format!("{text}\r").as_bytes())
        .expect("write");
}

#[test]
fn a_window_with_idle_tabs_holds_nothing() {
    let (mut app, told) = open("aw-idle", Duration::ZERO);
    app.second_tab();
    say(&app, 0, "hello");
    told.stays(&mut app, &[]);
}

#[test]
fn a_program_at_work_holds_it_until_it_is_done() {
    let (mut app, told) = open("aw-work", Duration::ZERO);
    say(&app, 0, "work");
    told.wait(&mut app, &["begin"]);
    say(&app, 0, "work");
    told.stays(&mut app, &["begin"]);
    say(&app, 0, "rest");
    told.wait(&mut app, &["begin", "end"]);
    told.stays(&mut app, &["begin", "end"]);
}

#[test]
fn a_program_that_waits_for_the_user_does_not_hold_it() {
    let (mut app, told) = open("aw-ask", Duration::ZERO);
    say(&app, 0, "work");
    told.wait(&mut app, &["begin"]);
    say(&app, 0, "ask");
    told.wait(&mut app, &["begin", "end"]);
}

#[test]
fn a_tab_that_is_not_shown_counts_and_the_last_one_ends_it() {
    // Long enough for the report of the other tab to arrive on a busy computer.
    let after = Duration::from_secs(2);
    let (mut app, told) = open_for("aw-hidden", Duration::ZERO, after);
    app.second_tab();
    say(&app, 0, "work");
    told.wait(&mut app, &["begin"]);
    say(&app, 1, "work");
    app.settle();
    say(&app, 0, "rest");
    app.serve(after * 2);
    assert_eq!(told.all(), ["begin"]);
    say(&app, 1, "rest");
    told.wait(&mut app, &["begin", "end"]);
}

#[test]
fn a_tab_that_ends_by_itself_at_work_ends_it() {
    let (mut app, told) = open("aw-bye", Duration::ZERO);
    app.second_tab();
    say(&app, 0, "work");
    told.wait(&mut app, &["begin"]);
    say(&app, 0, "bye");
    told.wait(&mut app, &["begin", "end"]);
    told.stays(&mut app, &["begin", "end"]);
}

#[test]
fn a_rustermd_that_goes_away_ends_it() {
    let (mut app, told) = open("aw-gone", Duration::ZERO);
    say(&app, 0, "work");
    told.wait(&mut app, &["begin"]);
    app.daemon.server.shutdown();
    let _ = std::fs::remove_file(&app.daemon.socket);
    app.daemon.end_connections();
    told.wait(&mut app, &["begin", "end"]);
    told.stays(&mut app, &["begin", "end"]);
}

#[test]
fn a_closed_window_ends_it_once() {
    let (mut app, told) = open("aw-close", Duration::ZERO);
    say(&app, 0, "work");
    told.wait(&mut app, &["begin"]);
    drop(app);
    let deadline = Instant::now() + PATIENCE;
    while told.all() != ["begin", "end"] {
        assert!(Instant::now() < deadline, "{:?}", told.all());
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(SHORT * 2);
    assert_eq!(told.all(), ["begin", "end"]);
}

#[test]
fn a_command_holds_it_and_does_not_wait_for_macos() {
    let late = Duration::from_secs(3);
    let (mut app, told) = open("aw-command", late);
    let start = Instant::now();
    let tabs = app.call("tab.list", json!({}));
    let took = start.elapsed();
    assert!(tabs.to_string().contains("tab_id"), "{tabs}");
    assert!(told.all().is_empty(), "macOS was not late");
    assert!(took < late, "the command waited: {took:?}");
    told.wait(&mut app, &["begin", "end"]);
    told.stays(&mut app, &["begin", "end"]);
}
