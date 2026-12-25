//! What one wake of the window costs, with 100 made-up tabs (#329).
//!
//! It prints numbers and checks nothing. Nothing here opens a window, and
//! nothing uses the GPU. Run it in an optimized build and one test at a time:
//! the time of a thread is that of all threads with its name in the process.
//!
//! ```text
//! cargo test --release --test wake_cost -- --ignored --nocapture --test-threads=1
//! ```
//!
//! A name at the end runs one of them, for example `share_in_a_small_window`.
//!
//! It counts the processor time of the thread of the window, not the time on
//! the clock: on a busy Mac the thread waits for its turn, and that is not the
//! cost of a wake. What it leaves out: the GPU, the title, the input method
//! and the accessibility tree, which belong to the host.
#![cfg(target_os = "macos")]

mod support;

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use rusterm::daemon::SpawnSessionRequest;
use rusterm::daemon_client::DaemonClient;
use rusterm::seen::{self, Seen};
use support::slow_app::empty_home;
use support::slow_daemon::SlowDaemon;
use support::{sh, PATIENCE};
use surface::CellGridFit;
use surface_app::{
    AnimationFrame, AnimationUpdate, Appearance, Application, CloseDecision, DisplayContrast,
    LayoutReport, Queue, Runtime, Shortcut, View,
};
use surface_platform::Clipboard;
use surface_wgpu::TextSystem;
use weave_desktop::{Action, WeaveApp};

const WORKSPACES: usize = 10;
const TABS: usize = 10;
const ROUNDS: usize = 5;
/// About as long as each kind of wake is measured in one round.
const SPAN: Duration = Duration::from_secs(12);
/// A window of a laptop, and one that fills a large display.
const SIZES: [(f32, f32); 2] = [(1440., 900.), (2560., 2880.)];
/// Takes a line and prints it as it is. `F` and a path print the file.
const SCRIPT: &str = "stty -echo; printf ready; while IFS= read -r x; do \
    case $x in F*) cat \"${x#F}\";; *) printf %s \"$x\";; esac; done";

/// The processor time that this thread has used.
fn thread_time() -> Duration {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: the clock exists, and `time` is a valid place for its answer.
    let done = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &raw mut time) };
    assert_eq!(done, 0);
    Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}

/// The processor time of all threads of this process with this name.
fn time_of(name: &str) -> Duration {
    const LIST_THREADS: i32 = 6;
    let pid = std::process::id() as i32;
    let mut ids = [0_u64; 1024];
    // SAFETY: the length is that of the buffer.
    let bytes = unsafe {
        libc::proc_pidinfo(
            pid,
            LIST_THREADS,
            0,
            ids.as_mut_ptr().cast(),
            size_of_val(&ids) as i32,
        )
    };
    let count = usize::try_from(bytes).unwrap_or(0) / size_of::<u64>();
    let mut sum = 0;
    for id in &ids[..count] {
        // SAFETY: plain numbers and characters, for which zero is a value.
        let mut info: libc::proc_threadinfo = unsafe { std::mem::zeroed() };
        let size = size_of_val(&info) as i32;
        // SAFETY: as above. A thread that has ended gives 0.
        let got = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTHREADINFO,
                *id,
                (&raw mut info).cast(),
                size,
            )
        };
        let its = info.pth_name.iter().take_while(|c| **c != 0);
        if got == size && its.map(|c| *c as u8).eq(name.bytes()) {
            sum += info.pth_user_time + info.pth_system_time;
        }
    }
    Duration::from_nanos(sum)
}

fn load() -> f64 {
    let mut loads = [0.];
    // SAFETY: room for the one value that is asked for.
    unsafe { libc::getloadavg(loads.as_mut_ptr(), 1) };
    loads[0]
}

/// The app, with a clock around its `wake` and its `view`.
struct Timed {
    app: WeaveApp,
    wake: Rc<Cell<Duration>>,
    view: Rc<Cell<Duration>>,
}

impl Application for Timed {
    type Message = Action;

    fn wake(&mut self) {
        let start = thread_time();
        self.app.wake();
        self.wake.set(self.wake.get() + (thread_time() - start));
    }
    fn view(&self) -> View<Action> {
        let start = thread_time();
        let view = self.app.view();
        self.view.set(self.view.get() + (thread_time() - start));
        view
    }

