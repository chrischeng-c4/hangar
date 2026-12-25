//! A tab that cannot be looked at does not stop the nudges of the others (#347).

use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicU64;
use std::sync::mpsc::{self, Receiver};

use super::*;
use crate::daemon::{DaemonServer, SpawnSessionRequest};
use crate::terminal::SpawnOptions;

/// A wait this long only ends a hang.
const PATIENCE: Duration = Duration::from_secs(20);

/// The first tab has the number 0.
const NO_TAB: u64 = u64::MAX;

const QUESTION: &str = "Option A: fast\nOption B: safe\nWhich option do you prefer?";

/// Ends `turns` turns of Claude Code, each when it is told to, and then shows
/// what is typed.
const TURNS: &str = r#"stty -echo; i=1
while [ "$i" -le "$TURNS" ]; do
  until [ -e "$GO.$i" ]; do sleep 0.02; done
  printf '\033]7501;state=working:app=claude-code\007'
  until [ -e "$GO.$i.done" ]; do sleep 0.02; done
  printf '\033[2J\033[H  effort\r\n%s\r\n❯ \0337\r\n%s\r\n  status\0338' "$EDGE" "$EDGE"
  printf '\033]7501;state=done:app=claude-code\007'
  i=$((i+1))
done
exec cat"#;

/// A `rustermd` of its own, with tabs in made-up folders.
struct Desk {
    dir: PathBuf,
    daemon: DaemonServer,
    handle: AutoNudgeHandle,
    states: Receiver<(u64, State)>,
}

impl Desk {
    fn new(name: &str, engine: AutoNudgeEngine) -> Self {
        let dir = PathBuf::from(format!("/tmp/hg-nudge-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("home")).unwrap();
        let dir = fs::canonicalize(dir).unwrap();
        let daemon = DaemonServer::start(dir.join("sock")).unwrap();
        let config = AutoNudgeConfig {
            enabled: true,
            debounce: Duration::from_millis(50),
            projects_dir: Some(dir.join("projects")),
            ..AutoNudgeConfig::default()
        };
        let handle = attach(daemon.state().clone(), config, engine);
        // After the engine, which then has each state before the test does.
        let (seen, states) = mpsc::channel();
        daemon.state().add_event_listener(Arc::new(move |event| {
            if let DaemonEvent::StatusChanged { id, status, .. } = event {
                let _ = status.map(|status| seen.send((id, status.state)));
            }
        }));
        Self {
            dir,
            daemon,
            handle,
            states,
        }
    }

    /// A tab in the folder `name`, whose Claude said `text` in the end.
    fn tab(&self, name: &str, text: &str, turns: usize) -> u64 {
        let folder = self.dir.join(name);
        fs::create_dir_all(&folder).unwrap();
        let said = self
            .dir
            .join("projects")
            .join(claude_session::encode_project_dir(&folder));
        fs::create_dir_all(&said).unwrap();
        let line = serde_json::json!({
            "type": "assistant",
            "uuid": name,
            "message": { "id": name, "content": [{ "type": "text", "text": text }] }
        });
        fs::write(said.join("a.jsonl"), format!("{line}\n")).unwrap();

        let mut options = SpawnOptions::new("/bin/sh", &folder)
            .args(["-c", TURNS])
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.dir.join("home"))
            .env("HISTFILE", "/dev/null")
            .env("GO", folder.join("go"))
            .env("TURNS", turns.to_string())
            .env("EDGE", "─".repeat(80));
        options.inherit_env = false;
        let request = SpawnSessionRequest::from_options("w".into(), options, false);
        self.daemon.state().spawn_session(request).unwrap().id
    }

    /// Lets the tab `id` in the folder `name` work, and end its turn.
    fn turn(&self, id: u64, name: &str, turn: usize) {
        let go = |end: &str| fs::write(self.dir.join(name).join(format!("go.{turn}{end}")), "");
        go("").unwrap();
        self.sees(id, State::Working);
        go(".done").unwrap();
        self.sees(id, State::Done);
    }

    fn sees(&self, id: u64, state: State) {
        let end = Instant::now() + PATIENCE;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match self.states.recv_timeout(left) {
                Ok(seen) if seen == (id, state) => return,
                Ok(_) => {}
                Err(error) => panic!("tab {id} is not seen as {state:?}: {error}"),
            }
        }
    }

