//! A command whose answer is late, comes in pieces or never comes (#354). The
//! window is a stand-in on a socket, or the real one that nobody serves. No
//! test needs load or waits for the real limits.

mod support;

use std::io::{BufRead, BufReader, Cursor, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use rusterm::control::{use_limits, Limits};
use serde_json::{json, Value};
use support::slow_app::{empty_home, wait, App};
use support::slow_daemon::Cut;
use support::PATIENCE;

const LONG: Duration = Duration::from_secs(60);
/// The caller gives up soon.
const SOON: Limits = Limits {
    window: LONG,
    still_waiting: LONG,
    caller: Duration::from_millis(300),
    tool: Duration::from_millis(300),
};
/// The caller says soon that it still waits, and does not give up.
const PATIENT: Limits = Limits {
    window: LONG,
    still_waiting: Duration::from_millis(50),
    caller: LONG,
    tool: LONG,
};
/// Nothing is late.
const PROMPT: Limits = Limits {
    window: LONG,
    still_waiting: LONG,
    caller: LONG,
    tool: LONG,
};

/// A window that does with the first connection what the test says.
struct StandIn(PathBuf);

impl StandIn {
    fn new(act: impl FnOnce(UnixStream) + Send + 'static) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = PathBuf::from(format!("/tmp/rt-late-{}-{n}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).expect("a socket");
        std::thread::spawn(move || act(listener.accept().expect("a caller").0));
        Self(path)
    }

    /// Reads the request first.
    fn reads(act: impl FnOnce(UnixStream) + Send + 'static) -> Self {
        Self::new(move |stream| {
            let mut line = String::new();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            reader.read_line(&mut line).expect("a request");
            act(stream);
        })
    }

    fn says(answer: impl Into<String>) -> Self {
        let answer = answer.into();
        Self::reads(move |mut stream| {
            let _ = stream.write_all(answer.as_bytes());
        })
    }

    fn never() -> Self {
        Self::reads(until_the_caller_leaves)
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn until_the_caller_leaves(mut stream: UnixStream) {
    let _ = stream.read(&mut [0]);
}

fn done(result: Value) -> String {
    format!("{}\n", json!({"id": 1, "ok": true, "result": result}))
}

fn refused(error: &str, outcome: Option<&str>) -> String {
    let mut answer = json!({"id": 1, "ok": false, "error": error});
    if let Some(outcome) = outcome {
        answer["outcome"] = outcome.into();
    }
    format!("{answer}\n")
}

#[derive(Debug)]
struct Ran {
    code: i32,
    out: String,
    err: String,
}

impl Ran {
    fn json(&self) -> Value {
        serde_json::from_str(&self.out).unwrap_or_else(|e| panic!("{e}: {self:?}"))
    }

    /// The case "not known", with how to look.
    fn is_unknown(&self, look: &[&str]) {
        assert_eq!(self.code, 3, "{self:?}");
        assert!(self.err.starts_with("error: "), "{self:?}");
        self.is_plain();
        for part in look {
            assert!(self.err.contains(part), "no {part}: {self:?}");
        }
    }

    fn is_not_done(&self) {
        assert_eq!(self.code, 1, "{self:?}");
        assert_eq!(self.out, "", "as before");
        assert!(self.err.starts_with("error: "), "{self:?}");
        self.is_plain();
    }

    fn is_plain(&self) {
        assert!(!self.err.contains("os error"), "{self:?}");
    }
}

/// `rusterm` with these arguments, in this process.
fn run(socket: &Path, limits: Limits, args: &[&str]) -> Ran {
    use_limits(limits);
    let args: Vec<String> = std::iter::once(&"rusterm")
        .chain(args)
        .map(|arg| (*arg).to_owned())
        .collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = rusterm::cli::run_with_io(&args, socket, None, &mut out, &mut err);
    Ran {
        code: code.expect("a command"),
        out: String::from_utf8(out).unwrap(),
        err: String::from_utf8(err).unwrap(),
    }
}

/// The result of an MCP tool.
fn tool(socket: &Path, limits: Limits, name: &str, arguments: Value) -> Value {
    use_limits(limits);
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": name, "arguments": arguments}});
    let mut out = Vec::new();
    rusterm::mcp::serve_io(Cursor::new(format!("{call}\n")), &mut out, socket).expect("mcp");
    let answer: Value = serde_json::from_slice(&out).expect("one line of JSON");
    answer["result"].clone()
}

#[test]
fn the_caller_waits_clearly_longer_than_the_window_needs() {
    let limits = rusterm::control::LIMITS;
    assert_eq!(limits.window, Duration::from_secs(15));
    // The longest time seen for the little work of an answer, in #318.
    assert!(limits.caller >= limits.window + 2 * Duration::from_secs(19));
    // The shell of an agent often ends a command after 120 s.
    assert!(limits.caller <= Duration::from_secs(90));
    assert!(limits.still_waiting > limits.window && limits.still_waiting < limits.caller);
    // Some clients of the tools give up after 60 s.
    assert!(limits.tool >= limits.window + Duration::from_secs(19));
    assert!(limits.tool <= Duration::from_secs(50));
}

/// Its client would give up before the limit of a command.
#[test]
fn a_tool_has_a_limit_of_its_own() {
    let limits = Limits {
        tool: Duration::from_millis(300),
        ..PROMPT
    };
    let answer = tool(&StandIn::never().0, limits, "rusterm_open_tab", json!({}));
    assert_eq!(answer["structuredContent"]["outcome"], "unknown");
    let text = answer["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("did not answer in 0.3 s"), "{text}");
}

#[test]
fn a_late_answer_arrives_and_the_caller_says_once_that_it_waits() {
    let window = StandIn::reads(|mut stream| {
        std::thread::sleep(Duration::from_millis(400));
        let _ = stream.write_all(done(json!({"tabs": []})).as_bytes());
    });
    let ran = run(&window.0, PATIENT, &["tab", "list", "--json"]);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert_eq!(ran.json(), json!({"tabs": []}));
    assert_eq!(ran.err.lines().count(), 1, "{ran:?}");
    assert!(ran.err.contains("has not answered yet"), "{ran:?}");
}

#[test]
fn an_answer_in_time_says_nothing_about_waiting() {
    let window = StandIn::says(done(json!({"tabs": []})));
    let ran = run(&window.0, PROMPT, &["tab", "list", "--json"]);
    assert_eq!((ran.code, ran.err.as_str()), (0, ""));
}

#[test]
fn an_answer_in_pieces_is_one_answer() {
    let window = StandIn::reads(|mut stream| {
        for piece in done(json!({"tabs": []})).as_bytes().chunks(7) {
            let _ = stream.write_all(piece);
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    let ran = run(&window.0, PROMPT, &["tab", "list", "--json"]);
    assert_eq!(ran.json(), json!({"tabs": []}));
}

/// Each piece alone would come in time. The connection ends long after the
/// limit, so that a caller without one does not wait for ever.
#[test]
fn the_limit_holds_for_all_pieces_together() {
    let window = StandIn::reads(|mut stream| {
        for _ in 0..200 {
            if stream.write_all(b" ").is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    let ran = run(&window.0, SOON, &["tab", "open"]);
    ran.is_unknown(&["did not answer in 0.3 s", "nobody knows"]);
}

#[test]
fn a_command_that_gets_no_answer_says_that_nobody_knows_and_how_to_look() {
    for (args, look) in [
        (&["tab", "open"][..], &["`rusterm tab list`"][..]),
        (
            &["tab", "open", "--worktree", "side"],
            &["`rusterm tab list`", "`git worktree list`"],
        ),
        (&["tab", "reopen"], &["`rusterm tab list`"]),
        (&["tab", "send", "3", "text"], &["`rusterm tab read"]),
        (
            &["msg", "send", "3", "text"],
            &["`rusterm msg history", "`rusterm tab read"],
        ),
        (&["ws", "create", "/tmp"], &["`rusterm ws list`"]),
        (&["profile", "select", "Work"], &["`rusterm profile list`"]),
        (
            &["config", "auto-nudge", "on"],
            &["`rusterm config auto-nudge`"],
        ),
    ] {
        let window = StandIn::never();
        let ran = run(&window.0, SOON, args);
        ran.is_unknown(look);
        assert!(ran.err.contains("nobody knows"), "{ran:?}");
        assert!(ran.err.contains("before you"), "{ran:?}");
        assert_eq!(ran.out, "");
    }
}

#[test]
fn json_has_the_case_not_known() {
    let window = StandIn::never();
    let ran = run(&window.0, SOON, &["tab", "open", "--json"]);
    ran.is_unknown(&[]);
    let said = ran.json();
    assert_eq!(said["outcome"], "unknown");
    let error = said["error"].as_str().expect("a text");
    assert!(ran.err.contains(error), "{ran:?}");
}

/// The answer was lost in another way than by the time.
#[test]
fn an_answer_that_cannot_be_read_is_not_known_either() {
    for answer in ["", "{\"id\": 1, \"ok\": tr", "no json\n", "{\"id\": 1}\n"] {
        let window = StandIn::says(answer);
        let ran = run(&window.0, PROMPT, &["tab", "reopen"]);
        ran.is_unknown(&["`rusterm tab list`"]);
    }
}

#[test]
fn a_command_that_only_reads_can_be_asked_again() {
    for args in [
        &["tab", "list", "--json"][..],
        &["tab", "status", "3", "--json"],
        &["tab", "read", "3"],
        &["tab", "closed"],
        &["tab", "wait", "3"],
        &["ws", "list"],
        &["ws", "discover"],
        &["profile", "list"],
        &["profile", "current"],
        &["msg", "history"],
        &["config", "auto-nudge"],
    ] {
        let window = StandIn::never();
        let ran = run(&window.0, SOON, args);
        ran.is_not_done();
        assert!(ran.err.contains("only reads"), "{ran:?}");
    }
    // Also when the window says that it took too long.
    let late = "timed out waiting for Rusterm UI; the command may still be carried out";
    let window = StandIn::says(refused(late, Some("unknown")));
    run(&window.0, PROMPT, &["tab", "list"]).is_not_done();
}

#[test]
fn a_window_that_does_not_read_the_request_does_nothing() {
    let window = StandIn::new(|stream| {
        std::thread::sleep(PATIENCE);
        drop(stream);
    });
    let long = "x".repeat(400_000);
    let ran = run(&window.0, SOON, &["msg", "send", "3", &long]);
    ran.is_not_done();
    assert!(ran.err.contains("nothing was done"), "{ran:?}");
}

#[test]
fn a_caller_that_cannot_send_says_that_it_waits_too() {
    let window = StandIn::new(|stream| {
        std::thread::sleep(Duration::from_millis(300));
        let mut line = String::new();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        reader.read_line(&mut line).expect("a request");
        let mut stream = stream;
        let _ = stream.write_all(done(json!({"deliveries": []})).as_bytes());
    });
    let long = "x".repeat(400_000);
    let ran = run(&window.0, PATIENT, &["msg", "send", "3", &long]);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert_eq!(ran.err.matches("has not answered yet").count(), 1);
    assert_eq!(ran.err.lines().count(), 1);
}

/// As a window that has too many callers.
#[test]
fn a_window_that_refuses_the_connection_is_heard() {
    let window = StandIn::new(|mut stream| {
        let _ = stream.write_all(refused("too many concurrent control clients", None).as_bytes());
    });
    let long = "x".repeat(400_000);
    let ran = run(&window.0, PROMPT, &["msg", "send", "3", &long]);
    ran.is_not_done();
    assert!(ran.err.contains("too many"), "{ran:?}");
}

#[test]
fn the_window_says_which_case_it_is() {
    for (outcome, code) in [("not_done", 1), ("unknown", 3), ("of a later version", 3)] {
        let window = StandIn::says(refused("some reason", Some(outcome)));
        let ran = run(&window.0, PROMPT, &["tab", "open", "--json"]);
        assert_eq!(ran.code, code, "{outcome}: {ran:?}");
        assert!(ran.err.contains("some reason"), "{ran:?}");
        assert_eq!(ran.out.is_empty(), code == 1, "{ran:?}");
    }
}

/// An older window has no field for it.
#[test]
fn the_texts_of_an_older_window_are_known() {
    let late = "timed out waiting for Rusterm UI; ";
    let to_the_terminal =
        "failed to write to terminal: the tab was closed or rustermd did not answer; ";
    for (error, code) in [
        ("session 99 not found".to_owned(), 1),
        (format!("{late}nothing was done"), 1),
        (format!("{late}nothing was typed"), 1),
        (
            format!("{late}the shell of the tab is still starting; nothing was typed"),
            1,
        ),
        (format!("{late}the command may still be carried out"), 3),
        (
            format!("{late}git still works on the worktree /a (branch b)"),
            3,
        ),
        ("Rusterm UI is shutting down".to_owned(), 3),
        (format!("{to_the_terminal}nothing was typed"), 1),
        (
            format!("{to_the_terminal}a part of the text may have arrived"),
            3,
        ),
        (
            "not sent: the connection was lost while the message was typed; it may have been sent"
                .to_owned(),
            3,
        ),
        (
            "not sent: the message is still in the input box after Enter".to_owned(),
            3,
        ),
        (
            "failed to write to terminal: the line of --cmd was not typed".to_owned(),
            3,
        ),
        // The text can be there, and only the answer to it was lost.
        (
            "not sent: rustermd did not answer, so the message was not typed".to_owned(),
            3,
        ),
        ("failed to write to terminal: broken pipe".to_owned(), 3),
        // The command had begun.
        (
            "cannot start a thread: Resource temporarily unavailable".to_owned(),
            3,
        ),
        // The keys behind the message can have had an Enter.
        (
            "not sent: something else typed into the tab, so Enter was not pressed".to_owned(),
            3,
        ),
        (
            "not sent: a question came up while the message was typed, so Enter was not pressed"
                .to_owned(),
            3,
        ),
        (
            "not sent: the program waits for an answer of the user".to_owned(),
            1,
        ),
    ] {
        let window = StandIn::says(refused(&error, None));
        let ran = run(&window.0, PROMPT, &["tab", "send", "3", "text"]);
        assert_eq!(ran.code, code, "{ran:?}");
        assert!(ran.err.contains(&error), "{ran:?}");
    }
}

/// The advice of the window is not said twice.
#[test]
fn the_text_for_a_new_worktree_stays() {
    let error = "timed out waiting for Rusterm UI; git still works on the worktree /a (branch b); \
                 `git worktree list` in /r shows it. Check `tab list` before you try again: a \
                 second try can make a second tab";
    let window = StandIn::says(refused(error, Some("unknown")));
    let ran = run(&window.0, PROMPT, &["tab", "open", "--worktree", "side"]);
    ran.is_unknown(&[]);
    assert_eq!(ran.err, format!("error: {error}\n"));
}

#[test]
fn without_a_window_nothing_is_done() {
    let nobody = Path::new("/tmp/rt-late-nobody.sock");
    run(nobody, PROMPT, &["tab", "open", "--json"]).is_not_done();
}

#[test]
fn the_mcp_tools_tell_the_cases_apart() {
    let open = |window: &StandIn, limits| tool(&window.0, limits, "rusterm_open_tab", json!({}));

    let answer = open(&StandIn::never(), SOON);
    assert_eq!(answer["isError"], true);
    let said = &answer["structuredContent"];
    assert_eq!(said["outcome"], "unknown", "{answer}");
    let text = answer["content"][0]["text"].as_str().unwrap();
    assert_eq!(said["error"], text);
    assert!(text.contains("nobody knows"), "{text}");
    // A tool is named, not a command.
    assert!(text.contains("`rusterm_list_tabs`"), "{text}");
    assert!(!text.contains("os error"), "{text}");

    let answer = open(&StandIn::says(refused("no such folder", None)), PROMPT);
    assert_eq!(answer["isError"], true);
    assert_eq!(answer["structuredContent"]["outcome"], "not_done");
    assert_eq!(answer["content"][0]["text"], "no such folder");

    let answer = open(&StandIn::says(done(json!({"session_id": 4}))), PROMPT);
    assert_eq!(answer["isError"], false);
    assert_eq!(answer["structuredContent"], Value::Null);

    // It does not reach the window.
    let nobody = Path::new("/tmp/rt-late-nobody.sock");
    let answer = tool(nobody, PROMPT, "rusterm_send_message", json!({}));
    assert_eq!(answer["structuredContent"]["outcome"], "not_done");

    let answer = tool(&StandIn::never().0, SOON, "rusterm_list_tabs", json!({}));
    assert_eq!(answer["structuredContent"]["outcome"], "not_done");
}

/// Nobody reads the error output of the server, so nothing waits there.
#[test]
fn a_late_answer_of_a_tool_is_only_the_answer() {
    let window = StandIn::reads(|mut stream| {
        std::thread::sleep(Duration::from_millis(300));
        let _ = stream.write_all(done(json!({"session_id": 4})).as_bytes());
    });
    let answer = tool(&window.0, PATIENT, "rusterm_open_tab", json!({}));
    assert_eq!(answer["isError"], false);
    assert!(!answer.to_string().contains("not answered"), "{answer}");
}

#[test]
fn a_terminal_that_is_lost_keeps_its_exit_code_and_says_that_nobody_knows() {
    let window = StandIn::says("");
    let ran = run(&window.0, PROMPT, &["tty", "--", "true"]);
    assert_eq!(ran.code, 125, "{ran:?}");
    assert!(ran.err.contains("nobody knows"), "{ran:?}");
}

#[test]
fn the_help_names_the_exit_codes() {
    use rusterm::cli::{help_text, HelpTopic};
    let main = help_text(HelpTopic::Main);
    assert!(main.contains("EXIT CODES"), "{main}");
    assert!(main.contains("  3  Not known"), "{main}");
    let codes = main.split("EXIT CODES").nth(1).unwrap();
    let codes = codes.split("ENVIRONMENT").next().unwrap();
    for other in ["'tty'", "'restart'"] {
        assert!(codes.contains(other), "no {other}: {codes}");
    }
    // The codes of `pipeline` are named only where it is on (tests/hive.rs).
    assert!(!main.contains("pipeline"), "{main}");
    assert!(help_text(HelpTopic::Agent).contains("`3`: **not known.**"));
}

// The real window.

/// Its limit is long, for a busy computer. A test of the time-out ends it with
/// [`time_is_up`], when the command is where the test wants it.
fn window(tag: &str) -> App {
    empty_home();
    use_limits(PROMPT);
    let mut app = App::open(tag);
    app.settle();
    app
}

/// The time of the window is over, also for a command that has begun. Called
/// on the thread that has opened the window.
fn time_is_up() {
    use_limits(Limits {
        window: Duration::ZERO,
        ..PROMPT
    });
}

/// Serves the window until `rustermd` has got a request of this kind.
fn until_asked(app: &mut App, op: &str, tab: Option<u64>, before: usize) {
    let deadline = Instant::now() + PATIENCE;
    while app.daemon.asked(op, tab) == before {
        assert!(Instant::now() < deadline, "no {op}");
        app.serve(Duration::from_millis(5));
    }
}

type Asked = mpsc::Receiver<Ran>;

fn ask(app: &App, args: &[&str]) -> Asked {
    let (send, answer) = mpsc::channel();
    let control = app.control.clone();
    let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    std::thread::spawn(move || {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        send.send(run(&control, PROMPT, &args))
    });
    answer
}

/// Serves the window until the command has ended.
fn end(app: &mut App, asked: &Asked) -> Ran {
    let deadline = Instant::now() + PATIENCE;
    loop {
        app.serve(Duration::from_millis(5));
        if let Ok(ran) = asked.try_recv() {
            return ran;
        }
        assert!(Instant::now() < deadline, "no answer");
    }
}

/// The thread of the window stands still, and the answer comes all the same.
#[test]
fn the_answer_of_a_time_out_does_not_need_the_window_thread() {
    let app = window("still");
    time_is_up();
    let asked = ask(&app, &["ws", "update", "0", "--name", "no"]);
    let ran = asked.recv_timeout(PATIENCE).expect("an answer");
    ran.is_not_done();
    assert!(ran.err.contains("nothing was done"), "{ran:?}");
    let asked = ask(&app, &["tab", "send", "0", "text"]);
    let ran = asked.recv_timeout(PATIENCE).expect("an answer");
    ran.is_not_done();
    assert!(ran.err.contains("nothing was typed"), "{ran:?}");
}

#[test]
fn a_text_on_its_way_is_not_known() {
    let mut app = window("on-its-way");
    let before = app.daemon.asked("write_user", Some(0));
    app.daemon.hold(&["write_user"], LONG);
    let asked = ask(&app, &["tab", "send", "0", "text", "--json"]);
    until_asked(&mut app, "write_user", Some(0), before);
    time_is_up();
    let ran = end(&mut app, &asked);
    ran.is_unknown(&["may still be carried out", "`rusterm tab read"]);
    assert_eq!(ran.json()["outcome"], "unknown");
}

#[test]
fn a_tab_whose_shell_is_on_its_way_is_not_known() {
    let mut app = window("shell-on-its-way");
    let before = app.daemon.asked("spawn_session", None);
    app.daemon.hold(&["spawn_session"], LONG);
    let asked = ask(&app, &["tab", "open", "--bg"]);
    until_asked(&mut app, "spawn_session", None, before);
    time_is_up();
    let ran = end(&mut app, &asked);
    ran.is_unknown(&["second tab", "`tab list`"]);
}

/// The connection to `rustermd` breaks while a text is written, and another
/// client types too. The window counts what was typed, so without the other
/// client it knows that the text has arrived.
fn lose_a_write(app: &mut App, tab: u64, args: &[&str]) -> Ran {
    let before = app.daemon.asked("write_user", Some(tab));
    app.daemon.hold(&["write_user"], LONG);
    app.daemon.cut("write_user", Cut::After);
    let asked = ask(app, args);
    until_asked(app, "write_user", Some(tab), before);
    app.direct.write_user(tab, b"o").expect("write");
    app.daemon.release();
    end(app, &asked)
}

#[test]
fn a_text_that_may_have_arrived_is_not_known() {
    let mut app = window("lost");
    let ran = lose_a_write(&mut app, 0, &["tab", "send", "0", "text"]);
    ran.is_unknown(&["may have arrived"]);

    app.settle();
    let ran = lose_a_write(&mut app, 0, &["msg", "send", "0", "text", "--json"]);
    assert_eq!(ran.code, 0, "the window has answered: {ran:?}");
    let delivery = &ran.json()["deliveries"][0];
    assert_eq!(delivery["status"], "failed");
    assert_eq!(delivery["outcome"], "unknown", "{delivery}");
}

#[test]
fn a_text_that_has_arrived_is_carried_out_although_the_connection_broke() {
    let mut app = window("found");
    app.daemon.cut("write_user", Cut::After);
    let asked = ask(&app, &["tab", "send", "0", "text"]);
    assert_eq!(end(&mut app, &asked).code, 0);
}

#[test]
fn a_tab_that_is_open_without_its_line_is_not_known() {
    let mut app = window("line-lost");
    let ran = lose_a_write(&mut app, 1, &["tab", "open", "--bg", "--cmd", "text"]);
    ran.is_unknown(&["the tab is open as session 1", "--cmd"]);
}

/// The line is refused at once, and the tab was there before.
#[test]
fn a_line_that_a_used_tab_does_not_take_is_not_carried_out() {
    let mut app = window("reuse-ended");
    app.direct.write_user(0, b"\x04").expect("the end of input");
    wait(&mut app.harness, "the ended shell", |h| {
        h.runtime().dom().by_id("start-again").is_some()
    });
    app.settle();
    let list = app.ask("tab.list");
    let path = list["tabs"][0]["path"].as_str().expect("a folder");
    let asked = ask(
        &app,
        &[
            "tab", "open", "--bg", "--reuse", "--cwd", path, "--cmd", "text",
        ],
    );
    let ran = end(&mut app, &asked);
    ran.is_not_done();
    assert!(ran.err.contains("failed to write"), "{ran:?}");
}

/// The second try finds the worktree, and the first one names it.
#[test]
fn a_worktree_without_a_tab_is_named() {
    let folder = std::env::temp_dir().join(format!("rt-late-{}", std::process::id()));
    std::fs::create_dir_all(folder.join("repo")).unwrap();
    let folder = std::fs::canonicalize(folder).unwrap();
    let repo = folder.join("repo");
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.name", "t"],
        &["config", "user.email", "t@example.invalid"],
        &["commit", "-q", "--allow-empty", "-m", "one"],
    ] {
        let mut git = std::process::Command::new("git");
        git.arg("-C").arg(&repo).args(args);
        git.env("GIT_CONFIG_GLOBAL", "/dev/null");
        assert!(git.status().expect("git").success(), "{args:?}");
    }
    let mut app = window("worktree-left");
    for _ in 0..2 {
        app.daemon.cut("spawn_session", Cut::Before);
    }
    let params = json!({"cwd": repo, "worktree": "side", "focus": false});
    let asked = app.begin("tab.open", params);
    let error = app.end(&asked).expect_err("no shell");
    let place = folder.join("repo-wt/side");
    assert!(place.join(".git").exists(), "{error}");
    assert!(error.contains(place.to_str().unwrap()), "{error}");
    assert!(error.contains("branch side"), "{error}");
    let _ = std::fs::remove_dir_all(&folder);
}

/// What a client of its own reads.
#[test]
fn the_error_on_the_wire_has_the_outcome() {
    let mut app = window("wire");
    let mut ask = |method: &str, params: Value| -> Value {
        let mut stream = UnixStream::connect(&app.control).expect("connect");
        let request = json!({"id": 7, "method": method, "params": params});
        writeln!(stream, "{request}").expect("write");
        let (send, answer) = mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(stream).read_line(&mut line);
            let _ = send.send(line);
        });
        let deadline = Instant::now() + PATIENCE;
        loop {
            app.serve(Duration::from_millis(5));
            if let Ok(line) = answer.try_recv() {
                return serde_json::from_str(&line).expect("JSON");
            }
            assert!(Instant::now() < deadline, "no answer");
        }
    };
    let answer = ask("tab.status", json!({"session_id": 99}));
    assert_eq!(answer["id"], 7);
    assert_eq!(answer["ok"], false);
    assert_eq!(answer["outcome"], "not_done", "{answer}");
    let answer = ask("tab.list", json!({}));
    assert_eq!(answer["ok"], true);
    assert_eq!(answer.get("outcome"), None, "{answer}");
}
