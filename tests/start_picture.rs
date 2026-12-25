//! The window has a picture before `rustermd` has answered at all (#352). A
//! real `rustermd` is behind a stand-in that holds its answers; nothing here
//! makes load.

mod support;

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use rusterm::daemon::SpawnSessionRequest;
use rusterm::daemon_client::{requests_of_this_thread, DaemonClient};
use rusterm::old_install::MacProcesses;
use serde_json::json;
use support::slow_app::{empty_home, ECHO};
use support::slow_daemon::SlowDaemon;
use support::start_host::Host;
use support::{sh, PATIENCE};
use surface_app::Application;

/// Longer than any test here runs, unless it lets the answers through.
const HELD: Duration = Duration::from_secs(45);
/// What the issue allows for the first picture.
const AT_ONCE: Duration = Duration::from_secs(1);
/// How long the window says nothing.
const QUIET: Duration = Duration::from_millis(300);

const WAITING: &str = "Waiting for your tabs";

/// A `rustermd` with one tab that has printed "ready", and without a layout.
fn with_a_tab(tag: &str) -> (SlowDaemon, DaemonClient) {
    empty_home();
    let daemon = SlowDaemon::start(tag);
    let direct = DaemonClient::connect(&daemon.direct).unwrap();
    let tab = SpawnSessionRequest::from_options("w".into(), sh(ECHO), false);
    direct.spawn_session(tab).unwrap();
    let end = Instant::now() + PATIENCE;
    while !direct.tail_lines(0, 20).unwrap().concat().contains("ready") {
        assert!(Instant::now() < end, "the tab does not get ready");
        std::thread::sleep(Duration::from_millis(10));
    }
    (daemon, direct)
}

fn open(daemon: &SlowDaemon) -> Host {
    Host::open(daemon.socket.clone(), sh(ECHO), None)
}

/// The fastest of three windows has its picture at once. A wait for `rustermd`
/// is in every one of them, a busy test machine is not.
#[track_caller]
fn opens_at_once(daemon: &SlowDaemon) -> Host {
    let mut times = Vec::new();
    for _ in 0..3 {
        let host = open(daemon);
        if host.first < AT_ONCE {
            return host;
        }
        times.push(host.first);
    }
    panic!("the first picture came after {times:?}");
}

/// The window up to the page of the wait.
#[track_caller]
fn waiting(daemon: &SlowDaemon) -> Host {
    let mut host = opens_at_once(daemon);
    host.wait("page of the wait", |h| h.texts().contains(WAITING));
    host
}

/// Nothing was started, and no layout was stored.
#[track_caller]
fn nothing_was_done<T>(host: &Host<T>, daemon: &SlowDaemon) {
    assert_eq!(host.launched.load(Ordering::SeqCst), 0);
    for op in ["spawn_session", "save_layout"] {
        assert_eq!(daemon.asked(op, None), 0, "{op}");
    }
}

#[track_caller]
fn a_late_answer_brings_the_tabs(tag: &str, held: &str) {
    let (daemon, direct) = with_a_tab(tag);
    daemon.hold(&[held], HELD);
    let before = requests_of_this_thread();
    let mut host = opens_at_once(&daemon);
    assert_eq!(host.texts(), "", "a normal start must not flicker");
    host.wait("page of the wait", |h| !h.texts().is_empty());
    assert!(host.start.elapsed() >= QUIET);
    let shown = host.texts();
    for line in [
        WAITING,
        "rustermd runs your tabs in the background, and it has not answered yet.",
        "Rusterm opens your tabs by itself when it answers. Until then nothing is started or stopped.",
        "Close window",
        "This can take up to 40 seconds.",
    ] {
        assert!(shown.contains(line), "{line}\n{shown}");
    }
    assert_eq!(host.runtime.app().title(), "Rusterm");
    host.wait("question", |_| daemon.asked(held, None) > 0);
    nothing_was_done(&host, &daemon);

    // Nothing is clicked.
    daemon.release();
    host.wait("tab", |h| h.grid(0).contains("ready"));
    assert!(!host.texts().contains(WAITING));
    host.wait("layout", |_| daemon.last("save_layout").is_some());
    let order = daemon.order();
    let first = |op: &str| order.iter().position(|asked| asked == op).unwrap();
    assert!(first("status") < first("save_layout"), "{order:?}");
    host.serve_for(Duration::from_millis(300));
    assert_eq!(requests_of_this_thread(), before);
    assert_eq!(host.launched.load(Ordering::SeqCst), 0);
    assert_eq!(direct.status().unwrap().sessions.len(), 1);
}

#[test]
fn a_late_greeting_does_not_hold_the_first_picture() {
    a_late_answer_brings_the_tabs("greeting", "hello");
}

#[test]
fn a_late_status_does_not_hold_the_first_picture() {
    a_late_answer_brings_the_tabs("late-status", "status");
}

