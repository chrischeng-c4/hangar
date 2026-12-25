//! Behavioral coverage tests for `worktree_diff`, `claude_session`,
//! `auto_nudge`, `sys_metrics`, and GUI view/action paths (`src/view.rs`,
//! `src/lib.rs`).

#[path = "support/home.rs"]
mod home;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rusterm::auto_nudge::{
    AutoNudgeEngine, AutoNudgeNotice, HeuristicQuestionClassifier, QuestionClassifier,
};
use rusterm::claude_session::{
    default_projects_dir, encode_project_dir, extract_latest_assistant_turn_from_file,
    find_latest_assistant_turn_in, from_tail_lines,
};
use rusterm::sys_metrics::{
    format_session_badge, AlertLevel, MemoryPressure, SessionMetrics, SystemMetrics,
};
use rusterm::terminal::{BlockKind, State};
use rusterm::worktree_diff::{inspect, DiffBase, FileStatus};
use rusterm::{Program, Rusterm, Session, Status, Workspace};
use weave_desktop::testing::Harness;

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn scratch_dir(tag: &str) -> PathBuf {
    let n = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = PathBuf::from(format!(
        "/tmp/hg-mod-cov-{}-{}-{n}",
        std::process::id(),
        tag
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_git(dir: &Path, args: &[&str]) {
    let out = Command::new("/usr/bin/git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn worktree_diff_covers_merge_base_file_statuses_counts_and_non_git_error() {
    assert_eq!(DiffBase::Head, DiffBase::default());

    // Non-git directory returns clean error.
    let non_git = scratch_dir("nongit");
    assert!(inspect(&non_git, DiffBase::Head).is_err());
    let _ = fs::remove_dir_all(&non_git);

    // Git repo with main + feature branch + added/modified/deleted/untracked files.
    let repo = scratch_dir("git");
    run_git(&repo, &["init", "-b", "main"]);
    run_git(&repo, &["config", "user.email", "test@example.com"]);
    run_git(&repo, &["config", "user.name", "Test"]);
    fs::write(repo.join("keep.txt"), "one\ntwo\nthree\n").unwrap();
    fs::write(repo.join("drop.txt"), "bye\n").unwrap();
    run_git(&repo, &["add", "."]);
    run_git(&repo, &["commit", "-m", "base"]);

    run_git(&repo, &["checkout", "-b", "feature/cov"]);
    fs::write(repo.join("added.txt"), "hello\nworld\n").unwrap();
    run_git(&repo, &["add", "added.txt"]);
    run_git(&repo, &["commit", "-m", "add file"]);

    // Modify keep.txt, delete drop.txt, add untracked.txt.
    fs::write(repo.join("keep.txt"), "one\nchanged\nthree\n").unwrap();
    fs::remove_file(repo.join("drop.txt")).unwrap();
    fs::write(repo.join("untracked.txt"), "fresh1\nfresh2\n").unwrap();

    // Against main: added.txt (+2), keep.txt (+1 -1), drop.txt (-1), untracked.txt (+2).
    let mb = inspect(&repo, DiffBase::MergeBase).unwrap();
    assert_eq!(mb.base, DiffBase::MergeBase);
    assert!(mb.files.iter().any(|f| f.status == FileStatus::Added));
    assert!(mb.files.iter().any(|f| f.status == FileStatus::Modified));
    assert!(mb.files.iter().any(|f| f.status == FileStatus::Deleted));
    assert!(mb.files.iter().any(|f| f.status == FileStatus::Untracked));
    assert_eq!(mb.files.len(), 4);
    assert_eq!(mb.total_additions, 5);
    assert_eq!(mb.total_deletions, 2);

    // Against HEAD: keep.txt (+1 -1), drop.txt (-1), untracked.txt (+2).
    let head = inspect(&repo, DiffBase::Head).unwrap();
    assert_eq!(head.base, DiffBase::Head);
    assert_eq!(head.files.len(), 3);
    assert_eq!(head.total_additions, 3);
    assert_eq!(head.total_deletions, 2);

    let _ = fs::remove_dir_all(&repo);
}

#[test]
fn claude_session_covers_string_blocks_fallbacks_malformed_lines_and_mtime() {
    let _ = default_projects_dir();
    let base = scratch_dir("claude");
    let cwd = Path::new("/tmp/my.project/dir");
    let proj = base.join(encode_project_dir(cwd));
    fs::create_dir_all(&proj).unwrap();

    // Non-jsonl file is ignored.
    fs::write(proj.join("notes.txt"), "ignored").unwrap();

    // Older jsonl with string content and no uuid -> uses message.id.
    let old_file = proj.join("a-old.jsonl");
    fs::write(
        &old_file,
        concat!(
            "not json\n",
            "\n",
            r#"{"type":"assistant","message":{"id":"m-str","content":"  hello string  "}}"#,
            "\n"
        ),
    )
    .unwrap();
    let t_old = extract_latest_assistant_turn_from_file(&old_file).unwrap();
    assert_eq!(t_old.turn_key, "m-str");
    assert_eq!(t_old.text, "hello string");

    // Newer jsonl with non-array/empty records skipped and hash fallback when no uuid/id.
    std::thread::sleep(Duration::from_millis(20));
    let new_file = proj.join("b-new.jsonl");
    fs::write(
        &new_file,
        concat!(
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"part1"},{"type":"thinking","text":"skip"},{"type":"text","text":"part2"}]}}"#,
            "\n",
            r#"{"type":"assistant","message":{"content":123}}"#,
            "\n",
            r#"{"type":"assistant","message":{"content":[]}}"#,
            "\n"
        ),
    )
    .unwrap();
    let t_new = find_latest_assistant_turn_in(&base, cwd).unwrap();
    assert_eq!(t_new.text, "part1\npart2");
    assert!(!t_new.turn_key.is_empty());

    // Missing file / empty tail lines -> None.
    assert!(extract_latest_assistant_turn_from_file(&proj.join("missing.jsonl")).is_none());
    assert!(from_tail_lines(&["   ".into(), "".into()]).is_none());

    // >24 lines truncated to last 24 lines.
    let many: Vec<String> = (1..=35).map(|i| format!("tail-{i}")).collect();
    let tail_turn = from_tail_lines(&many).unwrap();
    assert!(!tail_turn.text.contains("tail-1\n"));
    assert!(tail_turn.text.contains("tail-35"));

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn auto_nudge_classifier_and_engine_cover_all_exclusions_triggers_and_controls() {
    let c = HeuristicQuestionClassifier;

    // Empty & exclusions (fail-closed).
    assert!(!c.classify("   ").should_nudge);
    assert!(
        !c.classify("Please run `! idp login` first\nWhich option?")
            .should_nudge
    );
    assert!(
        !c.classify("Run manually:\n! cargo build\nShould I proceed?")
            .should_nudge
    );
    assert!(
        !c.classify("請在終端機執行 git push\n要繼續嗎？")
            .should_nudge
    );
    assert!(
        !c.classify(
            "AskUserQuestion cannot be used here so using plain text fallback. Which option?"
        )
        .should_nudge
    );
    assert!(!c.classify("All done! 還有什麼需要幫忙的嗎？").should_nudge);
    assert!(
        !c.classify("Finished refactoring.\nLet me know if you need anything else?")
            .should_nudge
    );
    assert!(!c.classify("Build succeeded with 0 warnings.").should_nudge);

    // Positive triggers: Chinese & English choice prompts, Option A/B, bullets + ?, binary confirms.
    assert!(c.classify("請回「A」或「B」").should_nudge);
    assert!(c.classify("你要選哪個方案？").should_nudge);
    assert!(c.classify("Which approach would you prefer?").should_nudge);
    // Bare Option A/B without a question mark or choice prompt is NOT nudged (avoids false positives on status summaries).
    assert!(
        !c.classify("Option A: fast\nOption B: thorough")
            .should_nudge
    );
    assert!(
        c.classify("Option A: fast\nOption B: thorough\nWhich one?")
            .should_nudge
    );
    assert!(
        c.classify("Option 1: sqlite\nOption 2: postgres\nWhich should I use?")
            .should_nudge
    );
    assert!(
        c.classify("A) Keep current\nB) Rewrite\nReady?")
            .should_nudge
    );
    assert!(c.classify("- First\n- Second\nWhich one?").should_nudge);
    assert!(c.classify("要我直接套用修改嗎？").should_nudge);
    assert!(
        c.classify("Should I proceed with the deployment?")
            .should_nudge
    );

    // Engine controls: set_enabled(false) cancels pending, set_prompt, BlockKind::Question reset.
    let mut engine = AutoNudgeEngine::default();
    assert!(engine.is_enabled());
    engine.set_debounce(Duration::from_millis(50));
    engine.set_prompt("custom prompt");
    let now = Instant::now();
    engine.observe(1, Program::Claude, State::Working, None, 0, now);
    engine.observe(1, Program::Claude, State::Done, None, 0, now);
    assert!(engine.has_pending(1));
    assert_eq!(engine.nudge_count(1), 0);

    engine.set_enabled(false);
    assert!(!engine.is_enabled());
    assert!(!engine.has_pending(1));
    engine.set_enabled(true);

    // Re-arm and confirm BlockKind::Question resets anti-loop state.
    engine.observe(1, Program::Claude, State::Working, None, 0, now);
    engine.observe(
        1,
        Program::Claude,
        State::Blocked,
        Some(BlockKind::Question),
        0,
        now,
    );
    assert!(!engine.has_pending(1));
}

#[test]
fn sys_metrics_helpers_and_alert_levels() {
    const GIB: u64 = 1024 * 1024 * 1024;
    let mut m = SystemMetrics {
        cpu_total_pct: 90.0,
        mem_used_bytes: 30 * GIB,
        mem_total_bytes: 64 * GIB,
        mem_pressure: MemoryPressure::Normal,
        disk_avail_bytes: 100 * GIB,
        disk_total_bytes: 500 * GIB,
        ..SystemMetrics::default()
    };
    assert_eq!(m.alert_level(), AlertLevel::Warning);
    m.cpu_total_pct = 10.0;
    assert_eq!(m.alert_level(), AlertLevel::Normal);
    m.mem_pressure = MemoryPressure::Critical;
    assert_eq!(m.alert_level(), AlertLevel::Critical);
    m.mem_pressure = MemoryPressure::Warn;
    assert_eq!(m.alert_level(), AlertLevel::Warning);
    m.mem_pressure = MemoryPressure::Normal;
    m.disk_avail_bytes = 5 * GIB;
    assert_eq!(m.alert_level(), AlertLevel::Critical);
    m.disk_avail_bytes = 40 * GIB;
    assert_eq!(m.alert_level(), AlertLevel::Warning);
    m.disk_avail_bytes = 100 * GIB;
    m.mem_used_bytes = 62 * GIB;
    assert_eq!(m.alert_level(), AlertLevel::Critical);

    let sm = SessionMetrics {
        session_id: 1,
        label: "api".into(),
        procs: 1,
        cpu_pct: 12.0,
        rss_bytes: 512 * 1024 * 1024,
    };
    assert!(format_session_badge(&sm).unwrap().contains("1 proc"));
    assert!(format_session_badge(&SessionMetrics::default()).is_none());
}

#[test]
fn gui_renders_auto_nudge_strip_and_settings_actions() {
    let mut session = Session::new(
        "~/dev/repo",
        Some("feature/x"),
        Program::Claude,
        Status::Waiting,
    );
    session.auto_nudge_notice = Some(AutoNudgeNotice {
        reason: "explicit_choice_prompt".into(),
        debounce_ms: 1500,
    });

    let mut rusterm = Rusterm::new(vec![Workspace::new("alpha", vec![session])]);
    rusterm.daemon_connected = true;
    let mut h = Harness::open(1280., 800., move |wake| {
        rusterm::app(move || wake.wake(), rusterm)
    });
    h.draw();
    h.draw();

    // Auto-Ask pill opens Tab Settings dialog, and strip dismiss removes the notice.
    h.runtime_mut().activate("inspector-toggle-btn").unwrap();
    h.draw();
    assert!(h.runtime().dom().by_id("info-auto-nudge").is_some());
    assert!(h.runtime().dom().by_id("auto-nudge-strip").is_some());
    h.runtime_mut().activate("auto-nudge-dismiss").unwrap();
    h.draw();
    assert!(h.runtime().dom().by_id("auto-nudge-strip").is_none());
    h.runtime_mut().activate("info-auto-nudge").unwrap();
    h.draw();
    assert!(h.runtime().dom().by_id("tab-settings-dialog").is_some());
    h.runtime_mut().activate("tab-settings-close").unwrap();
    h.draw();
    assert!(h.runtime().dom().by_id("tab-settings-dialog").is_none());
}

#[test]
fn sys_metrics_deadband_telemetry_view_states_and_worktree_diff_edges() {
    use rusterm::rush_bridge::{FallbackTelemetry, FormTelemetry, TelemetrySnapshot};
    use rusterm::sys_metrics::{should_wake_closed, MemoryPressure, SessionMetrics, SystemMetrics};
    use rusterm::worktree_diff::{inspect, DiffBase, FileStatus};
    use rusterm::{Program, Rusterm, Session, Status, Workspace};
    use surface_app::Event;

    // 1. `should_wake_closed` exercises mem, gpu, disk, and session-badge deadbands.
    let base = SystemMetrics {
        cpu_total_pct: 20.0,
        mem_total_bytes: 32 * 1024 * 1024 * 1024,
        mem_used_bytes: 10 * 1024 * 1024 * 1024,
        gpu_util_pct: Some(10.0),
        disk_total_bytes: 500 * 1024 * 1024 * 1024,
        disk_avail_bytes: 100 * 1024 * 1024 * 1024,
        sessions: vec![SessionMetrics {
            session_id: 1,
            label: "s1".into(),
            cpu_pct: 2.0,
            rss_bytes: 50 * 1024 * 1024,
            procs: 1,
        }],
        ..Default::default()
    };
    assert!(!should_wake_closed(&base, &base, Some(1)));

    let mut mem_shift = base.clone();
    mem_shift.mem_used_bytes += 512 * 1024 * 1024;
    assert!(should_wake_closed(&base, &mem_shift, Some(1)));

    let mut gpu_on = base.clone();
    gpu_on.gpu_util_pct = Some(30.0);
    assert!(should_wake_closed(&base, &gpu_on, Some(1)));
    let mut gpu_shift = gpu_on.clone();
    gpu_shift.gpu_util_pct = Some(35.0);
    assert!(should_wake_closed(&gpu_on, &gpu_shift, Some(1)));

    let mut disk_low = base.clone();
    disk_low.disk_avail_bytes = 50 * 1024 * 1024 * 1024;
    assert!(should_wake_closed(&base, &disk_low, Some(1)));
    let mut disk_shift = disk_low.clone();
    disk_shift.disk_avail_bytes = 49 * 1024 * 1024 * 1024;
    assert!(should_wake_closed(&disk_low, &disk_shift, Some(1)));

    let mut badge_shift = base.clone();
    badge_shift.sessions[0].cpu_pct = 95.0;
    assert!(should_wake_closed(&base, &badge_shift, Some(1)));

    // 2. Render Telemetry Panel across alert states, all route_look variants,
    //    empty session labels, and scroll-input edge cases.
    let s0 = Session::new("~/dev", None, Program::Claude, Status::Running);
    let mut rusterm = Rusterm::new(vec![Workspace::new("ws", vec![s0])]);
    rusterm.telemetry_open = true;
    rusterm.sys_metrics = Some(SystemMetrics {
        cpu_total_pct: 92.0,
        cpu_user_pct: 70.0,
        cpu_sys_pct: 22.0,
        gpu_util_pct: Some(55.0),
        gpu_wired_bytes: Some(4 * 1024 * 1024 * 1024),
        mem_total_bytes: 32 * 1024 * 1024 * 1024,
        mem_used_bytes: 28 * 1024 * 1024 * 1024,
        mem_pressure: MemoryPressure::Critical,
        disk_total_bytes: 500 * 1024 * 1024 * 1024,
        disk_avail_bytes: 12 * 1024 * 1024 * 1024,
        sessions: vec![
            SessionMetrics {
                session_id: 10,
                label: String::new(),
                cpu_pct: 12.0,
                rss_bytes: 300 * 1024 * 1024,
                procs: 2,
            },
            SessionMetrics {
                session_id: 999,
                label: String::new(),
                cpu_pct: 1.0,
                rss_bytes: 20 * 1024 * 1024,
                procs: 1,
            },
        ],
        ..Default::default()
    });
    let mut top_forms = Vec::new();
    for (i, route) in [
        "rush_inproc",
        "rush_daemon",
        "rush_ext",
        "fallback_zsh",
        "fallback_bash",
        "fallback_sh",
        "blocked",
        "unknown_route",
        "rush_inproc",
        "rush_daemon",
        "rush_ext",
        "fallback_bash",
    ]
    .iter()
    .enumerate()
    {
        top_forms.push(FormTelemetry {
            form: format!("cmd-{i}"),
            count: (i as u64) + 1,
            route: (*route).into(),
            total_cpu_us: 1_500_000,
            total_wall_us: 2_000_000,
            max_wall_us: 500,
        });
    }
    rusterm.telemetry = Some(TelemetrySnapshot {
        m1_no_shell_pct: 95.0,
        gate_limit: 4,
        top_forms,
        top_fallbacks: vec![FallbackTelemetry {
            reason: "subshell".into(),
            count: 3,
        }],
        ..Default::default()
    });

    let mut h = Harness::open(1280., 800., move |wake| {
        rusterm::app(move || wake.wake(), rusterm)
    });
    h.draw();
    h.draw();

    // Scroll telemetry-forms-table down, up, and zero-delta.
    let table_id = h.runtime().dom().by_id("telemetry-forms-table").unwrap();
    let bounds = h.runtime().computed().unwrap().nodes[table_id.index()].bounds;
    let cx = bounds.x + bounds.width * 0.5;
    let cy = bounds.y + bounds.height * 0.5;
    let _ = h.runtime_mut().dispatch(Event::Scroll {
        x: cx,
        y: cy,
        delta_x: 0.0,
        delta_y: 20.0,
    });
    h.draw();
    let _ = h.runtime_mut().dispatch(Event::Scroll {
        x: cx,
        y: cy,
        delta_x: 0.0,
        delta_y: -20.0,
    });
    h.draw();
    let _ = h.runtime_mut().dispatch(Event::Scroll {
        x: cx,
        y: cy,
        delta_x: 0.0,
        delta_y: 0.0,
    });
    h.draw();

    // Also render Warn memory pressure & empty forms (max_scroll == 0) scroll no-op.
    let mut rusterm_warn = Rusterm::new(vec![Workspace::new(
        "w",
        vec![Session::new("~/s", None, Program::Claude, Status::Idle)],
    )]);
    rusterm_warn.telemetry_open = true;
    rusterm_warn.sys_metrics = Some(SystemMetrics {
        mem_pressure: MemoryPressure::Warn,
        disk_total_bytes: 500 * 1024 * 1024 * 1024,
        disk_avail_bytes: 40 * 1024 * 1024 * 1024,
        ..Default::default()
    });
    rusterm_warn.telemetry = Some(TelemetrySnapshot::default());
    let mut hw = Harness::open(1280., 800., move |wake| {
        rusterm::app(move || wake.wake(), rusterm_warn)
    });
    hw.draw();
    let tid = hw.runtime().dom().by_id("telemetry-forms-table").unwrap();
    let trect = hw.runtime().computed().unwrap().nodes[tid.index()].bounds;
    let _ = hw.runtime_mut().dispatch(Event::Scroll {
        x: trect.x + trect.width * 0.5,
        y: trect.y + trect.height * 0.5,
        delta_x: 0.0,
        delta_y: 10.0,
    });
    hw.draw();

    // 3. `worktree_diff::inspect` edge cases: clean repo, MergeBase without main/master,
    //    staged added file, and deleted file.
    let repo = scratch_dir("diff-edges");
    run_git(&repo, &["init", "-b", "topic-only"]);
    run_git(&repo, &["config", "user.email", "test@example.com"]);
    run_git(&repo, &["config", "user.name", "Test"]);
    fs::write(repo.join("keep.txt"), "hello\n").unwrap();
    fs::write(repo.join("gone.txt"), "bye\n").unwrap();
    run_git(&repo, &["add", "."]);
    run_git(&repo, &["commit", "-m", "init"]);

    // Clean repo -> no changed files, MergeBase falls back to HEAD when no main/master exists.
    let clean = inspect(&repo, DiffBase::MergeBase).unwrap();
    assert!(clean.files.is_empty());
    assert_eq!(clean.total_additions, 0);
    assert_eq!(clean.total_deletions, 0);

    // Delete `gone.txt` and stage new `added.txt`.
    fs::remove_file(repo.join("gone.txt")).unwrap();
    fs::write(repo.join("added.txt"), "brand new\n").unwrap();
    run_git(&repo, &["add", "added.txt"]);
    let dirty = inspect(&repo, DiffBase::Head).unwrap();
    assert!(dirty
        .files
        .iter()
        .any(|f| f.path == "added.txt" && f.status == FileStatus::Added));
    assert!(dirty
        .files
        .iter()
        .any(|f| f.path == "gone.txt" && f.status == FileStatus::Deleted));
    let _ = fs::remove_dir_all(&repo);
}
