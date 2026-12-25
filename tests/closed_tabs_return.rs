//! A closed tab stays closed when the window ends within the 60 s in which it
//! can be reopened (#291). Each test has a `rustermd` of its own in this
//! process, and shells that stand in for the programs of the tabs.

mod support;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use rusterm::daemon::{DaemonLayout, SessionInfo, SpawnSessionRequest};
use rusterm::daemon_client::DaemonClient;
use rusterm::Launch;
use serde_json::{json, Value};
use support::slow_daemon::SlowDaemon;
use support::{sh, Scratch, PATIENCE};
use surface_app::Event;
use surface_platform::Clipboard;
use weave_desktop::testing::Harness;

const FIRST: &str = "00000000-0000-4000-8000-000000000001";
const SECOND: &str = "00000000-0000-4000-8000-000000000002";
const THIRD: &str = "00000000-0000-4000-8000-000000000003";

struct Desk {
    _scratch: Scratch,
    file: PathBuf,
    folder: PathBuf,
    socket: PathBuf,
    control: PathBuf,
    daemon: SlowDaemon,
    client: DaemonClient,
}

impl Desk {
    /// A `rustermd` and a saved state with these tabs. None of them
    /// has a terminal yet.
    fn new(tag: &str, tabs: &[&str]) -> Self {
        support::slow_app::empty_home();
        let scratch = Scratch::new(tag);
        let folder = std::fs::canonicalize(&scratch.0).unwrap();
        let daemon = SlowDaemon::start(tag);
        let desk = Self {
            file: folder.join("workspaces.json"),
            control: daemon.socket.with_extension("ctl"),
            client: DaemonClient::connect(&daemon.direct).unwrap(),
            _scratch: scratch,
            folder,
            socket: daemon.socket.clone(),
            daemon,
        };
        desk.write(tabs);
        desk
    }

    fn write(&self, tabs: &[&str]) {
        std::fs::write(&self.file, self.state(tabs).to_string()).unwrap();
    }

    fn state(&self, tabs: &[&str]) -> Value {
        let tabs: Vec<Value> = tabs
            .iter()
            .map(|id| json!({ "tab_id": id, "folder": self.folder }))
            .collect();
        json!({ "version": 1, "selected": 0, "workspaces": [
            { "name": "home", "folder": self.folder, "selected": 0, "tabs": tabs }
        ]})
    }

