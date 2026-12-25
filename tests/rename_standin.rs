//! The stand-in for `claude` of the trial: what it notes at a start, and what
//! it does on the hangup of its terminal.

#[path = "support/home.rs"]
mod home;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

struct Home(PathBuf, Vec<Child>);

impl Home {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "rt-standin-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(path.join(".standin")).unwrap();
        Self(path, Vec::new())
    }

    fn starts(&self) -> Vec<Value> {
        fs::read_to_string(self.0.join("starts"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// Starts `claude --resume <id>` and waits until it has written its files.
    fn resume(&mut self, id: &str) -> u32 {
        let records = self.records(id);
        let child = Command::new("/usr/bin/python3")
            .args(["-I", "-B"])
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rename/claude"))
            .args(["--resume", id])
            .env("HOME", &self.0)
            .env("STANDIN_LOG", self.0.join("starts"))
            .current_dir(&self.0)
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        self.1.push(child);
        let session = self.0.join(format!(".claude/sessions/{pid}.json"));
        wait_until(|| session.exists() && self.records(id) > records);
        // The handlers of signals are set after the files.
        std::thread::sleep(Duration::from_millis(200));
        pid
    }

    fn records(&self, id: &str) -> usize {
        let Ok(projects) = fs::read_dir(self.0.join(".claude/projects")) else {
            return 0;
        };
        projects
            .filter_map(|p| fs::read_to_string(p.unwrap().path().join(format!("{id}.jsonl"))).ok())
            .map(|text| text.lines().count())
            .sum()
    }

    fn kill(&mut self, index: usize) {
        self.1[index].kill().unwrap();
        self.1[index].wait().unwrap();
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        for child in &mut self.1 {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn wait_until(mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < end, "it did not happen");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_start_notes_who_still_has_the_conversation_open() {
    let mut home = Home::new();
    let first = home.resume("aaaa");
    home.resume("aaaa");
    home.resume("bbbb");
    home.kill(0);
    home.kill(1);
    // Both are gone, and their session files are still there.
    home.resume("aaaa");
    let open: Vec<Value> = home.starts().iter().map(|s| s["open"].clone()).collect();
    assert_eq!(open, [json!([]), json!([first]), json!([]), json!([])]);
}

#[test]
fn on_the_hangup_it_takes_its_time_and_writes_its_transcript() {
    let mut home = Home::new();
    fs::write(home.0.join(".standin/save_on_hangup"), "1").unwrap();
    let pid = home.resume("cccc");
    let before = home.records("cccc");
    let asked = Instant::now();
    assert!(Command::new("/bin/kill")
        .args(["-HUP", &pid.to_string()])
        .status()
        .unwrap()
        .success());
    assert!(home.1[0].wait().unwrap().success());
    let took = asked.elapsed();
    assert!(took >= Duration::from_millis(900), "{took:?}");
    assert!(took < Duration::from_millis(1900), "{took:?}");
    assert_eq!(home.records("cccc"), before + 1);
    assert!(home.0.join(".standin/saved").exists());
}
