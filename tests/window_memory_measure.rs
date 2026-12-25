//! What the window holds on its heap, by the number of tabs and what they did.
//! `rustermd` runs in a process of its own, so only the window is counted.
//! Run it alone: `cargo test --test window_memory_measure measure -- --ignored --nocapture`.

#[path = "support/heap_owners.rs"]
mod heap;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use heap::Held;
use rusterm::daemon::DaemonServer;
use rusterm::daemon_client::DaemonClient;
use rusterm::terminal::SpawnOptions;
use rusterm::Launch;
use surface_app::{Key, KeyPress, Modifiers, Runtime};
use surface_platform::Clipboard;
use surface_wgpu::Renderer;
use weave_desktop::WeaveApp;

#[global_allocator]
static HEAP: heap::Counting = heap::Counting;

const PATIENCE: Duration = Duration::from_secs(60);
/// The size of the real window, and its scale.
const SIZE: (f32, f32) = (1728., 1080.);
const SCALE: f32 = 2.;
const SOCKET: &str = "WINDOW_MEMORY_SOCKET";

/// `rustermd` of the measurement. Ends when its input does.
#[test]
#[ignore = "the other process of `measure`"]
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
        let socket = PathBuf::from(format!("/tmp/rt-mem-{}.sock", std::process::id()));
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

/// The window as the host of Surface draws it, on the GPU into a picture.
struct Window {
    runtime: Runtime<WeaveApp>,
    renderer: Renderer,
    target: wgpu::TextureView,
    wakes: mpsc::Receiver<()>,
    pending: Arc<AtomicBool>,
    start: Instant,
    frames: usize,
}

impl Window {
    fn open(app: impl FnOnce(Box<dyn Fn() + Send + Sync>) -> WeaveApp) -> Self {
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
        let target = renderer
            .device
            .create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: (SIZE.0 * SCALE) as u32,
                    height: (SIZE.1 * SCALE) as u32,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
            .create_view(&Default::default());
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
            renderer,
            target,
            wakes,
            pending,
            start: Instant::now(),
            frames: 0,
        };
        window.runtime.set_viewport(SIZE.0, SIZE.1).expect("a size");
        window.draw();
        window
    }

    fn draw(&mut self) {
        for _ in 0..8 {
            let now = self.start.elapsed().as_secs_f64() * 1000.;
            self.runtime.set_time(now);
            let list = self
                .runtime
                .render_extended(SIZE.0, SIZE.1, &mut self.renderer.text)
                .expect("a frame");
            let (width, height) = ((SIZE.0 * SCALE) as u32, (SIZE.1 * SCALE) as u32);
            self.renderer
                .render_extended(&list, &self.target, width, height, SCALE)
                .expect("drawn");
            self.renderer.device.poll(wgpu::Maintain::Wait);
            self.frames += 1;
            if !self.runtime.needs_frame() {
                return;
            }
        }
    }

    /// Runs the wakes that come within `time`. True when there was one.
    fn serve(&mut self, time: Duration) -> bool {
        if self.wakes.recv_timeout(time).is_err() {
            return false;
        }
        self.pending.store(false, Ordering::Release);
        self.runtime.wake().expect("a view");
        self.draw();
        true
    }

    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !done(self) {
            assert!(Instant::now() < deadline, "timeout: {what}");
            self.serve(Duration::from_millis(20));
        }
    }

    /// Serves the window for a while.
    fn rest(&mut self, time: Duration) {
        let end = Instant::now() + time;
        while Instant::now() < end {
            self.serve(Duration::from_millis(20));
        }
    }

    fn chord(&mut self, letter: &str) {
        let modifiers = Modifiers {
            meta: true,
            ..Modifiers::default()
        };
        let press = KeyPress::new(Key::Character(letter.into()), modifiers);
        if !self.runtime.key(&press).expect("a key") {
            assert!(self.runtime.shortcut(&press).expect("a shortcut"));
        }
        self.draw();
    }

    fn show(&mut self, tab: usize) {
        self.runtime
            .activate(&format!("session-{tab}"))
            .expect("a tab");
        self.draw();
    }

    fn grid(&self, id: u64) -> String {
        let dom = self.runtime.dom();
        dom.by_id(&format!("terminal-grid-{id}"))
            .and_then(|id| dom.get(id).ok()?.cell_grid_value())
            .map(|grid| grid.text())
            .unwrap_or_default()
    }
}

/// Rows of a program with many colors, and no two alike. `WIDE` of the 24 words
/// in a row are Chinese.
fn rows(seed: usize, count: usize) -> String {
    let wide = std::env::var("WIDE").map_or(0, |value| value.parse().expect("a number"));
    let mut text = String::new();
    let mut x = seed as u32 * 7919 + 1;
    for row in 0..count {
        for word in 0..24 {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let color = 16 + (x >> 16) % 216;
            let bold = if word % 5 == 0 { "1;" } else { "" };
            let mut part = format!("{:06x}", x >> 8);
            if word < wide {
                let letter = |by: u32| char::from_u32(0x4e00 + (x >> by) % 3000).unwrap();
                part = [letter(8), letter(12), letter(16)].iter().collect();
            }
            text.push_str(&format!("\x1b[{bold}38;5;{color}m{part}\x1b[0m "));
        }
        text.push_str(&format!("{seed}/{row}\r\n"));
    }
    text
}

