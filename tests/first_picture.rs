//! The numbers of #352. Run by name, with `--ignored --nocapture`.
mod support;
#[path = "support/rusterm_bin.rs"]
mod rusterm_bin;

use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rusterm::daemon::SpawnSessionRequest;
use rusterm::daemon_client::{requests_of_this_thread, DaemonClient};
use rusterm::terminal::SpawnOptions;
use rusterm::{marks, Launch};
use surface_app::{Event, Key, KeyPress, Modifiers, Runtime};
use surface_platform::Clipboard;
use surface_wgpu::Renderer;
use weave_desktop::WeaveApp;

const NOT_STARTED: usize = 15;
const SCRIPT: &str = "i=0; while [ $i -lt 60 ]; do echo \"line $i of the text of this tab, as long as a usual one\"; \
    i=$((i+1)); done; echo ready; exec cat";

fn shell(home: &Path) -> SpawnOptions {
    support::sh(SCRIPT).env("HOME", home).env("HISTFILE", "/dev/null")
}
fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64() * 1e3
}
fn tab(n: usize) -> String {
    format!("00000000-0000-4000-8000-{n:012x}")
}
fn load() -> f64 {
    let mut l = [0f64; 3];
    unsafe { libc::getloadavg(l.as_mut_ptr(), 3) };
    l[0]
}

struct Service(Child, PathBuf);
impl Service {
    fn start(home: &Path, n: usize) -> Self {
        let socket = PathBuf::from(format!("/tmp/rt-fp-{}-{n}.sock", std::process::id()));
        let _ = std::fs::remove_file(&socket);
        let child = rusterm_bin::command(env!("CARGO_BIN_EXE_rusterm"))
            .args(["daemon", "serve", "--socket"]).arg(&socket)
            .env("HOME", home).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
            .spawn().unwrap();
        while DaemonClient::connect(&socket).is_err() {
            std::thread::sleep(Duration::from_millis(20));
        }
        Self(child, socket)
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        if let Ok(c) = DaemonClient::connect(&self.1) { let _ = c.shutdown(); }
        let _ = self.0.wait();
        let _ = std::fs::remove_file(&self.1);
        let _ = std::fs::remove_file(format!("{}.stopping", self.1.display()));
    }
}

fn write_file(file: &Path, started: usize) {
    let all = started + NOT_STARTED;
    let workspaces: Vec<_> = (0..5).map(|w| {
        let tabs: Vec<_> = (0..all).filter(|t| t % 5 == w)
            .map(|t| serde_json::json!({"folder": "/", "tab_id": tab(t)})).collect();
        serde_json::json!({"name": format!("w{w}"), "folder": "/", "selected": 0, "tabs": tabs})
    }).collect();
    let saved = serde_json::json!({"version": 1, "selected": 0, "workspaces": workspaces});
    std::fs::write(file, saved.to_string()).unwrap();
}

/// One start in a process of its own, from an app folder with a rush.
fn child(exe: &Path, home: &Path, socket: &Path, file: &Path) -> Vec<(String, f64)> {
    let out = rusterm_bin::command(exe)
        .args(["one_start", "--exact", "--ignored", "--nocapture"])
        .env("HOME", home).env("HISTFILE", "/dev/null")
        .env("FP_SOCKET", socket).env("FP_FILE", file).env("FP_T0", now().to_string())
        .env("RUSTERM_SOCKET", home.join("c.sock"))
        .output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success(), "{text}{}", String::from_utf8_lossy(&out.stderr));
    text.lines().filter_map(|l| l.strip_prefix("@")).map(|l| {
        let (name, at) = l.rsplit_once('=').unwrap();
        (name.to_owned(), at.parse().unwrap())
    }).collect()
}