/// Three starts, as one of them can be slow on a busy test machine.
#[test]
fn a_normal_start_shows_no_page_of_the_wait() {
    let (daemon, _direct) = with_a_tab("normal");
    let quiet = (0..3).any(|_| {
        let mut host = open(&daemon);
        let mut said = false;
        let end = Instant::now() + PATIENCE;
        while !host.grid(0).contains("ready") {
            assert!(Instant::now() < end, "no tab:\n{}", host.texts());
            host.serve(Duration::from_millis(20));
            said |= host.texts().contains(WAITING);
        }
        !said
    });
    assert!(quiet, "each start showed the page of the wait");
}

#[test]
fn a_key_of_the_wait_reaches_no_tab() {
    let (daemon, direct) = with_a_tab("keys");
    daemon.hold(&["status"], HELD);
    // Also before the page is there.
    let mut host = opens_at_once(&daemon);
    host.type_line("early");
    host.wait("page of the wait", |h| h.texts().contains(WAITING));
    host.type_line("lost");
    for letter in ["t", "w", "v", "k", "n"] {
        host.command(letter);
    }
    assert!(host.texts().contains(WAITING));
    assert!(!host.runtime.take_close());
    daemon.release();
    host.wait("tab", |h| h.grid(0).contains("ready"));

    // The tab has the focus without a click, and gets what is typed now.
    host.type_line("later");
    host.wait("answer of the tab", |h| h.grid(0).contains("got-later"));
    let lines = direct.tail_lines(0, 20).unwrap().join("\n");
    assert!(
        !lines.contains("early") && !lines.contains("lost"),
        "{lines}"
    );
    assert_eq!(direct.status().unwrap().sessions.len(), 1);
    assert_eq!(host.launched.load(Ordering::SeqCst), 0);
}

#[test]
fn settings_asked_for_in_the_wait_open_once_with_the_tabs() {
    let (daemon, _direct) = with_a_tab("settings");
    daemon.hold(&["status"], HELD);
    let mut host = waiting(&daemon);
    host.command(",");
    host.command(",");
    assert!(!host.has("app-settings-close"));
    daemon.release();
    host.wait("settings", |h| h.has("app-settings-close"));
    host.press("app-settings-close");
    host.wait("tab", |h| h.grid(0).contains("ready"));
    host.serve_for(Duration::from_millis(300));
    assert!(!host.has("app-settings-close"), "they opened twice");
}

#[test]
fn a_start_without_settings_opens_none() {
    let (daemon, _direct) = with_a_tab("no-settings");
    daemon.hold(&["status"], HELD);
    let mut host = waiting(&daemon);
    daemon.release();
    host.wait("tab", |h| h.grid(0).contains("ready"));
    host.serve_for(Duration::from_millis(300));
    assert!(!host.has("app-settings-close"));
}

#[test]
fn the_window_closes_at_once_during_the_wait() {
    let (daemon, direct) = with_a_tab("close");
    daemon.hold(&["status"], HELD);
    for button in [true, false] {
        let mut host = waiting(&daemon);
        let start = Instant::now();
        if button {
            host.press("waiting-close");
            assert!(host.runtime.take_close(), "the button");
        } else {
            // The close button of macOS, and Quit.
            assert!(host.runtime.request_close().unwrap(), "a question");
        }
        nothing_was_done(&host, &daemon);
        drop(host);
        // The question itself is held for much longer.
        assert!(start.elapsed() < HELD / 9, "{:?}", start.elapsed());
    }
    // An answer that comes when the window is gone does nothing.
    daemon.release();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(daemon.asked("save_layout", None), 0);
    assert_eq!(direct.status().unwrap().sessions.len(), 1);
}

/// `rustermd` stays silent: the page of #322, and no settings on it.
#[test]
fn a_rustermd_that_never_answers_is_told_after_the_wait() {
    let (daemon, _direct) = with_a_tab("never");
    daemon.hold(&["status"], HELD);
    let mut host = waiting(&daemon);
    host.command(",");
    host.wait("other page", |h| !h.texts().contains(WAITING));
    let shown = host.texts();
    assert!(shown.contains("Rusterm cannot reach rustermd"), "{shown}");
    assert!(shown.contains("Nothing was started or stopped."), "{shown}");
    assert!(!host.has("app-settings-close"));
    let title = host.runtime.app().title().to_owned();
    assert_eq!(title, "Rusterm · rustermd does not answer");
    nothing_was_done(&host, &daemon);
    host.press("unreachable-close");
    assert!(host.runtime.take_close(), "the page has no queue");
}

