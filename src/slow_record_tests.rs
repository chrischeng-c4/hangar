use std::ffi::{c_void, CString};
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::{self, sleep};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::slow_record::{control_part, part, turn, watch, Record, Times, LIMIT, MOST_BYTES};

const LATE: Duration = Duration::from_millis(150);

/// A new folder for one test. It goes with the test.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("rt-slow-{}-{name}-{n}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn file(&self) -> PathBuf {
        self.0.join("slow.jsonl")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn read(file: &Path) -> Vec<Value> {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let lines = text.lines().map(serde_json::from_str);
    lines.collect::<Result<_, _>>().expect("whole lines")
}

fn until<T>(what: &str, mut get: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(found) = get() {
            return found;
        }
        assert!(Instant::now() < end, "timeout: {what}");
        sleep(Duration::from_millis(5));
    }
}

fn first(file: &Path) -> Value {
    until("a line", || read(file).into_iter().next())
}

fn ms(value: &Value) -> u128 {
    value.as_u64().unwrap_or_else(|| panic!("{value}")).into()
}

#[test]
fn a_late_turn_names_what_took_the_time() {
    let folder = Folder::new("turn");
    watch(&Record::start(folder.file()).unwrap());
    turn(|| {
        let _command = part(control_part("tab.list"));
        sleep(Duration::from_millis(20));
        let _view = part("view");
        sleep(LATE);
    });
    let line = first(&folder.file());
    assert_eq!(line["stage"], "turn");
    let (all, view) = (ms(&line["ms"]), ms(&line["parts"]["view"]));
    let command = ms(&line["parts"]["control tab.list"]);
    assert!(view >= LATE.as_millis(), "{line}");
    // Without the part inside it.
    assert!(command >= 20 && command < view, "{line}");
    assert!(all >= view + command, "{line}");
    assert!(line["at"].as_str().unwrap().len() == 29, "{line}");
    let mode = std::fs::metadata(folder.file()).unwrap().permissions();
    assert_eq!(mode.mode() & 0o777, 0o600);
}

#[test]
fn time_without_a_name_is_the_rest() {
    let folder = Folder::new("rest");
    watch(&Record::start(folder.file()).unwrap());
    turn(|| sleep(LATE));
    let line = first(&folder.file());
    assert!(ms(&line["rest"]) >= LATE.as_millis(), "{line}");
}

/// Whether the thread had much to do or did not get the processor.
#[test]
fn a_late_turn_has_the_time_that_its_thread_really_ran() {
    let folder = Folder::new("cpu");
    watch(&Record::start(folder.file()).unwrap());
    turn(|| sleep(LATE));
    let waits = first(&folder.file());
    assert!(ms(&waits["cpu"]) < 50, "{waits}");
    turn(|| {
        let _busy = part("save");
        // SAFETY: the clock is one that macOS knows.
        let ran = || unsafe {
            let mut now: libc::timespec = std::mem::zeroed();
            libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut now);
            Duration::new(now.tv_sec as u64, now.tv_nsec as u32)
        };
        let start = ran();
        while ran() - start < LATE {}
    });
    let busy = until("the second line", || {
        read(&folder.file()).into_iter().nth(1)
    });
    assert!(ms(&busy["cpu"]) >= LATE.as_millis(), "{busy}");
    assert!(ms(&busy["cpu"]) <= ms(&busy["ms"]), "{busy}");
}

#[test]
fn a_turn_in_time_and_a_part_outside_a_turn_write_nothing() {
    let folder = Folder::new("quick");
    watch(&Record::start(folder.file()).unwrap());
    let late = part("view");
    sleep(LATE);
    drop(late);
    // A busy test machine can be late by itself, but not three times.
    let quick = (0..3).any(|_| {
        let start = Instant::now();
        turn(|| drop(part("view")));
        start.elapsed() < LIMIT
    });
    assert!(quick, "a very busy machine");
    turn(|| {
        let _marker = part("save");
        sleep(LATE);
    });
    let lines = until("the marker", || {
        let lines = read(&folder.file());
        let marked = lines.last()?["parts"].get("save").is_some();
        marked.then_some(lines)
    });
    for line in lines {
        assert!(ms(&line["ms"]) >= LIMIT.as_millis(), "{line}");
        assert!(line["parts"].get("save").is_some() || line["parts"].get("view").is_none());
    }
}

