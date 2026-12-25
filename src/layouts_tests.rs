//! How long a window that ends waits, with a clock of the test, and that it
//! waits at all. No result here rests on how fast the machine is.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::thread;

use super::*;
use crate::sessions::Sessions;
use crate::Clipboard;

/// Much longer than anything here takes, also on a busy Mac.
const PATIENCE: Duration = Duration::from_secs(20);
const PID: u32 = 42;

#[test]
fn the_waits_of_one_end_share_one_second() {
    let start = Instant::now();
    let at = |millis| start + Duration::from_millis(millis);
    let words = LastWords::default();
    // A window that goes without a wait before has all of it.
    assert_eq!(words.end(at(0)), at(1000));
    assert_eq!(words.end(at(300)), at(1300));
    words.begin(at(500));
    for now in [500, 700, 1500, 9000] {
        assert_eq!(words.end(at(now)), at(1500), "{now}");
    }
    // That end was called off, and this one has a full second again.
    words.begin(at(9000));
    assert_eq!(words.end(at(9400)), at(10000));
}

fn layout(selected: usize) -> DaemonLayout {
    DaemonLayout {
        snapshot: None,
        selected,
        workspaces: Vec::new(),
    }
}

/// A `rustermd` that takes a layout only when the test lets it.
fn stand_in(
    tag: &str,
) -> (
    Arc<DaemonClient>,
    Arc<AtomicUsize>,
    Receiver<()>,
    Arc<AtomicBool>,
) {
    let path = std::path::PathBuf::from(format!("/tmp/rt-lay-{}-{tag}.sock", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    let (taken, open) = (Arc::<AtomicUsize>::default(), Arc::<AtomicBool>::default());
    let (arrived, arrivals) = channel();
    let (count, gate) = (Arc::clone(&taken), Arc::clone(&open));
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (count, gate, arrived) = (Arc::clone(&count), Arc::clone(&gate), arrived.clone());
            thread::spawn(move || {
                let _ = answer(stream, &count, &gate, &arrived);
            });
        }
    });
    let client = Arc::new(DaemonClient::connect(&path).unwrap());
    (client, taken, arrivals, open)
}

fn answer(
    mut stream: UnixStream,
    taken: &AtomicUsize,
    open: &AtomicBool,
    arrived: &std::sync::mpsc::Sender<()>,
) -> std::io::Result<()> {
    for line in BufReader::new(stream.try_clone()?).lines() {
        let line = line?;
        let answer = if line.contains("\"hello\"") {
            serde_json::json!({"kind": "hello",
                "protocol_version": crate::daemon::DAEMON_PROTOCOL_VERSION,
                "daemon_pid": PID, "uptime_secs": 1, "session_count": 0})
        } else if line.contains("\"save_layout\"") {
            let _ = arrived.send(());
            let end = Instant::now() + PATIENCE;
            while !open.load(Ordering::Acquire) && Instant::now() < end {
                thread::sleep(Duration::from_millis(2));
            }
            taken.fetch_add(1, Ordering::AcqRel);
            serde_json::json!({"kind": "ok"})
        } else if line.contains("\"subscribe\"") {
            serde_json::json!({"kind": "ok"})
        } else {
            serde_json::json!({"kind": "error", "message": "unknown"})
        };
        writeln!(stream, "{answer}")?;
    }
    Ok(())
}

/// A window that goes waits for the layout that came after its first wait. The
/// clock of its last second is far ahead here, so the wait does not end early
/// on a busy machine.
#[test]
fn a_window_that_goes_waits_for_the_layout_that_came_last() {
    let (client, taken, arrivals, open) = stand_in("goes");
    let path = client.socket_path().to_owned();
    let _app = weave_desktop::WeaveApp::new(
        || {},
        move |cx| {
            let (woken, _woken) = cx.channel();
            let (answered, _answered) = cx.channel();
            let (telemetry, _telemetry) = cx.channel();
            let (metrics, _metrics) = cx.channel();
            let sessions = Sessions::new_with_daemon(
                || Err("no shell".to_owned()),
                Clipboard::memory(),
                woken,
                answered,
                telemetry,
                metrics,
                Arc::new(|_, _| {}),
                Some((client, PID)),
            );
            sessions.last_words.begin(Instant::now() + PATIENCE);
            sessions.save_daemon_layout(layout(1));
            // The layout is on its way, and is taken a while later.
            arrivals.recv_timeout(PATIENCE).expect("a layout");
            let gate = thread::spawn(move || {
                thread::sleep(Duration::from_millis(200));
                open.store(true, Ordering::Release);
            });
            drop(sessions);
            assert_eq!(taken.load(Ordering::Acquire), 1, "the window did not wait");
            gate.join().unwrap();
            let _ = std::fs::remove_file(path);
            || surface_app::View::new(surface::Node::new(surface::Role::Group, "test"))
        },
    );
}
