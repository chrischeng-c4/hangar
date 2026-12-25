//! A text behind one that ends Claude Code is refused, also when Claude began
//! to work right before that one (#326). The rules are in
//! docs/restart-window.md, "Between two held texts".
//!
//! The real window, control socket and `rustermd`, all in temporary folders.
//! A gate in front of `rustermd` stops one request until the test goes on. So
//! the order of the events is fixed, and nothing depends on the time.

mod support;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use rusterm::daemon_client::DaemonClient;
use rusterm::terminal::State;
use rusterm::Launch;
use serde_json::{json, Value};
use support::fake_claude::FakeClaude;
use support::sh;
use support::slow_daemon::SlowDaemon;
use surface_platform::Clipboard;
use weave_desktop::testing::Harness;

/// A busy computer takes its time to start a few shells.
const PATIENCE: Duration = Duration::from_secs(60);
const LOOK: &str = "snapshot";
const PROMPT: &str = "prompt_state";
const WRITE: &str = "write_user";

// ----- the gate -----------------------------------------------------------------------

#[derive(Default)]
struct Passing {
    /// Each request, with the tab that it is about.
    seen: Vec<(String, u64)>,
    /// The request that is to be stopped, and how many of them are left to it.
    stop: Option<(&'static str, u64, usize)>,
    waits: bool,
}

/// It passes each request on to `rustermd`, or stops one.
struct Gate {
    socket: PathBuf,
    passing: Arc<(Mutex<Passing>, Condvar)>,
}

impl Gate {
    fn new(daemon: &Path) -> Self {
        let socket = daemon.with_extension("gate");
        let _ = std::fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket).unwrap();
        let passing = Arc::<(Mutex<Passing>, Condvar)>::default();
        let (shared, daemon) = (Arc::clone(&passing), daemon.to_owned());
        std::thread::spawn(move || {
            for client in listener.incoming().flatten() {
                let (shared, daemon) = (Arc::clone(&shared), daemon.clone());
                std::thread::spawn(move || relay(&client, &daemon, &shared));
            }
        });
        Self { socket, passing }
    }

    fn passing(&self) -> MutexGuard<'_, Passing> {
        self.passing.0.lock().unwrap()
    }

    /// The `nth` request of this kind for the tab from now on is stopped, and
    /// the one that waits goes on.
    fn stop(&self, op: &'static str, tab: u64, nth: usize) {
        let mut passing = self.passing();
        (passing.stop, passing.waits) = (Some((op, tab, nth)), false);
        self.passing.1.notify_all();
    }

    fn go_on(&self) {
        let mut passing = self.passing();
        (passing.stop, passing.waits) = (None, false);
        self.passing.1.notify_all();
    }

    fn waits(&self) -> bool {
        self.passing().waits
    }

    /// The requests of these kinds for the tab, in their order.
    fn seen(&self, ops: &[&str], tab: u64) -> Vec<String> {
        let passing = self.passing();
        let of = |(op, about): &&(String, u64)| *about == tab && ops.contains(&op.as_str());
        let seen = passing.seen.iter().filter(of);
        seen.map(|(op, _)| op.clone()).collect()
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        self.go_on();
        let _ = std::fs::remove_file(&self.socket);
    }
}

fn relay(client: &UnixStream, daemon: &Path, passing: &(Mutex<Passing>, Condvar)) {
    let Ok(server) = UnixStream::connect(daemon) else {
        return;
    };
    let mut answers = server.try_clone().unwrap();
    let mut to_client = client.try_clone().unwrap();
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut answers, &mut to_client);
        let _ = to_client.shutdown(Shutdown::Both);
    });
    for line in BufReader::new(client).lines().map_while(Result::ok) {
        let request: Value = serde_json::from_str(&line).unwrap();
        let op = request["op"].as_str().unwrap_or_default().to_owned();
        let tab = request["id"].as_u64().unwrap_or_default();
        {
            let mut now = passing.0.lock().unwrap();
            now.seen.push((op.clone(), tab));
            if let Some((stop, about, left)) = &mut now.stop {
                if *stop == op && *about == tab {
                    *left -= 1;
                    if *left == 0 {
                        (now.stop, now.waits) = (None, true);
                        drop(passing.1.wait_while(now, |now| now.waits).unwrap());
                    }
                }
            }
        }
        if (&server).write_all(format!("{line}\n").as_bytes()).is_err() {
            break;
        }
    }
    let _ = server.shutdown(Shutdown::Both);
}

// ----- the stand-in -------------------------------------------------------------------

