//! A window whose subscription is not answered (#322): it shows its tabs, and
//! hears what it missed once the answer is there. The stand-in answers
//! everything else.

mod support;

use std::sync::Arc;
use std::time::Duration;

use rusterm::daemon::SpawnSessionRequest;
use rusterm::daemon_client::DaemonClient;
use rusterm::Launch;
use support::slow_app::{empty_home, grid, wait, ECHO};
use support::slow_daemon::SlowDaemon;
use support::{sh, PATIENCE};
use surface_platform::Clipboard;
use weave_desktop::testing::Harness;

/// So long that a window that waits for it does not get through, and with an
/// end, so that the test has one too.
const LATE: Duration = Duration::from_secs(8);

fn open(daemon: &SlowDaemon) -> Harness {
    let (path, control) = (daemon.socket.clone(), daemon.socket.with_extension("ctl"));
    Harness::open(1000., 600., move |wake| {
        rusterm::live_app_with_daemon_and_control(
            move || wake.wake(),
            || {
                Ok(Launch {
                    options: sh(ECHO),
                    fallback: false,
                })
            },
            Clipboard::memory(),
            None,
            Arc::new(rusterm::notify::NoopNotifier),
            path,
            Some(control),
        )
    })
}

fn until(client: &DaemonClient, want: &str) {
    let end = std::time::Instant::now() + PATIENCE;
    while !client.tail_lines(0, 20).unwrap().concat().contains(want) {
        assert!(std::time::Instant::now() < end, "no {want}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn the_window_shows_its_tab_before_the_subscription_is_answered() {
    empty_home();
    let daemon = SlowDaemon::start("subscribe");
    let direct = DaemonClient::connect(&daemon.direct).unwrap();
    let tab = SpawnSessionRequest::from_options("w".into(), sh(ECHO), false);
    direct.spawn_session(tab).unwrap();
    until(&direct, "ready");
    daemon.hold(&["subscribe"], LATE);

    let mut harness = open(&daemon);
    wait(&mut harness, "the tab", |h| grid(h, 0).contains("ready"));
    wait(&mut harness, "the question", |_| {
        daemon.asked("subscribe", None) > 0
    });
    assert!(
        daemon.last("subscribe").is_none(),
        "the window waited for the answer to its subscription"
    );

    // Nobody tells the window of this.
    direct.write_user(0, b"unheard\r").unwrap();
    until(&direct, "got-unheard");
    daemon.release();
    wait(&mut harness, "what came before the answer", |h| {
        grid(h, 0).contains("got-unheard")
    });
    direct.write_user(0, b"heard\r").unwrap();
    wait(&mut harness, "what came after it", |h| {
        grid(h, 0).contains("got-heard")
    });
}