/// AppKit runs a loop inside a turn for a dialog.
#[test]
fn a_turn_inside_a_turn_counts_for_itself() {
    let folder = Folder::new("inside");
    watch(&Record::start(folder.file()).unwrap());
    turn(|| {
        let _asks = part("view");
        sleep(Duration::from_millis(400));
        turn(|| sleep(LATE));
    });
    let line = first(&folder.file());
    let all = ms(&line["ms"]);
    assert!(all >= LATE.as_millis() && all < 400, "{line}");
}

/// What comes much later is not the picture of the key.
#[test]
fn output_that_changes_nothing_is_not_the_picture_of_a_key() {
    let folder = Folder::new("nothing");
    let record = Record::start(folder.file()).unwrap();
    let key = |times: &Times| {
        times.key();
        times.put(true);
        times.done(false);
        times.printed();
    };
    let tabs = [
        Times::new(1, Some(record.clone())),
        Times::new(2, Some(record)),
    ];
    key(&tabs[0]);
    tabs[0].screen(Instant::now(), false, false);
    sleep(Duration::from_millis(2100));
    // The other tab has its picture late, but it has one.
    key(&tabs[1]);
    sleep(LATE);
    for times in &tabs {
        times.printed();
        times.screen(Instant::now(), true, false);
        times.built(times.screens());
    }
    assert_eq!(first(&folder.file())["tab"], 2);
    assert_eq!(read(&folder.file()).len(), 1);
}

static HIDDEN: AtomicBool = AtomicBool::new(false);

#[test]
fn a_hidden_window_writes_nothing() {
    let folder = Folder::new("hidden");
    let hidden = || HIDDEN.load(Ordering::SeqCst);
    watch(&Record::with(folder.file(), hidden, || false).unwrap());
    HIDDEN.store(true, Ordering::SeqCst);
    turn(|| sleep(LATE));
    // It was hidden when this one began.
    turn(|| {
        HIDDEN.store(false, Ordering::SeqCst);
        sleep(LATE);
    });
    turn(|| {
        let _marker = part("save");
        sleep(LATE);
    });
    let line = first(&folder.file());
    assert!(line["parts"].get("save").is_some(), "{line}");
}

static LOCKED: AtomicBool = AtomicBool::new(false);

/// macOS slows an app down while the screen is locked.
#[test]
fn a_locked_screen_writes_nothing() {
    let folder = Folder::new("locked");
    let locked = || LOCKED.load(Ordering::SeqCst);
    let record = Record::with(folder.file(), || false, locked).unwrap();
    watch(&record);
    LOCKED.store(true, Ordering::SeqCst);
    turn(|| sleep(LATE));
    until("the look at the lock", || {
        record.is_written_for_test().then_some(())
    });
    LOCKED.store(false, Ordering::SeqCst);
    turn(|| {
        let _marker = part("save");
        sleep(LATE);
    });
    let line = first(&folder.file());
    assert!(line["parts"].get("save").is_some(), "{line}");
}

#[test]
fn a_file_has_a_largest_size_and_one_older_file_beside_it() {
    let folder = Folder::new("size");
    let old = folder.0.join("slow.1.jsonl");
    std::fs::write(&old, "from before\n").unwrap();
    std::fs::write(folder.file(), "x".repeat(MOST_BYTES as usize - 10) + "\n").unwrap();
    watch(&Record::start(folder.file()).unwrap());
    turn(|| sleep(LATE));
    let size = |file: &Path| std::fs::metadata(file).map_or(0, |meta| meta.len());
    until("a new file", || {
        (0 < size(&folder.file()) && size(&folder.file()) < 1000).then_some(())
    });
    assert_eq!(size(&old), MOST_BYTES - 9);
    assert_eq!(first(&folder.file())["stage"], "turn");
    assert_eq!(std::fs::read_dir(&folder.0).unwrap().count(), 2);
}