/// Runs in a tab in place of Claude Code. `exit` ends it: its box and its
/// report stay until the test says that it is gone.
#[test]
#[ignore = "the stand-in for Claude Code"]
fn stand_in() {
    let Some(dir) = std::env::var_os("STAND_IN").map(PathBuf::from) else {
        return;
    };
    let is = |what: &str| dir.join(what).exists();
    let mut claude = FakeClaude::default();
    claude.question = is("asks");
    let (send, keys) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = [0; 65536];
        while let Ok(n @ 1..) = std::io::stdin().read(&mut bytes) {
            let _ = send.send(bytes[..n].to_vec());
        }
    });
    loop {
        // SAFETY: the call fills a plain struct that is ours.
        let size = unsafe {
            let mut size: libc::winsize = std::mem::zeroed();
            libc::ioctl(0, libc::TIOCGWINSZ, &mut size);
            size
        };
        (claude.columns, claude.rows) = (usize::from(size.ws_col), usize::from(size.ws_row));
        let mut out = std::io::stdout();
        let _ = out.write_all(claude.screen().as_bytes());
        let _ = out.flush();
        let ends = claude.sent.last().is_some_and(|text| text == "exit");
        match keys.recv_timeout(Duration::from_millis(20)) {
            Ok(bytes) if ends => std::fs::write(dir.join("late"), bytes).unwrap(),
            Ok(bytes) => {
                claude.key(&bytes);
                // The answer lets it work on, and a text makes it work.
                claude.working |= claude.sent.last().is_some_and(|text| text != "exit");
                std::fs::write(dir.join("sent"), claude.sent.join("\n")).unwrap();
            }
            Err(mpsc::RecvTimeoutError::Timeout) if ends && is("gone") => return,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

// ----- the window ---------------------------------------------------------------------

/// One home for the whole test program, so that nothing reads the real one.
fn home() -> &'static PathBuf {
    static HOME: OnceLock<PathBuf> = OnceLock::new();
    HOME.get_or_init(|| {
        let home = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("text-after-exit");
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join(".claude/sessions")).unwrap();
        let home = home.canonicalize().unwrap();
        std::env::set_var("HOME", &home);
        std::env::remove_var("CLAUDE_CONFIG_DIR");
        home
    })
}

/// Two saved Claude tabs. The second one is shown, and the first one starts
/// when a text comes for it.
struct Desk {
    window: Harness,
    gate: Gate,
    direct: DaemonClient,
    _daemon: SlowDaemon,
    dir: PathBuf,
    control: PathBuf,
}

impl Desk {
    fn open(name: &str, asks: bool) -> Self {
        // The tests run side by side with one home folder, so each window has
        // conversations of its own.
        static DESKS: AtomicUsize = AtomicUsize::new(0);
        let desk = DESKS.fetch_add(1, Ordering::Relaxed);
        let dir = home().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        if asks {
            std::fs::write(dir.join("asks"), "").unwrap();
        }
        let tab = |n: usize| {
            json!({
                "tab_id": format!("00000000-0000-4000-8000-{n:012x}"),
                "folder": home(),
                "claude_session_id": format!("00000000-0000-4000-9{desk:03x}-{n:012x}"),
                "session_name": format!("tab-{n}"),
            })
        };
        let state = json!({ "version": 1, "selected": 0, "workspaces": [
            { "name": "home", "folder": home(), "selected": 1, "tabs": [tab(0), tab(1)] }
        ] });
        let file = dir.join("workspaces.json");
        std::fs::write(&file, serde_json::to_vec(&state).unwrap()).unwrap();
        let daemon = SlowDaemon::start("exit");
        let gate = Gate::new(&daemon.direct);
        let control = daemon.socket.with_extension("ctl");
        // The shell notes each byte that it gets when the stand-in is gone.
        let script = format!(
            r#"stty -icanon -echo
            printf '$ \033]133;B\007\033[?2004h'
            read line
            printf '\033]133;C\007'
            case "$RUSTERM_TAB_ID" in *1) exec cat > /dev/null;; esac
            stty raw -echo
            STAND_IN='{}' '{}' --exact stand_in --ignored --nocapture
            stty sane
            stty -icanon -echo
            printf '\033[?1049l\r\n\033]133;A\007$ \033]133;B\007\033[?2004h'
            exec cat > '{}'"#,
            dir.display(),
            std::env::current_exe().unwrap().display(),
            dir.join("shell").display(),
        );
        let (socket, listen) = (gate.socket.clone(), control.clone());
        let mut window = Harness::open(1280., 800., move |wake| {
            rusterm::live_app_with_daemon_and_control(
                move || wake.wake(),
                move || {
                    Ok(Launch {
                        options: sh(&script),
                        fallback: false,
                    })
                },
                Clipboard::memory(),
                Some(file.clone()),
                Arc::new(rusterm::notify::NoopNotifier),
                socket.clone(),
                Some(listen.clone()),
            )
        });
        window.draw();
        Self {
            window,
            gate,
            direct: DaemonClient::connect(&daemon.direct).unwrap(),
            _daemon: daemon,
            dir,
            control,
        }
    }

    fn call(&mut self, method: &'static str, params: Value) -> Value {
        let (send, answer) = mpsc::channel();
        let control = self.control.clone();
        std::thread::spawn(move || {
            let _ = send.send(rusterm::control::send_request(&control, method, params));
        });
        let deadline = Instant::now() + PATIENCE;
        loop {
            self.window.take_wake(Duration::from_millis(5));
            if let Ok(answer) = answer.try_recv() {
                return answer.unwrap();
            }
            assert!(Instant::now() < deadline, "no answer to {method}");
        }
    }

    /// Sends the texts to the first tab, and returns its number in `rustermd`.
    fn send(&mut self, texts: &[&str]) -> u64 {
        for text in texts {
            let answer = self.call("tab.send", json!({ "target": "tab-0", "text": text }));
            assert_eq!(answer["starting"], true, "{answer}");
        }
        let deadline = Instant::now() + PATIENCE;
        loop {
            let list = self.call("tab.list", json!({}));
            if let Some(number) = list["tabs"][0]["session_id"].as_u64() {
                return number;
            }
            assert!(Instant::now() < deadline, "{list}");
        }
    }

    #[track_caller]
    fn wait(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !done(self) {
            assert!(
                Instant::now() < deadline,
                "no {what}: {:?} {:?}",
                self.file("sent"),
                self.file("late")
            );
            self.window.draw();
            self.window.take_wake(Duration::from_millis(5));
        }
    }

    fn file(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.join(name)).unwrap_or_default()
    }

    fn says(&self, tab: u64, state: State) -> bool {
        let status = self.direct.program_status(tab).unwrap().status;
        status.is_some_and(|status| status.state == state && status.app.is_some())
    }

    /// Why the text was not sent, once that is known.
    fn refused(&mut self, text: &str) -> String {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let all = self.call("msg.history", json!({ "workspace": "home" }));
            let mut all = all["messages"].as_array().unwrap().iter();
            if let Some(found) = all.find(|m| m["message"] == json!(text)) {
                if found["status"] == "failed" {
                    return found["reason"].as_str().unwrap().to_owned();
                }
            }
            assert!(Instant::now() < deadline, "{text} is not refused");
            self.window.draw();
        }
    }
}

