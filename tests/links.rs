//! `⌘+Click` in the window on a tab of `rustermd`, through the view tree.
//!
//! The clicked text is a `! <cmd>` block: it is found the same way as an
//! address, and a click types it into the tab. No browser is opened. Every
//! socket is a temporary one.

mod support;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rusterm::daemon::DaemonServer;
use rusterm::Launch;
use support::{sh, PATIENCE};
use surface::Rect;
use surface_app::{Modifiers, PointerButton, PointerInput, PointerPhase};
use surface_platform::Clipboard;
use weave_desktop::testing::Harness;

fn grid_text(harness: &Harness) -> String {
    let dom = harness.runtime().dom();
    dom.by_id("terminal-grid-0")
        .and_then(|id| dom.get(id).ok()?.cell_grid_value())
        .map(|grid| grid.text())
        .unwrap_or_default()
}

fn see(harness: &mut Harness, needle: &str) {
    let deadline = Instant::now() + PATIENCE;
    loop {
        harness.draw();
        if grid_text(harness).contains(needle) {
            return;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(
            harness.take_wake(left),
            "no {needle:?}:\n{}",
            grid_text(harness)
        );
    }
}

#[test]
fn cmd_click_reaches_the_text_of_a_tab_of_rustermd() {
    let socket = PathBuf::from(format!("/tmp/hg-ln-{}-window.sock", std::process::id()));
    let server = DaemonServer::start(&socket).expect("daemon");
    let path = socket.clone();
    let mut harness = Harness::open(1000., 600., move |wake| {
        rusterm::live_app_with_daemon(
            move || wake.wake(),
            move || {
                Ok(Launch {
                    options: sh(
                        "stty -echo -icanon; echo '! echo clicked'; echo; echo READY; \
                         exec cat -v",
                    ),
                    fallback: false,
                })
            },
            Clipboard::memory(),
            None,
            Arc::new(rusterm::notify::NoopNotifier),
            path.clone(),
        )
    });
    see(&mut harness, "READY");
    // The screen in the size of the window comes a moment later. Until it is
    // drawn, a click on the one before it does nothing.
    harness.settle(Duration::from_millis(300), PATIENCE);

    let dom = harness.runtime().dom();
    let grid = dom.by_id("terminal-grid-0").expect("a terminal is shown");
    let bounds = harness.runtime().computed().expect("a layout").nodes[grid.index()].bounds;
    // The cells of the harness are 8 by 16 pixels.
    let position = (bounds.x + 2. * 8. + 1., bounds.y + 1.);
    for (phase, click_count) in [(PointerPhase::Down, 1), (PointerPhase::Up, 0)] {
        harness
            .runtime_mut()
            .dispatch_pointer_input(PointerInput {
                phase,
                button: Some(PointerButton::Primary),
                position,
                bounds: Rect::default(),
                modifiers: Modifiers {
                    meta: true,
                    ..Modifiers::default()
                },
                click_count,
            })
            .expect("the pointer is taken");
        harness.draw();
    }
    see(&mut harness, "READY\necho clicked");
    server.shutdown();
    let _ = std::fs::remove_file(&socket);
}