/// Opening a pipe for writing waits until somebody reads it, as a disk that
/// does not answer.
#[test]
fn a_disk_that_does_not_answer_holds_nobody_and_the_lost_lines_are_counted() {
    let folder = Folder::new("disk");
    let path = CString::new(folder.file().as_os_str().as_bytes()).unwrap();
    // SAFETY: the path ends with a zero.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    let record = Record::start(folder.file()).unwrap();
    watch(&record);
    let start = Instant::now();
    for _ in 0..200 {
        record.line_for_test();
    }
    let took = start.elapsed();
    assert!(took < Duration::from_secs(2), "{took:?}");
    // Somebody reads now.
    let mut pipe = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(folder.file())
        .unwrap();
    let mut text = String::new();
    let mut part = [0; 4096];
    until("the first lines", || {
        let n = pipe.read(&mut part).unwrap_or(0);
        text.push_str(std::str::from_utf8(&part[..n]).unwrap());
        (text.lines().count() >= 60).then_some(())
    });
    record.line_for_test();
    let lost = until("a line that says what is lost", || {
        let n = pipe.read(&mut part).unwrap_or(0);
        text.push_str(std::str::from_utf8(&part[..n]).unwrap());
        let whole = text.rsplit_once('\n').map_or("", |(whole, _)| whole);
        whole.lines().find_map(|line| {
            let line: Value = serde_json::from_str(line).unwrap();
            line["lost"].as_u64()
        })
    });
    assert!((100..200).contains(&lost), "{lost}");
}

#[test]
fn a_method_from_outside_is_named_only_when_it_is_known() {
    assert_eq!(control_part("tab.list"), "control tab.list");
    assert_eq!(control_part("msg.send"), "control msg.send");
    for odd in ["", "tab.list ", "/Users/someone/secret", "tab.nothing"] {
        assert_eq!(control_part(odd), "control other", "{odd}");
    }
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFRunLoopDefaultMode: *const c_void;
    fn CFRunLoopGetCurrent() -> *const c_void;
    fn CFRunLoopRunInMode(mode: *const c_void, seconds: f64, once: u8) -> i32;
    fn CFAbsoluteTimeGetCurrent() -> f64;
    fn CFRunLoopTimerCreate(
        allocator: *const c_void,
        at: f64,
        every: f64,
        flags: usize,
        order: isize,
        call: extern "C" fn(*const c_void, *mut c_void),
        context: *const c_void,
    ) -> *const c_void;
    fn CFRunLoopAddTimer(run_loop: *const c_void, timer: *const c_void, mode: *const c_void);
    fn CFRelease(what: *const c_void);
}

extern "C" fn slow(_: *const c_void, _: *mut c_void) {
    let _part = part("telemetry");
    sleep(LATE);
}

/// The real run loop of macOS, on the thread of the test. It waits before and
/// after the timer, and that is no time of a turn.
#[test]
fn a_turn_of_the_run_loop_is_measured_without_its_waits() {
    let folder = Folder::new("loop");
    let file = folder.file();
    thread::spawn(move || {
        watch(&Record::start(file).unwrap());
        // SAFETY: the calls follow the rules of CoreFoundation, all on the
        // thread of this run loop, and the timer is released once.
        unsafe {
            let at = CFAbsoluteTimeGetCurrent() + 0.4;
            let none = std::ptr::null();
            // It comes again, so that the loop has something to wait for.
            let timer = CFRunLoopTimerCreate(none, at, 60., 0, 0, slow, none);
            CFRunLoopAddTimer(CFRunLoopGetCurrent(), timer, kCFRunLoopDefaultMode);
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.9, 0);
            CFRelease(timer);
        }
    })
    .join()
    .unwrap();
    let line = first(&folder.file());
    assert!(ms(&line["parts"]["telemetry"]) >= LATE.as_millis());
    assert!(ms(&line["ms"]) < 400, "with a wait: {line}");
    assert_eq!(read(&folder.file()).len(), 1);
}
