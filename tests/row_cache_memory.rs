//! What the window keeps on its heap for the screens of tabs that were shown
//! (#321, #382). The renderer keeps the shaped rows of a terminal. It counts
//! bytes and rows, not time. The window is drawn on the GPU into a picture, so
//! no window opens. The programs are scripts with made-up text.
//!
//! It needs a GPU, so CI does not run it:
//! `cargo test --test row_cache_memory -- --ignored`.

#[path = "support/heap.rs"]
mod heap;
mod support;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use rusterm::Launch;
use support::{sh, Scratch};
use surface::CellGrid;
use surface_app::{Key, KeyPress, Modifiers, Runtime};
use surface_platform::Clipboard;
use surface_wgpu::Renderer;
use weave_desktop::WeaveApp;

#[global_allocator]
static HEAP: heap::Counting = heap::Counting;

const PATIENCE: Duration = Duration::from_secs(120);
const COLUMNS: u32 = 200;
const ROWS: u32 = 60;
/// Each has a full screen that no other tab has.
const TABS: usize = 24;
/// What the renderer may hold after all the tabs were shown. 64 MiB of it are
/// the limit of the cache of shaped rows. The rest of the 128 is room for its
/// fonts, glyphs and device, which differ from one GPU to another. Measured on
/// an Apple GPU: 71 MiB with Surface v0.22.0, 280 MiB with
/// the revision before, whose cache was limited to 4096 rows.
const MOST: usize = 128 << 20;

/// A screen of lines in which every second word is Chinese, so no row is one run.
fn screen(seed: usize) -> String {
    let mut x = seed as u32 * 7919 + 1;
    let mut next = move || {
        x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
        x
    };
    let mut text = String::new();
    for row in 0..ROWS - 1 {
        text.push_str(&format!("{seed}/{row} "));
        for word in 0..(COLUMNS - 12) / 7 {
            let color = 16 + (next() >> 16) % 216;
            let part: String = if word % 2 == 1 {
                (0..3)
                    .map(|_| char::from_u32(0x4e00 + (next() >> 12) % 3000).unwrap())
                    .collect()
            } else {
                format!("{:06x}", next() >> 8)
            };
            text.push_str(&format!("\x1b[38;5;{color}m{part}\x1b[0m "));
        }
        text.push_str("\r\n");
    }
    text
}

struct Window {
    runtime: Runtime<WeaveApp>,
    renderer: Renderer,
    target: wgpu::TextureView,
    size: (f32, f32),
    wakes: mpsc::Receiver<()>,
    pending: Arc<AtomicBool>,
    start: Instant,
}