    fn title(&self) -> &str {
        self.app.title()
    }
    fn update(&mut self, action: Action) {
        self.app.update(action);
    }
    fn attach_queue(&mut self, queue: Queue<Action>) {
        self.app.attach_queue(queue);
    }
    fn wake_on_redraw(&self) -> bool {
        self.app.wake_on_redraw()
    }
    fn close_requested(&mut self) -> CloseDecision {
        self.app.close_requested()
    }
    fn text_scale(&self) -> f32 {
        self.app.text_scale()
    }
    fn viewport_changed(&mut self, width: f32, height: f32) -> bool {
        self.app.viewport_changed(width, height)
    }
    fn cell_grid_fit_changed(&mut self, id: &str, fit: CellGridFit) -> bool {
        self.app.cell_grid_fit_changed(id, fit)
    }
    fn layout_changed(&mut self, layout: LayoutReport<'_>) -> bool {
        self.app.layout_changed(layout)
    }
    fn animation_frame(&mut self, frame: AnimationFrame<'_>) -> AnimationUpdate {
        self.app.animation_frame(frame)
    }
    fn appearance_changed(&mut self, appearance: Appearance) -> bool {
        self.app.appearance_changed(appearance)
    }
    fn display_contrast_changed(&mut self, contrast: DisplayContrast) -> bool {
        self.app.display_contrast_changed(contrast)
    }
    fn cancel_transient(&mut self) -> bool {
        self.app.cancel_transient()
    }
    fn shortcuts(&self) -> Vec<Shortcut<Action>> {
        self.app.shortcuts()
    }
}

/// The parts of one wake.
#[derive(Clone, Copy, Default)]
struct Cost {
    wake: Duration,
    /// The part of `build` that is code of Rusterm.
    view: Duration,
    build: Duration,
    layout: Duration,
    frames: usize,
}

struct Window {
    runtime: Runtime<Timed>,
    fonts: TextSystem,
    size: (f32, f32),
    pending: Arc<AtomicBool>,
    wakes: mpsc::Receiver<()>,
    wake: Rc<Cell<Duration>>,
    view: Rc<Cell<Duration>>,
}

impl Window {
    fn open(daemon: &SlowDaemon, size: (f32, f32)) -> Self {
        let pending = Arc::new(AtomicBool::new(false));
        let (notify, wakes) = mpsc::channel();
        let mark = Arc::clone(&pending);
        // As the handle of Surface: many calls give one wake.
        let app = rusterm::live_app_with_daemon(
            move || {
                if !mark.swap(true, Ordering::AcqRel) {
                    let _ = notify.send(());
                }
            },
            || Err("no tab starts here".to_owned()),
            Clipboard::memory(),
            None,
            Arc::new(rusterm::notify::NoopNotifier),
            daemon.socket.clone(),
        );
        let mut fonts = TextSystem::default();
        for font in rusterm::fonts() {
            fonts.add_font(font);
        }
        let (wake, view) = (Rc::default(), Rc::default());
        let app = Timed {
            app,
            wake: Rc::clone(&wake),
            view: Rc::clone(&view),
        };
        let mut window = Self {
            runtime: Runtime::new(app).expect("a window"),
            fonts,
            size,
            pending,
            wakes,
            wake,
            view,
        };
        window.draw();
        window
    }

    /// Lays out as the host does, again while the app asks for it.
    fn draw(&mut self) -> usize {
        for frames in 1..=8 {
            let (width, height) = self.size;
            self.runtime
                .render_extended(width, height, &mut self.fonts)
                .expect("a frame");
            if !self.runtime.needs_frame() {
                return frames;
            }
        }
        8
    }

    fn run(&mut self) -> Cost {
        self.pending.swap(false, Ordering::AcqRel);
        self.wake.take();
        self.view.take();
        let start = thread_time();
        self.runtime.wake().expect("a view");
        let built = thread_time();
        let (wake, view) = (self.wake.get(), self.view.get());
        let frames = self.draw();
        Cost {
            wake,
            view,
            build: built - start - wake,
            layout: thread_time() - built,
            frames,
        }
    }

    /// Runs the wake that comes in `span`.
    fn next(&mut self, span: Duration) -> Option<Cost> {
        self.wakes.recv_timeout(span).ok()?;
        Some(self.run())
    }

    fn settle(&mut self, quiet: Duration) {
        while self.next(quiet).is_some() {}
    }

    fn shown_text(&self, id: u64) -> String {
        let dom = self.runtime.dom();
        dom.by_id(&format!("terminal-grid-{id}"))
            .and_then(|id| dom.get(id).ok()?.cell_grid_value())
            .map(|grid| grid.text())
            .unwrap_or_default()
    }
}

