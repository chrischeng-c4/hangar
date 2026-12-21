//! The bar that says a link could not be opened.
//!
//! One test only: it sets `RUSTERM_OPEN_PROGRAM` for the whole process, to a
//! script that stands in for `/usr/bin/open`. No browser is opened.

mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rusterm::daemon::DaemonServer;
use rusterm::Launch;
use support::{sh, Window, PATIENCE};
use surface::Rect;
use surface_app::{Modifiers, PointerButton, PointerInput, PointerPhase};
use surface_platform::Clipboard;
use weave_desktop::testing::Harness;

fn cmd_click(window: &mut Window, column: f32, row: f32) {
    let meta = Modifiers {
        meta: true,
        ..Modifiers::default()
    };
    // `pointer_raw` counts rows of 16 pixels. Aim at the middle of the row
    // as it is laid out.
    let dom = window.runtime().dom();
    let grid = dom.by_id("terminal-grid-0").expect("a terminal is shown");
    let height = window.runtime().computed().expect("a layout").nodes[grid.index()]
        .bounds
        .height;
    let rows = window.grid().rows() as f32;
    let row = ((row + 0.5) * (height / rows) - 1.) / 16.;
    for (phase, clicks) in [(PointerPhase::Down, 1), (PointerPhase::Up, 0)] {
        window.pointer_raw(
            phase,
            Some(PointerButton::Primary),
            column,
            row,
            meta,
            clicks,
        );
    }
    window.draw();
}

/// The left and right edge of a node in window pixels.
fn edges(window: &Window, id: &str) -> (f32, f32) {
    let node = window.runtime().dom().by_id(id).expect("a node");
    let bounds = window.runtime().computed().expect("a layout").nodes[node.index()].bounds;
    (bounds.x, bounds.x + bounds.width)
}

fn bar(window: &Window) -> bool {
    window.has("link-failed-0")
}

