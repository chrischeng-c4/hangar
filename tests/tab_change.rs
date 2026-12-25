//! How long the change to a hidden tab takes, from choosing it to its drawn
//! frame, and how long a new layout of a screen takes (#321). A measurement:
//! nothing here is a test, and it opens no window.
//!
//! `KIND` is `ascii`, `half` (each second word Chinese) or `claude` (lines as
//! Claude Code writes them). `BIG=1` takes a window of 2560x2880 points in
//! place of a grid of 200x60 cells. `OTHERS=1,10,40` says how many other tabs
//! are shown before a tab comes back.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use rusterm::daemon::DaemonServer;
use rusterm::daemon_client::DaemonClient;
use rusterm::terminal::SpawnOptions;
use rusterm::Launch;
use surface::{
    Cell, CellFlags, CellGrid, CellGridPaint, Color, ExtendedDisplayList, ExtendedPaintOp,
    FontFamily, Rect,
};
use surface_app::{Key, KeyPress, Modifiers, Runtime};
use surface_platform::Clipboard;
use surface_wgpu::Renderer;
use weave_desktop::WeaveApp;

const PATIENCE: Duration = Duration::from_secs(120);
const SCALE: f32 = 2.;
const SOCKET: &str = "TAB_CHANGE_SOCKET";

fn number(name: &str, usual: usize) -> usize {
    std::env::var(name).map_or(usual, |value| value.parse().expect("a number"))
}

/// The processor time of this thread, in ms. Other programs do not add to it.
fn busy() -> f64 {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `time` is valid for the call.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
    time.tv_sec as f64 * 1000. + time.tv_nsec as f64 / 1e6
}

fn load() -> f64 {
    let mut load = [0.; 3];
    // SAFETY: the array has the three places.
    unsafe { libc::getloadavg(load.as_mut_ptr(), 3) };
    load[0]
}

fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.
}

/// The least, the median and the value that 9 of 10 stay under.
fn spread(mut times: Vec<f64>) -> String {
    times.sort_by(f64::total_cmp);
    let at = |part: f64| times[((times.len() - 1) as f64 * part).round() as usize];
    format!("{:.1} / {:.1} / {:.1}", at(0.), at(0.5), at(0.9))
}

/// `rustermd` of the measurement. Ends when its input does.
#[test]
#[ignore = "the other process of `tab_change`"]
fn daemon() {
    let Some(socket) = std::env::var_os(SOCKET) else {
        return;
    };
    let server = DaemonServer::start(PathBuf::from(socket)).expect("daemon");
    let _ = std::io::stdin().read(&mut [0]);
    server.shutdown();
}

struct Daemon(Child, PathBuf);

impl Daemon {
    fn start(folder: &Path) -> Self {
        let socket = PathBuf::from(format!("/tmp/rt-tab-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&socket);
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "daemon", "--ignored", "--nocapture"])
            .env(SOCKET, &socket)
            .env("HOME", folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .expect("the daemon process");
        let deadline = Instant::now() + PATIENCE;
        while DaemonClient::connect(&socket).is_err() {
            assert!(Instant::now() < deadline, "no daemon");
            std::thread::sleep(Duration::from_millis(20));
        }
        Self(child, socket)
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
        let _ = std::fs::remove_file(&self.1);
    }
}

/// The renderer of the app, which draws into a picture.
struct Picture {
    renderer: Renderer,
    target: wgpu::TextureView,
    size: (f32, f32),
}

impl Picture {
    fn new(size: (f32, f32)) -> Self {
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(Renderer::request(&instance, None)).expect("a GPU");
        let format = wgpu::TextureFormat::Bgra8UnormSrgb;
        let mut renderer = pollster::block_on(Renderer::new(&adapter, format)).expect("a renderer");
        for font in rusterm::fonts() {
            renderer.text.add_shared_font(Arc::new(font));
        }
        for path in rusterm::system_fallback_font_paths() {
            let _ = renderer.text.add_font_file(path);
        }
        let target = Self::target(&renderer, size);
        Self {
            renderer,
            target,
            size,
        }
    }

    fn target(renderer: &Renderer, size: (f32, f32)) -> wgpu::TextureView {
        renderer
            .device
            .create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: (size.0 * SCALE) as u32,
                    height: (size.1 * SCALE) as u32,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Bgra8UnormSrgb,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
            .create_view(&Default::default())
    }

    fn resize(&mut self, size: (f32, f32)) {
        self.target = Self::target(&self.renderer, size);
        self.size = size;
    }

    fn draw(&mut self, list: &ExtendedDisplayList) {
        let (width, height) = ((self.size.0 * SCALE) as u32, (self.size.1 * SCALE) as u32);
        self.renderer
            .render_extended(list, &self.target, width, height, SCALE)
            .expect("drawn");
    }