/// 100 tabs in 10 workspaces, each a shell that only prints what it is sent.
fn made_up_tabs(client: &DaemonClient) -> Vec<u64> {
    let mut ids = Vec::new();
    for n in 0..WORKSPACES * TABS {
        let mut options = sh(SCRIPT)
            .env("HOME", std::env::var_os("HOME").expect("a home"))
            .env("HISTFILE", "/dev/null");
        options.cwd = "/tmp".into();
        let name = format!("work-{:02}", n / TABS);
        let request = SpawnSessionRequest::from_options(name, options, false);
        ids.push(client.spawn_session(request).expect("a tab").id);
    }
    let end = Instant::now() + PATIENCE;
    for &id in &ids {
        while client.tail_lines(id, 1).expect("tail").concat() != "ready" {
            assert!(Instant::now() < end, "the tab {id} does not start");
            std::thread::sleep(Duration::from_millis(10));
        }
        client
            .write_user(
                id,
                format!("{}\r", report("working", id as usize)).as_bytes(),
            )
            .expect("write");
    }
    ids
}

fn report(state: &str, n: usize) -> String {
    format!(
        "\x1b]7501;state={state}:app=claude-code:progress={}\x07",
        n % 100
    )
}

/// A screen full of text in many colors, as an agent prints it.
fn full_screen(columns: usize, rows: usize) -> String {
    let mut text = "\x1b[2J\x1b[H".to_owned();
    for row in 0..rows {
        let mut column = 0;
        for word in 0.. {
            let word = ["let", "window", "=", "a_longer_name", "->", "Result"][(row + word) % 6];
            if column + word.len() + 1 > columns * (40 + row * 7 % 60) / 100 {
                break;
            }
            text += &format!("\x1b[38;5;{}m{word}\x1b[0m ", 20 + (row * 5 + column) % 200);
            column += word.len() + 1;
        }
        if row + 1 < rows {
            text += "\r\n";
        }
    }
    text
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Nothing,
    Metrics,
    HiddenStatus,
    ShownScreen,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Nothing => "nothing changed",
            Self::Metrics => "system metrics",
            Self::HiddenStatus => "status of a hidden tab",
            Self::ShownScreen => "new screen of the tab in view",
        }
    }
}

fn line(name: &str, mut times: Vec<Duration>) -> String {
    times.sort();
    let ms = |at: usize| times[at].as_secs_f64() * 1000.;
    format!("{name} {:.2}/{:.2}", ms(0), ms(times.len() / 2))
}

fn tell(what: &str, costs: &[Cost]) {
    if costs.is_empty() {
        println!("{what}: none");
        return;
    }
    let of = |part: fn(&Cost) -> Duration| costs.iter().map(part).collect::<Vec<_>>();
    let frames: usize = costs.iter().map(|cost| cost.frames).sum();
    println!(
        "{what}: {} wakes, {:.2} layouts each, ms least/median: {}, {} (view {}), {}, {}",
        costs.len(),
        frames as f64 / costs.len() as f64,
        line("wake", of(|cost| cost.wake)),
        line("build", of(|cost| cost.build)),
        line("", of(|cost| cost.view)).trim(),
        line("layout", of(|cost| cost.layout)),
        line("all", of(|cost| cost.wake + cost.build + cost.layout)),
    );
}