/// The window is opened while an old `rustermd` still ends its tabs.
#[test]
fn a_stop_that_has_begun_is_told_after_the_wait() {
    empty_home();
    let socket = PathBuf::from(format!("/tmp/rt-first-{}.sock", std::process::id()));
    let record = PathBuf::from(format!("{}.stopping", socket.display()));
    let mut ending = std::process::Command::new("/bin/sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let started = MacProcesses.one(ending.id()).unwrap().started_us;
    std::fs::write(&record, format!("daemon {} {started}\n", ending.id())).unwrap();
    let mut host = Host::open(socket.clone(), sh(ECHO), None);
    let first = host.texts();
    host.wait("page of the stop", |h| {
        h.texts().contains("Your tabs are still ending")
    });
    let launched = host.launched.load(Ordering::SeqCst);
    drop(host);
    ending.kill().unwrap();
    ending.wait().unwrap();
    let _ = std::fs::remove_file(record);
    assert_eq!(first, "", "the stop was waited for before the picture");
    assert_eq!(launched, 0);
    assert!(!socket.exists(), "a rustermd was started");
}

/// The terminals of closed tabs end before there are tabs (#291). The window
/// shows the page meanwhile, and waits for them no longer than before.
#[test]
fn closed_tabs_that_end_late_do_not_hold_the_window() {
    let (daemon, direct) = with_a_tab("closed");
    let id = "00000000-0000-4000-8000-000000000002";
    let options = sh(ECHO).env("RUSTERM_TAB_ID", id);
    let closed = SpawnSessionRequest::from_options("w".into(), options, false);
    let closed = direct.spawn_session(closed).unwrap().id;
    let named = json!([{ "tab_id": id, "live": closed }]);
    let layout = json!({ "snapshot": { "closed_tabs": named }, "selected": 0, "workspaces": [] });
    direct
        .save_layout(serde_json::from_value(layout).unwrap())
        .unwrap();
    daemon.hold(&["close_session"], HELD);
    let before = requests_of_this_thread();
    // It takes more than the time in which the window says nothing.
    let mut host = waiting(&daemon);
    assert_eq!(daemon.asked("close_session", Some(closed)), 1);
    host.wait("tab", |h| h.grid(0).contains("ready"));
    // It has not ended, so it does not run unseen.
    assert!(host.has("session-1"), "{}", host.texts());
    assert!(
        host.start.elapsed() < HELD / 9,
        "{:?}",
        host.start.elapsed()
    );
    assert_eq!(requests_of_this_thread(), before);
    assert_eq!(host.launched.load(Ordering::SeqCst), 0);
}

#[test]
fn two_windows_that_wait_get_the_same_tab() {
    let (daemon, direct) = with_a_tab("two");
    daemon.hold(&["status"], HELD);
    let (mut one, mut two) = (waiting(&daemon), waiting(&daemon));
    daemon.release();
    for host in [&mut one, &mut two] {
        host.wait("tab", |h| h.grid(0).contains("ready"));
        assert_eq!(host.launched.load(Ordering::SeqCst), 0);
    }
    assert_eq!(direct.status().unwrap().sessions.len(), 1);
}

/// The whole way as pictures, drawn on the GPU with no window: the empty
/// frame, the page of the wait, and the tab. `RUSTERM_TEST_PICTURES` is the
/// folder for them.
#[test]
#[ignore = "draws on a GPU and writes pictures"]
fn the_whole_way_in_pictures() {
    let folder = std::env::var_os("RUSTERM_TEST_PICTURES").expect("a folder");
    let folder = PathBuf::from(folder);
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..Default::default()
    });
    let adapter = pollster::block_on(surface_wgpu::Renderer::request(&instance, None)).unwrap();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut gpu = pollster::block_on(surface_wgpu::Renderer::new(&adapter, format)).unwrap();
    let mut text = std::mem::take(&mut gpu.text);
    for font in rusterm::fonts() {
        text.add_font(font);
    }
    let mut picture = |host: &mut Host<surface_wgpu::TextSystem>, name: &str| {
        let frame = host.frame();
        let (width, height) = support::start_host::SIZE;
        let size = (width as u32, height as u32);
        // The fonts that measured the text draw it.
        std::mem::swap(&mut gpu.text, &mut host.text);
        let shot = gpu.capture_extended(&frame, size.0 * 2, size.1 * 2, 2.);
        std::mem::swap(&mut gpu.text, &mut host.text);
        let shot = shot.unwrap();
        // A bitmap needs no library: the size, then the rows from the bottom.
        let mut file = b"BM".to_vec();
        let length = 54 + shot.rgba.len() as u32;
        for word in [length, 0, 54, 40, shot.width, shot.height] {
            file.extend(word.to_le_bytes());
        }
        file.extend([1, 0, 32, 0]);
        file.extend([0; 24]);
        for row in shot.rgba.chunks(shot.width as usize * 4).rev() {
            for pixel in row.chunks(4) {
                file.extend([pixel[2], pixel[1], pixel[0], pixel[3]]);
            }
        }
        std::fs::write(folder.join(name), file).unwrap();
    };

    let (daemon, _direct) = with_a_tab("pictures");
    daemon.hold(&["hello"], HELD);
    let mut host = Host::measured(text, daemon.socket.clone(), sh(ECHO), None);
    assert_eq!(host.texts(), "");
    picture(&mut host, "1-empty.bmp");
    host.wait("page of the wait", |h| h.texts().contains(WAITING));
    picture(&mut host, "2-waiting.bmp");
    nothing_was_done(&host, &daemon);
    daemon.release();
    host.wait("tab", |h| h.grid(0).contains("ready"));
    picture(&mut host, "3-tabs.bmp");
}
