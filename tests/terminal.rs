//! Terminals running real programs. `/bin/sh` with fixed commands, so no
//! user shell configuration is involved.

#[path = "support/home.rs"]
mod home;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use home::Alone;
use rusterm::terminal::{
    CellFlags, Color, CursorShape, DefaultColors, ExitStatus, KeyboardFlags, Position, Size,
    Snapshot, SpawnError, SpawnOptions, State, Terminal,
};

/// Far above what a test needs, so a loaded machine does not fail it.
const PATIENCE: Duration = Duration::from_secs(20);

struct Run {
    terminal: Terminal,
    wakes: Receiver<()>,
}

/// `sh -c script` without the caller's environment.
fn options(script: &str) -> SpawnOptions {
    let mut options = SpawnOptions::new("/bin/sh", "/")
        .args(["-c", script])
        .env("PATH", "/usr/bin:/bin");
    options.alone();
    options
}

fn start(options: SpawnOptions) -> Run {
    let (sender, wakes) = mpsc::channel();
    let terminal = Terminal::spawn(options, move || {
        let _ = sender.send(());
    })
    .expect("spawn");
    Run { terminal, wakes }
}

fn sh(script: &str) -> Run {
    start(options(script))
}

impl Run {
    /// Wait for a screen that satisfies `done`, woken only by the terminal.
    fn wait(&self, what: &str, done: impl Fn(&Snapshot) -> bool) -> Arc<Snapshot> {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let snapshot = self.terminal.snapshot();
            if done(&snapshot) {
                return snapshot;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(
                self.wakes.recv_timeout(left).is_ok(),
                "no {what}; exit {:?}, screen:\n{}",
                snapshot.exit,
                snapshot.text()
            );
        }
    }

    fn see(&self, text: &str) -> Arc<Snapshot> {
        self.wait(text, |s| s.text().contains(text))
    }

    fn end(&self) -> Arc<Snapshot> {
        self.wait("exit", |s| s.exit.is_some())
    }

    fn input(&self, text: &str) {
        self.terminal.write(text.as_bytes()).expect("write");
    }
}