    fn wait(&self) {
        self.renderer.device.poll(wgpu::Maintain::Wait);
    }
}

/// The parts of one change of the tab, in ms.
#[derive(Default)]
struct Change {
    /// From choosing the tab until the GPU has drawn its frame.
    all: f64,
    /// The processor time of the thread in it.
    busy: f64,
    /// The call of the renderer for the last frame: it shapes the rows.
    draw: f64,
    /// Rows shaped for it.
    shaped: u64,
    /// Frames until the right screen was there.
    frames: usize,
}

struct Window {
    runtime: Runtime<WeaveApp>,
    picture: Picture,
    wakes: mpsc::Receiver<()>,
    pending: Arc<AtomicBool>,
    start: Instant,
}

impl Window {
    fn open(size: (f32, f32), app: impl FnOnce(Box<dyn Fn() + Send + Sync>) -> WeaveApp) -> Self {
        let picture = Picture::new(size);
        let (notify, wakes) = mpsc::channel();
        let pending = Arc::new(AtomicBool::new(false));
        let asked = Arc::clone(&pending);
        let app = app(Box::new(move || {
            if !asked.swap(true, Ordering::AcqRel) {
                let _ = notify.send(());
            }
        }));
        let mut window = Self {
            runtime: Runtime::new(app).expect("a view"),
            picture,
            wakes,
            pending,
            start: Instant::now(),
        };
        window.runtime.set_viewport(size.0, size.1).expect("a size");
        window.settle();
        window
    }

    fn resize(&mut self, size: (f32, f32)) {
        self.picture.resize(size);
        self.runtime.set_viewport(size.0, size.1).expect("a size");
        self.settle();
    }

    /// One frame, without the wait for the GPU. Returns the time of the
    /// renderer alone.
    fn frame(&mut self) -> f64 {
        self.runtime.set_time(ms(self.start));
        let (width, height) = self.picture.size;
        let list = self
            .runtime
            .render_extended(width, height, &mut self.picture.renderer.text)
            .expect("a frame");
        let start = Instant::now();
        self.picture.draw(&list);
        ms(start)
    }

    fn settle(&mut self) {
        for _ in 0..8 {
            self.frame();
            self.picture.wait();
            if !self.runtime.needs_frame() {
                return;
            }
        }
    }

    fn serve(&mut self, time: Duration) -> bool {
        if self.wakes.recv_timeout(time).is_err() {
            return false;
        }
        self.pending.store(false, Ordering::Release);
        self.runtime.wake().expect("a view");
        true
    }

    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !done(self) {
            assert!(Instant::now() < deadline, "timeout: {what}");
            if self.serve(Duration::from_millis(20)) {
                self.settle();
            }
        }
    }

    fn rest(&mut self, time: Duration) {
        let end = Instant::now() + time;
        while Instant::now() < end {
            if self.serve(Duration::from_millis(5)) {
                self.settle();
            }
        }
    }

    fn new_tab(&mut self) {
        let modifiers = Modifiers {
            meta: true,
            ..Modifiers::default()
        };
        let press = KeyPress::new(Key::Character("t".into()), modifiers);
        if !self.runtime.key(&press).expect("a key") {
            assert!(self.runtime.shortcut(&press).expect("a shortcut"));
        }
        self.settle();
    }

    fn grid(&self, id: usize) -> Option<&CellGrid> {
        let dom = self.runtime.dom();
        let node = dom.by_id(&format!("terminal-grid-{id}"))?;
        dom.get(node).ok()?.cell_grid_value()
    }

    fn shows(&self, id: usize, text: &str) -> bool {
        self.grid(id).is_some_and(|grid| grid.text().contains(text))
    }

    fn change(&mut self, tab: usize, text: &str) -> Change {
        let mut change = Change::default();
        let deadline = Instant::now() + PATIENCE;
        loop {
            let (start, spent) = (Instant::now(), busy());
            let shaped = self.picture.renderer.cell_grid_rows_shaped();
            if change.frames == 0 {
                self.runtime
                    .activate(&format!("session-{tab}"))
                    .expect("a tab");
            } else {
                self.serve(Duration::from_millis(5));
            }
            change.draw = self.frame();
            change.busy += busy() - spent;
            self.picture.wait();
            change.all += ms(start);
            change.shaped += self.picture.renderer.cell_grid_rows_shaped() - shaped;
            change.frames += 1;
            // Not in the time: only the measurement reads the text.
            if self.shows(tab, text) {
                return change;
            }
            assert!(Instant::now() < deadline, "tab {tab} is not drawn");
        }
    }
}

struct Random(u32);

impl Random {
    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(1_103_515_245).wrapping_add(12345);
        self.0
    }

    fn chinese(&mut self) -> char {
        char::from_u32(0x4e00 + (self.next() >> 12) % 3000).unwrap()
    }
}