#[test]
#[ignore = "a measurement, run in an optimized build"]
fn cost_of_one_wake() {
    empty_home();
    if cfg!(debug_assertions) {
        println!("not an optimized build: the numbers mean little");
    }
    let daemon = SlowDaemon::start("wake-cost");
    let client = DaemonClient::connect(&daemon.direct).expect("connect");
    let tabs = made_up_tabs(&client);
    let (shown, hidden) = (tabs[0], tabs[TABS * 5 + 3]);
    let file = std::env::temp_dir().join(format!("wake-cost-{}", std::process::id()));
    for size in SIZES {
        let mut window = Window::open(&daemon, size);
        window.settle(Duration::from_millis(1500));
        let screen = client.snapshot(shown).expect("a screen");
        std::fs::write(
            &file,
            full_screen(screen.size.columns.into(), screen.size.rows.into()),
        )
        .expect("a file");
        let send = |id: u64, text: &str| {
            client
                .write_user(id, format!("{text}\r").as_bytes())
                .expect("write");
        };
        send(shown, &format!("F{}", file.display()));
        window.settle(Duration::from_millis(500));
        assert!(window.shown_text(shown).contains("a_longer_name"));
        println!(
            "\n{} tabs, window {}x{}, screen {}x{}, {} nodes",
            tabs.len(),
            size.0,
            size.1,
            screen.size.columns,
            screen.size.rows,
            window.runtime.dom().len(),
        );
        let mut all: BTreeMap<Kind, Vec<Cost>> = BTreeMap::new();
        let mut n = 0;
        for round in 1..=ROUNDS {
            for kind in [
                Kind::Nothing,
                Kind::Metrics,
                Kind::HiddenStatus,
                Kind::ShownScreen,
            ] {
                let (mut costs, end) = (Vec::new(), Instant::now() + SPAN);
                let (load_before, screens) = (load(), time_of("tab-screens"));
                while Instant::now() < end {
                    n += 1;
                    match kind {
                        Kind::Nothing => {
                            costs.push(window.run());
                            std::thread::sleep(Duration::from_millis(50));
                            continue;
                        }
                        // Nobody else wakes a window whose tabs are quiet.
                        Kind::Metrics => {
                            costs.extend(window.next(SPAN));
                            continue;
                        }
                        Kind::HiddenStatus => {
                            send(hidden, &report(["working", "blocked"][n % 2], n));
                        }
                        Kind::ShownScreen => {
                            send(shown, &format!("\x1b7\x1b[3;1H* Working {n}s\x1b8"));
                        }
                    }
                    costs.extend(window.next(Duration::from_secs(2)));
                    // What is left of this change is not measured.
                    window.settle(Duration::from_millis(40));
                }
                let screens = time_of("tab-screens") - screens;
                tell(
                    &format!("round {round}, load {load_before:.0}, {}", kind.name()),
                    &costs,
                );
                if kind == Kind::ShownScreen {
                    println!(
                        "    the threads that fetch screens: {:.2} ms for each",
                        screens.as_secs_f64() * 1000. / costs.len() as f64
                    );
                }
                all.entry(kind).or_default().extend(costs);
            }
        }
        for (kind, costs) in &all {
            tell(&format!("ALL {}", kind.name()), costs);
        }
    }
    let _ = std::fs::remove_file(file);
}

/// What the made-up agents do. Each one that works draws its spinner, reports
/// another progress every 3 s and another state every 30 s, which is often:
/// an agent mostly goes on for minutes. `rustermd` tells the counts of the
/// running commands 2 times in a second, the most that it does.
fn agents(
    daemon: &SlowDaemon,
    client: &DaemonClient,
    working: &[u64],
    spins: Option<u64>,
    end: Instant,
) {
    const TICK: Duration = Duration::from_millis(100);
    for tick in 0_usize.. {
        let start = Instant::now();
        if start >= end {
            return;
        }
        for (at, &id) in working.iter().enumerate() {
            let n = tick + at * 7;
            let mut text = String::new();
            // Nobody hears of more output of a tab that is not in view.
            if spins == Some(id) || n.is_multiple_of(10) {
                text += &format!("\x1b7\x1b[3;1H* Working {tick}\x1b8");
            }
            if n.is_multiple_of(30) {
                let state = if n / 300 % 2 == 0 {
                    "working"
                } else {
                    "blocked"
                };
                text += &report(state, n / 30);
            }
            if !text.is_empty() {
                let text = format!("{text}\r");
                client.write_user(id, text.as_bytes()).expect("write");
            }
        }
        if !working.is_empty() && tick.is_multiple_of(5) {
            let snapshot = serde_json::json!({
                "sync_state": "ready",
                "gate_limit": 8,
                "gate_active": tick / 5 % 4,
                "sessions": [{ "id": "made-up", "active_cmds": tick / 5 % 4 }],
            });
            daemon.push(&serde_json::json!({ "event": "telemetry", "snapshot": snapshot }));
        }
        std::thread::sleep(TICK.saturating_sub(start.elapsed()));
    }
}

/// A window with the made-up tabs, and a full screen in the one in view.
fn filled(tag: &str, size: (f32, f32)) -> (SlowDaemon, DaemonClient, Vec<u64>, Seen, Window) {
    empty_home();
    let daemon = SlowDaemon::start(tag);
    let client = DaemonClient::connect(&daemon.direct).expect("connect");
    let tabs = made_up_tabs(&client);
    let shown = tabs[0];
    let seen = Seen::default();
    seen::tell_next_window(&seen);
    let mut window = Window::open(&daemon, size);
    window.settle(Duration::from_millis(1500));
    let screen = client.snapshot(shown).expect("a screen").size;
    let file = std::env::temp_dir().join(format!("{tag}-{}", std::process::id()));
    std::fs::write(
        &file,
        full_screen(screen.columns.into(), screen.rows.into()),
    )
    .expect("a file");
    let line = format!("F{}\r", file.display());
    client.write_user(shown, line.as_bytes()).expect("write");
    window.settle(Duration::from_millis(500));
    let _ = std::fs::remove_file(file);
    println!(
        "\n{} tabs, window {}x{}, screen {}x{}",
        tabs.len(),
        size.0,
        size.1,
        screen.columns,
        screen.rows
    );
    (daemon, client, tabs, seen, window)
}

