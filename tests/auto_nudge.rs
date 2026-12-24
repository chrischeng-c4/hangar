//! Integration tests for Claude Code Auto-Ask nudge (`#36`, Stitch Screen `c63ede278bcb4b7792ba368670c0f8aa`).

use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use rusterm::auto_nudge::{attach_auto_nudge, AutoNudgeConfig, AutoNudgeNotice};
use rusterm::claude_session::encode_project_dir;
use rusterm::daemon::{DaemonServer, SpawnSessionRequest};
use rusterm::terminal::SpawnOptions;
use rusterm::{Program, Rusterm, Session, Status, Workspace};
use surface_app::Runtime;

fn temp_sock(label: &str) -> PathBuf {
    PathBuf::from(format!(
        "/tmp/rusterm-nudge-{label}-{}.sock",
        std::process::id()
    ))
}

fn temp_projects_dir(label: &str) -> PathBuf {
    let dir = PathBuf::from(format!(
        "/tmp/rusterm-claude-proj-{label}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_claude_turn(projects_dir: &Path, cwd: &Path, uuid: &str, text: &str) {
    let dir = projects_dir.join(encode_project_dir(cwd));
    std::fs::create_dir_all(&dir).unwrap();
    let line = serde_json::json!({
        "type": "assistant",
        "uuid": uuid,
        "message": {
            "id": uuid,
            "content": [{ "type": "text", "text": text }]
        }
    });
    std::fs::write(dir.join("active.jsonl"), format!("{line}\n")).unwrap();
}

#[test]
fn working_to_done_with_plain_text_question_auto_nudges_real_pty_after_debounce() {
    let sock = temp_sock("fire");
    let projects = temp_projects_dir("fire");
    let cwd = std::fs::canonicalize("/tmp").unwrap();
    write_claude_turn(
        &projects,
        &cwd,
        "turn-ask-1",
        "請選擇你要哪一種實作方式：\n1. 方案 A\n2. 方案 B\n要選哪一個？",
    );

    let daemon = DaemonServer::start(&sock).unwrap();
    let config = AutoNudgeConfig {
        enabled: true,
        debounce: Duration::from_millis(120),
        projects_dir: Some(projects.clone()),
        ..AutoNudgeConfig::default()
    };
    let handle = attach_auto_nudge(daemon.state().clone(), config);

    let mut opts = SpawnOptions::new("/bin/sh", &cwd)
        .args([
            "-c",
            &format!(
                "{} IFS= read -r line; echo \"NUDGED:$line\"; sleep 5",
                turn_ends_read_late("")
            ),
        ])
        .env("PATH", "/usr/bin:/bin");
    opts.inherit_env = false;
    let req = SpawnSessionRequest::from_options("devops".into(), opts, false);
    let info = daemon.state().spawn_session(req).unwrap();
    let transport = daemon.state().get_transport(info.id).unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let lines = transport.tail_lines(40).join("\n");
        if lines.contains("NUDGED:") && lines.contains("AskUserQuestion") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "auto-nudge never arrived in PTY; tail:\n{lines}"
        );
        thread::sleep(Duration::from_millis(25));
    }

    assert_eq!(handle.nudge_count(info.id), 1);

    drop(handle);
    daemon.shutdown();
    let _ = std::fs::remove_dir_all(&projects);
}

/// Claude Code finishes a turn, with `draft` in its input box.
fn turn_ends(draft: &str) -> String {
    let edge = "─".repeat(80);
    format!(
        "printf '\\033]7501;state=working:app=claude-code\\007'; sleep 0.25; \
         printf '  effort\\r\\n{edge}\\r\\n❯ {draft}\\0337\\r\\n{edge}\\r\\n  status\\0338'; \
         printf '\\033]7501;state=done:app=claude-code\\007';"
    )
}

/// [`turn_ends`] as a reader sees it that is late: both reports at once.
fn turn_ends_read_late(draft: &str) -> String {
    let edge = "─".repeat(80);
    format!(
        "printf '  effort\\r\\n{edge}\\r\\n❯ {draft}\\0337\\r\\n{edge}\\r\\n  status\\0338'; \
         printf '\\033]7501;state=working:app=claude-code\\007\\033]7501;state=done:app=claude-code\\007';"
    )
}

