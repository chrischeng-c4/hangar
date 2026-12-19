//! The window of a new Hangar while the hangard of the previous version runs
//! the tabs. It reads only what every protocol has (`status` and `shutdown`)
//! and the saved file, and it changes neither until the user confirms.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use surface::{Align, Color, Length, Node, Role, Style};
use surface_app::{CursorStyle, ModalDismissal, Queue, View};
use surface_material::shape::LayoutDirection;
use surface_material::{
    BasicDialogConfirmOptions, BasicDialogConfirmStyle, BasicDialogContent, BasicDialogOptions,
    MaterialSymbol, Theme,
};
use weave_desktop::{action, Action, WeaveApp};
use weave_reactive::{signal, ReadSignal, WriteSignal};
use weave_surface::desktop::{Density, DesktopTheme};

use crate::daemon_client::DaemonClient;
use crate::look::*;
use crate::view::{group, inline, medium, pad, symbol, text, V};

const WIDTH: f32 = 600.;

/// What can be known about the tabs. `None` is a number that nothing gave.
#[derive(Clone, Copy)]
struct Counts {
    running: Option<usize>,
    resumable: Option<usize>,
}

#[derive(Clone, Default)]
struct Upgrade {
    confirm: bool,
    error: Option<String>,
}

type Shared = (ReadSignal<Upgrade>, WriteSignal<Upgrade>);
type Close = Rc<RefCell<Option<Box<dyn Fn()>>>>;

fn running_tabs(socket: &Path) -> Option<usize> {
    let status = DaemonClient::connect_any_version(socket)
        .and_then(|client| client.status())
        .ok()?;
    Some(status.sessions.len())
}

/// The saved tabs of every profile that have a Claude session ID.
fn saved_ids(file: &Path) -> Option<usize> {
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    let desks = std::iter::once(&saved).chain(saved["inactive"].as_array().into_iter().flatten());
    Some(
        desks
            .flat_map(|desk| desk["workspaces"].as_array().into_iter().flatten())
            .flat_map(|workspace| workspace["tabs"].as_array().into_iter().flatten())
            .filter(|tab| tab["claude_session_id"].is_string())
            .count(),
    )
}

/// Stops the old daemon and waits until its socket is gone.
fn stop(socket: &Path) -> Result<(), String> {
    let failed = |err: std::io::Error| format!("Could not stop hangard: {err}");
    DaemonClient::connect_any_version(socket)
        .and_then(|client| client.shutdown())
        .map_err(failed)?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while socket.exists() {
        if Instant::now() >= deadline {
            return Err("Could not stop hangard: it is still running.".to_owned());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}

/// Opens this version of Hangar again, which starts its own hangard.
pub(crate) fn relaunch() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    // `open -n` keeps the identity of the app bundle.
    let bundle = exe
        .ancestors()
        .find(|path| path.extension().is_some_and(|e| e == "app"));
    let started = match bundle {
        Some(bundle) => Command::new("/usr/bin/open").arg("-n").arg(bundle).spawn(),
        None => Command::new(&exe).args(std::env::args_os().skip(1)).spawn(),
    };
    if let Err(err) = started {
        eprintln!("hangar: could not reopen: {err}");
    }
}

pub(crate) fn app(
    wake: impl Fn() + Send + Sync + 'static,
    socket: PathBuf,
    file: Option<PathBuf>,
    relaunch: impl Fn() + 'static,
) -> WeaveApp {
    let counts = Counts {
        running: running_tabs(&socket),
        resumable: file.as_deref().and_then(saved_ids),
    };
    WeaveApp::new(wake, move |cx| {
        cx.title("Hangar · Daemon update required");
        let close: Close = Rc::default();
        let attached = Rc::clone(&close);
        cx.attach_queue(move |queue: Queue<Action>| {
            *attached.borrow_mut() = Some(Box::new(move || queue.close()));
        });
        let state: Shared = signal(Upgrade::default());
        let window = Rc::new(Cell::new((1280., 800.)));
        let sized = Rc::clone(&window);
        cx.viewport_changed(move |width, height| sized.replace((width, height)) != (width, height));
        let relaunch = Rc::new(relaunch);
        let update = {
            let close = Rc::clone(&close);
            action(move || match stop(&socket) {
                Ok(()) => {
                    relaunch();
                    if let Some(close) = &*close.borrow() {
                        close();
                    }
                }
                Err(err) => state.1.update(|s| {
                    s.confirm = false;
                    s.error = Some(err);
                }),
            })
        };
        let close_window = action(move || {
            if let Some(close) = &*close.borrow() {
                close();
            }
        });
        move || view(counts, state, window.get(), &close_window, &update)
    })
}

fn tabs(count: usize) -> String {
    if count == 1 {
        "1 tab".to_owned()
    } else {
        format!("{count} tabs")
    }
}

fn line(dot: Color, words: &str) -> V {
    inline(
        10.,
        [
            group(
                "",
                Style::default()
                    .width(Length::Px(8.))
                    .height(Length::Px(8.))
                    .radius(4.)
                    .background(dot),
                [],
            ),
            text(words, 13., ON_SURFACE),
        ],
    )
}

fn pill(id: &str, label: &str, fill: Color, ink: Color, press: Action) -> V {
    View::new(
        Node::new(Role::Button, label).id(id).styled(
            Style::row()
                .height(Length::Px(36.))
                .radius(18.)
                .align(Align::Center)
                .background(fill)
                .foreground(ink)
                .state_layer(ink),
        ),
    )
    .children([pad(18.), medium(label, 12., ink), pad(18.)])
    .cursor(CursorStyle::Pointer)
    .on_press(press)
}

/// The dialog with a red confirm button.
fn danger() -> &'static Theme {
    static THEME: OnceLock<DesktopTheme> = OnceLock::new();
    THEME
        .get_or_init(|| {
            DesktopTheme::dark(Density::Compact).with_colors(|colors| {
                colors.primary = ERROR;
                colors.on_primary = SURFACE_LOWEST;
                colors.surface_container_high = DIALOG;
                colors.on_surface = ON_SURFACE;
                colors.on_surface_variant = ON_SURFACE_VARIANT;
            })
        })
        .theme()
}