#[test]
#[ignore = "prints numbers, checks nothing"]
fn numbers() {
    let home = PathBuf::from(format!("/tmp/rt-fp-home-{}", std::process::id()));
    let app = home.join("Rusterm.app/Contents");
    for d in ["MacOS", "Helpers", "Resources"] { std::fs::create_dir_all(app.join(d)).unwrap(); }
    let exe = app.join("MacOS/rusterm");
    std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
    std::fs::copy(std::env::var("FP_RUSH").unwrap(), app.join("Helpers/rush")).unwrap();
    std::fs::write(app.join("Resources/rush.sha"), option_env!("RUSTERM_RUSH_SHA").unwrap()).unwrap();
    let rounds: usize = std::env::var("FP_ROUNDS").map_or(7, |r| r.parse().unwrap());
    for started in [0usize, 10, 50] {
        let file = home.join(format!("tabs-{started}.json"));
        let mut service = Service::start(&home, started);
        write_file(&file, started);
        let fill = |s: &Service| {
            let c = DaemonClient::connect(&s.1).unwrap();
            for t in 0..started {
                let o = shell(&home).env("RUSTERM_TAB_ID", tab(t));
                c.spawn_session(SpawnSessionRequest::from_options(format!("w{}", t % 5), o, false)).unwrap();
            }
        };
        fill(&service);
        // The first one stores the layout, as the window before did.
        child(&exe, &home, &service.1, &file);
        std::thread::sleep(Duration::from_secs(1));
        let mut all: Vec<Vec<(String, f64)>> = Vec::new();
        let mut loads = Vec::new();
        for _ in 0..rounds {
            if started == 0 {
                drop(service);
                service = Service::start(&home, started);
                write_file(&file, started);
            }
            loads.push(load());
            all.push(child(&exe, &home, &service.1, &file));
            std::thread::sleep(Duration::from_millis(500));
        }
        println!("== {started} started, {NOT_STARTED} not; load {loads:.0?}");
        for (i, (name, _)) in all[0].iter().enumerate() {
            let mut v: Vec<f64> = all.iter().filter_map(|r| {
                r.iter().find(|(n, _)| n == name).map(|(_, v)| *v).or_else(|| r.get(i).map(|x| x.1))
            }).collect();
            v.sort_by(f64::total_cmp);
            println!("{name:<46} median {:>8.1}  min {:>8.1}  max {:>8.1}", v[v.len() / 2], v[0], v[v.len() - 1]);
        }
    }
    let _ = std::fs::remove_dir_all(&home);
}

struct Host { rt: Runtime<WeaveApp>, wakes: mpsc::Receiver<()>, gpu: Renderer }
impl Host {
    fn draw(&mut self) {
        for _ in 0..8 {
            self.frame();
            if !self.rt.needs_frame() { break; }
        }
    }
    fn frame(&mut self) {
        let list = self.rt.render_extended(1280., 800., &mut self.gpu.text).unwrap();
        self.gpu.capture_extended(&list, 1280, 800, 1.).unwrap();
    }
    fn serve(&mut self, d: Duration) {
        if self.wakes.recv_timeout(d).is_ok() {
            while self.wakes.try_recv().is_ok() {}
            self.rt.wake().unwrap();
            self.draw();
        }
    }
    /// The line of the cursor: equal lines of an earlier start are above it.
    fn last_line(&self) -> String {
        self.shown().trim_end().lines().last().unwrap_or_default().trim_end().to_owned()
    }
    fn shown(&self) -> String {
        let dom = self.rt.dom();
        (0..60).find_map(|n| {
            let id = dom.by_id(&format!("terminal-grid-{n}"))?;
            Some(dom.get(id).ok()?.cell_grid_value()?.text())
        }).unwrap_or_default()
    }
}