    fn text(&self, id: u64) -> String {
        let tab = self.daemon.state().get_transport(id).unwrap();
        tab.tail_lines(40).join("\n")
    }

    fn is_nudged(&self, id: u64) {
        wait(&format!("a nudge for {id}"), || {
            self.text(id).contains("Please present")
        });
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        self.daemon.shutdown();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn wait(what: &str, done: impl Fn() -> bool) {
    let end = Instant::now() + PATIENCE;
    while !done() {
        assert!(Instant::now() < end, "timeout: {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn the_other_tabs_are_nudged_when_the_look_at_one_fails_again_and_again() {
    let desk = Desk::new("look", AutoNudgeEngine::default());
    let looks = Arc::new(Mutex::new(Vec::new()));
    let fails = Arc::new(AtomicU64::new(NO_TAB));
    let (seen, failing) = (Arc::clone(&looks), Arc::clone(&fails));
    desk.handle.before_due(move |id| {
        seen.lock().unwrap().push(id);
        if failing.load(Ordering::SeqCst) == id {
            panic!("a made-up failure");
        }
    });

    let broken = desk.tab("broken", QUESTION, 4);
    fails.store(broken, Ordering::SeqCst);
    for turn in 1..=3 {
        desk.turn(broken, "broken", turn);
        wait("a look", || looks.lock().unwrap().len() >= turn);
    }
    let other = desk.tab("other", QUESTION, 1);
    desk.turn(other, "other", 1);
    desk.is_nudged(other);
    // One look for each turn: nothing is tried again, and nothing waits.
    assert_eq!(*looks.lock().unwrap(), [broken, broken, broken, other]);
    let waiting = desk.handle.engine.lock().map(|engine| engine.next_due());
    assert_eq!(waiting.unwrap(), None);
    assert_eq!(desk.handle.nudge_count(broken), 0);

    // The next turn of the broken one is looked at as any other.
    fails.store(NO_TAB, Ordering::SeqCst);
    desk.turn(broken, "broken", 4);
    desk.is_nudged(broken);
    assert_eq!(desk.handle.nudge_count(broken), 1);
}

/// Fails for one text, while the lock of the engine is held.
struct Breaks;

impl QuestionClassifier for Breaks {
    fn classify(&self, text: &str) -> Decision {
        assert!(!text.contains("broken"), "a made-up failure: {text}");
        HeuristicQuestionClassifier.classify(text)
    }
}

#[test]
fn a_failure_that_holds_the_lock_stops_neither_the_nudges_nor_the_reports() {
    let desk = Desk::new("lock", AutoNudgeEngine::new(Box::new(Breaks)));
    // This one had its nudge before the failure.
    let before = desk.tab("before", QUESTION, 2);
    desk.turn(before, "before", 1);
    wait("the first nudge", || desk.handle.nudge_count(before) == 1);

    let broken = desk.tab("broken", "broken: which option do you prefer?", 2);
    desk.turn(broken, "broken", 1);
    wait("the failure", || desk.handle.engine.is_poisoned());

    // The state of a tab is told to the engine too, on another thread.
    desk.turn(broken, "broken", 2);
    desk.turn(before, "before", 2);
    let other = desk.tab("other", QUESTION, 1);
    desk.turn(other, "other", 1);
    desk.is_nudged(other);
    assert!(!desk.text(broken).contains("Please"));
    assert_eq!(desk.handle.nudge_count(broken), 0);
    // What the engine knew is still there: nobody was asked twice.
    desk.is_nudged(before);
    assert_eq!(desk.text(before).matches("Please present").count(), 1);
    assert_eq!(desk.handle.nudge_count(before), 1);

    // The switch works, and so does the end.
    desk.handle.set_enabled(false);
    assert!(!desk.handle.is_enabled());
}