/// `count` lines for a grid of `columns`, no two alike.
fn lines(kind: &str, seed: usize, columns: usize, count: usize) -> String {
    let mut random = Random(seed as u32 * 7919 + 1);
    let mut text = String::new();
    for row in 0..count {
        let tag = format!("{seed}/{row} ");
        if kind == "claude" {
            // Text of up to 100 columns, some tools, some empty lines.
            let part = match random.next() >> 16 & 7 {
                0 | 1 => String::new(),
                2 => format!("\x1b[32m⏺\x1b[0m \x1b[1mBash\x1b[0m(cargo test --test t{tag})"),
                3 => format!("\x1b[2m  ⎿  {tag}tests passed, 0 failed, finished in 3.21s\x1b[0m"),
                4 | 5 => {
                    let length = 15 + (random.next() >> 16) as usize % 30;
                    let words: String = (0..length).map(|_| random.chinese()).collect();
                    format!("  {tag}{words}，\x1b[34msrc/view.rs\x1b[0m。")
                }
                _ => format!(
                    "  {tag}the rows that no grid has drawn for the longest time go first, {:08x}",
                    random.next()
                ),
            };
            text.push_str(&part);
        } else {
            text.push_str(&tag);
            for word in 0..(columns - 12) / 7 {
                let color = 16 + (random.next() >> 16) % 216;
                let bold = if word % 5 == 0 { "1;" } else { "" };
                let part: String = if kind == "half" && word % 2 == 1 {
                    (0..3).map(|_| random.chinese()).collect()
                } else {
                    format!("{:06x}", random.next() >> 8)
                };
                text.push_str(&format!("\x1b[{bold}38;5;{color}m{part}\x1b[0m "));
            }
        }
        text.push_str("\r\n");
    }
    text
}

#[test]
#[ignore = "a measurement, no test"]
fn tab_change() {
    let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("tab-change-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a folder");
    // No program of this measurement reads the home folder of the user.
    std::env::set_var("HOME", &folder);
    let kind = std::env::var("KIND").unwrap_or_else(|_| "ascii".into());
    let (big, samples) = (number("BIG", 0) == 1, number("SAMPLES", 40));
    let others: Vec<usize> = std::env::var("OTHERS")
        .unwrap_or_else(|_| "1,10,40".into())
        .split(',')
        .map(|value| value.parse().expect("a number"))
        .collect();
    let tabs = others.iter().max().unwrap() + 1;

    let daemon = Daemon::start(&folder);
    let direct = DaemonClient::connect(&daemon.1).expect("connect");
    let script = "stty -echo; echo ready; while read x; do cat \"$x\"; echo \"end-$x\"; done";
    let home = folder.clone();
    let launch = move || {
        let mut options = SpawnOptions::new("/bin/sh", "/")
            .args(["-c", script])
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", home.display().to_string())
            .env("HISTFILE", "/dev/null");
        options.inherit_env = false;
        Ok(Launch {
            options,
            fallback: false,
        })
    };
    let socket = daemon.1.clone();
    let control = socket.with_extension("ctl");
    let size = if big { (2560., 2880.) } else { (1900., 1180.) };
    let mut window = Window::open(size, move |wake| {
        rusterm::live_app_with_daemon_and_control(
            wake,
            launch,
            Clipboard::memory(),
            None,
            Arc::new(rusterm::notify::NoopNotifier),
            socket,
            Some(control),
        )
    });
    window.until("the first tab", |w| w.shows(0, "ready"));
    // A program starts with 80x24 cells and gets the size of the window later.
    window.until("the size of the window", |w| {
        w.grid(0).is_some_and(|grid| grid.columns() != 80)
    });
    window.rest(Duration::from_millis(500));
    if !big {
        // The size at which the grid has 200x60 cells.
        for _ in 0..4 {
            let grid = window.grid(0).expect("a grid");
            let off = (200. - grid.columns() as f32, 60. - grid.rows() as f32);
            if off == (0., 0.) {
                break;
            }
            let (width, height) = window.picture.size;
            window.resize((
                (width + off.0 * 7.8).round(),
                (height + off.1 * 17.).round(),
            ));
            window.rest(Duration::from_millis(500));
        }
    }
    let (columns, rows) = window
        .grid(0)
        .map(|g| (g.columns() as usize, g.rows() as usize))
        .unwrap();
    if !big {
        assert_eq!((columns, rows), (200, 60), "{:?}", window.picture.size);
    }
    for id in 1..tabs {
        window.new_tab();
        window.until("a new tab", |w| w.shows(id, "ready"));
    }
    let end = |id: usize| format!("end-{}", folder.join(format!("s{id}")).display());
    for id in 0..tabs {
        let file = folder.join(format!("s{id}"));
        std::fs::write(&file, lines(&kind, id + 1, columns, rows)).unwrap();
        direct
            .write_user(id as u64, format!("{}\r", file.display()).as_bytes())
            .expect("write");
    }
    for id in 0..tabs {
        window.change(id, &end(id));
        window.rest(Duration::from_millis(30));
        let grid = window.grid(id).unwrap();
        let size = (grid.columns() as usize, grid.rows() as usize);
        assert_eq!(size, (columns, rows), "tab {id}");
        // The screen is full but for the last line and the cursor.
        let filled = grid.text().lines().filter(|l| !l.trim().is_empty()).count();
        assert!(kind == "claude" || filled >= rows - 2, "{filled} of {rows}");
    }
    println!(
        "{kind}, {columns}x{rows}, window {:?}, {tabs} tabs",
        window.picture.size
    );
    println!(
        "| others shown | rows shaped | all: least / median / 9 of 10 | processor time \
         | renderer | frames | load |"
    );
    println!("|---|---|---|---|---|---|---|");
    for others in others {
        let turn = others + 1;
        for tab in 0..turn {
            window.change(tab, &end(tab));
            window.rest(Duration::from_millis(10));
        }
        let mut changes = Vec::new();
        for n in 0..samples.max(turn) {
            let tab = n % turn;
            changes.push(window.change(tab, &end(tab)));
            window.settle();
            window.rest(Duration::from_millis(10));
        }
        let of = |part: fn(&Change) -> f64| spread(changes.iter().map(part).collect());
        println!(
            "| {others} | {} | {} | {} | {} | {} | {:.0} |",
            of(|c| c.shaped as f64),
            of(|c| c.all),
            of(|c| c.busy),
            of(|c| c.draw),
            of(|c| c.frames as f64),
            load()
        );
    }
    drop(window);
    drop(daemon);
    let _ = std::fs::remove_dir_all(&folder);
}