fn target(renderer: &Renderer, size: (f32, f32)) -> wgpu::TextureView {
    renderer
        .device
        .create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: size.0 as u32,
                height: size.1 as u32,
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

impl Window {
    fn open(folder: &Path) -> Self {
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
        let size = (1900., 1180.);
        let target = target(&renderer, size);
        let (notify, wakes) = mpsc::channel();
        let pending = Arc::new(AtomicBool::new(false));
        let asked = Arc::clone(&pending);
        let next = AtomicUsize::new(0);
        let folder = folder.to_path_buf();
        let app = rusterm::live_app(
            move || {
                if !asked.swap(true, Ordering::AcqRel) {
                    let _ = notify.send(());
                }
            },
            // The tab prints its screen when the window has given it the size.
            move || {
                let n = next.fetch_add(1, Ordering::SeqCst);
                let script = format!(
                    "until [ \"$(stty size)\" = '{ROWS} {COLUMNS}' ]; do sleep 0.05; done; \
                     cat '{}'; printf 'end-{n}.'; exec cat",
                    folder.join(format!("s{n}")).display()
                );
                Ok(Launch {
                    options: sh(&script).env("HISTFILE", "/dev/null"),
                    fallback: false,
                })
            },
            Clipboard::memory(),
        );
        let mut window = Self {
            runtime: Runtime::new(app).expect("a view"),
            renderer,
            target,
            size,
            wakes,
            pending,
            start: Instant::now(),
        };
        window.resize(size);
        window
    }

    fn resize(&mut self, size: (f32, f32)) {
        self.size = size;
        self.target = target(&self.renderer, size);
        self.runtime.set_viewport(size.0, size.1).expect("a size");
        self.draw();
    }

    fn draw(&mut self) {
        for _ in 0..8 {
            self.runtime
                .set_time(self.start.elapsed().as_secs_f64() * 1000.);
            let (width, height) = self.size;
            let list = self
                .runtime
                .render_extended(width, height, &mut self.renderer.text)
                .expect("a frame");
            self.renderer
                .render_extended(&list, &self.target, width as u32, height as u32, 1.)
                .expect("drawn");
            self.renderer.device.poll(wgpu::Maintain::Wait);
            if !self.runtime.needs_frame() {
                return;
            }
        }
    }

    /// Takes one wake, if one comes soon.
    fn serve(&mut self) {
        if self.wakes.recv_timeout(Duration::from_millis(20)).is_ok() {
            self.pending.store(false, Ordering::Release);
            self.runtime.wake().expect("a view");
            self.draw();
        }
    }

    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !done(self) {
            assert!(Instant::now() < deadline, "timeout: {what}");
            self.serve();
        }
    }

    fn grid(&self, id: usize) -> Option<&CellGrid> {
        let dom = self.runtime.dom();
        let node = dom.by_id(&format!("terminal-grid-{id}"))?;
        dom.get(node).ok()?.cell_grid_value()
    }

    fn shows(&self, id: usize) -> bool {
        self.grid(id)
            .is_some_and(|grid| grid.text().contains(&format!("end-{id}.")))
    }

    /// Gives the window the size at which the grid has `COLUMNS` and `ROWS`.
    fn fit(&mut self) {
        for _ in 0..6 {
            self.until("a grid of the window", |w| {
                w.grid(0).is_some_and(|grid| grid.columns() != 80)
            });
            let grid = self.grid(0).expect("a grid");
            let off = (
                COLUMNS as f32 - grid.columns() as f32,
                ROWS as f32 - grid.rows() as f32,
            );
            if off == (0., 0.) {
                return;
            }
            let (width, height) = self.size;
            let size = (width + off.0 * 7.8, height + off.1 * 17.);
            self.resize((size.0.round(), size.1.round()));
            let end = Instant::now() + Duration::from_millis(500);
            while Instant::now() < end {
                self.serve();
            }
        }
        panic!("no grid of {COLUMNS}x{ROWS} at {:?}", self.size);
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
        self.draw();
    }
}

#[test]
#[ignore = "requires a native GPU; run explicitly, never skip a missing adapter"]
fn tabs_that_were_shown_once_keep_their_rows_within_a_limit() {
    let scratch = Scratch::new("row-cache");
    let folder: PathBuf = scratch.0.clone();
    for n in 0..TABS {
        std::fs::write(folder.join(format!("s{n}")), screen(n + 1)).unwrap();
    }
    let mut window = Window::open(&folder);
    window.fit();
    window.until("the screen of the first tab", |w| w.shows(0));
    for id in 1..TABS {
        window.new_tab();
        window.until("the screen of a new tab", |w| w.shows(id));
    }
    // The tab that was shown ten tabs ago shapes no row again.
    let back = TABS - 11;
    let shaped = window.renderer.cell_grid_rows_shaped();
    window
        .runtime
        .activate(&format!("session-{back}"))
        .expect("a tab");
    window.draw();
    assert!(window.shows(back), "tab {back} is not shown");
    assert_eq!(
        window.renderer.cell_grid_rows_shaped() - shaped,
        0,
        "tab {back} was shaped again"
    );
    // What the renderer holds is what goes when it goes. The terminals of the
    // tabs, which are in this test program, stay and do not count.
    let with = heap::held();
    let Window {
        renderer,
        target,
        runtime,
        ..
    } = window;
    drop(target);
    drop(renderer);
    let kept = with.saturating_sub(heap::held());
    drop(runtime);
    assert!(
        kept < MOST,
        "after {TABS} tabs were shown the renderer holds {} MiB",
        kept >> 20
    );
}