/// The user writes already, so nobody asks for them (#238).
#[test]
fn a_draft_in_the_input_box_is_not_nudged() {
    let sock = temp_sock("draft");
    let projects = temp_projects_dir("draft");
    let cwd = std::fs::canonicalize("/tmp").unwrap();
    write_claude_turn(
        &projects,
        &cwd,
        "turn-draft-1",
        "Option A: fast\nOption B: safe\nWhich option do you prefer?",
    );
    let daemon = DaemonServer::start(&sock).unwrap();
    let config = AutoNudgeConfig {
        enabled: true,
        debounce: Duration::from_millis(120),
        projects_dir: Some(projects.clone()),
        ..AutoNudgeConfig::default()
    };
    let handle = attach_auto_nudge(daemon.state().clone(), config);
    let mut tabs = Vec::new();
    // The empty one shows when the nudge would have come.
    for draft in ["my draft", ""] {
        let late = if draft.is_empty() { "" } else { "sleep 1; " };
        let script = format!("{late}stty -echo; {} exec cat", turn_ends(draft));
        let mut opts = SpawnOptions::new("/bin/sh", &cwd)
            .args(["-c", &script])
            .env("PATH", "/usr/bin:/bin");
        opts.inherit_env = false;
        let req = SpawnSessionRequest::from_options("devops".into(), opts, false);
        tabs.push(daemon.state().spawn_session(req).unwrap().id);
    }
    let text = |id| {
        let tab = daemon.state().get_transport(id).unwrap();
        tab.tail_lines(40).join("\n")
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while !text(tabs[1]).contains("Please present") {
        assert!(Instant::now() < deadline, "no nudge: {}", text(tabs[1]));
        thread::sleep(Duration::from_millis(25));
    }
    thread::sleep(Duration::from_millis(300));
    assert!(text(tabs[0]).contains("❯ my draft"), "{}", text(tabs[0]));
    assert!(!text(tabs[0]).contains("Please"), "{}", text(tabs[0]));

    drop(handle);
    daemon.shutdown();
    let _ = std::fs::remove_dir_all(&projects);
}

#[test]
fn user_input_during_debounce_cancels_pending_nudge() {
    let sock = temp_sock("cancel");
    let projects = temp_projects_dir("cancel");
    let cwd = std::fs::canonicalize("/tmp").unwrap();
    write_claude_turn(
        &projects,
        &cwd,
        "turn-cancel-1",
        "Option A: fast\nOption B: safe\nWhich option do you prefer?",
    );

    let daemon = DaemonServer::start(&sock).unwrap();
    let config = AutoNudgeConfig {
        enabled: true,
        debounce: Duration::from_millis(350),
        projects_dir: Some(projects.clone()),
        ..AutoNudgeConfig::default()
    };
    let handle = attach_auto_nudge(daemon.state().clone(), config);

    let mut opts = SpawnOptions::new("/bin/sh", &cwd)
        .args([
            "-c",
            "printf '\\033]7501;state=working:app=claude-code\\033\\\\'; sleep 0.25; printf '\\033]7501;state=done:app=claude-code\\033\\\\'; echo READY; sleep 5",
        ])
        .env("PATH", "/usr/bin:/bin");
    opts.inherit_env = false;
    let req = SpawnSessionRequest::from_options("devops".into(), opts, false);
    let info = daemon.state().spawn_session(req).unwrap();
    let transport = daemon.state().get_transport(info.id).unwrap();

    // Wait for Done to be reported and debounce to start.
    let deadline = Instant::now() + Duration::from_secs(3);
    while !transport.tail_lines(20).join("\n").contains("READY") {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(15));
    }
    thread::sleep(Duration::from_millis(600));

    // Human types during the 350ms debounce window -> must cancel the nudge!
    transport.write_user(b"A\r").unwrap();

    // Wait past the debounce window and verify nudge_count remains 0.
    thread::sleep(Duration::from_millis(450));
    assert_eq!(
        handle.nudge_count(info.id),
        0,
        "human input during debounce must cancel the pending nudge"
    );

    drop(handle);
    daemon.shutdown();
    let _ = std::fs::remove_dir_all(&projects);
}

#[test]
fn gui_context_row_auto_ask_pill_toggles_and_shows_inline_nudge_notice() {
    let mut session = Session::new("~/dev/rusterm", Some("main"), Program::Claude, Status::Done);
    session.auto_nudge_notice = Some(AutoNudgeNotice {
        reason: "explicit_choice_prompt".into(),
        debounce_ms: 1500,
    });
    let rusterm = Rusterm::new(vec![Workspace::new("devops", vec![session])]);
    let mut ui = Runtime::new(rusterm::app(|| {}, rusterm)).expect("valid view");

    // 1. The pill of the Inspector renders and opens Tab Settings dialog.
    ui.set_viewport(1280., 800.).unwrap();
    ui.activate("inspector-toggle-btn").unwrap();
    assert!(
        ui.dom().by_id("info-auto-nudge").is_some(),
        "Auto-Ask pill in the Inspector"
    );

    // 2. Inline 40px nudge strip renders notice + anti-loop 1/1 + dismiss button.
    assert!(
        ui.dom().by_id("auto-nudge-strip").is_some(),
        "inline auto-nudge strip must render when session has a notice"
    );
    let strip_id = ui.dom().by_id("auto-nudge-strip").unwrap();
    let mut texts = Vec::new();
    let mut stack = vec![strip_id];
    while let Some(node) = stack.pop() {
        let name = ui.dom().get(node).unwrap().name();
        if !name.is_empty() {
            texts.push(name.to_owned());
        }
        let children: Vec<_> = ui.dom().children(node).collect();
        stack.extend(children.into_iter().rev());
    }
    let joined = texts.join(" ");
    assert!(
        joined.contains("Auto-nudged → AskUserQuestion (1.5s)"),
        "expected Stitch notice text, got: {joined}"
    );
    assert!(
        joined.contains("anti-loop 1/1"),
        "expected anti-loop badge, got: {joined}"
    );

    // 3. Clicking dismiss removes the inline notice strip.
    ui.activate("auto-nudge-dismiss").unwrap();
    assert!(ui.dom().by_id("auto-nudge-strip").is_none());

    // 4. Clicking #info-auto-nudge opens Tab Settings with Inherit / On / Off controls.
    ui.activate("info-auto-nudge").unwrap();
    assert!(ui.dom().by_id("tab-settings-dialog").is_some());
    ui.activate("tab-auto-nudge-on").unwrap();
    ui.activate("tab-auto-nudge-off").unwrap();
    ui.activate("tab-auto-nudge-inherit").unwrap();
    ui.activate("tab-settings-close").unwrap();
    assert!(ui.dom().by_id("tab-settings-dialog").is_none());
}
