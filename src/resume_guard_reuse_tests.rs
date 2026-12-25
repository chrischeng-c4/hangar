//! The id of a killed Claude goes to another process between the read of the
//! session files and that of the process table (#332). The processes are made
//! up, with ids that no Mac gives, so each id is free when the files are read.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::tests::{moved, said, Home};
use super::{Answer, Guard};
use crate::claude_session::{process_start, Live, Processes};

const PID: u32 = 300_201;
const OTHER_PID: u32 = 300_202;
/// A second in 2023, and one long after it.
const THEN: i64 = 1_700_000_000;
const LATER: i64 = 1_800_000_000;

/// What a process answers. `None` and no arguments are no answer.
#[derive(Clone, Default)]
struct Made {
    args: Vec<String>,
    cwd: Option<PathBuf>,
    start: Option<i64>,
}

/// The processes of the moment when the table is read.
#[derive(Default)]
struct Table {
    made: HashMap<u32, Made>,
    /// The process ends when its start was asked once.
    ends: bool,
    tables: AtomicUsize,
    asked: Mutex<Vec<u32>>,
}

impl Processes for Table {
    fn table(&self) -> Vec<(u32, u32)> {
        self.tables.fetch_add(1, Ordering::SeqCst);
        let made = self.made.keys().map(|&pid| (pid, 1));
        std::iter::once((1, 0)).chain(made).collect()
    }
    fn args(&self, pid: u32) -> Vec<String> {
        self.made
            .get(&pid)
            .map_or_else(Vec::new, |p| p.args.clone())
    }
    fn cwd(&self, pid: u32) -> Option<PathBuf> {
        self.made.get(&pid)?.cwd.clone().filter(|_| !self.ended())
    }
    fn start(&self, pid: u32) -> Option<i64> {
        let ended = self.ended();
        self.asked.lock().unwrap().push(pid);
        self.made.get(&pid)?.start.filter(|_| !ended)
    }
}

impl Table {
    fn ended(&self) -> bool {
        self.ends && !self.asked.lock().unwrap().is_empty()
    }
}

fn made(args: &[&str], cwd: Option<&str>, start: Option<i64>) -> Made {
    Made {
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        cwd: cwd.map(PathBuf::from),
        start,
    }
}