fn dialog(counts: Counts, state: Shared, size: (f32, f32), update: &Action) -> Option<V> {
    let (heading, confirm, first) = match counts.running {
        Some(n) => (
            format!("Stop all {} and update?", tabs(n)),
            format!("Stop {} and update", tabs(n)),
            format!("All {} stop now.", tabs(n)),
        ),
        None => (
            "Stop all tabs and update?".to_owned(),
            "Stop all and update".to_owned(),
            "All terminal tabs stop now.".to_owned(),
        ),
    };
    let message =
        format!("{first} Unsaved work in running programs is lost. This cannot be undone.");
    let resume = match counts.resumable {
        Some(1) => "1 tab has a saved Claude session ID and resumes its conversation.".to_owned(),
        Some(n) => {
            format!("{n} tabs have a saved Claude session ID and resume their conversation.")
        }
        None => {
            "Hangar could not read the saved tabs, so it cannot tell which ones resume.".to_owned()
        }
    };
    let cancel = || action(move || state.1.update(|s| s.confirm = false));
    danger().basic_dialog_with_confirm(
        BasicDialogOptions {
            id: "upgrade-dialog",
            label: "Stop and update",
            heading: Some(&heading),
            supporting: Some(&message),
            icon: None,
            window_size: size,
            preferred_width: 480.,
            direction: LayoutDirection::LeftToRight,
            dismissal: ModalDismissal::Escape,
            alert: true,
            initial_focus: Some("upgrade-dialog-cancel"),
            restore_focus_to: None,
        },
        BasicDialogContent {
            extra: vec![
                text(&resume, 13., ON_SURFACE_VARIANT),
                text(
                    "Hangar cannot tell whether other tabs run Claude. A tab without a saved ID reopens as a plain shell.",
                    13.,
                    ON_SURFACE_VARIANT,
                ),
            ],
            confirm: (&confirm, update.clone()),
            cancel: Some(("Cancel", cancel())),
            on_dismiss: cancel(),
        },
        BasicDialogConfirmOptions {
            style: BasicDialogConfirmStyle::Filled,
            disabled: false,
        },
    )
}

fn view(
    counts: Counts,
    state: Shared,
    size: (f32, f32),
    close_window: &Action,
    update: &Action,
) -> V {
    let now = state.0.get();
    let (running, stopping) = match counts.running {
        Some(n) => (
            format!(
                "{} {} still running. Closing this window does not stop {}.",
                tabs(n),
                if n == 1 { "is" } else { "are" },
                if n == 1 { "it" } else { "them" }
            ),
            format!(
                "Updating stops all {}. Running commands and agent turns end.",
                tabs(n)
            ),
        ),
        None => (
            "Hangar could not count your tabs. They are still running, and closing this window does not stop them.".to_owned(),
            "Updating stops all of them. Running commands and agent turns end.".to_owned(),
        ),
    };
    let mut body = vec![
        symbol("upgrade-icon", MaterialSymbol::Download, ON_SECONDARY_CONTAINER),
        medium("Hangar needs a matching version of hangard", 22., ON_SURFACE),
        text(
            "Hangar was updated, but the service that runs your tabs (hangard) is still the previous version.",
            14.,
            ON_SURFACE_VARIANT,
        ),
        text(
            "This window cannot show your tabs until the service is updated.",
            14.,
            ON_SURFACE_VARIANT,
        ),
        group(
            "",
            Style::column()
                .gap(10.)
                .padding(16.)
                .radius(16.)
                .background(SURFACE_LOWEST),
            [line(DONE, &running), line(WAITING, &stopping)],
        ),
        inline(
            10.,
            [
                pill(
                    "upgrade-close",
                    "Close window",
                    SECONDARY_CONTAINER,
                    ON_SECONDARY_CONTAINER,
                    close_window.clone(),
                ),
                pill(
                    "upgrade-stop",
                    "Stop all and update…",
                    PRIMARY,
                    SURFACE_LOWEST,
                    action(move || state.1.update(|s| s.confirm = true)),
                ),
            ],
        ),
        text(
            "Afterwards Hangar reopens your tabs. A tab with a saved Claude session ID runs claude --resume.",
            12.,
            ON_SURFACE_VARIANT,
        ),
        text(
            "All other tabs reopen as plain shells in the same folder.",
            12.,
            ON_SURFACE_VARIANT,
        ),
    ];
    if let Some(error) = &now.error {
        body.push(text(error, 13., ERROR));
    }
    let mut children = vec![group(
        "",
        Style::column().width(Length::Px(WIDTH)).gap(14.),
        body,
    )];
    if now.confirm {
        children.extend(dialog(counts, state, size, update));
    }
    View::new(
        Node::new(Role::Window, "Hangar update")
            .id("window")
            .styled(
                Style::column()
                    .background(SURFACE)
                    .align(Align::Center)
                    .justify(Align::Center),
            ),
    )
    .children(children)
}