struct Table(Held);

impl Table {
    fn row(&mut self, what: &str) {
        let (rust, all) = (heap::held(), heap::malloc());
        let mb = |bytes: usize| bytes as f64 / 1e6;
        println!(
            "| {what} | {:.1} | {} | {:+.1} | {:.1} | {:.1} | {} |",
            mb(rust.bytes),
            rust.blocks,
            mb(rust.bytes) - mb(self.0.bytes),
            mb(heap::most()),
            mb(all.bytes),
            all.blocks,
        );
        self.0 = rust;
    }
}

#[test]
#[ignore = "a measurement, no test"]
fn measure() {
    let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("window-memory");
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("a folder");
    // No program of this test reads the home folder of the user.
    std::env::set_var("HOME", &folder);
    let number = |name: &str, usual: usize| {
        std::env::var(name).map_or(usual, |value| value.parse().expect("a number"))
    };
    let (tabs, lines, turns) = (number("TABS", 50), number("LINES", 0), number("TURNS", 0));
    if std::env::var_os("OWNERS").is_some() {
        heap::trace();
    }
    let mut table = Table(heap::held());
    println!("| after | Rust MB | blocks | change | most MB | malloc MB | blocks |");
    println!("|---|---|---|---|---|---|---|");
    table.row("nothing yet");

    let daemon = Daemon::start(&folder);
    let direct = DaemonClient::connect(&daemon.1).expect("connect");
    let script = "stty -echo; echo ready; while read x; do cat \"$x\"; echo \"end-$x\"; done";
    let launch = move || {
        let mut options = SpawnOptions::new("/bin/sh", "/")
            .args(["-c", script])
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", "/var/empty")
            .env("HISTFILE", "/dev/null");
        options.inherit_env = false;
        Ok(Launch {
            options,
            fallback: false,
        })
    };
    let socket = daemon.1.clone();
    let control = socket.with_extension("ctl");
    let mut window = Window::open(move |wake| {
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
    window.until("the first tab", |w| w.grid(0).contains("ready"));
    window.rest(Duration::from_secs(2));
    table.row("1 tab");

    // Prints a file in a tab, past the window.
    let print = |id: u64, name: &str, text: &str| {
        let file = folder.join(name);
        std::fs::write(&file, text).unwrap();
        let line = format!("{}\r", file.display());
        direct.write_user(id, line.as_bytes()).expect("write");
        let (deadline, end) = (Instant::now() + PATIENCE, name.to_owned());
        loop {
            let tail = direct.tail_lines(id, 5).expect("tail").join("");
            if tail.contains("end-") && tail.contains(&end) {
                return;
            }
            assert!(Instant::now() < deadline, "{name} is not printed");
            std::thread::sleep(Duration::from_millis(5));
        }
    };

    for count in 2..=tabs {
        window.chord("t");
        let id = count as u64 - 1;
        window.until("a new tab", |w| w.grid(id).contains("ready"));
        if count == 10 || count == tabs {
            window.rest(Duration::from_secs(1));
            table.row(&format!("{count} tabs, almost empty screens"));
        }
    }
    for id in 0..tabs {
        print(id as u64, &format!("full-{id}"), &rows(id, 70));
    }
    window.rest(Duration::from_secs(3));
    table.row("each tab printed a full screen, all but one hidden");
    for tab in 0..tabs {
        window.show(tab);
        window.rest(Duration::from_millis(60));
    }
    window.rest(Duration::from_secs(2));
    table.row("each tab shown once");
    if lines > 0 {
        for id in 0..tabs {
            print(id as u64, &format!("long-{id}"), &rows(1000 + id, lines));
        }
        window.rest(Duration::from_secs(3));
        table.row(&format!("each tab printed {lines} lines"));
    }
    for round in 0..turns {
        let id = (round % tabs) as u64;
        window.show(id as usize);
        for part in 0..10 {
            let seed = 100_000 + round * 10 + part;
            print(id, &format!("turn-{round}-{part}"), &rows(seed, 60));
            window.rest(Duration::from_millis(40));
        }
        if (round + 1) % 5 == 0 || round + 1 == turns {
            let shown = (round + 1) * 10;
            let shaped = window.renderer.cell_grid_rows_shaped();
            table.row(&format!(
                "{shown} more full screens drawn, {shaped} rows shaped"
            ));
        }
    }
    println!("frames: {}", window.frames);
    if let Some(file) = std::env::var_os("OWNERS") {
        heap::write_owners(Path::new(&file));
    }
    for _ in 1..tabs {
        window.chord("w");
        window.rest(Duration::from_millis(50));
    }
    window.rest(Duration::from_secs(2));
    table.row("all but one tab closed");
    if std::env::var_os("UNDO").is_some() {
        window.rest(rusterm::DEFAULT_UNDO_GRACE + Duration::from_secs(2));
        table.row("and the time to undo is over");
    }
    drop(window);
    table.row("window gone");
}

/// The memory after each of `TABS` tabs with Claude was looked at with the
/// Inspector open. Each has a conversation file of `MEGABYTES`.
#[test]
#[ignore = "a measurement, no test"]
fn conversations() {
    let number = |name: &str, usual: usize| {
        std::env::var(name).map_or(usual, |value| value.parse().expect("a number"))
    };
    let (tabs, megabytes) = (number("TABS", 10), number("MEGABYTES", 20));
    let home = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("window-memory-claude");
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).expect("a folder");
    let home = std::fs::canonicalize(home).unwrap();
    std::env::set_var("HOME", &home);
    std::env::remove_var("CLAUDE_CONFIG_DIR");
    rusterm::use_context_folders(&home);
    if std::env::var_os("OWNERS").is_some() {
        heap::trace();
    }
    let kept: Vec<_> = (0..tabs)
        .map(|n| {
            let folder = home.join(format!("talk-{n}"));
            std::fs::create_dir_all(&folder).unwrap();
            serde_json::json!({
                "folder": folder,
                "tab_id": format!("00000000-0000-4000-8000-0000000000{n:02x}"),
                "claude_session_id": format!("talk-{n}"),
            })
        })
        .collect();
    let file = home.join("workspaces.json");
    let saved = serde_json::json!({
        "version": 1, "selected": 0, "inspector_open": true,
        "workspaces": [{ "name": "home", "folder": null, "selected": 0, "tabs": kept }],
    });
    std::fs::write(&file, saved.to_string()).unwrap();
    let sessions = home.join(".claude/sessions");
    let script = format!(
        r#"stty -echo; mkdir -p {s}; printf '{{"sessionId":"'"$(basename "$PWD")"'"}}' > {s}/$$.tmp
mv {s}/$$.tmp {s}/$$.json; printf '\033]7501;state=working:app=claude-code\033\\'
while read x; do [ "$x" = end ] && break; done"#,
        s = sessions.display()
    );
    let mut table = Table(heap::held());
    println!("| after | Rust MB | blocks | change | most MB | malloc MB | blocks |");
    println!("|---|---|---|---|---|---|---|");
    let daemon = Daemon::start(&home);
    let launch = move || {
        let mut options = SpawnOptions::new("/bin/sh", "/")
            .args(["-c", &script])
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", "/var/empty")
            .env("HISTFILE", "/dev/null");
        options.inherit_env = false;
        Ok(Launch {
            options,
            fallback: false,
        })
    };
    let socket = daemon.1.clone();
    let control = socket.with_extension("ctl");
    let mut window = Window::open(move |wake| {
        rusterm::live_app_with_daemon_and_control(
            wake,
            launch,
            Clipboard::memory(),
            Some(file),
            Arc::new(rusterm::notify::NoopNotifier),
            socket,
            Some(control),
        )
    });
    window.rest(Duration::from_secs(2));
    table.row("the window with its first tab");
    let talks = home.join(".claude/projects/-work");
    std::fs::create_dir_all(&talks).unwrap();
    for n in 0..tabs {
        window.show(n);
        window.until("Claude in the tab", |w| {
            w.runtime.dom().by_id("inspector-status").is_some()
        });
        std::fs::write(talks.join(format!("talk-{n}.jsonl")), talk(megabytes)).unwrap();
        window.until("the tokens", |w| {
            w.runtime.dom().by_id("inspector-tokens").is_some()
        });
        window.rest(Duration::from_secs(1));
        table.row(&format!(
            "{} conversations of {megabytes} MB looked at",
            n + 1
        ));
    }
    if let Some(file) = std::env::var_os("OWNERS") {
        heap::write_owners(Path::new(&file));
    }
}

/// A conversation as Claude Code writes it: answers of 2 KB, and between them
/// what the tools said.
fn talk(megabytes: usize) -> String {
    let (mut text, said) = (String::new(), "word ".repeat(400));
    let mut n = 0;
    while text.len() < megabytes << 20 {
        let answer = serde_json::json!({
            "type": "assistant", "isSidechain": false, "effort": "low",
            "message": { "id": format!("msg_{n:024}"), "model": "claude-sonnet-5-5",
                "content": [{ "type": "text", "text": said }],
                "usage": { "input_tokens": 10, "cache_creation_input_tokens": 10,
                    "cache_read_input_tokens": 1000, "output_tokens": 10 } },
        });
        let result = serde_json::json!({ "type": "user", "content": said.repeat(4) });
        text.push_str(&format!("{answer}\n{result}\n"));
        n += 1;
    }
    text
}