#[test]
fn a_link_that_cannot_be_opened_is_said_in_a_bar() {
    let dir = PathBuf::from(format!("/tmp/hg-open-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let opened = dir.join("opened");
    let program = dir.join("open");
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\necho \"$1\" >> {}\ncase \"$1\" in\n*/ok) exit 0 ;;\n*/slow) sleep 2; exit 1 ;;\nesac\nexit 1\n",
            opened.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(dir.join("note.txt"), "x").unwrap();
    std::env::set_var("RUSTERM_OPEN_PROGRAM", &program);

    // A found file is named by its resolved path.
    let file = std::fs::canonicalize(dir.join("note.txt")).unwrap();
    let mut window = Window::sh(&format!(
        "stty -echo; echo https://example.com/ok; echo https://example.com/bad; \
         echo https://example.com/slow; echo {}; echo READY; read x; printf '\\033[2J\\033[H\\n\\n\\n\\n\\n%s\\n\\n\\n\\n\\n\\n\\nSHOWN\\n' \"$x\"; read y",
        file.display()
    ));
    window.see("READY");

    // It goes well: no bar.
    cmd_click(&mut window, 3., 0.);
    window.settle(Duration::from_millis(500));
    assert!(!bar(&window), "{}", window.texts());

    // It fails: the bar, without taking the keyboard.
    cmd_click(&mut window, 3., 1.);
    window.wait("bar for the address", bar);
    assert!(window.texts().contains("Could not open the link"));
    assert!(window.texts().contains("https://example.com/bad"));
    assert_eq!(window.runtime().focused(), Some("terminal-input-0"));
    window.press("link-failed-copy-0");
    assert_eq!(
        window.clipboard.get_text().unwrap().as_deref(),
        Some("https://example.com/bad")
    );
    assert_eq!(window.runtime().focused(), Some("terminal-input-0"));
    window.press("link-failed-dismiss-0");
    assert!(!bar(&window));

    // A file.
    cmd_click(&mut window, 3., 3.);
    window.wait("bar for the file", bar);
    assert!(window.texts().contains("Could not open the file"));
    window.press("link-failed-copy-0");
    assert_eq!(
        window.clipboard.get_text().unwrap().as_deref(),
        file.to_str()
    );
    window.press("link-failed-dismiss-0");

    // A program that takes long does not hold the window, and the bar
    // closes by itself after 8 s.
    let clicked = Instant::now();
    cmd_click(&mut window, 3., 2.);
    assert!(clicked.elapsed() < Duration::from_secs(1));
    window.wait("bar for the slow program", bar);
    let shown = Instant::now();
    window.wait("bar that closes", |window| !bar(window));
    assert!(shown.elapsed() > Duration::from_secs(7));

    // A long address leaves the buttons inside the terminal.
    window.type_text(&format!("https://example.com/{}", "long/".repeat(60)));
    window.enter();
    window.see("SHOWN");
    cmd_click(&mut window, 3., 5.);
    window.wait("bar for the long address", bar);
    let terminal = edges(&window, "terminal-grid-0");
    for id in ["link-failed-copy-0", "link-failed-dismiss-0"] {
        let (left, right) = edges(&window, id);
        assert!(
            terminal.0 <= left && left < right && right <= terminal.1,
            "{id}: {left}..{right} is not inside {terminal:?}"
        );
    }
    // The long address is shortened in the middle: the domain stays in view,
    // and the copy is the whole address.
    let long = format!("https://example.com/{}", "long/".repeat(60));
    let texts = window.texts();
    assert!(
        texts
            .lines()
            .any(|line| line.starts_with("https://example.com/") && line.contains('…')),
        "{texts}"
    );
    // One line each, in the font of the window and not of the terminal.
    for id in ["link-failed-title-0", "link-failed-detail-0"] {
        let dom = window.runtime().dom();
        let node = dom.by_id(id).expect("a line of the bar");
        let height = window.runtime().computed().expect("a layout").nodes[node.index()]
            .bounds
            .height;
        assert!(height <= 18., "{id} is {height} high");
        assert_eq!(
            dom.get(node).unwrap().style().font_family,
            surface::FontFamily::Named("Roboto Flex".to_owned())
        );
    }
    window.press("link-failed-copy-0");
    assert_eq!(
        window.clipboard.get_text().unwrap().as_deref(),
        Some(long.as_str())
    );
    window.press("link-failed-dismiss-0");

    window.settle(Duration::from_millis(500));

    let log = std::fs::read_to_string(&opened).unwrap();
    assert_eq!(log.lines().count(), 5, "{log}");
    in_a_tab_of_rustermd(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A tab of `rustermd` is made another way, and must also draw the bar.
fn in_a_tab_of_rustermd(dir: &std::path::Path) {
    let socket = dir.join("pty.sock");
    let server = DaemonServer::start(&socket).expect("daemon");
    let path = socket.clone();
    let mut harness = Harness::open(1000., 600., move |wake| {
        rusterm::live_app_with_daemon(
            move || wake.wake(),
            || {
                Ok(Launch {
                    options: sh("stty -echo; echo https://example.com/daemon; read x"),
                    fallback: false,
                })
            },
            Clipboard::memory(),
            None,
            Arc::new(rusterm::notify::NoopNotifier),
            path.clone(),
        )
    });
    let see = |harness: &mut Harness, what: &str, done: &dyn Fn(&Harness) -> bool| {
        let deadline = Instant::now() + PATIENCE;
        loop {
            harness.draw();
            if done(harness) {
                return;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(harness.take_wake(left), "no {what}");
        }
    };
    see(&mut harness, "address", &|harness| {
        let dom = harness.runtime().dom();
        dom.by_id("terminal-grid-0")
            .and_then(|id| dom.get(id).ok()?.cell_grid_value())
            .is_some_and(|grid| grid.text().contains("example.com/daemon"))
    });
    harness.settle(Duration::from_millis(300), PATIENCE);
    let dom = harness.runtime().dom();
    let grid = dom.by_id("terminal-grid-0").expect("a terminal is shown");
    let bounds = harness.runtime().computed().expect("a layout").nodes[grid.index()].bounds;
    for (phase, click_count) in [(PointerPhase::Down, 1), (PointerPhase::Up, 0)] {
        harness
            .runtime_mut()
            .dispatch_pointer_input(PointerInput {
                phase,
                button: Some(PointerButton::Primary),
                position: (bounds.x + 17., bounds.y + 1.),
                bounds: Rect::default(),
                modifiers: Modifiers {
                    meta: true,
                    ..Modifiers::default()
                },
                click_count,
            })
            .expect("the pointer is taken");
    }
    see(&mut harness, "bar", &|harness| {
        harness.runtime().dom().by_id("link-failed-0").is_some()
    });
    server.shutdown();
}