/// The conversations `x` and `y`, and what the Claude with the id `PID` left:
/// a file that says `y`, with `more` in it, and that it started at `THEN`.
fn left(more: &str) -> Home {
    let home = Home::new();
    home.said("x");
    home.said("y");
    file(&home, PID, &format!(r#""sessionId":"y"{more}"#), THEN);
    home
}

fn file(home: &Home, pid: u32, fields: &str, start: i64) {
    let start = crate::old_install::ps_time(u64::try_from(start).unwrap() * 1_000_000);
    let path = home.config("default").join(format!("sessions/{pid}.json"));
    fs::write(path, format!(r#"{{{fields},"procStart":"{start}"}}"#)).unwrap();
}

/// A guard for which `PID` is the process `now` when the table is read.
fn guard(home: &Home, now: Made) -> Guard {
    guard_of(home, [(PID, now)]).0
}

fn guard_of(home: &Home, now: impl IntoIterator<Item = (u32, Made)>) -> (Guard, Arc<Table>) {
    let table = Arc::new(Table {
        made: now.into_iter().collect(),
        ..Table::default()
    });
    let configs = vec![home.config("default")];
    (Guard::new(configs, table.clone()), table)
}

fn is_free(answer: &Answer) -> bool {
    matches!(answer, Answer::Free(_))
}

#[test]
fn a_resume_with_the_id_of_a_killed_claude_is_held() {
    let home = left("");
    let now = made(&["claude", "--resume", "x"], Some("/p"), Some(LATER));
    assert_eq!(guard(&home, now).ask("x"), Answer::Held);
}

#[test]
fn a_resume_by_name_with_the_id_of_a_killed_claude_is_unknown() {
    let home = left("");
    let args = ["claude", "--resume", "some words"];
    let now = made(&args, Some("/p"), Some(LATER));
    assert_eq!(guard(&home, now).ask("x"), Answer::Unknown);
    // Of another project, it does not matter.
    let now = made(&args, Some("/q"), Some(LATER));
    assert!(is_free(&guard(&home, now).ask("x")));
}

#[test]
fn a_terminal_attached_with_the_id_of_a_killed_claude_is_not_hidden() {
    let home = left("");
    let now = made(&["claude", "attach", "j1"], Some("/p"), Some(LATER));
    // Its job has no file that can be found, so it cannot be told.
    assert_eq!(guard(&home, now.clone()).ask("x"), Answer::Unknown);
    // With its job it can.
    let job = r#""sessionId":"x","kind":"bg","jobId":"j1""#;
    file(&home, OTHER_PID, job, THEN);
    let runs = made(&["claude"], Some("/p"), Some(THEN));
    let (mut guard, _) = guard_of(&home, [(PID, now), (OTHER_PID, runs)]);
    assert_eq!(guard.ask("x"), Answer::Held);
    assert_eq!(guard.job.as_ref().unwrap().0, "j1");
    // The terminal shows that job, so it leaves no doubt about another one.
    assert!(is_free(&guard.ask("y")));
}

#[test]
fn a_file_that_another_process_wrote_holds_nothing() {
    let home = left("");
    let shell = made(&["zsh"], Some("/p"), Some(LATER));
    assert!(is_free(&guard(&home, shell).ask("y")));
    // Also when its conversation could not be told.
    let home = left("");
    home.unknown("y");
    let shell = made(&["zsh"], Some("/p"), Some(LATER));
    assert!(is_free(&guard(&home, shell).ask("x")));
}

#[test]
fn a_job_whose_id_another_process_has_is_no_job() {
    let home = left(r#","kind":"bg","jobId":"j1""#);
    let shell = made(&["zsh"], Some("/p"), Some(LATER));
    let mut guard = guard(&home, shell);
    assert!(!guard.runs_in_background("y"));
    assert!(is_free(&guard.ask("y")));
    assert!(guard.job.is_none());
}

#[test]
fn a_process_whose_start_is_not_known_does_not_hide_its_arguments() {
    let home = left("");
    for (args, x) in [
        (vec!["claude", "--resume", "x"], Answer::Held),
        (vec!["claude", "attach", "j1"], Answer::Unknown),
        (vec!["claude", "--resume", "some words"], Answer::Unknown),
    ] {
        let now = made(&args, Some("/p"), None);
        assert_eq!(guard(&home, now.clone()).ask("x"), x, "{args:?}");
        // The file can be its own all the same.
        assert_eq!(guard(&home, now).ask("y"), Answer::Held, "{args:?}");
    }
}

#[test]
fn a_living_process_whose_arguments_cannot_be_read_is_never_free() {
    let home = left("");
    for start in [Some(LATER), None] {
        let now = made(&[], Some("/p"), start);
        assert_eq!(guard(&home, now).ask("x"), Answer::Unknown, "{start:?}");
        let now = made(&[], Some("/q"), start);
        assert!(is_free(&guard(&home, now).ask("x")), "{start:?}");
    }
    // It says when it started, so it lives, and its folder is not known.
    let now = made(&[], None, Some(LATER));
    assert_eq!(guard(&home, now).ask("x"), Answer::Unknown);
}

/// A Claude that ends while the guard looks stops no other resume.
#[test]
fn a_process_that_answers_nothing_has_ended() {
    let home = left("");
    let mut guard = guard(&home, Made::default());
    assert!(is_free(&guard.ask("x")));
    assert_eq!(guard.ask("y"), Answer::Held, "until the next look");
}

#[test]
fn another_process_that_ends_during_the_look_leaves_no_doubt() {
    let home = left("");
    let table = Arc::new(Table {
        made: HashMap::from([(PID, made(&[], Some("/p"), Some(LATER)))]),
        ends: true,
        ..Table::default()
    });
    let mut guard = Guard::new(vec![home.config("default")], table);
    assert!(is_free(&guard.ask("x")));
    assert!(is_free(&guard.ask("y")));
}

/// As before.
#[test]
fn a_claude_with_its_own_file_holds_its_conversation_and_no_other() {
    let home = left("");
    // It went on to `y` by `/clear`, so its arguments say nothing any more.
    let now = made(&["claude", "--resume", "x"], Some("/p"), Some(THEN));
    let mut guard = guard(&home, now);
    assert_eq!(guard.ask("y"), Answer::Held);
    assert!(guard.job.is_none());
    assert!(is_free(&guard.ask("x")));
}

/// As before.
#[test]
fn a_job_with_its_own_file_is_found_with_its_id() {
    let home = left(r#","kind":"bg","jobId":"j1""#);
    home.write("default", "x", &[said("user"), moved("x", "y")]);
    let now = made(&["claude"], Some("/q"), Some(THEN));
    let mut guard = guard(&home, now);
    assert!(guard.runs_in_background("x"));
    assert_eq!(guard.ask("x"), Answer::Held);
    assert_eq!(guard.job.unwrap().0, "j1");
}

#[test]
fn a_file_is_judged_in_each_folder_of_its_own() {
    let home = left("");
    // The old folder has a file of the process that runs now.
    let old = home.root.join("old");
    fs::create_dir_all(old.join("sessions")).unwrap();
    let start = crate::old_install::ps_time(u64::try_from(LATER).unwrap() * 1_000_000);
    let body = format!(r#"{{"sessionId":"x","procStart":"{start}"}}"#);
    fs::write(old.join(format!("sessions/{PID}.json")), body).unwrap();
    let table = Arc::new(Table {
        made: HashMap::from([(PID, made(&["claude"], Some("/p"), Some(LATER)))]),
        ..Table::default()
    });
    let mut guard = Guard::new(vec![home.config("default"), old], table.clone());
    assert_eq!(guard.ask("x"), Answer::Held);
    assert!(is_free(&guard.ask("y")));
    // One answer for both folders.
    assert_eq!(*table.asked.lock().unwrap(), [PID]);
}

#[test]
fn a_look_reads_one_table_and_asks_only_processes_with_a_file() {
    let home = left("");
    // One whose process is gone is not asked either.
    file(&home, 300_203, r#""sessionId":"gone""#, THEN);
    let claude = made(&["claude"], Some("/p"), Some(THEN));
    let shell = made(&["zsh"], Some("/p"), Some(THEN));
    let (mut guard, table) = guard_of(&home, [(PID, claude), (OTHER_PID, shell)]);
    for id in ["x", "y", "x"] {
        guard.ask(id);
    }
    assert_eq!(table.tables.load(Ordering::SeqCst), 1);
    assert_eq!(*table.asked.lock().unwrap(), [PID]);
}

#[test]
fn the_start_of_a_process_of_this_mac_is_asked() {
    let own = std::process::id();
    assert_eq!(Live.start(own), process_start(own));
    assert!(Live.start(own).is_some_and(|start| start > 0));
    assert_eq!(Live.start(PID), None);
}