#[test]
#[ignore = "one start, for the numbers"]
fn one_start() {
    let t0: f64 = std::env::var("FP_T0").unwrap().parse().unwrap();
    let (base, wall) = (Instant::now(), now() - t0);
    let at = move |i: Instant| wall + i.duration_since(base).as_secs_f64() * 1e3;
    let mut steps: Vec<(String, f64)> = vec![("program loaded".into(), wall)];
    macro_rules! step { ($n:expr) => { steps.push(($n.into(), at(Instant::now()))) } }
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    let sh = rusterm::terminal::default_shell().unwrap();
    assert!(!sh.fallback);
    step!("rush of the app");
    let (fonts, paths) = (rusterm::fonts(), rusterm::system_fallback_font_paths());
    step!("fonts read");
    let (tx, wakes) = mpsc::channel();
    let launch_home = home.clone();
    let app = rusterm::live_app_with_daemon_and_control(
        move || { let _ = tx.send(()); },
        move || Ok(Launch { options: shell(&launch_home), fallback: false }),
        Clipboard::memory(),
        Some(PathBuf::from(std::env::var("FP_FILE").unwrap())),
        Arc::new(rusterm::notify::NoopNotifier),
        PathBuf::from(std::env::var("FP_SOCKET").unwrap()),
        // Never the socket of a Rusterm that runs.
        Some(home.join("c.sock")),
    );
    step!("app made");
    let asked_by_setup = requests_of_this_thread();
    let rt = Runtime::new(app).unwrap();
    step!("first view");
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY, ..Default::default() });
    let adapter = pollster::block_on(Renderer::request(&instance, None)).unwrap();
    let mut gpu = pollster::block_on(Renderer::new(&adapter, wgpu::TextureFormat::Bgra8Unorm)).unwrap();
    step!("GPU ready");
    for f in fonts { gpu.text.add_font(f); }
    for p in paths { let _ = gpu.text.add_font_file(p); }
    step!("fonts added");
    let mut host = Host { rt, wakes, gpu };
    host.frame();
    let first = Instant::now();
    step!("FIRST PICTURE");
    host.draw();
    // The keys of the start before may have moved "ready" out of the view.
    let new_tab = std::env::var("FP_FILE").unwrap().ends_with("tabs-0.json");
    let there = |shown: String| if new_tab { shown.contains("ready") } else { !shown.trim().is_empty() };
    while !there(host.shown()) {
        assert!(first.elapsed() < Duration::from_secs(60), "no text");
        host.serve(Duration::from_millis(20));
    }
    step!("TEXT OF THE SHOWN TAB");
    let began = Instant::now();
    let mut keys: Vec<(Instant, f64)> = Vec::new();
    let mut typed = String::new();
    while began.elapsed() < Duration::from_secs(6) {
        let c = char::from(b'a' + (keys.len() % 26) as u8);
        if typed.len() == 20 {
            let enter = KeyPress::new(Key::Enter, Modifiers::default());
            host.rt.key(&enter).unwrap();
            typed.clear();
            let until = Instant::now() + Duration::from_millis(150);
            while Instant::now() < until { host.serve(Duration::from_millis(10)); }
        }
        typed.push(c);
        let pressed = Instant::now();
        host.rt.dispatch(Event::Text(c.to_string())).unwrap();
        let end = pressed + Duration::from_secs(20);
        while host.last_line() != typed {
            assert!(Instant::now() < end, "no {typed}: {}", host.shown());
            host.serve(Duration::from_millis(5));
        }
        keys.push((pressed, pressed.elapsed().as_secs_f64() * 1e3));
        std::thread::sleep(Duration::from_millis(30));
    }
    // The next start finds this tab with an empty line.
    host.rt.key(&KeyPress::new(Key::Enter, Modifiers::default())).unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    while !host.shown().trim_end().ends_with(&format!("{typed}\n{typed}")) && Instant::now() < until {
        host.serve(Duration::from_millis(10));
    }
    let half = keys.len() / 2;
    let mut later: Vec<f64> = keys[half..].iter().map(|k| k.1).collect();
    later.sort_by(f64::total_cmp);
    let (median, p90) = (later[later.len() / 2], later[later.len() * 9 / 10]);
    // From here on five keys one after the other are as quick as nine of ten later ones.
    let calm = keys.windows(5).find(|w| w.iter().all(|k| k.1 <= p90)).map(|w| w[0].0);
    let mut last = steps[2].1;
    println!();
    for (n, i) in marks::take() {
        if n.starts_with('|') {
            if n.contains("begins") { println!("@{n}={:.3}", at(i)); } else { println!("@{n}={:.3}", at(i)); }
            if n.contains("ends") { break; }
            continue;
        }
        println!("@   in the app: {n}={:.3}", at(i) - last);
        last = at(i);
    }
    let mut before = 0.;
    for (n, a) in &steps { println!("@{n} (ms from the start)={a:.3}"); println!("@{n} (this step)={:.3}", a - before); before = *a; }
    println!("@first key={:.3}", keys[0].1);
    println!("@worst of the first 5 keys={:.3}", keys.iter().take(5).map(|k| k.1).fold(0., f64::max));
    println!("@later keys, median={median:.3}");
    println!("@later keys, 9 of 10={p90:.3}");
    println!("@KEYS AS QUICK AS LATER (ms from the start)={:.3}", calm.map_or(-1., at));
    println!("@requests before the first view={}", asked_by_setup.len());
    println!("@requests after it={}", requests_of_this_thread().len() - asked_by_setup.len());
    eprintln!("{asked_by_setup:?}");
}