// ----- the tests ----------------------------------------------------------------------

/// Claude asks something. The user answers right before Rusterm looks for the
/// `nth` time from then on, so Claude is at work when `exit` ends it.
fn begins_to_work_before_look(nth: usize) {
    let text = format!("behind-exit-{nth}");
    let mut desk = Desk::open(&format!("look-{nth}"), true);
    let tab = desk.send(&["exit", &text]);
    desk.wait("question", |d| d.says(tab, State::Blocked));
    // Each try for `exit` ends with this request while the question waits.
    desk.gate.stop(PROMPT, tab, 1);
    desk.wait("end of a try", |d| d.gate.waits());
    desk.gate.stop(LOOK, tab, nth);
    desk.wait("look", |d| d.gate.waits());
    assert_eq!(desk.file("sent"), "");
    desk.direct.write_user(tab, b"y").unwrap();
    desk.wait("work", |d| d.says(tab, State::Working));

    // From here on this request comes once for each look whether Claude has
    // outlived `exit`. In the first one everything is as in a living Claude.
    desk.gate.stop(PROMPT, tab, 2);
    desk.wait("second look behind the exit", |d| {
        d.gate.waits() || !d.file("late").is_empty()
    });
    assert_eq!(desk.file("sent"), "ANSWER 'y'\nexit");
    assert_eq!(desk.file("late"), "", "typed while Claude shuts down");
    std::fs::write(desk.dir.join("gone"), "").unwrap();
    desk.wait("prompt", |d| {
        d.direct.prompt(tab).unwrap() == rusterm::terminal::Prompt::Ready
    });
    desk.gate.go_on();
    let why = desk.refused(&text);
    assert_eq!(why, "the program has ended, or the tab was closed");
    assert_eq!(desk.file("shell"), "", "typed into the shell");
}

/// The first and the second look of a try are not told apart from outside, so
/// each of them has its turn.
#[test]
fn a_claude_that_begins_to_work_before_the_first_look_gets_no_text_behind_its_end() {
    begins_to_work_before_look(1);
}

#[test]
fn a_claude_that_begins_to_work_before_the_second_look_gets_no_text_behind_its_end() {
    begins_to_work_before_look(2);
}

/// It began to work because of the first text, so one look is enough for the
/// second one. When that one came it was at work already, and has to stay.
#[test]
fn a_claude_that_works_because_of_a_text_gets_the_next_one_at_the_first_look() {
    let mut desk = Desk::open("works", false);
    let tab = desk.send(&["one", "two", "three"]);
    desk.wait("texts", |d| d.file("sent") == "one\ntwo\nthree");
    let seen = desk.gate.seen(&[PROMPT, WRITE], tab);
    // The text and its Enter are two writes.
    let looks: Vec<usize> = seen
        .split(|op| op == WRITE)
        .map(<[String]>::len)
        .rev()
        .take(6)
        .collect();
    let [_, _, behind_two, _, behind_one, _] = looks[..] else {
        panic!("{seen:?}");
    };
    assert_eq!(behind_one, 1, "{seen:?}");
    assert!(behind_two > 1, "{seen:?}");
}