    fn window(&self) -> App {
        let (file, socket, control) =
            (self.file.clone(), self.socket.clone(), self.control.clone());
        let window = Harness::open(1100., 680., move |wake| {
            rusterm::live_app_with_daemon_and_control(
                move || wake.wake(),
                || {
                    Ok(Launch {
                        options: sh("exec cat"),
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
        App {
            window,
            control: self.control.clone(),
        }
    }

    /// A terminal of a tab, as `rustermd` has it when a window is gone.
    fn terminal(&self, tab_id: Option<&str>) -> SessionInfo {
        let mut options = sh("exec cat");
        if let Some(id) = tab_id {
            options = options.env("RUSTERM_TAB_ID", id);
        }
        let request = SpawnSessionRequest::from_options("home".into(), options, false);
        self.client.spawn_session(request).unwrap()
    }

    /// The layout of a window with these tabs, and with the closed tabs that
    /// it names. Both have their terminals.
    fn save_layout(&self, tabs: &[(&str, Option<u64>)], closed: &[(&str, u64)]) {
        let ids: Vec<&str> = tabs.iter().map(|(id, _)| *id).collect();
        let mut snapshot = self.state(&ids);
        let closed = closed.iter();
        snapshot["closed_tabs"] = closed
            .map(|(id, live)| json!({ "tab_id": id, "live": live }))
            .collect();
        let slots: Vec<Value> = tabs
            .iter()
            .map(|(id, live)| json!({ "tab_id": id, "folder": self.folder, "live": live }))
            .collect();
        let layout = json!({ "snapshot": snapshot, "selected": 0, "workspaces": [
            { "name": "home", "folder": self.folder, "selected": 0, "tabs": slots }
        ]});
        self.client
            .save_layout(serde_json::from_value::<DaemonLayout>(layout).unwrap())
            .unwrap();
    }

    fn running(&self) -> BTreeSet<u64> {
        let status = self.client.status().unwrap();
        status.sessions.iter().map(|s| s.id).collect()
    }

    /// The tabs that the layout in `rustermd` names as closed.
    fn named_closed(&self) -> Vec<(String, u64)> {
        let layout = self.client.status().unwrap().layout.unwrap();
        let closed = &layout.snapshot.unwrap()["closed_tabs"];
        let closed = closed.as_array().into_iter().flatten();
        closed
            .map(|tab| {
                let id = tab["tab_id"].as_str().unwrap().to_owned();
                (id, tab["live"].as_u64().unwrap())
            })
            .collect()
    }

    /// Waits for `rustermd` without a window.
    fn wait_for(&self, running: &[u64]) {
        let deadline = Instant::now() + PATIENCE;
        while self.running() != running.iter().copied().collect() {
            assert!(Instant::now() < deadline, "{:?} run", self.running());
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn until(&self, app: &mut App, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !done(self) {
            assert!(Instant::now() < deadline, "not {what}");
            app.window.draw();
            app.window.take_wake(Duration::from_millis(20));
        }
    }

    /// The tab ids in the file: what a restart compares with.
    fn saved(&self) -> BTreeSet<String> {
        let state: Value = serde_json::from_slice(&std::fs::read(&self.file).unwrap()).unwrap();
        let tabs = state["workspaces"][0]["tabs"].as_array().unwrap();
        tabs.iter()
            .map(|t| t["tab_id"].as_str().unwrap().to_owned())
            .collect()
    }
}

struct App {
    window: Harness,
    control: PathBuf,
}

impl App {
    fn call(&mut self, method: &'static str, params: Value) -> Value {
        let (send, answer) = mpsc::channel();
        let control = self.control.clone();
        std::thread::spawn(move || {
            let _ = send.send(rusterm::control::send_request(&control, method, params));
        });
        let deadline = Instant::now() + PATIENCE;
        loop {
            self.window.draw();
            self.window.take_wake(Duration::from_millis(5));
            if let Ok(answer) = answer.try_recv() {
                return answer.unwrap_or_else(|error| panic!("{method}: {error}"));
            }
            assert!(Instant::now() < deadline, "no answer to {method}");
        }
    }

    /// The tab ids of the window with their terminals, in the order shown.
    fn tabs(&mut self) -> Vec<(String, Option<u64>)> {
        let list = self.call("tab.list", json!({}));
        let tabs = list["tabs"].as_array().unwrap().iter();
        tabs.map(|t| {
            let id = t["tab_id"].as_str().unwrap().to_owned();
            (id, t["session_id"].as_u64())
        })
        .collect()
    }

    fn ids(&mut self) -> Vec<String> {
        self.tabs().into_iter().map(|(id, _)| id).collect()
    }

    /// Shows a tab and returns its terminal when it has one.
    fn start(&mut self, tab: usize) -> u64 {
        self.window
            .runtime_mut()
            .activate(&format!("session-{tab}"))
            .unwrap();
        let deadline = Instant::now() + PATIENCE;
        loop {
            if let Some(number) = self.tabs()[tab].1 {
                return number;
            }
            assert!(Instant::now() < deadline, "tab {tab} has no terminal");
        }
    }

    /// Closes the window as a restart does, and keeps the tabs in `rustermd`.
    fn leave(&mut self) {
        assert!(!self.window.runtime_mut().request_close().unwrap());
        self.window.draw();
        self.window.runtime_mut().activate("quit-detach").unwrap();
        self.window.draw();
        assert!(self.window.runtime_mut().take_close());
    }
}

#[test]
fn a_closed_tab_stays_closed_when_the_window_ends_in_order() {
    let desk = Desk::new("closed-order", &[FIRST, SECOND]);
    let mut app = desk.window();
    let kept = app.start(0);
    let closed = app.start(1);
    let answer = app.call("tab.close", json!({ "session_id": closed }));
    assert_eq!(answer["parked"], true, "it can still be reopened");
    app.leave();
    drop(app);
    desk.wait_for(&[kept]);

    let mut app = desk.window();
    assert_eq!(app.tabs(), [(FIRST.to_owned(), Some(kept))]);
    // What `rusterm restart` compares.
    assert_eq!(app.ids().into_iter().collect::<BTreeSet<_>>(), desk.saved());
}

#[test]
fn a_closed_tab_reopens_in_a_window_that_was_to_end_and_stayed() {
    let desk = Desk::new("closed-stays", &[FIRST, SECOND]);
    let mut app = desk.window();
    app.start(0);
    let closed = app.start(1);
    app.call("tab.close", json!({ "session_id": closed }));
    app.leave();
    desk.until(&mut app, "ended", |desk| !desk.running().contains(&closed));

    let answer = app.call("tab.reopen", json!({}));
    assert_eq!(answer["revived_live"], false, "{answer}");
    let number = app.start(1);
    assert_ne!(number, closed);
    assert_eq!(app.ids(), [FIRST, SECOND]);
}

#[test]
fn the_layout_names_the_closed_tabs_until_they_are_reopened() {
    let desk = Desk::new("closed-named", &[FIRST, SECOND, THIRD]);
    let mut app = desk.window();
    app.start(0);
    let (second, third) = (app.start(1), app.start(2));
    app.call("tab.close", json!({ "session_id": second }));
    // Its terminal is ended at once, and that message can be lost too.
    app.call("tab.close", json!({ "session_id": third, "force": true }));
    desk.until(&mut app, "named", |desk| {
        desk.named_closed() == [(SECOND.to_owned(), second), (THIRD.to_owned(), third)]
    });
    app.call("tab.reopen", json!({}));
    desk.until(&mut app, "without the third", |desk| {
        desk.named_closed() == [(SECOND.to_owned(), second)]
    });
    app.call("tab.reopen", json!({}));
    desk.until(&mut app, "without a name", |desk| {
        desk.named_closed().is_empty()
    });
    assert!(desk.running().contains(&second), "revived");
}

#[test]
fn a_closed_tab_stays_closed_after_a_crash() {
    let desk = Desk::new("closed-crash", &[FIRST]);
    let (kept, closed) = (desk.terminal(Some(FIRST)), desk.terminal(Some(SECOND)));
    desk.save_layout(&[(FIRST, Some(kept.id))], &[(SECOND, closed.id)]);

    let mut app = desk.window();
    assert_eq!(app.tabs(), [(FIRST.to_owned(), Some(kept.id))]);
    assert!(!desk.running().contains(&closed.id), "it runs unseen");
    assert_eq!(app.ids().into_iter().collect::<BTreeSet<_>>(), desk.saved());
}

#[test]
fn a_terminal_that_is_not_known_to_be_closed_is_shown() {
    let desk = Desk::new("closed-unknown", &[FIRST]);
    let kept = desk.terminal(Some(FIRST));
    let opened = desk.terminal(Some(THIRD));
    let without_id = desk.terminal(None);
    // One name fits by its number and one by its tab id.
    let closed = [(SECOND, opened.id), (THIRD, kept.id)];
    desk.save_layout(&[(FIRST, Some(kept.id))], &closed);

    let mut app = desk.window();
    let shown: Vec<_> = app
        .tabs()
        .into_iter()
        .filter_map(|(_, live)| live)
        .collect();
    assert_eq!(shown, [kept.id, opened.id, without_id.id]);
    assert_eq!(app.ids()[1], THIRD);
}

#[test]
fn a_tab_that_a_list_has_open_is_not_ended_as_a_closed_one() {
    // The tab was reopened, and only one of the two lists has it.
    let desk = Desk::new("closed-file", &[FIRST, SECOND]);
    let (kept, back) = (desk.terminal(Some(FIRST)), desk.terminal(Some(SECOND)));
    desk.save_layout(&[(FIRST, Some(kept.id))], &[(SECOND, back.id)]);
    let mut app = desk.window();
    assert!(app.tabs().contains(&(SECOND.to_owned(), Some(back.id))));
    drop(app);

    let desk = Desk::new("closed-layout", &[FIRST]);
    let (kept, back) = (desk.terminal(Some(FIRST)), desk.terminal(Some(SECOND)));
    let tabs = [(FIRST, Some(kept.id)), (SECOND, Some(back.id))];
    desk.save_layout(&tabs, &[(SECOND, back.id)]);
    let mut app = desk.window();
    assert!(app.tabs().contains(&(SECOND.to_owned(), Some(back.id))));
}

#[test]
fn of_two_terminals_with_one_tab_id_the_tab_gets_the_one_of_the_layout() {
    let desk = Desk::new("closed-slot", &[FIRST]);
    let terminals = [(); 3].map(|()| desk.terminal(Some(FIRST)).id);
    desk.save_layout(&[(FIRST, Some(terminals[1]))], &[]);

    let mut app = desk.window();
    let tabs = app.tabs();
    assert_eq!(tabs[0], (FIRST.to_owned(), Some(terminals[1])));
    let ids: BTreeSet<_> = tabs.iter().map(|(id, _)| id).collect();
    assert_eq!((tabs.len(), ids.len()), (3, 3), "one id, one tab: {tabs:?}");
}

#[test]
fn of_two_terminals_with_one_tab_id_the_newest_that_runs_comes_first() {
    let desk = Desk::new("closed-newest", &[FIRST]);
    let _old = desk.terminal(Some(FIRST));
    let newest = desk.terminal(Some(FIRST));
    let ended = desk.terminal(Some(FIRST));
    desk.client
        .write_user(ended.id, &[4])
        .expect("the end of the input");
    let deadline = Instant::now() + PATIENCE;
    while desk.client.program_status(ended.id).unwrap().exit.is_none() {
        assert!(Instant::now() < deadline, "it still runs");
        std::thread::sleep(Duration::from_millis(10));
    }
    desk.save_layout(&[(FIRST, None)], &[]);

    let mut app = desk.window();
    assert_eq!(app.tabs()[0], (FIRST.to_owned(), Some(newest.id)));
}

/// Two terminals were started with one tab id, and the window shows the second
/// one as a tab with an id of its own.
#[test]
fn closing_one_of_two_terminals_with_one_tab_id_never_ends_the_other() {
    let desk = Desk::new("closed-twins", &[FIRST]);
    let [first, other] = [(); 2].map(|()| desk.terminal(Some(FIRST)).id);
    desk.save_layout(&[(FIRST, Some(first))], &[]);
    let mut app = desk.window();
    let tabs = app.tabs();
    assert_eq!((&tabs[0].1, &tabs[1].1), (&Some(first), &Some(other)));
    let new_id = tabs[1].0.clone();
    app.call("tab.close", json!({ "session_id": first }));
    app.leave();
    drop(app);
    desk.wait_for(&[other]);
    // The next window finds the name of the closed one in the layout.
    let mut app = desk.window();
    assert_eq!(app.tabs(), [(new_id.clone(), Some(other))]);
    app.leave();
    drop(app);

    // The same after a crash, with the terminal of the closed tab still there.
    let closed = desk.terminal(Some(FIRST)).id;
    desk.save_layout(&[(&new_id, Some(other))], &[(FIRST, closed)]);
    let mut app = desk.window();
    assert_eq!(app.tabs(), [(new_id.clone(), Some(other))]);
    desk.wait_for(&[other]);
    drop(app);

    // A name that fits the terminal of an open tab does not end it.
    desk.save_layout(&[(&new_id, Some(other))], &[(FIRST, other)]);
    let mut app = desk.window();
    assert_eq!(app.tabs(), [(new_id, Some(other))]);
}

#[test]
fn a_tab_without_a_terminal_takes_none_that_another_tab_has() {
    let desk = Desk::new("closed-taken", &[FIRST, SECOND]);
    let other = desk.terminal(Some(FIRST)).id;
    desk.save_layout(&[(FIRST, None), (SECOND, Some(other))], &[]);
    let mut app = desk.window();
    let tabs = app.tabs();
    assert_eq!(tabs[1], (SECOND.to_owned(), Some(other)));
    assert_eq!((tabs.len(), tabs[0].0.as_str()), (2, FIRST));
    assert_ne!(tabs[0].1, Some(other));
}

#[test]
fn two_listed_tabs_with_one_id_keep_their_terminals() {
    let desk = Desk::new("closed-double", &[FIRST]);
    let terminals = [(); 2].map(|()| desk.terminal(Some(FIRST)).id);
    for [first, second] in [terminals, [terminals[1], terminals[0]]] {
        desk.save_layout(&[(FIRST, Some(first)), (FIRST, Some(second))], &[]);
        let mut app = desk.window();
        let tabs = app.tabs();
        assert_eq!(tabs[0], (FIRST.to_owned(), Some(first)));
        assert_eq!((tabs.len(), tabs[1].1), (2, Some(second)));
        assert_ne!(tabs[1].0, FIRST, "one id, one tab");
    }
}

#[test]
fn what_is_typed_for_a_starting_tab_goes_to_no_other_with_its_old_id() {
    let desk = Desk::new("closed-typed", &[FIRST, SECOND]);
    let other = desk.terminal(Some(FIRST)).id;
    desk.save_layout(&[(FIRST, None), (SECOND, Some(other))], &[]);
    desk.daemon
        .hold(&["spawn_session"], Duration::from_secs(60));
    let mut app = desk.window();
    app.window.draw();
    let text = Event::Text("for-the-first".into());
    app.window.runtime_mut().dispatch(text).unwrap();
    app.window.draw();
    desk.daemon.release();
    let started = app.start(0);
    let has = |id| {
        let lines = desk.client.tail_lines(id, 20).unwrap();
        lines.join("").contains("for-the-first")
    };
    let deadline = Instant::now() + PATIENCE;
    while !has(started) {
        assert!(!has(other), "typed into the other tab");
        assert!(Instant::now() < deadline, "not typed");
        app.window.draw();
        app.window.take_wake(Duration::from_millis(20));
    }
    assert!(!has(other));
}

#[test]
fn a_rustermd_that_does_not_end_the_closed_tabs_does_not_hold_up_the_window() {
    let desk = Desk::new("closed-late", &[FIRST]);
    let kept = desk.terminal(Some(FIRST)).id;
    let [second, third] = [SECOND, THIRD].map(|id| desk.terminal(Some(id)).id);
    desk.save_layout(&[(FIRST, Some(kept))], &[(SECOND, second), (THIRD, third)]);
    desk.daemon
        .hold(&["close_session"], Duration::from_secs(30));
    let start = Instant::now();
    let mut app = desk.window();
    let took = start.elapsed();
    assert!(took < Duration::from_secs(8), "{took:?}");
    let shown: Vec<_> = app
        .tabs()
        .into_iter()
        .filter_map(|(_, live)| live)
        .collect();
    assert_eq!(shown, [kept, second, third], "it runs unseen");
    assert_eq!(desk.daemon.asked("close_session", Some(third)), 0);
}