/// How often the window is woken, and what its threads use, while 0, 10 and
/// 50 tabs work, and what is left when macOS says that nobody sees it. The wakes are held together as Surface does for a window that
/// nobody sees.
fn share(tag: &str, size: (f32, f32)) {
    const SPAN: Duration = Duration::from_secs(15);
    const APART: Duration = Duration::from_micros(16_667);
    let (daemon, client, tabs, seen, mut window) = filled(tag, size);
    let shown = tabs[0];
    let cases = [
        (0, false, true),
        (10, false, true),
        (50, false, true),
        (1, true, true),
        (1, true, false),
        (50, true, true),
        (50, true, false),
    ];
    for (count, in_view, is_seen) in cases {
        seen.set(is_seen);
        // The tab in view is the first one.
        let working: Vec<u64> = tabs
            .iter()
            .copied()
            .filter(|id| in_view || *id != shown)
            .take(count)
            .collect();
        let threads = ["tab-screens", "tab-states", "rustermd-sub", "rustermd-conn"];
        let before = threads.map(time_of);
        let (start, mut costs, mut last) = (Instant::now(), Vec::new(), None::<Instant>);
        let end = start + SPAN;
        let load_before = load();
        std::thread::scope(|scope| {
            let spins = in_view.then_some(shown);
            let (daemon, client, working) = (&daemon, &client, &working);
            scope.spawn(move || agents(daemon, client, working, spins, end));
            while Instant::now() < end {
                if let Some(last) = last {
                    std::thread::sleep((last + APART).saturating_duration_since(Instant::now()));
                }
                last = Some(Instant::now());
                costs.extend(window.next(end.saturating_duration_since(Instant::now())));
            }
        });
        let seconds = start.elapsed().as_secs_f64();
        let each = |part: fn(&Cost) -> Duration| {
            let sum: Duration = costs.iter().map(part).sum();
            sum.as_secs_f64() * 1000. / seconds
        };
        println!(
            "load {load_before:.0}, {count} tabs work, the one in view {}, {}: {:.1} wakes/s; \
             ms in a second: wake {:.1}, build {:.1}, layout {:.1}",
            if in_view { "too" } else { "is quiet" },
            if is_seen { "seen" } else { "not seen" },
            costs.len() as f64 / seconds,
            each(|cost| cost.wake),
            each(|cost| cost.build),
            each(|cost| cost.layout),
        );
        for (name, before) in threads.iter().zip(before) {
            let used = (time_of(name).saturating_sub(before)).as_secs_f64() * 1000. / seconds;
            print!("    {name} {used:.1}");
        }
        println!();
        window.settle(Duration::from_millis(500));
    }
}

#[test]
#[ignore = "a measurement, run in an optimized build and alone"]
fn share_in_a_small_window() {
    share("share-small", SIZES[0]);
}

#[test]
#[ignore = "a measurement, run in an optimized build and alone"]
fn share_in_a_large_window() {
    share("share-large", SIZES[1]);
}

/// How long the old screen stays when somebody looks at the window again.
#[test]
#[ignore = "a measurement, run in an optimized build and alone"]
fn time_until_a_window_that_is_seen_again_is_current() {
    for (tag, size) in [("again-small", SIZES[0]), ("again-large", SIZES[1])] {
        let (_daemon, client, tabs, seen, mut window) = filled(tag, size);
        let shown = tabs[0];
        let mut times: Vec<Duration> = (0..15)
            .map(|n| {
                seen.set(false);
                // The first text is read at once, so the second one has to
                // wait. They have a place of their own: the end of a row would
                // break them.
                for word in ["first", "second"] {
                    let text = format!("\x1b[H{word}-{n:02} \r");
                    client.write_user(shown, text.as_bytes()).expect("write");
                    window.next(Duration::from_millis(150));
                }
                let newest = format!("second-{n:02}");
                let start = Instant::now();
                seen.set(true);
                while !window.shown_text(shown).contains(&newest) {
                    if start.elapsed() > PATIENCE {
                        let text = client.snapshot(shown).expect("a screen").text();
                        panic!("no {newest}; rustermd has it: {}", text.contains(&newest));
                    }
                    window.next(Duration::from_millis(100));
                }
                start.elapsed()
            })
            .collect();
        times.sort_unstable();
        println!(
            "load {:.0}, seen again until the newest screen is laid out: \
             least {:.1?}, median {:.1?}, most {:.1?}",
            load(),
            times[0],
            times[7],
            times[14]
        );
    }
}
