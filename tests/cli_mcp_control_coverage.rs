//! Exhaustive behavioral tests for `src/cli.rs`, `src/mcp.rs`, and `src/control.rs`.

#[path = "support/home.rs"]
mod home;

use std::io::{BufRead, BufReader, Cursor, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rusterm::cli::{help_text, parse_command, run_with_io, Command, HelpTopic};
use rusterm::control::{client_socket_path, ControlResponse, ControlServer};
use rusterm::mcp;
use serde_json::{json, Value};

#[path = "support/rusterm_bin.rs"]
mod rusterm_bin;

static SOCK_SEQ: AtomicU64 = AtomicU64::new(0);

fn iso_sock(tag: &str) -> PathBuf {
    let n = SOCK_SEQ.fetch_add(1, Ordering::Relaxed);
    PathBuf::from(format!("/tmp/hg-cmc-{tag}-{}-{n}.sock", std::process::id()))
}

fn argv(items: &[&str]) -> Vec<String> {
    let mut out = vec!["rusterm".to_owned()];
    out.extend(items.iter().map(|s| (*s).to_owned()));
    out
}

fn parse_ok(items: &[&str], ws: Option<&str>) -> Command {
    parse_command(&argv(items), ws)
        .expect("expected CLI command, got None")
        .unwrap_or_else(|e| panic!("expected Ok for {items:?}, got Err({e})"))
}

fn parse_err(items: &[&str], ws: Option<&str>) -> String {
    parse_command(&argv(items), ws)
        .expect("expected CLI command, got None")
        .expect_err(&format!("expected Err for {items:?}"))
}

#[test]
fn cli_parses_all_subcommands_flags_equals_forms_and_errors() {
    // Fallthrough to GUI for non-CLI args.
    assert!(parse_command(&argv(&[]), None).is_none());
    assert!(parse_command(&argv(&["--some-gui-flag"]), None).is_none());

    // Help & Version & MCP.
    assert!(matches!(
        parse_ok(&["help"], None),
        Command::Help(HelpTopic::Main)
    ));
    assert!(matches!(
        parse_ok(&["--help"], None),
        Command::Help(HelpTopic::Main)
    ));
    assert!(matches!(
        parse_ok(&["-h"], None),
        Command::Help(HelpTopic::Main)
    ));
    assert!(matches!(
        parse_ok(&["help", "ws"], None),
        Command::Help(HelpTopic::Workspace)
    ));
    assert!(matches!(
        parse_ok(&["help", "workspace"], None),
        Command::Help(HelpTopic::Workspace)
    ));
    assert!(matches!(
        parse_ok(&["help", "tab"], None),
        Command::Help(HelpTopic::Tab)
    ));
    assert!(matches!(
        parse_ok(&["help", "mcp"], None),
        Command::Help(HelpTopic::Mcp)
    ));
    assert!(parse_err(&["help", "unknown"], None).contains("unknown help topic"));

    assert!(matches!(
        parse_ok(&["version"], None),
        Command::Version { json: false }
    ));
    assert!(matches!(
        parse_ok(&["--version", "--json"], None),
        Command::Version { json: true }
    ));
    assert!(matches!(
        parse_ok(&["-V"], None),
        Command::Version { json: false }
    ));
    assert!(parse_err(&["--version", "--bogus"], None).contains("unexpected argument"));

    assert!(matches!(parse_ok(&["mcp"], None), Command::Mcp));
    assert!(matches!(
        parse_ok(&["mcp", "--help"], None),
        Command::Help(HelpTopic::Mcp)
    ));
    assert!(matches!(
        parse_ok(&["mcp", "-h"], None),
        Command::Help(HelpTopic::Mcp)
    ));
    assert!(parse_err(&["mcp", "extra"], None).contains("unexpected argument"));

    // Help texts are non-empty.
    for topic in [
        HelpTopic::Main,
        HelpTopic::Workspace,
        HelpTopic::Tab,
        HelpTopic::Mcp,
    ] {
        assert!(!help_text(topic).is_empty());
    }

    // Config subcommand.
    let _ = parse_ok(&["config", "auto-nudge"], None);
    let _ = parse_ok(&["config", "auto-nudge", "on", "--json"], None);
    let _ = parse_ok(&["config", "auto-nudge", "off"], None);
    assert!(parse_err(&["config"], None).contains("Usage"));
    assert!(parse_err(&["config", "other"], None).contains("unknown config key"));
    assert!(parse_err(&["config", "auto-nudge", "maybe"], None).contains("Expected 'on' or 'off'"));

    // Workspace subcommands.
    assert!(parse_err(&["ws"], None).contains("missing workspace subcommand"));
    assert!(parse_err(&["ws", "bogus"], None).contains("unknown workspace subcommand"));
    assert!(matches!(
        parse_ok(&["ws", "help"], None),
        Command::Help(HelpTopic::Workspace)
    ));
    assert!(matches!(
        parse_ok(&["ws", "-h"], None),
        Command::Help(HelpTopic::Workspace)
    ));
    assert!(matches!(
        parse_ok(&["ws", "list", "--help"], None),
        Command::Help(HelpTopic::Workspace)
    ));
    let _ = parse_ok(&["ws", "list", "--json"], None);
    assert!(parse_err(&["ws", "list", "extra"], None).contains("unexpected argument"));

    // ws create
    assert!(matches!(
        parse_ok(&["ws", "create", "-h"], None),
        Command::Help(HelpTopic::Workspace)
    ));
    let _ = parse_ok(
        &[
            "ws", "create", "/tmp/a", "--name", "alpha", "--bg", "--json",
        ],
        None,
    );
    let _ = parse_ok(&["ws", "create", "--name=beta", "--", "-weird"], None);
    assert!(parse_err(&["ws", "create"], None).contains("missing required"));
    assert!(parse_err(&["ws", "create", "   "], None).contains("cannot be empty"));
    assert!(parse_err(&["ws", "create", "--bad"], None).contains("unknown flag"));
    assert!(parse_err(&["ws", "create", "/a", "/b"], None).contains("unexpected positional"));
    assert!(parse_err(&["ws", "create", "/a", "--name"], None).contains("requires a value"));

    // ws update
    assert!(matches!(
        parse_ok(&["ws", "update", "--help"], None),
        Command::Help(HelpTopic::Workspace)
    ));
    let _ = parse_ok(
        &[
            "ws",
            "update",
            "--ws",
            "0",
            "--name",
            "n",
            "--folder",
            "/tmp",
            "--auto-nudge",
            "on",
            "--json",
        ],
        None,
    );
    let _ = parse_ok(
        &[
            "ws",
            "update",
            "--workspace=api",
            "--name=api2",
            "--folder=/tmp/2",
            "--auto-nudge=off",
        ],
        None,
    );
    let _ = parse_ok(&["ws", "update", "--ws=api", "--auto-nudge=inherit"], None);
    let _ = parse_ok(&["ws", "update", "--name", "x", "--", "-ws"], None);
    let _ = parse_ok(&["ws", "update", "--name", "x"], Some("default-ws"));
    assert!(parse_err(&["ws", "update"], None).contains("missing update flag"));
    assert!(parse_err(&["ws", "update", "--folder="], None).contains("cannot be empty"));
    assert!(parse_err(&["ws", "update", "--ws="], None).contains("cannot be empty"));
    assert!(parse_err(
        &[
            "ws",
            "update",
            "--ws",
            "a",
            "--workspace",
            "b",
            "--name",
            "c"
        ],
        None
    )
    .contains("extra workspace"));
    assert!(parse_err(&["ws", "update", "--unknown"], None).contains("unknown flag"));

    // ws select
    assert!(matches!(
        parse_ok(&["ws", "select", "-h"], None),
        Command::Help(HelpTopic::Workspace)
    ));
    let _ = parse_ok(&["ws", "select", "1", "--json"], None);
    let _ = parse_ok(&["ws", "select", "--", "-dash"], None);
    assert!(parse_err(&["ws", "select"], None).contains("missing required"));
    assert!(parse_err(&["ws", "select", ""], None).contains("cannot be empty"));
    assert!(parse_err(&["ws", "select", "--bad"], None).contains("unknown flag"));
    assert!(parse_err(&["ws", "select", "a", "b"], None).contains("unexpected positional"));

    // ws pin / unpin
    assert!(matches!(
        parse_ok(&["ws", "pin", "-h"], None),
        Command::Help(HelpTopic::Workspace)
    ));
    let _ = parse_ok(&["ws", "pin", "api", "--json"], None);
    let _ = parse_ok(&["ws", "pin", "api", "--unpin"], None);
    let _ = parse_ok(&["ws", "pin", "api", "--toggle"], None);
    let _ = parse_ok(&["ws", "pin", "--", "-dash"], None);
    let _ = parse_ok(&["ws", "unpin", "api", "--json"], None);
    assert!(parse_err(&["ws", "pin"], None).contains("missing required"));
    assert!(parse_err(&["ws", "pin", ""], None).contains("cannot be empty"));
    assert!(parse_err(&["ws", "pin", "--bad", "api"], None).contains("unknown flag"));
    assert!(parse_err(&["ws", "pin", "a", "b"], None).contains("unexpected positional"));
    assert!(parse_err(&["ws", "unpin", "--toggle", "api"], None).contains("unknown flag"));

    // ws move
    assert!(matches!(
        parse_ok(&["ws", "move", "-h"], None),
        Command::Help(HelpTopic::Workspace)
    ));
    let _ = parse_ok(&["ws", "move", "api", "--up", "--json"], None);
    let _ = parse_ok(&["ws", "move", "api", "--down"], None);
    let _ = parse_ok(&["ws", "move", "api", "--to", "2"], None);
    let _ = parse_ok(&["ws", "move", "--to=0", "--", "-dash"], None);
    assert!(parse_err(&["ws", "move", "api", "--up", "--down"], None).contains("only one"));
    assert!(parse_err(&["ws", "move", "api", "--down", "--up"], None).contains("only one"));
    assert!(parse_err(&["ws", "move", "api", "--up", "--to", "1"], None).contains("only one"));
    assert!(parse_err(&["ws", "move", "api", "--up", "--to=1"], None).contains("only one"));
    assert!(parse_err(&["ws", "move", "api", "--to=abc"], None).contains("non-negative"));
    assert!(parse_err(&["ws", "move", "api"], None).contains("missing direction"));
    assert!(parse_err(&["ws", "move", "--up"], None).contains("missing required"));
    assert!(parse_err(&["ws", "move", "", "--up"], None).contains("cannot be empty"));
    assert!(parse_err(&["ws", "move", "--bad"], None).contains("unknown flag"));
    assert!(parse_err(&["ws", "move", "a", "b", "--up"], None).contains("unexpected positional"));

    // ws sort
    assert!(matches!(
        parse_ok(&["ws", "sort", "-h"], None),
        Command::Help(HelpTopic::Workspace)
    ));
    let _ = parse_ok(&["ws", "sort", "status", "--json"], None);
    assert!(parse_err(&["ws", "sort"], None).contains("missing required"));
    assert!(parse_err(&["ws", "sort", "--bad"], None).contains("unknown flag"));
    assert!(parse_err(&["ws", "sort", "name", "extra"], None).contains("unexpected argument"));
    assert!(parse_err(&["ws", "sort", "invalid"], None).contains("invalid sort order"));

    // ws discover
    assert!(matches!(
        parse_ok(&["ws", "discover", "-h"], None),
        Command::Help(HelpTopic::Workspace)
    ));
    let _ = parse_ok(&["ws", "discover", "--ws", "api", "--json"], None);
    let _ = parse_ok(&["ws", "discover", "--ws=api"], None);
    let _ = parse_ok(&["ws", "discover", "--workspace=0"], None);
    let _ = parse_ok(&["ws", "discover", "--", "-dash"], None);
    let _ = parse_ok(&["ws", "discover"], Some("fallback"));
    assert!(parse_err(&["ws", "discover", "--bad"], None).contains("unknown flag"));

    // Tab subcommands.
    assert!(parse_err(&["tab"], None).contains("missing tab subcommand"));
    assert!(parse_err(&["tab", "bogus"], None).contains("unknown tab subcommand"));
    assert!(matches!(
        parse_ok(&["tab", "help"], None),
        Command::Help(HelpTopic::Tab)
    ));

    // tab list
    assert!(matches!(
        parse_ok(&["tab", "list", "-h"], None),
        Command::Help(HelpTopic::Tab)
    ));
    let _ = parse_ok(&["tab", "list", "--ws", "api", "--json"], None);
    let _ = parse_ok(&["tab", "list", "--ws=api"], None);
    let _ = parse_ok(&["tab", "list", "--workspace=0"], None);
    assert!(parse_err(&["tab", "list", "--ws", ""], None).contains("cannot be empty"));
    assert!(parse_err(&["tab", "list", "--ws="], None).contains("cannot be empty"));
    assert!(parse_err(&["tab", "list", "--workspace="], None).contains("cannot be empty"));
    assert!(parse_err(&["tab", "list", "extra"], None).contains("unexpected argument"));

    // tab open
    assert!(matches!(
        parse_ok(&["tab", "open", "-h"], None),
        Command::Help(HelpTopic::Tab)
    ));
    let _ = parse_ok(
        &[
            "tab",
            "open",
            "--ws",
            "api",
            "--cwd",
            "/tmp",
            "--worktree",
            "wt1",
            "--branch",
            "b1",
            "--base",
            "main",
            "--cmd",
            "ls",
            "--reuse",
            "--bg",
            "--json",
        ],
        None,
    );
    let _ = parse_ok(
        &[
            "tab",
            "open",
            "--ws=api",
            "--cwd=/tmp",
            "--worktree=wt1",
            "--branch=b1",
            "--base=main",
            "--cmd=ls",
        ],
        None,
    );
    let _ = parse_ok(&["tab", "open", "--workspace=0"], None);
    let _ = parse_ok(&["tab", "open"], Some("default-ws"));
    assert!(parse_err(&["tab", "open", "--ws", ""], None).contains("cannot be empty"));
    assert!(parse_err(&["tab", "open", "--ws="], None).contains("cannot be empty"));
    assert!(parse_err(&["tab", "open", "--workspace="], None).contains("cannot be empty"));
    assert!(parse_err(&["tab", "open", "extra"], None).contains("unexpected argument"));

    // tab focus / status
    assert!(matches!(
        parse_ok(&["tab", "focus", "-h"], None),
        Command::Help(HelpTopic::Tab)
    ));
    let _ = parse_ok(&["tab", "focus", "7", "--json"], None);
    let _ = parse_ok(&["tab", "status", "7"], None);
    assert!(parse_err(&["tab", "focus"], None).contains("missing required"));
    assert!(parse_err(&["tab", "focus", "--bad"], None).contains("unknown flag"));
    assert!(parse_err(&["tab", "focus", "1", "2"], None).contains("unexpected argument"));
    assert!(parse_err(&["tab", "focus", "7.5"], None).contains("invalid session id"));
    assert!(parse_err(&["tab", "focus", " "], None).contains("invalid session id"));
    // A tab that has not started has no number, so a name names it (#217).
    for verb in ["focus", "close", "pin", "unpin", "status", "read"] {
        let Command::Rpc(call) = parse_ok(&["tab", verb, "docs-site"], Some("home")) else {
            panic!("{verb}");
        };
        assert_eq!(call.params["target"], "docs-site", "{verb}");
        assert_eq!(call.params["caller_workspace"], "home", "{verb}");
        assert!(call.params.get("session_id").is_none(), "{verb}");
    }
    for args in [
        &["tab", "move", "docs-site", "--left"][..],
        &["tab", "send", "docs-site", "hello"],
    ] {
        let Command::Rpc(call) = parse_ok(args, None) else {
            panic!("{args:?}");
        };
        assert_eq!(call.params["target"], "docs-site");
        assert!(call.params.get("caller_workspace").is_none());
    }

    // tab close
    assert!(matches!(
        parse_ok(&["tab", "close", "-h"], None),
        Command::Help(HelpTopic::Tab)
    ));
    let _ = parse_ok(&["tab", "close", "3", "--force", "--json"], None);
    assert!(parse_err(&["tab", "close"], None).contains("missing required"));
    assert!(parse_err(&["tab", "close", "--bad"], None).contains("unknown flag"));
    assert!(parse_err(&["tab", "close", "1", "2"], None).contains("unexpected argument"));

    // tab reopen / closed
    assert!(matches!(
        parse_ok(&["tab", "reopen", "-h"], None),
        Command::Help(HelpTopic::Tab)
    ));
    let _ = parse_ok(&["tab", "reopen", "--json"], None);
    let _ = parse_ok(&["tab", "closed"], None);
    assert!(parse_err(&["tab", "closed", "extra"], None).contains("unexpected argument"));

    // tab pin / unpin
    assert!(matches!(
        parse_ok(&["tab", "pin", "-h"], None),
        Command::Help(HelpTopic::Tab)
    ));
    let _ = parse_ok(&["tab", "pin", "2", "--unpin", "--json"], None);
    let _ = parse_ok(&["tab", "pin", "2", "--toggle"], None);
    let _ = parse_ok(&["tab", "unpin", "2"], None);
    assert!(parse_err(&["tab", "pin"], None).contains("missing required"));
    assert!(parse_err(&["tab", "unpin"], None).contains("missing required"));
    assert!(parse_err(&["tab", "pin", "--bad", "2"], None).contains("unknown flag"));
    assert!(parse_err(&["tab", "unpin", "--toggle", "2"], None).contains("unknown flag"));
    assert!(parse_err(&["tab", "pin", "1", "2"], None).contains("unexpected argument"));
    assert!(parse_err(&["tab", "unpin", "1", "2"], None).contains("unexpected argument"));

    // tab move
    assert!(matches!(
        parse_ok(&["tab", "move", "-h"], None),
        Command::Help(HelpTopic::Tab)
    ));
    let _ = parse_ok(&["tab", "move", "1", "--left", "--json"], None);
    let _ = parse_ok(&["tab", "move", "1", "--right"], None);
    let _ = parse_ok(&["tab", "move", "1", "--to", "3"], None);
    let _ = parse_ok(&["tab", "move", "1", "--to=0"], None);
    assert!(parse_err(&["tab", "move", "1", "--left", "--right"], None).contains("only one"));
    assert!(parse_err(&["tab", "move", "1", "--right", "--left"], None).contains("only one"));
    assert!(parse_err(&["tab", "move", "1", "--left", "--to", "1"], None).contains("only one"));
    assert!(parse_err(&["tab", "move", "1", "--left", "--to=1"], None).contains("only one"));
    assert!(parse_err(&["tab", "move", "1"], None).contains("missing direction"));
    assert!(parse_err(&["tab", "move", "--left"], None).contains("missing required"));
    assert!(parse_err(&["tab", "move", "--bad"], None).contains("unknown flag"));
    assert!(parse_err(&["tab", "move", "1", "2", "--left"], None).contains("unexpected argument"));

    // tab sort
    assert!(matches!(
        parse_ok(&["tab", "sort", "-h"], None),
        Command::Help(HelpTopic::Tab)
    ));
    let _ = parse_ok(&["tab", "sort", "--ws", "api", "recent", "--json"], None);
    let _ = parse_ok(&["tab", "sort", "--ws=api", "name"], None);
    let _ = parse_ok(&["tab", "sort", "--workspace=0", "manual"], None);
    let _ = parse_ok(&["tab", "sort", "status"], Some("def"));
    assert!(parse_err(&["tab", "sort"], None).contains("missing required"));
    assert!(parse_err(&["tab", "sort", "--bad"], None).contains("unknown flag"));
    assert!(parse_err(&["tab", "sort", "name", "extra"], None).contains("unexpected argument"));

    // tab read
    assert!(matches!(
        parse_ok(&["tab", "read", "-h"], None),
        Command::Help(HelpTopic::Tab)
    ));
    let _ = parse_ok(&["tab", "read", "5", "--lines", "40", "--json"], None);
    let _ = parse_ok(&["tab", "read", "5", "-n", "10"], None);
    let _ = parse_ok(&["tab", "read", "5", "--lines=25"], None);
    assert!(parse_err(&["tab", "read"], None).contains("missing required"));
    assert!(parse_err(&["tab", "read", "5", "--lines", "0"], None).contains("at least 1"));
    assert!(parse_err(&["tab", "read", "5", "--lines=abc"], None).contains("positive integer"));
    assert!(parse_err(&["tab", "read", "--bad"], None).contains("unknown flag"));
    assert!(parse_err(&["tab", "read", "1", "2"], None).contains("unexpected argument"));

    // tab send
    assert!(matches!(
        parse_ok(&["tab", "send", "-h"], None),
        Command::Help(HelpTopic::Tab)
    ));
    let _ = parse_ok(
        &[
            "tab",
            "send",
            "5",
            "hello",
            "--no-enter",
            "--paste",
            "--json",
        ],
        None,
    );
    let _ = parse_ok(&["tab", "send", "5", "--", "-flag-text"], None);
    assert!(parse_err(&["tab", "send"], None).contains("missing required argument <id>"));
    assert!(parse_err(&["tab", "send", "5"], None).contains("missing required argument <text>"));
    assert!(parse_err(&["tab", "send", "--bad"], None).contains("unknown flag"));
    assert!(parse_err(&["tab", "send", "5", "a", "b"], None).contains("unexpected positional"));

    // tab wait & tab auto-nudge
    let _ = parse_ok(
        &[
            "tab",
            "wait",
            "api:0",
            "--states",
            "idle,done",
            "--timeout",
            "10",
            "--json",
        ],
        Some("api"),
    );
    assert!(parse_err(&["tab", "wait"], None).contains("Usage"));
    assert!(parse_err(&["tab", "wait", "--bogus", "1"], None).contains("unknown flag"));

    let _ = parse_ok(&["tab", "auto-nudge", "api:0", "on", "--json"], Some("api"));
    assert!(parse_err(&["tab", "auto-nudge", "only-one"], None).contains("Usage"));

    // msg send & msg history
    assert!(parse_err(&["msg"], None).contains("Usage"));
    assert!(parse_err(&["msg", "other"], None).contains("unknown msg subcommand"));
    let _ = parse_ok(
        &[
            "msg",
            "send",
            "api",
            "hello",
            "world",
            "--when-idle",
            "--json",
        ],
        Some("ws"),
    );
    assert!(parse_err(&["msg", "send", "only-target"], None).contains("Usage"));

    let _ = parse_ok(
        &[
            "msg",
            "history",
            "--ws",
            "api",
            "--session",
            "4",
            "--limit",
            "10",
            "--json",
        ],
        None,
    );
    let _ = parse_ok(&["msg", "history", "--workspace", "api"], None);
    assert!(parse_err(&["msg", "history", "--session", "nope"], None).contains("invalid --session"));
    assert!(parse_err(&["msg", "history", "--limit", "nope"], None).contains("invalid --limit"));
    assert!(parse_err(&["msg", "history", "--bogus"], None).contains("unknown flag"));
}

#[test]
fn cli_run_with_io_exercises_every_formatter_help_version_and_error() {
    let sock = iso_sock("cli-fmt");
    let next_reply: Arc<Mutex<Result<Value, String>>> = Arc::new(Mutex::new(Ok(json!({}))));
    let reply_bg = Arc::clone(&next_reply);
    let _srv = ControlServer::start(sock.clone(), move |env| {
        let resp = match reply_bg.lock().unwrap().clone() {
            Ok(v) => ControlResponse::ok(env.request.id, v),
            Err(e) => ControlResponse::err(env.request.id, e),
        };
        let _ = env.reply.send(resp);
    })
    .unwrap();

    let call = |args: &[&str], reply: Result<Value, String>| -> (i32, String, String) {
        *next_reply.lock().unwrap() = reply;
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_with_io(&argv(args), &sock, Some("api"), &mut out, &mut err).unwrap();
        (
            code,
            String::from_utf8_lossy(&out).into_owned(),
            String::from_utf8_lossy(&err).into_owned(),
        )
    };

    // Help, Version (plain & json), parse error.
    let (code, out, _) = call(&["--help"], Ok(json!({})));
    assert_eq!(code, 0);
    assert!(out.contains("rusterm"));
    let (code, out, _) = call(&["--version"], Ok(json!({})));
    assert_eq!(code, 0);
    assert!(out.contains("rusterm "));
    let (code, out, _) = call(&["--version", "--json"], Ok(json!({})));
    assert_eq!(code, 0);
    assert!(out.contains("\"version\""));
    let (code, _, err) = call(&["ws", "bogus"], Ok(json!({})));
    assert_eq!(code, 2);
    assert!(err.contains("error:"));

    // RPC error path & --json path.
    let (code, _, err) = call(&["ws", "list"], Err("boom".into()));
    assert_eq!(code, 1);
    assert!(err.contains("boom"));
    let (code, out, _) = call(&["ws", "list", "--json"], Ok(json!({"workspaces": []})));
    assert_eq!(code, 0);
    assert!(out.contains("workspaces"));

    // workspace.list: empty, fallback, full (kind + none, pinned, running, waiting, 1 tab vs 2 tabs).
    let (_, out, _) = call(&["ws", "list"], Ok(json!({"workspaces": []})));
    assert!(out.contains("(no workspaces)"));
    let (_, out, _) = call(&["ws", "list"], Ok(json!({"other": 1})));
    assert!(out.contains("\"other\""));
    let (_, out, _) = call(
        &["ws", "list"],
        Ok(json!({"workspaces": [
            {"selected": true, "index": 0, "name": "api", "folder": "/a", "pinned": true, "tab_count": 1, "running": 1, "waiting": 2, "kind": "git"},
            {"selected": false, "index": 1, "name": "web", "folder": "/w", "pinned": false, "tab_count": 2, "running": 0, "waiting": 0}
        ]})),
    );
    assert!(out.contains("[pin]") && out.contains("[git]") && out.contains("1 running, 2 waiting"));

    // workspace.create: with folder, without folder, fallback.
    let (_, out, _) = call(
        &["ws", "create", "/a"],
        Ok(json!({"name": "a", "index": 0, "folder": "/a"})),
    );
    assert!(out.contains("Created workspace 'a' [0] at /a"));
    let (_, out, _) = call(
        &["ws", "create", "/a"],
        Ok(json!({"name": "a", "index": 0})),
    );
    assert!(out.contains("Created workspace 'a' [0]"));
    let (_, out, _) = call(&["ws", "create", "/a"], Ok(json!({})));
    assert!(out.contains("{}"));

    // workspace.update: with folder, without folder, fallback.
    let (_, out, _) = call(
        &["ws", "update", "--name", "b"],
        Ok(json!({"name": "b", "index": 0, "folder": "/b"})),
    );
    assert!(out.contains("Updated workspace 'b' [0] at /b"));
    let (_, out, _) = call(
        &["ws", "update", "--name", "b"],
        Ok(json!({"name": "b", "index": 0})),
    );
    assert!(out.contains("Updated workspace 'b' [0]"));
    let (_, out, _) = call(&["ws", "update", "--name", "b"], Ok(json!({})));
    assert!(out.contains("{}"));

    // workspace.select
    let (_, out, _) = call(&["ws", "select", "a"], Ok(json!({"name": "a", "index": 1})));
    assert!(out.contains("Selected workspace 'a' [1]"));
    let (_, out, _) = call(&["ws", "select", "a"], Ok(json!({"name": "a"})));
    assert!(out.contains("Selected workspace 'a'"));
    let (_, out, _) = call(&["ws", "select", "a"], Ok(json!({})));
    assert!(out.contains("{}"));

    // workspace.pin
    let (_, out, _) = call(
        &["ws", "pin", "a"],
        Ok(json!({"name": "a", "index": 0, "pinned": true})),
    );
    assert!(out.contains("Pinned workspace"));
    let (_, out, _) = call(
        &["ws", "unpin", "a"],
        Ok(json!({"name": "a", "index": 0, "pinned": false})),
    );
    assert!(out.contains("Unpinned workspace"));
    let (_, out, _) = call(&["ws", "pin", "a"], Ok(json!({})));
    assert!(out.contains("{}"));

    // workspace.move
    let (_, out, _) = call(
        &["ws", "move", "a", "--up"],
        Ok(json!({"name": "a", "index": 0, "moved": true})),
    );
    assert!(out.contains("Moved workspace"));
    let (_, out, _) = call(
        &["ws", "move", "a", "--up"],
        Ok(json!({"name": "a", "index": 0, "moved": false})),
    );
    assert!(out.contains("stayed at"));
    let (_, out, _) = call(&["ws", "move", "a", "--up"], Ok(json!({})));
    assert!(out.contains("{}"));

    // workspace.sort
    let (_, out, _) = call(
        &["ws", "sort", "name"],
        Ok(json!({"workspace_sort": "name"})),
    );
    assert!(out.contains("Sorted workspaces by name"));
    let (_, out, _) = call(&["ws", "sort", "name"], Ok(json!({})));
    assert!(out.contains("{}"));

    // workspace.discover
    let (_, out, _) = call(&["ws", "discover"], Ok(json!({})));
    assert!(out.contains("{}"));
    let (_, out, _) = call(
        &["ws", "discover"],
        Ok(json!({
            "kind": "git",
            "root": "/r",
            "worktrees": [{"name": "main", "path": "/r", "branch": "main", "open_session_ids": [1, 2]}],
            "repos": [{"name": "sub", "path": "/r/sub", "branch": "dev", "open_session_ids": []}]
        })),
    );
    assert!(out.contains("[open: #1, #2]") && out.contains("repo  sub"));

    // tab.list
    let (_, out, _) = call(&["tab", "list"], Ok(json!({})));
    assert!(out.contains("{}"));
    let (_, out, _) = call(&["tab", "list"], Ok(json!({"tabs": []})));
    assert!(out.contains("(no tabs)"));
    let (_, out, _) = call(
        &["tab", "list"],
        Ok(json!({"tabs": [
            {"active": true, "session_id": 1, "workspace": "api", "index": 0, "program": "claude", "status": "Working", "branch": "main", "folder": "/a", "pinned": true, "session_name": "dev", "task_summary": "fixing"},
            {"active": false, "workspace": "api", "index": 1}
        ]})),
    );
    assert!(out.contains("[pin]") && out.contains("— fixing") && out.contains("#-"));

    // tab.open
    let (_, out, _) = call(
        &["tab", "open"],
        Ok(json!({"session_id": 2, "workspace": "api", "folder": "/a", "reused": true})),
    );
    assert!(out.contains("Reused tab #2 in 'api' (/a)"));
    let (_, out, _) = call(&["tab", "open"], Ok(json!({"session_id": 3})));
    assert!(out.contains("Opened tab #3"));
    let (_, out, _) = call(&["tab", "open"], Ok(json!({})));
    assert!(out.contains("{}"));

    // tab.pin / tab.move / tab.sort / tab.focus / tab.close / tab.send
    let (_, out, _) = call(
        &["tab", "pin", "1"],
        Ok(json!({"session_id": 1, "pinned": true})),
    );
    assert!(out.contains("Pinned tab #1"));
    let (_, out, _) = call(
        &["tab", "unpin", "1"],
        Ok(json!({"session_id": 1, "pinned": false})),
    );
    assert!(out.contains("Unpinned tab #1"));
    let (_, out, _) = call(&["tab", "pin", "1"], Ok(json!({})));
    assert!(out.contains("{}"));

    let (_, out, _) = call(
        &["tab", "move", "1", "--left"],
        Ok(json!({"session_id": 1, "index": 0, "moved": true})),
    );
    assert!(out.contains("Moved tab #1"));
    let (_, out, _) = call(
        &["tab", "move", "1", "--left"],
        Ok(json!({"session_id": 1, "index": 0, "moved": false})),
    );
    assert!(out.contains("stayed at index 0"));
    let (_, out, _) = call(&["tab", "move", "1", "--left"], Ok(json!({})));
    assert!(out.contains("{}"));

    let (_, out, _) = call(
        &["tab", "sort", "name"],
        Ok(json!({"workspace": "api", "order": "name"})),
    );
    assert!(out.contains("Sorted tabs in 'api' by name"));
    let (_, out, _) = call(&["tab", "sort", "name"], Ok(json!({"tab_sort": "name"})));
    assert!(out.contains("Sorted tabs by name"));
    let (_, out, _) = call(&["tab", "sort", "name"], Ok(json!({})));
    assert!(out.contains("{}"));

    let (_, out, _) = call(&["tab", "focus", "1"], Ok(json!({"session_id": 1})));
    assert!(out.contains("Focused tab #1"));
    let (_, out, _) = call(&["tab", "close", "1"], Ok(json!({})));
    assert!(out.contains("{}"));
    let (_, out, _) = call(&["tab", "send", "1", "hi"], Ok(json!({"session_id": 1})));
    assert!(out.contains("Sent input to tab #1"));

    // tab.reopen & tab.closed
    let (_, out, _) = call(
        &["tab", "reopen"],
        Ok(json!({"session_id": 1, "workspace": "api", "revived_live": true})),
    );
    assert!(out.contains("(live)"));
    let (_, out, _) = call(
        &["tab", "reopen"],
        Ok(json!({"session_id": 2, "resumed_claude": true})),
    );
    assert!(out.contains("(resumed claude)"));
    let (_, out, _) = call(&["tab", "reopen"], Ok(json!({"session_id": 3})));
    assert!(out.contains("(cold)"));
    let (_, out, _) = call(&["tab", "reopen"], Ok(json!({})));
    assert!(out.contains("{}"));

    let (_, out, _) = call(&["tab", "closed"], Ok(json!({})));
    assert!(out.contains("{}"));
    let (_, out, _) = call(&["tab", "closed"], Ok(json!({"closed": []})));
    assert!(out.contains("(no closed tabs)"));
    let (_, out, _) = call(
        &["tab", "closed"],
        Ok(json!({"closed": [
            {"index": 0, "workspace": "api", "folder": "/a", "live": true, "seconds_ago": 5, "session_name": "s1", "claude_session_id": "cid-1"}
        ]})),
    );
    assert!(out.contains("(claude:cid-1)") && out.contains("live"));

    // tab.status
    let (_, out, _) = call(&["tab", "status", "1"], Ok(json!("not-an-object")));
    assert!(out.contains("not-an-object"));
    let (_, out, _) = call(&["tab", "status", "1"], Ok(json!({"unknown_only": 1})));
    assert!(out.contains("unknown_only"));
    let (_, out, _) = call(
        &["tab", "status", "1"],
        Ok(json!({"session_id": 1, "workspace": "api", "pinned": true})),
    );
    assert!(out.contains("session_id: 1") && out.contains("workspace: api"));

    // tab.read
    let (_, out, _) = call(&["tab", "read", "1"], Ok(json!({"text": "no-newline"})));
    assert_eq!(out, "no-newline\n");
    let (_, out, _) = call(&["tab", "read", "1"], Ok(json!({"lines": ["l1", "l2"]})));
    assert_eq!(out, "l1\nl2\n");
    let (_, out, _) = call(&["tab", "read", "1"], Ok(json!({"raw": true})));
    assert!(out.contains("\"raw\""));

    // Fallback formatter for config/msg/tab.wait/tab.auto_nudge
    let (_, out, _) = call(&["config", "auto-nudge"], Ok(json!({"enabled": false})));
    assert!(out.contains("enabled"));
}

#[test]
fn mcp_serve_io_covers_all_protocol_validation_and_tool_paths() {
    let sock = iso_sock("mcp-cov");
    let next_reply: Arc<Mutex<Result<Value, String>>> =
        Arc::new(Mutex::new(Ok(json!({"ok": true}))));
    let reply_bg = Arc::clone(&next_reply);
    let _srv = ControlServer::start(sock.clone(), move |env| {
        let resp = match reply_bg.lock().unwrap().clone() {
            Ok(v) => ControlResponse::ok(env.request.id, v),
            Err(e) => ControlResponse::err(env.request.id, e),
        };
        let _ = env.reply.send(resp);
    })
    .unwrap();

    let send_lines = |lines: &[String], reply: Result<Value, String>| -> Vec<Value> {
        *next_reply.lock().unwrap() = reply;
        let input = lines.join("\n") + "\n";
        let mut out = Vec::new();
        mcp::serve_io(Cursor::new(input), &mut out, &sock).unwrap();
        String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .collect()
    };

    // Protocol edge cases: blank line, parse error, non-object, missing method with/without id,
    // notifications, initialize (supported & fallback), ping, tools/list, unknown method.
    let resps = send_lines(
        &[
            "".into(),
            "{bad-json".into(),
            "[1,2,3]".into(),
            json!({"id": 1}).to_string(),
            json!({"no_id": true}).to_string(),
            json!({"method": "notifications/initialized"}).to_string(),
            json!({"method": "notifications/custom", "id": 99}).to_string(),
            json!({"method": "ping"}).to_string(),
            json!({"id": 2, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}})
                .to_string(),
            json!({"id": 3, "method": "initialize", "params": {"protocolVersion": "1999-01-01"}})
                .to_string(),
            json!({"id": 4, "method": "ping"}).to_string(),
            json!({"id": 5, "method": "tools/list"}).to_string(),
            json!({"id": 6, "method": "no/such/method"}).to_string(),
        ],
        Ok(json!({})),
    );
    assert_eq!(resps.len(), 8);
    assert_eq!(resps[0]["error"]["code"], -32700);
    assert_eq!(resps[1]["error"]["code"], -32600);
    assert_eq!(resps[2]["error"]["code"], -32600);
    assert_eq!(resps[3]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(resps[4]["result"]["protocolVersion"], "2024-11-05");
    assert!(resps[6]["result"]["tools"].as_array().unwrap().len() >= 20);
    assert_eq!(resps[7]["error"]["code"], -32601);

    // tools/call envelope & validation errors.
    let err_cases: Vec<Value> = vec![
        json!({"id": 10, "method": "tools/call", "params": "not-obj"}),
        json!({"id": 11, "method": "tools/call", "params": {}}),
        json!({"id": 12, "method": "tools/call", "params": {"name": "unknown_tool"}}),
        json!({"id": 13, "method": "tools/call", "params": {"name": "rusterm_list_tabs", "arguments": 123}}),
        json!({"id": 14, "method": "tools/call", "params": {"name": "rusterm_create_workspace", "arguments": {}}}),
        json!({"id": 15, "method": "tools/call", "params": {"name": "rusterm_create_workspace", "arguments": {"folder": 123}}}),
        json!({"id": 16, "method": "tools/call", "params": {"name": "rusterm_update_workspace", "arguments": {"workspace": true, "name": "a"}}}),
        json!({"id": 17, "method": "tools/call", "params": {"name": "rusterm_update_workspace", "arguments": {"name": 1}}}),
        json!({"id": 18, "method": "tools/call", "params": {"name": "rusterm_update_workspace", "arguments": {"folder": 1}}}),
        json!({"id": 19, "method": "tools/call", "params": {"name": "rusterm_update_workspace", "arguments": {"auto_nudge": 1}}}),
        json!({"id": 20, "method": "tools/call", "params": {"name": "rusterm_update_workspace", "arguments": {}}}),
        json!({"id": 21, "method": "tools/call", "params": {"name": "rusterm_select_workspace", "arguments": {}}}),
        json!({"id": 22, "method": "tools/call", "params": {"name": "rusterm_select_workspace", "arguments": {"workspace": false}}}),
        json!({"id": 23, "method": "tools/call", "params": {"name": "rusterm_pin_workspace", "arguments": {"workspace": 0, "pinned": "yes"}}}),
        json!({"id": 24, "method": "tools/call", "params": {"name": "rusterm_sort_workspaces", "arguments": {}}}),
        json!({"id": 25, "method": "tools/call", "params": {"name": "rusterm_sort_workspaces", "arguments": {"order": 1}}}),
        json!({"id": 26, "method": "tools/call", "params": {"name": "rusterm_sort_workspaces", "arguments": {"order": "bogus"}}}),
        json!({"id": 27, "method": "tools/call", "params": {"name": "rusterm_focus_tab", "arguments": {}}}),
        json!({"id": 28, "method": "tools/call", "params": {"name": "rusterm_focus_tab", "arguments": {"session_id": "bad"}}}),
        json!({"id": 29, "method": "tools/call", "params": {"name": "rusterm_close_tab", "arguments": {"session_id": 1, "force": "no"}}}),
        json!({"id": 30, "method": "tools/call", "params": {"name": "rusterm_pin_tab", "arguments": {"session_id": 1, "pinned": "no"}}}),
        json!({"id": 31, "method": "tools/call", "params": {"name": "rusterm_move_tab", "arguments": {"session_id": 1, "delta": "bad"}}}),
        json!({"id": 32, "method": "tools/call", "params": {"name": "rusterm_move_tab", "arguments": {"session_id": 1, "index": -1}}}),
        json!({"id": 33, "method": "tools/call", "params": {"name": "rusterm_move_tab", "arguments": {"session_id": 1}}}),
        json!({"id": 34, "method": "tools/call", "params": {"name": "rusterm_move_tab", "arguments": {"session_id": 1, "delta": 1, "index": 0}}}),
        json!({"id": 35, "method": "tools/call", "params": {"name": "rusterm_sort_tabs", "arguments": {"workspace": false, "order": "name"}}}),
        json!({"id": 36, "method": "tools/call", "params": {"name": "rusterm_send_input", "arguments": {"session_id": 1}}}),
        json!({"id": 37, "method": "tools/call", "params": {"name": "rusterm_set_tab_auto_nudge", "arguments": {}}}),
        json!({"id": 38, "method": "tools/call", "params": {"name": "rusterm_send_message", "arguments": {"to": "a"}}}),
    ];
    let err_lines: Vec<String> = err_cases.iter().map(Value::to_string).collect();
    let resps = send_lines(&err_lines, Ok(json!({})));
    assert_eq!(resps.len(), err_cases.len());
    assert_eq!(resps[0]["error"]["code"], -32602);
    assert_eq!(resps[1]["error"]["code"], -32602);
    assert_eq!(resps[2]["error"]["code"], -32602);
    for r in &resps[3..] {
        assert_eq!(r["result"]["isError"], true, "expected tool error: {r}");
    }

    // Valid calls across every tool + read_screen (text, lines, fallback) + RPC error.
    let valid_calls: Vec<Value> = vec![
        json!({"id": 100, "method": "tools/call", "params": {"name": "rusterm_config_auto_nudge", "arguments": {"enabled": "on"}}}),
        json!({"id": 101, "method": "tools/call", "params": {"name": "rusterm_list_workspaces"}}),
        json!({"id": 102, "method": "tools/call", "params": {"name": "rusterm_create_workspace", "arguments": {"folder": "/tmp"}}}),
        json!({"id": 103, "method": "tools/call", "params": {"name": "rusterm_update_workspace", "arguments": {"workspace": 0, "auto_nudge": "on"}}}),
        json!({"id": 104, "method": "tools/call", "params": {"name": "rusterm_select_workspace", "arguments": {"workspace": 0}}}),
        json!({"id": 105, "method": "tools/call", "params": {"name": "rusterm_pin_workspace", "arguments": {"workspace": "api", "pinned": true}}}),
        json!({"id": 106, "method": "tools/call", "params": {"name": "rusterm_sort_workspaces", "arguments": {"order": "name"}}}),
        json!({"id": 107, "method": "tools/call", "params": {"name": "rusterm_discover_workspace", "arguments": null}}),
        json!({"id": 108, "method": "tools/call", "params": {"name": "rusterm_list_tabs"}}),
        json!({"id": 109, "method": "tools/call", "params": {"name": "rusterm_open_tab", "arguments": {}}}),
        json!({"id": 110, "method": "tools/call", "params": {"name": "rusterm_focus_tab", "arguments": {"session_id": 1}}}),
        json!({"id": 111, "method": "tools/call", "params": {"name": "rusterm_pin_tab", "arguments": {"session_id": 1, "pinned": false}}}),
        json!({"id": 112, "method": "tools/call", "params": {"name": "rusterm_move_tab", "arguments": {"session_id": 1, "index": 0}}}),
        json!({"id": 113, "method": "tools/call", "params": {"name": "rusterm_sort_tabs", "arguments": {"workspace": "api", "order": "status"}}}),
        json!({"id": 114, "method": "tools/call", "params": {"name": "rusterm_close_tab", "arguments": {"session_id": 1, "force": true}}}),
        json!({"id": 115, "method": "tools/call", "params": {"name": "rusterm_reopen_tab"}}),
        json!({"id": 116, "method": "tools/call", "params": {"name": "rusterm_list_closed_tabs"}}),
        json!({"id": 117, "method": "tools/call", "params": {"name": "rusterm_tab_status", "arguments": {"session_id": 1}}}),
        json!({"id": 118, "method": "tools/call", "params": {"name": "rusterm_send_input", "arguments": {"session_id": 1, "text": "ls"}}}),
        json!({"id": 119, "method": "tools/call", "params": {"name": "rusterm_wait_session", "arguments": {"target": "1"}}}),
        json!({"id": 120, "method": "tools/call", "params": {"name": "rusterm_set_tab_auto_nudge", "arguments": {"mode": "on"}}}),
        json!({"id": 121, "method": "tools/call", "params": {"name": "rusterm_send_message", "arguments": {"to": "1", "message": "hi"}}}),
        json!({"id": 122, "method": "tools/call", "params": {"name": "rusterm_message_history"}}),
    ];
    let valid_lines: Vec<String> = valid_calls.iter().map(Value::to_string).collect();
    let resps = send_lines(&valid_lines, Ok(json!({"ok": true})));
    assert_eq!(resps.len(), valid_calls.len());
    for r in &resps {
        assert_eq!(r["result"]["isError"], false, "expected success: {r}");
    }

    // rusterm_read_screen with `text`, `lines`, and RPC error.
    let req = json!({"id": 200, "method": "tools/call", "params": {"name": "rusterm_read_screen", "arguments": {"session_id": 1}}}).to_string();
    let r_text = send_lines(
        std::slice::from_ref(&req),
        Ok(json!({"text": "hello screen"})),
    );
    assert_eq!(r_text[0]["result"]["content"][0]["text"], "hello screen");
    let r_lines = send_lines(std::slice::from_ref(&req), Ok(json!({"lines": ["a", "b"]})));
    assert_eq!(r_lines[0]["result"]["content"][0]["text"], "a\nb");
    let r_err = send_lines(&[req], Err("backend error".into()));
    assert_eq!(r_err[0]["result"]["isError"], true);
}

#[test]
fn control_server_handles_utf8_json_oversized_disconnect_and_active_socket() {
    let _ = client_socket_path();

    let sock = iso_sock("ctl-edge");
    let srv = ControlServer::start(sock.clone(), |env| {
        if env.request.method == "drop_me" {
            drop(env.reply);
            return;
        }
        let _ = env.reply.send(ControlResponse::ok(
            env.request.id,
            json!({"method": env.request.method, "params": env.request.params}),
        ));
    })
    .unwrap();
    assert_eq!(srv.socket_path(), sock.as_path());

    // Starting a second server on the active socket is refused.
    assert!(ControlServer::start(sock.clone(), |_| {}).is_err());

    // Invalid UTF-8, blank line, invalid JSON, valid default id/params, and dropped reply.
    let mut stream = UnixStream::connect(&sock).unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());

    stream.write_all(b"\xff\xfe\n").unwrap();
    stream.write_all(b"   \n").unwrap();
    stream.write_all(b"{not-json}\n").unwrap();
    stream.write_all(b"{\"method\":\"ping\"}\n").unwrap();
    stream
        .write_all(b"{\"id\":9,\"method\":\"drop_me\"}\n")
        .unwrap();
    stream.flush().unwrap();

    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(line.contains("not valid UTF-8"));

    line.clear();
    reader.read_line(&mut line).unwrap();
    assert!(line.contains("invalid request JSON"));

    line.clear();
    reader.read_line(&mut line).unwrap();
    let v: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["id"], 1);

    line.clear();
    reader.read_line(&mut line).unwrap();
    assert!(line.contains("shutting down"));

    // Oversized line (> 1 MiB) receives length error.
    let mut big_stream = UnixStream::connect(&sock).unwrap();
    let mut big_reader = BufReader::new(big_stream.try_clone().unwrap());
    let big = vec![b'a'; 1024 * 1024 + 32];
    let _ = big_stream.write_all(&big);
    let _ = big_stream.write_all(b"\n");
    let _ = big_stream.flush();
    let mut big_resp = String::new();
    big_reader.read_line(&mut big_resp).unwrap();
    assert!(big_resp.contains("exceeds maximum length"));

    // `cli::send_request` error paths: missing socket, abrupt EOF, and `ok: false` without error msg.
    assert!(rusterm::cli::send_request(
        std::path::Path::new("/tmp/hg-nonexistent-ctl-xyz.sock"),
        "workspace.list",
        json!({})
    )
    .is_err());

    let eof_sock = iso_sock("cli-eof");
    let _ = std::fs::remove_file(&eof_sock);
    let eof_listener = std::os::unix::net::UnixListener::bind(&eof_sock).unwrap();
    let eof_thread = std::thread::spawn(move || {
        // First connection: read the request then close without replying (EOF on client read).
        if let Ok((s, _)) = eof_listener.accept() {
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut l = String::new();
            let _ = r.read_line(&mut l);
            let _ = s.shutdown(std::net::Shutdown::Both);
            drop(s);
        }
        // Second connection: reply `{"id":1,"ok":false}` (no `error` string -> fallback error).
        if let Ok((mut s, _)) = eof_listener.accept() {
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut l = String::new();
            let _ = r.read_line(&mut l);
            let _ = s.write_all(b"{\"id\":1,\"ok\":false}\n");
            let _ = s.flush();
        }
    });
    assert!(
        rusterm::cli::send_request(&eof_sock, "workspace.list", json!({}))
            .unwrap_err()
            .contains("closed")
    );
    assert!(rusterm::cli::send_request(&eof_sock, "workspace.list", json!({})).is_err());
    eof_thread.join().unwrap();
    let _ = std::fs::remove_file(&eof_sock);

    // Run the `rusterm` binary directly with `--version` and `--help` to cover `main.rs` CLI dispatch.
    let bin = env!("CARGO_BIN_EXE_rusterm");
    let ver = rusterm_bin::command(bin)
        .arg("--version")
        .output()
        .expect("run rusterm --version");
    assert!(ver.status.success());
    let help = rusterm_bin::command(bin)
        .arg("--help")
        .output()
        .expect("run rusterm --help");
    assert!(help.status.success());

    // `ControlServer::start` error when parent path is a regular file (`create_dir_all` fails).
    let blocker = PathBuf::from(format!("/tmp/hg-ctl-blocker-{}", std::process::id()));
    std::fs::write(&blocker, b"file").unwrap();
    assert!(ControlServer::start(blocker.join("nested/ctl.sock"), |_| {}).is_err());
    let _ = std::fs::remove_file(&blocker);

    // `ControlServer` enforces `MAX_ACTIVE_CLIENTS` (32) by returning a clear error to client #33.
    let cap_sock = iso_sock("ctl-cap");
    let gate = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    let active_in = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let gate_bg = Arc::clone(&gate);
    let active_bg = Arc::clone(&active_in);
    let cap_srv = ControlServer::start(cap_sock.clone(), move |env| {
        active_bg.fetch_add(1, Ordering::AcqRel);
        let (lock, cv) = &*gate_bg;
        let mut released = lock.lock().unwrap();
        while !*released {
            released = cv.wait(released).unwrap();
        }
        let _ = env
            .reply
            .send(ControlResponse::ok(env.request.id, json!({})));
    })
    .unwrap();
    let mut holders = Vec::new();
    for _ in 0..32 {
        let mut s = UnixStream::connect(&cap_sock).unwrap();
        s.write_all(b"{\"id\":1,\"method\":\"hold\"}\n").unwrap();
        s.flush().unwrap();
        holders.push(s);
    }
    let wait_deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while active_in.load(Ordering::Acquire) < 32 && std::time::Instant::now() < wait_deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let extra = UnixStream::connect(&cap_sock).unwrap();
    // The server says no and closes at once, before this side goes on.
    std::thread::sleep(std::time::Duration::from_millis(200));
    // macOS refuses the option when the other side has closed. The answer is
    // there to be read, and a read does not wait then.
    match extra.set_read_timeout(Some(std::time::Duration::from_secs(20))) {
        Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => {}
        set => set.unwrap(),
    }
    let mut extra_reader = BufReader::new(extra);
    let mut cap_line = String::new();
    extra_reader.read_line(&mut cap_line).unwrap();
    assert!(cap_line.contains("too many concurrent control clients"));
    {
        let (lock, cv) = &*gate;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }
    drop(holders);
    drop(cap_srv);
}
