//! The window draws only when something visible has changed (#234).
//!
//! The harness draws once for each wake. The real host draws once for all the
//! wakes in one frame time, so its frames are at most these.

mod support;

use std::time::{Duration, Instant};

use rusterm::daemon_client::DaemonClient;
use rusterm::redraws::{counts, Counts};
use support::slow_app::{command, App};

/// What the window did in some time.
#[derive(Debug, Default)]
struct Seen {
    wakes: usize,
    /// Wakes after which the window looks exactly as before.
    same: usize,
}

/// Serves the window for `span`.
fn watch(app: &mut App, span: Duration) -> Seen {
    let (end, mut seen) = (Instant::now() + span, Seen::default());
    let mut before = app.harness.frame().clone();
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return seen;
        }
        if app.harness.take_wake(left) {
            seen.wakes += 1;
            let after = app.harness.frame();
            if *after == before {
                seen.same += 1;
            } else {
                before = after.clone();
            }
        }
    }
}

fn since(before: &Counts) -> String {
    let now = counts();
    let mut line = format!("frames {}", now.frames - before.frames);
    for (source, count) in &now.values {
        let new = count - before.values.get(source).copied().unwrap_or(0);
        if new > 0 {
            line += &format!(", {source} {new}");
        }
    }
    line
}

/// Types `line` of a running number into each of `tabs` 20 times in a second,
/// for 2 s. A line that starts with `!` is printed as it is.
fn busy(app: &mut App, tabs: &[u64], line: fn(usize) -> String) -> (Seen, String) {
    const SPAN: Duration = Duration::from_secs(2);
    let before = counts();
    let client = DaemonClient::connect(&app.daemon.direct).expect("connect");
    let tabs = tabs.to_vec();
    let writer = std::thread::spawn(move || {
        let end = Instant::now() + SPAN;
        for n in 0.. {
            if Instant::now() >= end {
                return n;
            }
            for &id in &tabs {
                let line = format!("{}\r", line(n));
                client.write_user(id, line.as_bytes()).expect("write");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        0
    });
    let seen = watch(app, SPAN + Duration::from_millis(300));
    let lines = writer.join().expect("writer");
    (
        seen,
        format!("{lines} lines for each tab; {}", since(&before)),
    )
}

fn plain(n: usize) -> String {
    n.to_string()
}

/// The same text each time, so a full screen looks the same after it.
fn same(_: usize) -> String {
    "!same".to_owned()
}

/// A report whose state stays, and whose progress changes.
fn progress(n: usize) -> String {
    format!(
        "!\x1b]7501;state=working:app=claude-code:progress={}\x07",
        n % 100
    )
}

/// The numbers of the issue. Run it by name, with `--ignored --nocapture`.
#[test]
#[ignore = "prints numbers, checks nothing"]
fn numbers() {
    let mut app = App::open("numbers");
    app.settle();
    let before = counts();
    let seen = watch(&mut app, Duration::from_secs(4));
    println!("quiet, 4 s: {seen:?}; {}", since(&before));
    let show = |app: &mut App, what: &str, tabs: &[u64], line| {
        let (seen, line) = busy(app, tabs, line);
        println!("{what}: {seen:?}; {line}");
        app.settle();
    };
    show(&mut app, "shown, other output", &[0], plain);
    show(&mut app, "shown, same output", &[0], same);
    show(&mut app, "shown, reports", &[0], progress);
    for _ in 0..8 {
        command(&mut app.harness, "t", false);
        app.settle();
    }
    let hidden = [0, 1, 2, 3, 4, 5, 6, 7];
    show(&mut app, "8 hidden, output", &hidden, plain);
    show(&mut app, "8 hidden, reports", &hidden, progress);
    let before = counts();
    app.daemon.cut_subscriptions();
    let seen = watch(&mut app, Duration::from_secs(2));
    println!("subscription again, 9 tabs: {seen:?}; {}", since(&before));
}
