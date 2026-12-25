//! Not a test by itself: `scripts/try-rename.sh` runs it inside its sandbox,
//! as the new app of one trial case. It is the real move, with the real files,
//! processes and sockets. Only the places are those of the case, and it sees
//! only the processes that work in the trial folder, so that the app of the
//! user is no part of it.

#[path = "support/home.rs"]
mod home;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use home::Alone;
use rusterm::move_in::{After, Env, Machine, Mover, Screen, Window};
use rusterm::move_view::{begin, Begin, Outside};
use rusterm::names;
use rusterm::old_install::{Process, Processes};
use rusterm::terminal::SpawnOptions;
use rusterm::Launch;
use surface_platform::Clipboard;
use weave_desktop::testing::Harness;

/// The processes whose working folder is in the trial folder.
struct InTheTrial {
    all: Arc<dyn Machine>,
    root: PathBuf,
}

impl Processes for InTheTrial {
    fn list(&self) -> Option<Vec<Process>> {
        let mut found = self.all.list()?;
        found.retain(|p| {
            self.all
                .cwd(p.pid)
                .is_some_and(|cwd| cwd.starts_with(&self.root))
        });
        Some(found)
    }
    fn args(&self, pid: u32) -> Option<Vec<String>> {
        self.all.args(pid)
    }
    fn program(&self, pid: u32) -> Option<PathBuf> {
        self.all.program(pid)
    }
}

impl Machine for InTheTrial {
    fn cwd(&self, pid: u32) -> Option<PathBuf> {
        self.all.cwd(pid)
    }
}

fn path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("{name}")))
}

fn env_of(case: &Path) -> Env {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let home = path("HOME");
    // Never the installation of the user.
    assert!(case.starts_with("/private/tmp") && home.starts_with(case));
    let mut env = Env::of_this_mac(&names::NEW, &names::OLD, false, &home, case, uid)
        .expect("two installations");
    env.old.daemon_socket = case.join("p.sock");
    env.old.control_socket = case.join("c.sock");
    env.daemon_socket = case.join("n.sock");
    env.control_socket = case.join("nc.sock");
    env.machine = Arc::new(InTheTrial {
        all: env.machine.clone(),
        root: case.to_owned(),
    });
    env
}

/// The user, who presses the button that goes on.
fn go_on(mover: &mut Mover) -> Screen {
    let mut quiet = |_| {};
    let mut screen = mover.start(&mut quiet);
    for _ in 0..8 {
        println!("screen: {screen:?}");
        screen = match screen {
            Screen::Found {
                window: Window::Closed,
                ..
            }
            | Screen::FoundNoTabs { window_open: false }
            | Screen::HangarOpened { .. } => mover.check(&mut quiet),
            Screen::Confirm(_) => mover.confirm(&mut quiet),
            other => return other,
        };
    }
    screen
}

fn nothing_outside() -> Outside {
    Outside {
        import: Box::new(|_| panic!("the import was asked for")),
        start_service: Box::new(|| panic!("a service was asked for")),
        relaunch: Box::new(|| panic!("a new start was asked for")),
        open_old: Box::new(|| panic!("the old app was asked for")),
    }
}

/// The first window after the move, on the background program that runs.
fn window(case: &Path, seconds: u64) {
    let env = env_of(case);
    let mut mover = Mover::open(env.clone()).unwrap();
    if mover.after() == Some(After::Service) {
        mover.set_after(Some(After::Tabs)).unwrap();
    }
    drop(mover);
    let file = env.data.join("workspaces.json");
    let socket = env.daemon_socket.clone();
    let begun = begin(
        Some(env),
        nothing_outside(),
        std::process::id(),
        &|_| false,
        &|| false,
    );
    let Begin::Usual(arrival) = begun else {
        panic!("no usual start");
    };
    let home = path("HOME");
    let bin = format!("{}:/usr/bin:/bin", case.join("bin").display());
    let log = case.join("starts.log");
    let launch = move || {
        let mut options = SpawnOptions::new("/bin/sh", &home)
            .args(["-i"])
            .env("HOME", &home)
            .env("PATH", &bin)
            .env("PS1", "$ ")
            .env("STANDIN_LOG", &log);
        options.alone();
        Ok(Launch {
            options,
            fallback: false,
        })
    };
    let mut window = Harness::open(1280., 800., move |wake| {
        rusterm::live_app_after_move(
            move || wake.wake(),
            launch,
            Clipboard::memory(),
            Some(file),
            Arc::new(rusterm::notify::NoopNotifier),
            socket,
            arrival,
        )
    });
    let end = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < end {
        window.take_wake(Duration::from_millis(100));
    }
}

#[test]
#[ignore = "runs only in the trial of the rename"]
fn trial_move() {
    let case = path("TRIAL_CASE");
    let open = || Mover::open(env_of(&case)).unwrap();
    match std::env::var("TRIAL_ACTION").unwrap().as_str() {
        "move" => {
            let screen = go_on(&mut open());
            println!("screen: {screen:?}");
            assert!(matches!(screen, Screen::Moved(_)));
        }
        "back" => println!("back: {:?}", open().move_back().unwrap()),
        "without" => open().start_without().unwrap(),
        "again" => open().move_in(true).unwrap(),
        "window" => window(
            &case,
            std::env::var("TRIAL_SECONDS").unwrap().parse().unwrap(),
        ),
        other => panic!("no action {other}"),
    }
}