fn exists(pid: i32) -> bool {
    // SAFETY: signal 0 only checks.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// The number after `label` once the line is complete.
fn number(run: &Run, label: &str) -> i32 {
    let marker = format!("{label}=");
    let find = |s: &Snapshot| {
        // The first match can be the command line the shell echoed.
        s.text()
            .split(&marker)
            .skip(1)
            .find_map(|after| after.split_once(';')?.0.parse::<i32>().ok())
    };
    let snapshot = run.wait(label, |s| find(s).is_some());
    find(&snapshot).unwrap()
}

/// Wait until processes that rusterm did not reap itself are gone too.
fn gone(pids: &[i32]) {
    let deadline = Instant::now() + PATIENCE;
    while pids.iter().any(|&pid| exists(pid)) {
        assert!(Instant::now() < deadline, "still running: {pids:?}");
        std::thread::yield_now();
    }
}

#[test]
fn output_shows_and_the_exit_status_follows_it() {
    let run = sh("printf 'hello\\n'; exit 3");
    let screen = run.end();
    assert_eq!(screen.row_text(0), "hello");
    assert_eq!(screen.exit, Some(ExitStatus::Code(3)));
    assert_eq!(run.terminal.exit_status(), Some(ExitStatus::Code(3)));
    assert!(!ExitStatus::Code(3).success());
    // Reaped, so not even a zombie is left.
    assert!(!exists(run.terminal.pid() as i32));
    let deadline = Instant::now() + PATIENCE;
    while run.terminal.write(b"x").is_ok() {
        assert!(Instant::now() < deadline, "input still accepted");
        std::thread::yield_now();
    }
    // The last screen can still be laid out for a new window size.
    run.terminal.resize(40, 10).unwrap();
    let resized = run.terminal.snapshot();
    assert_eq!(resized.size.columns, 40);
    assert_eq!(resized.row_text(0), "hello");
}

#[test]
fn a_signal_is_reported_as_the_exit_status() {
    let run = sh("kill -TERM $$");
    assert_eq!(run.end().exit, Some(ExitStatus::Signal(15)));
}

#[test]
fn input_reaches_the_program() {
    let run = sh("read line; echo \"got:$line\"");
    run.input("你好 rusterm\r");
    run.see("got:你好 rusterm");
    assert!(run.end().exit.unwrap().success());
}

#[test]
fn the_program_starts_in_the_folder_with_a_terminal_of_its_own() {
    let folder = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("rusterm-cwd-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let mut options = options(
        "pwd -P; test -t 0 && test -t 1 && test -t 2 && echo tty-ok; \
         ps -o pid=,pgid=,tpgid= -p $$; : </dev/tty && echo ctty-ok",
    );
    options.cwd = folder.clone();
    let run = start(options.size(200, 24));
    let screen = run.end();
    std::fs::remove_dir(&folder).unwrap();

    assert_eq!(screen.row_text(0), folder.to_str().unwrap());
    assert!(screen.text().contains("tty-ok"));
    assert!(screen.text().contains("ctty-ok"));
    let ids: Vec<u32> = screen
        .row_text(2)
        .split_whitespace()
        .map(|n| n.parse().unwrap())
        .collect();
    // Its own group, and in the foreground of its own terminal.
    assert_eq!(ids, [run.terminal.pid(); 3]);
}

#[test]
fn the_environment_is_what_the_caller_gave() {
    let script = "echo \"$TERM $COLORTERM $TERM_PROGRAM $LC_CTYPE [$HOME] [$MINE]\"; \
                  tput colors";
    let run = start(options(script).env("MINE", "a b").env("HOME", "/mine"));
    let screen = run.end();
    assert_eq!(
        screen.row_text(0),
        "xterm-256color truecolor rusterm UTF-8 [/mine] [a b]"
    );
    assert_eq!(screen.row_text(1), "256");

    // Nothing of the environment of the test is in it.
    let run = start(options("env | cut -d= -f1 | xargs").size(200, 24));
    let names = run.end().row_text(0);
    let names: BTreeSet<&str> = names.split_whitespace().collect();
    let given = [
        "PATH",
        "HOME",
        "HISTFILE",
        "RUSTERM_TEST_HOME",
        "__CF_USER_TEXT_ENCODING",
    ];
    let of_a_tab = [
        "TERM",
        "COLORTERM",
        "TERM_PROGRAM",
        "TERM_PROGRAM_VERSION",
        "LC_CTYPE",
        "LC_TERMINAL",
        "LC_TERMINAL_VERSION",
        "PWD",
    ];
    let of_the_shell = ["SHLVL", "_"];
    let all = given.iter().chain(&of_a_tab).chain(&of_the_shell);
    assert_eq!(names, all.copied().collect());

    let run = start(options("echo \"$TERM\"").env("TERM", "vt100"));
    assert_eq!(run.end().row_text(0), "vt100");

    let run = start(SpawnOptions::new("/bin/sh", "/").args(["-c", "echo \"[$HOME]\""]));
    let home = std::env::var("HOME").unwrap();
    assert_eq!(run.end().row_text(0), format!("[{home}]"));
}

#[test]
fn spawn_errors_name_the_problem() {
    let error = Terminal::spawn(SpawnOptions::new("/bin/sh", "/no/such/folder"), || {});
    assert!(matches!(error, Err(SpawnError::Folder(path)) if path == Path::new("/no/such/folder")));

    let error = Terminal::spawn(SpawnOptions::new("/no/such/program", "/"), || {}).unwrap_err();
    assert!(matches!(&error, SpawnError::Start { program, .. }
        if program == &PathBuf::from("/no/such/program")));
    assert!(error.to_string().contains("/no/such/program"));
}

#[test]
fn resize_changes_the_pty_and_the_grid() {
    let run = start(options("stty size; read x; stty size").size(80, 24));
    run.see("24 80");
    run.terminal.resize(100, 30).unwrap();
    let screen = run.terminal.snapshot();
    assert_eq!(
        screen.size,
        Size {
            columns: 100,
            rows: 30
        }
    );
    assert_eq!(screen.cells.len(), 3000);
    run.input("\r");
    run.see("30 100");

    run.terminal.resize(0, 0).unwrap();
    assert_eq!(
        run.terminal.snapshot().size,
        Size {
            columns: 2,
            rows: 1
        }
    );
}

#[test]
fn the_program_is_told_about_a_resize() {
    let run = sh("trap 'stty size; exit 0' WINCH; echo ready; while :; do sleep 0.05; done");
    run.see("ready");
    run.terminal.resize(90, 20).unwrap();
    run.see("20 90");
}

#[test]
fn colors_and_attributes_reach_the_cells() {
    let run = sh(concat!(
        "printf '\\033[31;44mA\\033[0m\\033[92mB\\033[0m\\033[38;5;208mC\\033[0m",
        "\\033[38;2;1;2;3;48;2;4;5;6mD\\033[0m\\033[1;4;7mE\\033[0m",
        "\\033[2;3;9mF\\033[0mG\\n'"
    ));
    let screen = run.end();
    assert_eq!(screen.row_text(0), "ABCDEFG");
    let cells = screen.row(0);
    let colors = |i: usize| (cells[i].foreground, cells[i].background);
    assert_eq!(colors(0), (Color::Indexed(1), Color::Indexed(4)));
    assert_eq!(colors(1), (Color::Indexed(10), Color::Default));
    assert_eq!(colors(2), (Color::Indexed(208), Color::Default));
    assert_eq!(colors(3), (Color::Rgb(1, 2, 3), Color::Rgb(4, 5, 6)));
    assert_eq!(
        cells[4].flags,
        CellFlags::BOLD | CellFlags::UNDERLINE | CellFlags::INVERSE
    );
    assert_eq!(
        cells[5].flags,
        CellFlags::DIM | CellFlags::ITALIC | CellFlags::STRIKETHROUGH
    );
    assert_eq!(cells[6].flags, CellFlags::NONE);
    assert_eq!(colors(6), (Color::Default, Color::Default));
}

#[test]
fn a_chinese_character_takes_two_columns() {
    let run = sh("printf '中文a'; read x");
    let screen = run.see("中文a");
    let cells = screen.row(0);
    let characters: Vec<char> = cells[..5].iter().map(|c| c.character).collect();
    assert_eq!(characters, ['中', '\0', '文', '\0', 'a']);
    assert!(cells[0].flags.contains(CellFlags::WIDE));
    assert!(!cells[1].flags.contains(CellFlags::WIDE));
    assert_eq!(screen.cursor.map(|c| (c.column, c.row)), Some((5, 0)));
}

#[test]
fn the_alternate_screen_is_entered_and_left() {
    let run = sh(concat!(
        "printf 'first\\n\\033[?1049h\\033[Hsecond'; read x; ",
        "printf '\\033[?1049l'; read x"
    ));
    let inside = run.see("second");
    assert!(inside.alternate_screen);
    assert!(!inside.text().contains("first"));
    run.input("\r");
    let outside = run.wait("main screen", |s| !s.alternate_screen);
    assert!(outside.text().contains("first"));
    assert!(!outside.text().contains("second"));
}

#[test]
fn cursor_modes_title_and_bell() {
    let run = sh(concat!(
        "printf '\\033]2;我的標題\\007\\007\\033[?2004h\\033[?1h\\033[6 q\\033[3;5Hhere'; ",
        "read x; printf '\\033[?2004l\\033[?1l\\033[?25l\\ngone'; read x"
    ));
    let screen = run.see("here");
    assert_eq!(screen.title.as_deref(), Some("我的標題"));
    assert_eq!(screen.bells, 1);
    assert!(screen.bracketed_paste);
    assert!(screen.application_cursor);
    let cursor = screen.cursor.expect("a cursor");
    assert_eq!((cursor.column, cursor.row), (8, 2));
    assert_eq!(cursor.shape, CursorShape::Bar);
    assert!(!cursor.blinking);

    run.input("\r");
    let screen = run.see("gone");
    assert!(!screen.bracketed_paste);
    assert!(!screen.application_cursor);
    assert_eq!(screen.cursor, None);
}

#[test]
fn a_cursor_position_query_is_answered() {
    let run = sh(concat!(
        "stty raw -echo; printf '\\033[2;3H\\033[6n'; ",
        "reply=$(dd bs=1 count=6 2>/dev/null); stty sane; ",
        "printf '\\nreply=%s;' \"$(printf %s \"$reply\" | od -An -c | tr -d ' ')\""
    ));
    run.see("reply=033[2;3R;");
}

#[test]
fn scrollback_is_bounded_and_can_be_viewed() {
    let mut options = options("i=1; while [ $i -le 100 ]; do echo line$i; i=$((i+1)); done");
    options.rows = 10;
    options.scrollback = 20;
    let run = start(options);
    let bottom = run.end();
    assert_eq!(bottom.history, 20);
    assert_eq!(bottom.row_text(8), "line100");

    run.terminal.scroll(1000);
    let top = run.terminal.snapshot();
    assert_eq!(top.scroll_offset, 20);
    assert_eq!(top.row_text(0), "line72");
    assert_eq!(top.cursor, None);

    run.terminal.scroll_to_bottom();
    assert_eq!(*run.terminal.snapshot(), *bottom);
}

#[test]
fn a_view_that_is_scrolled_up_stays_while_a_part_of_the_screen_scrolls() {
    // A file says when to go on: a key would move the view itself.
    let go_on = PathBuf::from(format!("/tmp/hg-part-{}", std::process::id()));
    let _ = std::fs::remove_file(&go_on);
    let mut options = options(concat!(
        "i=1; while [ $i -le 15 ]; do echo line$i; i=$((i+1)); done; printf '\\033]0;ready\\007'; ",
        "until [ -e \"$GO_ON\" ]; do sleep 0.02; done; printf '\\033[3;8r\\033[8;1H'; ",
        "i=1; while [ $i -le 2000 ]; do echo part$i; i=$((i+1)); done; ",
        "printf '\\033]0;done\\007'; read x"
    ))
    .env("GO_ON", &go_on);
    options.rows = 10;
    let run = start(options);
    run.wait("ready", |s| s.title.as_deref() == Some("ready"));
    run.terminal.scroll(2);
    let before = run.terminal.snapshot();
    assert_eq!((before.history, before.scroll_offset), (6, 2));
    std::fs::write(&go_on, "").unwrap();
    let after = run.wait("the end", |s| s.title.as_deref() == Some("done"));
    let _ = std::fs::remove_file(&go_on);
    assert_eq!((after.history, after.scroll_offset), (6, 2));
    assert_eq!(after.row_text(0), before.row_text(0));
    assert_eq!(after.row_text(1), before.row_text(1));
}

#[test]
fn an_unfinished_synchronized_update_is_shown_after_its_time_limit() {
    let run = sh("printf '\\033[?2026hheld'; read x");
    run.see("held");
}

#[test]
fn a_flood_of_output_neither_blocks_nor_piles_up_wakes() {
    let run = sh("yes 'abcdefghij klmnopqrst' | head -n 200000; echo the-end");
    // Nothing takes a snapshot, so however much arrives there is one wake.
    run.wakes.recv_timeout(PATIENCE).expect("a wake");
    let deadline = Instant::now() + PATIENCE;
    while run.terminal.exit_status().is_none() {
        assert!(Instant::now() < deadline, "the flood did not finish");
        std::thread::yield_now();
    }
    assert_eq!(run.wakes.try_iter().count(), 0);
    let screen = run.terminal.snapshot();
    assert!(screen.text().contains("the-end"));
    assert_eq!(screen.history, 10_000);
    // Unchanged screens are the same allocation.
    assert!(Arc::ptr_eq(&screen, &run.terminal.snapshot()));
}

#[test]
fn the_screen_stays_usable_while_output_never_stops() {
    let run = start(options("exec yes").size(250, 70));
    run.see("y");
    for round in 0..50 {
        run.wakes.recv_timeout(PATIENCE).expect("a wake");
        let screen = run.terminal.snapshot();
        let Size { columns, rows } = screen.size;
        assert_eq!(rows, 70);
        assert_eq!(screen.cells.len(), usize::from(columns) * 70);
        run.terminal.resize(250 - round % 2, 70).unwrap();
    }
    let pid = run.terminal.pid() as i32;
    drop(run);
    assert!(!exists(pid));
}

#[test]
fn input_is_refused_when_the_program_reads_none_of_it() {
    let run = sh("stty raw -echo; echo ready; exec sleep 100");
    run.see("ready");
    let chunk = vec![b'x'; 1024 * 1024];
    let refused = (0..32).find_map(|_| run.terminal.write(&chunk).err());
    assert_eq!(
        refused.map(|e| e.kind()),
        Some(std::io::ErrorKind::WouldBlock)
    );
}

#[test]
fn a_large_input_arrives_whole() {
    let run = sh("stty raw -echo; echo ready; head -c 1000000 | wc -c");
    run.see("ready");
    run.terminal.write(&vec![b'x'; 1_000_000]).unwrap();
    run.see("1000000");
}

#[test]
fn dropping_ends_the_program_and_what_it_started() {
    let run = sh("sleep 100 & echo \"child=$!;\"; wait");
    let child = number(&run, "child");
    let shell = run.terminal.pid() as i32;
    assert!(exists(shell) && exists(child));
    drop(run);
    assert!(!exists(shell), "the program is reaped");
    gone(&[child]);
}

#[test]
fn dropping_kills_a_program_that_ignores_the_hangup() {
    let run = sh("trap '' HUP TERM; sleep 100 & echo \"child=$!;\"; wait; sleep 100");
    let child = number(&run, "child");
    let shell = run.terminal.pid() as i32;
    let started = Instant::now();
    drop(run);
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(!exists(shell));
    gone(&[child]);
}

#[test]
fn dropping_ends_the_foreground_job_of_an_interactive_shell() {
    let mut options = options("").env("PS1", "$ ");
    options.args = vec!["-i".into()];
    let run = start(options);
    // Job control gives this command a process group of its own.
    run.input("sh -c 'echo \"job=$$;\"; exec sleep 100'\r");
    let job = number(&run, "job");
    let shell = run.terminal.pid() as i32;
    // SAFETY: a plain system call.
    assert_ne!(unsafe { libc::getpgid(job) }, shell);
    drop(run);
    assert!(!exists(shell));
    gone(&[job]);
}

#[test]
fn dropping_ends_a_foreground_job_whose_group_leader_has_ended() {
    let mut options = options("").env("PS1", "$ ");
    options.args = vec!["-i".into()];
    let run = start(options);
    // The job's group is named after `true`, which ends at once. What stays
    // ignores SIGHUP, so only a signal from rusterm ends it.
    run.input("true | sh -c 'trap \"\" HUP; echo \"member=$$;\"; exec sleep 100'\r");
    let member = number(&run, "member");
    // SAFETY: plain system calls.
    let group = unsafe { libc::getpgid(member) };
    assert!(group > 1 && group != member && group != run.terminal.pid() as i32);
    let deadline = Instant::now() + PATIENCE;
    while exists(group) {
        assert!(Instant::now() < deadline, "the group leader is still there");
        std::thread::yield_now();
    }
    drop(run);
    gone(&[member]);
}

#[test]
fn closing_many_terminals_leaves_nothing_behind() {
    let runs: Vec<Run> = (0..8).map(|_| sh("echo ready; exec cat")).collect();
    let pids: Vec<i32> = runs.iter().map(|r| r.terminal.pid() as i32).collect();
    for run in &runs {
        run.see("ready");
    }
    drop(runs);
    assert!(pids.iter().all(|&pid| !exists(pid)));
}

#[test]
fn color_queries_get_the_colors_of_the_screen() {
    let script = "stty -echo -icanon min 1; printf '\\033]11;?\\007'; \
                  dd bs=1 count=24 2>/dev/null | cat -v";
    let mut options = options(script);
    options.colors = Some(DefaultColors {
        foreground: (0xe2, 0xe2, 0xe6),
        background: (0x0c, 0x0e, 0x11),
    });
    start(options).see("]11;rgb:0c0c/0e0e/1111^G");
}

#[test]
fn text_between_two_cells_reads_the_history_too() {
    let run = sh("i=0; while [ $i -lt 40 ]; do echo line-$i; i=$((i+1)); done; echo end");
    let screen = run.end();
    assert!(screen.history > 0);
    let at = |line, column| Position { line, column };
    assert_eq!(
        run.terminal.text_between(at(0, 0), at(1, 5)),
        "line-0\nline-1"
    );
}

#[test]
fn a_program_that_ends_at_once_is_still_reported() {
    for _ in 0..30 {
        let run = start(SpawnOptions::new("/usr/bin/true", "/"));
        assert_eq!(run.end().exit, Some(ExitStatus::Code(0)));
    }
}

/// Reads what the terminal answers, and shows it with ESC as `^[`. The line
/// ends with the answer to `CSI c`, which every terminal gives.
fn answers(queries: &str) -> String {
    let run = sh(&format!(
        "stty raw -echo; {queries}; \
         answer=$(while c=$(dd bs=1 count=1 2>/dev/null); do printf %s \"$c\"; \
         [ \"$c\" = c ] && break; done); \
         printf %s \"$answer\" | cat -v; sleep 30"
    ));
    let screen = run.wait("answers", |s| s.row_text(0).trim_end().ends_with('c'));
    screen.row_text(0).trim_end().to_owned()
}

#[test]
fn the_status_query_is_answered_before_the_attributes_query_after_it() {
    let status = "^[]7501;?^[\\";
    // In one write, and so in one read, and in two.
    for queries in [
        "printf '\\033]7501;?\\033\\\\\\033[c'",
        "printf '\\033]7501;?\\007'; sleep 0.1; printf '\\033[c'",
    ] {
        let answers = answers(queries);
        assert!(answers.starts_with(&format!("{status}^[[?")), "{answers:?}");
    }
    // Only the query is answered, and nothing of a report comes back.
    let answers = answers("printf '\\033]7501;state=done:app=x\\007\\033[c'");
    assert!(answers.starts_with("^[[?"), "{answers:?}");
}

#[test]
fn the_status_query_keeps_its_place_in_a_synchronized_update() {
    let answers = answers("printf '\\033[?2026h\\033]7501;?\\007\\033[c\\033[?2026l'");
    assert!(answers.starts_with("^[]7501;?^[\\^[[?"), "{answers:?}");
}

/// Sends `body` in a report.
fn report(body: &str) -> String {
    format!("printf '\\033]7501;{body}\\007'")
}

impl Run {
    /// Waits until `marker` shows, and returns the state reported then.
    fn state_at(&self, marker: &str) -> Option<State> {
        self.see(marker);
        self.terminal.program_status().map(|status| status.state)
    }
}

#[test]
fn a_prompt_mark_ends_unfinished_records_and_a_full_reset_ends_all() {
    let working = report("state=working:id=a");
    let done = report("state=done:id=b");
    let run = sh(&format!(
        "{working}; echo one; read x; \
         printf '\\033]133;A\\007'; echo two; read x; \
         {done}; printf '\\033]133;A\\007\\033[!p'; echo three; read x; \
         printf '\\033c'; echo four; read x"
    ));
    assert_eq!(run.state_at("one"), Some(State::Working));
    run.input("\n");
    assert_eq!(run.state_at("two"), None);
    run.input("\n");
    assert_eq!(run.state_at("three"), Some(State::Done));
    run.input("\n");
    assert_eq!(run.state_at("four"), None);
}

#[test]
fn the_end_of_the_program_keeps_only_its_results() {
    let blocked = report("state=blocked:id=a");
    let failed = report("state=error:id=b");
    let run = sh(&format!("{blocked}; {failed}"));
    run.end();
    let status = run.terminal.program_status().expect("a result");
    assert_eq!(status.state, State::Error);
}

#[test]
fn the_records_of_a_job_that_was_killed_go_away() {
    // With job control the inner shell is a job of its own.
    let working = report("state=working").replace('\\', "\\\\");
    let run = sh(&format!(
        "set -m; /bin/sh -c \"{working}; echo 'pid='\\$\\$';'; exec sleep 30\"; \
         echo back; read x"
    ));
    let job = number(&run, "pid");
    assert_eq!(run.state_at("pid="), Some(State::Working));
    // SAFETY: the process that this test started.
    unsafe { libc::kill(job, libc::SIGKILL) };
    assert_eq!(run.state_at("back"), None);
}

#[test]
fn the_program_is_told_the_folder_it_starts_in() {
    // `awk` is not a shell, so it says what it was given. It then waits for a
    // line, so it does not end with its output on the way. This process has a
    // PWD of its own, which is not the folder of the program.
    let says = || {
        SpawnOptions::new("/usr/bin/awk", "/usr/share")
            .args([r#"BEGIN { print ENVIRON["PWD"]; getline }"#])
    };
    start(says()).see("/usr/share");
    start(says().env("PWD", "/as/given")).see("/as/given");
}

#[test]
fn a_background_job_that_holds_the_terminal_does_not_keep_it_open() {
    // The job ignores the hangup that the end of the program sends it.
    let run = sh("trap '' HUP; sleep 30 & printf 'pid=%s;\\nlast' $!");
    let job = number(&run, "pid");
    let started = Instant::now();
    let screen = run.end();
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "waited for the job"
    );
    assert_eq!(screen.row_text(1), "last");
    // SAFETY: the process that this test started.
    unsafe { libc::kill(job, libc::SIGKILL) };
    gone(&[job]);
}

#[test]
fn kitty_keyboard_protocol_query_push_pop_set_and_ris_reset() {
    let run = sh(concat!(
        "stty raw -echo; ",
        "ask() { printf '\\033[?u'; r=$(dd bs=1 count=5 2>/dev/null); ",
        "printf '%s=' \"$1\"; printf %s \"$r\" | od -An -c | tr -d ' \\n'; printf ';\\r\\n'; }; ",
        "ask init; ",
        "printf '\\033[>1u'; ask push1; ",
        "printf '\\033[>9u'; ask push9; ",
        "printf '\\033[<u'; ask pop1; ",
        "printf '\\033[=3;2u'; ask or3; ",
        "printf '\\033[=2;3u'; ask clear2; ",
        "printf '\\033[=0;1u'; ask zero; ",
        "printf '\\033[>1u'; echo pre-ris; dd bs=1 count=1 >/dev/null 2>&1; ",
        "printf '\\033c'; ask ris; ",
        "stty sane; echo done; read x"
    ));
    let before_ris = run.see("pre-ris");
    let text = before_ris.text();
    for expected in [
        "init=033[?0u;",
        "push1=033[?1u;",
        "push9=033[?9u;",
        "pop1=033[?1u;",
        "or3=033[?3u;",
        "clear2=033[?1u;",
        "zero=033[?0u;",
    ] {
        assert!(text.contains(expected), "missing {expected} in:\n{text}");
    }
    assert_eq!(before_ris.keyboard_flags, KeyboardFlags::DISAMBIGUATE);

    run.input("\r");
    let after_ris = run.see("done");
    let after_text = after_ris.text();
    assert!(
        after_text.contains("ris=033[?0u;"),
        "missing ris=033[?0u; in:\n{after_text}"
    );
    assert_eq!(after_ris.keyboard_flags, KeyboardFlags::NONE);
}

#[test]
fn kitty_keyboard_protocol_resets_on_alt_screen_exit_prompt_and_job_exit() {
    // 1. Alternate screen isolation and cleanup on exit, plus OSC 133;A reset.
    let run = sh(concat!(
        "printf '\\033[>1u'; echo main1; read a; ",
        "printf '\\033[?1049h'; echo alt0; read b; ",
        "printf '\\033[>3u'; echo alt3; read c; ",
        "printf '\\033[?1049l'; echo back1; read d; ",
        "printf '\\033[?1049h'; echo alt_clean; read e; ",
        "printf '\\033[?1049l\\033]133;A\\033\\\\'; echo prompt0; read f"
    ));
    assert_eq!(run.see("main1").keyboard_flags, KeyboardFlags::DISAMBIGUATE);
    run.input("\r");
    assert_eq!(run.see("alt0").keyboard_flags, KeyboardFlags::NONE);
    run.input("\r");
    assert_eq!(
        run.see("alt3").keyboard_flags,
        KeyboardFlags::DISAMBIGUATE | KeyboardFlags::REPORT_EVENTS
    );
    run.input("\r");
    assert_eq!(run.see("back1").keyboard_flags, KeyboardFlags::DISAMBIGUATE);
    run.input("\r");
    assert_eq!(run.see("alt_clean").keyboard_flags, KeyboardFlags::NONE);
    run.input("\r");
    assert_eq!(run.see("prompt0").keyboard_flags, KeyboardFlags::NONE);
    run.input("\r");

    // 2. Foreground job that crashes/exits without popping does not leak flags.
    let run = sh(concat!(
        "set -m; /bin/sh -c \"printf '\\033[>1u'; echo job-on; read x\"; ",
        "echo job-gone; read y"
    ));
    assert_eq!(
        run.see("job-on").keyboard_flags,
        KeyboardFlags::DISAMBIGUATE
    );
    run.input("\r");
    assert_eq!(run.see("job-gone").keyboard_flags, KeyboardFlags::NONE);
}