/// A screen as the grid of the app has it, made without the app.
fn screen(kind: &str, seed: usize, columns: usize, rows: usize) -> CellGrid {
    let mut random = Random(seed as u32 * 7919 + 1);
    let mut cells = Vec::new();
    for _ in 0..rows {
        let mut row = Vec::new();
        for word in 0..columns / 7 {
            let x = random.next();
            let color = Color::rgb(
                (x >> 24) as u8 | 64,
                (x >> 16) as u8 | 64,
                (x >> 8) as u8 | 64,
            );
            if kind == "half" && word % 2 == 1 {
                for _ in 0..3 {
                    let c = random.chinese();
                    row.push(Cell::new(c, color, Color::TRANSPARENT).flags(CellFlags::WIDE));
                    row.push(Cell::new(' ', color, Color::TRANSPARENT));
                }
            } else {
                let word = format!("{:06x}", x >> 8);
                row.extend(
                    word.chars()
                        .map(|c| Cell::new(c, color, Color::TRANSPARENT)),
                );
            }
            row.push(Cell::EMPTY);
        }
        row.resize(columns, Cell::EMPTY);
        cells.extend(row);
    }
    CellGrid::new(columns as u32, rows as u32, cells)
        .unwrap()
        .font_family(FontFamily::Named("JetBrains Mono".into()))
        .font_size(13.)
        .ligatures(false)
}

/// The time of a frame whose 60 rows are all new, and of the same frame again.
#[test]
#[ignore = "a measurement, no test"]
fn layout() {
    let samples = number("SAMPLES", 40);
    println!("| 200x60 | its rows | all: least / median / 9 of 10 | processor time | load |");
    println!("|---|---|---|---|---|");
    let size = (1728., 1080.);
    let mut picture = Picture::new(size);
    let rect = Rect {
        x: 0.,
        y: 0.,
        width: size.0,
        height: size.1,
    };
    for kind in ["ascii", "half"] {
        let mut times = [(Vec::new(), Vec::new()), (Vec::new(), Vec::new())];
        for n in 0..samples + 10 {
            let grid = screen(kind, 1000 + n, 200, 60);
            let paint = CellGridPaint::new(grid, rect, rect).unwrap();
            let list = ExtendedDisplayList::new(rect, vec![ExtendedPaintOp::CellGrid(paint)]);
            let before = picture.renderer.cell_grid_rows_shaped();
            for (all, thread) in &mut times {
                let (start, spent) = (Instant::now(), busy());
                picture.draw(&list);
                let (time, used) = (ms(start), busy() - spent);
                picture.wait();
                // The first ones also draw letters for the first time.
                if n >= 10 {
                    all.push(time);
                    thread.push(used);
                }
            }
            assert_eq!(picture.renderer.cell_grid_rows_shaped() - before, 60);
        }
        for (what, (all, thread)) in ["new", "kept"].into_iter().zip(times) {
            println!(
                "| {kind} | {what} | {} | {} | {:.0} |",
                spread(all),
                spread(thread),
                load()
            );
        }
    }
}
