//! Auto-nudge engine for Claude Code sessions (#36).
//!
//! Detects `Working -> Done` (non-`BlockKind::Question`) transitions on Claude
//! Code tabs, classifies whether the last assistant turn asked a plain-text
//! decision/choice question that should have used `AskUserQuestion`, and
//! schedules a debounced, anti-loop-protected nudge prompt.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::claude_session::{self, AssistantTurn};
use crate::daemon::{DaemonEvent, DaemonState};
use crate::terminal::{BlockKind, State};
use crate::Program;

/// Default debounce window after `Working -> Done` before sending a nudge.
pub const DEFAULT_DEBOUNCE: Duration = Duration::from_millis(1500);

/// Default nudge prompt sent to Claude Code when a plain-text question is detected.
pub const DEFAULT_NUDGE_PROMPT: &str = "Please present the pending choice or confirmation using the AskUserQuestion tool instead of plain text (unless it requires the user to run manual terminal commands).";

/// Lightweight notice attached to a session when Hangar auto-nudges it,
/// rendered in the 40px inline strip above the terminal (Stitch Screen `c63ede278bcb4b7792ba368670c0f8aa`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoNudgeNotice {
    pub reason: String,
    pub debounce_ms: u64,
}

/// Configuration for [`attach_auto_nudge`].
#[derive(Clone, Debug)]
pub struct AutoNudgeConfig {
    pub enabled: bool,
    pub debounce: Duration,
    pub prompt: String,
    /// Optional override for `~/.claude/projects` (used by isolated tests).
    pub projects_dir: Option<PathBuf>,
}

impl Default for AutoNudgeConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            debounce: DEFAULT_DEBOUNCE,
            prompt: DEFAULT_NUDGE_PROMPT.to_owned(),
            projects_dir: None,
        }
    }
}

/// Classification output from a [`QuestionClassifier`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decision {
    pub should_nudge: bool,
    pub reason: &'static str,
}

impl Decision {
    pub const fn yes(reason: &'static str) -> Self {
        Self {
            should_nudge: true,
            reason,
        }
    }

    pub const fn no(reason: &'static str) -> Self {
        Self {
            should_nudge: false,
            reason,
        }
    }
}

/// Pluggable classifier interface (Phase 1: [`HeuristicQuestionClassifier`];
/// Phase 2: optional local LLM classifier).
pub trait QuestionClassifier: Send + Sync {
    fn classify(&self, text: &str) -> Decision;
}

/// Zero-dependency, fail-closed heuristic classifier (Phase 1 MVP).
#[derive(Clone, Copy, Debug, Default)]
pub struct HeuristicQuestionClassifier;

impl QuestionClassifier for HeuristicQuestionClassifier {
    fn classify(&self, text: &str) -> Decision {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Decision::no("empty");
        }
        let lower = trimmed.to_lowercase();

        // 1. Strict exclusions FIRST (fail-closed).
        if has_manual_command_checklist(trimmed, &lower) {
            return Decision::no("manual_terminal_commands");
        }
        if has_explicit_fallback_explanation(&lower) {
            return Decision::no("explicit_plain_text_fallback");
        }
        if is_polite_sign_off(trimmed, &lower) {
            return Decision::no("polite_sign_off");
        }

        // 2. Positive triggers: explicit choice prompts.
        if has_explicit_choice_prompt(trimmed, &lower) {
            return Decision::yes("explicit_choice_prompt");
        }

        // 3. Positive triggers: 2+ numbered/lettered/bulleted options with a question.
        if has_option_list_with_question(trimmed) {
            return Decision::yes("option_list_question");
        }

        // 4. Positive triggers: binary proceed/action confirmation question.
        if has_binary_confirmation_question(trimmed) {
            return Decision::yes("binary_confirmation_question");
        }

        // 5. Fail-closed default.
        Decision::no("no_actionable_plain_text_question")
    }
}

fn has_manual_command_checklist(text: &str, lower: &str) -> bool {
    // Claude Code `! <cmd>` manual shell instructions or explicit manual-run checklists.
    if text.contains("`! ") || lower.contains("run manually") || text.contains("手動執行") {
        return true;
    }
    text.lines().any(|line| {
        let l = line.trim_start();
        l.starts_with("! ")
            || l.starts_with("- `! ")
            || l.starts_with("* `! ")
            || l.contains("請在終端機執行")
            || l.contains("run these commands")
            || l.contains("run the following command")
    })
}

fn has_explicit_fallback_explanation(lower: &str) -> bool {
    lower.contains("askuserquestion")
        && (lower.contains("fallback")
            || lower.contains("plain text")
            || lower.contains("permission")
            || lower.contains("instead")
            || lower.contains("無法使用")
            || lower.contains("改用純文字"))
}

fn is_polite_sign_off(text: &str, lower: &str) -> bool {
    let last_non_empty = text
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let last_lower = last_non_empty.to_lowercase();

    let sign_offs = [
        "還有什麼需要幫忙的嗎",
        "還有其他需要幫忙",
        "還有什麼我可以幫忙",
        "有需要我幫忙",
        "如果有其他問題",
        "有任何問題隨時告訴我",
        "let me know if you need anything else",
        "anything else i can help",
        "is there anything else",
        "how else can i help",
        "feel free to ask",
        "what would you like to do next",
    ];
    sign_offs
        .iter()
        .any(|phrase| last_lower.contains(phrase) || (lower.len() < 120 && lower.contains(phrase)))
}

fn has_explicit_choice_prompt(text: &str, lower: &str) -> bool {
    let zh_markers = [
        "請回「",
        "請回覆「",
        "請選擇",
        "要哪一種",
        "要選哪個",
        "要選哪一",
        "你想選哪",
        "你要哪個",
        "傾向哪一種",
        "偏好哪一種",
        "請告訴我你要選",
    ];
    if zh_markers.iter().any(|m| text.contains(m)) {
        return true;
    }
    let en_markers = [
        "which option",
        "which approach",
        "which one would you",
        "which would you prefer",
        "please choose",
        "please select",
        "option a",
        "option 1",
    ];
    let has_option_pair = (lower.contains("option a") && lower.contains("option b"))
        || (lower.contains("option 1") && lower.contains("option 2"));
    if has_option_pair {
        return true;
    }
    en_markers.iter().take(6).any(|m| lower.contains(m))
}

fn has_option_list_with_question(text: &str) -> bool {
    let mut option_lines = 0usize;
    let mut ends_with_question = false;
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        ends_with_question = l.ends_with('?') || l.ends_with('？');
        if is_option_bullet(l) {
            option_lines += 1;
        }
    }
    option_lines >= 2 && ends_with_question
}

fn is_option_bullet(line: &str) -> bool {
    let bytes = line.as_bytes();
    if bytes.len() >= 3
        && (bytes[0].is_ascii_digit() || matches!(bytes[0], b'A'..=b'E'))
        && matches!(bytes[1], b'.' | b')')
        && bytes[2] == b' '
    {
        return true;
    }
    line.starts_with("- ") || line.starts_with("* ") || line.starts_with("• ")
}

fn has_binary_confirmation_question(text: &str) -> bool {
    let last_line = text
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if !(last_line.ends_with('?') || last_line.ends_with('？')) {
        return false;
    }
    let last_lower = last_line.to_lowercase();
    let zh_confirm = [
        "要繼續嗎",
        "要我直接",
        "是否要我",
        "要不要我",
        "要現在",
        "確定要",
    ];
    if zh_confirm.iter().any(|p| last_line.contains(p)) {
        return true;
    }
    let en_confirm = [
        "should i proceed",
        "should i go ahead",
        "would you like me to",
        "do you want me to",
        "shall i ",
    ];
    en_confirm.iter().any(|p| last_lower.contains(p))
}

#[derive(Clone, Debug)]
struct PendingNudge {
    scheduled_at: Instant,
    input_seq_at_schedule: u64,
}

#[derive(Clone, Debug, Default)]
struct SessionNudgeState {
    prev_state: Option<State>,
    pending: Option<PendingNudge>,
    last_nudged_turn_key: Option<String>,
    nudged_since_human_input: bool,
    last_user_input_seq: u64,
    nudge_count: u64,
}

/// Per-session debounce and anti-loop state machine for auto-nudge.
pub struct AutoNudgeEngine {
    enabled: bool,
    debounce: Duration,
    prompt: String,
    classifier: Box<dyn QuestionClassifier>,
    sessions: HashMap<u64, SessionNudgeState>,
}

impl Default for AutoNudgeEngine {
    fn default() -> Self {
        Self::new(Box::new(HeuristicQuestionClassifier))
    }
}

impl AutoNudgeEngine {
    pub fn new(classifier: Box<dyn QuestionClassifier>) -> Self {
        Self {
            enabled: true,
            debounce: DEFAULT_DEBOUNCE,
            prompt: DEFAULT_NUDGE_PROMPT.to_owned(),
            classifier,
            sessions: HashMap::new(),
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            for state in self.sessions.values_mut() {
                state.pending = None;
            }
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_debounce(&mut self, debounce: Duration) {
        self.debounce = debounce;
    }

    pub fn set_prompt(&mut self, prompt: impl Into<String>) {
        self.prompt = prompt.into();
    }

    pub fn nudge_count(&self, session_id: u64) -> u64 {
        self.sessions.get(&session_id).map_or(0, |s| s.nudge_count)
    }

    pub fn has_pending(&self, session_id: u64) -> bool {
        self.sessions
            .get(&session_id)
            .is_some_and(|s| s.pending.is_some())
    }

    /// Records a status/input observation for `session_id`.
    /// Schedules a debounced nudge on `Working -> Done` (non-`BlockKind::Question`)
    /// for Claude Code tabs; cancels any pending nudge on human input or state change.
    pub fn observe(
        &mut self,
        session_id: u64,
        program: Program,
        state: State,
        block_kind: Option<BlockKind>,
        user_input_seq: u64,
        now: Instant,
    ) {
        let entry = self.sessions.entry(session_id).or_default();

        if user_input_seq > entry.last_user_input_seq {
            entry.last_user_input_seq = user_input_seq;
            entry.nudged_since_human_input = false;
            entry.pending = None;
        }

        if block_kind == Some(BlockKind::Question) {
            entry.nudged_since_human_input = false;
            entry.pending = None;
        }

        let prev = entry.prev_state.replace(state);

        if state != State::Done {
            entry.pending = None;
            return;
        }

        if self.enabled
            && program == Program::Claude
            && prev == Some(State::Working)
            && block_kind.is_none()
            && !entry.nudged_since_human_input
        {
            entry.pending = Some(PendingNudge {
                scheduled_at: now + self.debounce,
                input_seq_at_schedule: user_input_seq,
            });
        }
    }

    /// Cancels and forgets all state for a closed tab.
    pub fn on_tab_closed(&mut self, session_id: u64) {
        self.sessions.remove(&session_id);
    }

    /// Evaluates a due pending nudge for `session_id`.
    /// Returns `Some((prompt, reason))` when a nudge should be sent now.
    pub fn evaluate_due(
        &mut self,
        session_id: u64,
        now: Instant,
        current_state: State,
        current_block_kind: Option<BlockKind>,
        current_user_input_seq: u64,
        turn: Option<&AssistantTurn>,
    ) -> Option<(String, &'static str)> {
        if !self.enabled {
            return None;
        }
        let entry = self.sessions.get_mut(&session_id)?;
        let pending = entry.pending.as_ref()?;
        if now < pending.scheduled_at {
            return None;
        }
        let scheduled_seq = pending.input_seq_at_schedule;
        // Consume the pending slot regardless of outcome.
        entry.pending = None;

        // Abort if human typed, tab left Done, or tab already entered a block state.
        if current_user_input_seq != scheduled_seq
            || current_state != State::Done
            || current_block_kind.is_some()
        {
            if current_user_input_seq > entry.last_user_input_seq {
                entry.last_user_input_seq = current_user_input_seq;
                entry.nudged_since_human_input = false;
            }
            return None;
        }

        let turn = turn?;
        if turn.used_ask_user_question {
            entry.nudged_since_human_input = false;
            return None;
        }
        if entry.nudged_since_human_input
            || entry.last_nudged_turn_key.as_deref() == Some(turn.turn_key.as_str())
        {
            return None;
        }

        let decision = self.classifier.classify(&turn.text);
        if !decision.should_nudge {
            return None;
        }

        entry.last_nudged_turn_key = Some(turn.turn_key.clone());
        entry.nudged_since_human_input = true;
        entry.nudge_count += 1;
        Some((self.prompt.clone(), decision.reason))
    }

    /// Returns the earliest scheduled pending nudge `(session_id, scheduled_at)`.
    pub fn next_due(&self) -> Option<(u64, Instant)> {
        self.sessions
            .iter()
            .filter_map(|(&id, s)| s.pending.as_ref().map(|p| (id, p.scheduled_at)))
            .min_by_key(|(_, at)| *at)
    }
}

/// Background worker handle for daemon-attached auto-nudge (`#36`).
pub struct AutoNudgeHandle {
    engine: Arc<Mutex<AutoNudgeEngine>>,
    wake: Arc<Condvar>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl AutoNudgeHandle {
    pub fn set_enabled(&self, enabled: bool) {
        self.engine.lock().unwrap().set_enabled(enabled);
        self.wake.notify_all();
    }

    pub fn is_enabled(&self) -> bool {
        self.engine.lock().unwrap().is_enabled()
    }

    pub fn nudge_count(&self, session_id: u64) -> u64 {
        self.engine.lock().unwrap().nudge_count(session_id)
    }
}

impl Drop for AutoNudgeHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.wake.notify_all();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Attaches the auto-nudge worker to a running `hangard` [`DaemonState`].
/// Transcript reads and classification run entirely off the UI thread.
pub fn attach_auto_nudge(state: Arc<DaemonState>, config: AutoNudgeConfig) -> AutoNudgeHandle {
    let mut engine = AutoNudgeEngine::default();
    engine.set_enabled(config.enabled);
    engine.set_debounce(config.debounce);
    engine.set_prompt(config.prompt);
    let projects_dir = config.projects_dir;

    let engine = Arc::new(Mutex::new(engine));
    let wake = Arc::new(Condvar::new());
    let stop = Arc::new(AtomicBool::new(false));

    // Subscribe to daemon lifecycle & status transitions.
    let listener_engine = Arc::clone(&engine);
    let listener_wake = Arc::clone(&wake);
    let listener_stop = Arc::clone(&stop);
    let listener_state = Arc::clone(&state);
    state.add_event_listener(Arc::new(move |event| match event {
        DaemonEvent::StatusChanged { id, exit, status } => {
            let (program, _) = crate::shown_state(exit, status.as_ref());
            let term_state = status.as_ref().map_or(State::Idle, |s| s.state);
            let block_kind = status.as_ref().and_then(|s| s.kind);
            let input_seq = listener_state
                .get_transport(id)
                .map_or(0, |t| t.user_input_seq());
            listener_engine.lock().unwrap().observe(
                id,
                program,
                term_state,
                block_kind,
                input_seq,
                Instant::now(),
            );
            listener_wake.notify_all();
        }
        DaemonEvent::SessionClosed { id } => {
            listener_engine.lock().unwrap().on_tab_closed(id);
            listener_wake.notify_all();
        }
        DaemonEvent::ShuttingDown => {
            listener_stop.store(true, Ordering::Relaxed);
            listener_wake.notify_all();
        }
        _ => {}
    }));

    let worker_engine = Arc::clone(&engine);
    let worker_wake = Arc::clone(&wake);
    let worker_stop = Arc::clone(&stop);
    let worker = thread::Builder::new()
        .name("hangar-auto-nudge".to_owned())
        .spawn(move || loop {
            if worker_stop.load(Ordering::Relaxed) || state.is_shutting_down() {
                break;
            }
            let due_id = {
                let mut guard = worker_engine.lock().unwrap();
                loop {
                    if worker_stop.load(Ordering::Relaxed) || state.is_shutting_down() {
                        return;
                    }
                    match guard.next_due() {
                        Some((id, at)) => {
                            let now = Instant::now();
                            if now >= at {
                                break id;
                            }
                            let wait = at.saturating_duration_since(now);
                            let (next, _) = worker_wake.wait_timeout(guard, wait).unwrap();
                            guard = next;
                        }
                        None => {
                            guard = worker_wake.wait(guard).unwrap();
                        }
                    }
                }
            };

            // Read transcript / tail lines OUTSIDE the engine lock.
            let Some(info) = state.get_session_info(due_id) else {
                worker_engine.lock().unwrap().on_tab_closed(due_id);
                continue;
            };
            let Some(transport) = state.get_transport(due_id) else {
                worker_engine.lock().unwrap().on_tab_closed(due_id);
                continue;
            };
            let (_, current_report) = transport.program_status();
            let current_state = current_report.as_ref().map_or(State::Idle, |r| r.state);
            let current_block_kind = current_report.as_ref().and_then(|r| r.kind);
            let current_input_seq = transport.user_input_seq();

            let turn = match &projects_dir {
                Some(base) => claude_session::find_latest_assistant_turn_in(base, &info.folder),
                None => claude_session::find_latest_assistant_turn(&info.folder),
            }
            .or_else(|| claude_session::from_tail_lines(&transport.tail_lines(40)));

            let decision = worker_engine.lock().unwrap().evaluate_due(
                due_id,
                Instant::now(),
                current_state,
                current_block_kind,
                current_input_seq,
                turn.as_ref(),
            );
            if let Some((prompt, _reason)) = decision {
                let _ = transport.send_control_input(&prompt, true);
            }
        })
        .expect("spawn hangar-auto-nudge thread");

    AutoNudgeHandle {
        engine,
        wake,
        stop,
        worker: Some(worker),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heuristic_classifier_positive_cases() {
        let c = HeuristicQuestionClassifier;
        for sample in [
            "請回「A」、「B」或「C」讓我知道要走哪個方案。",
            "請選擇你要哪一種實作方式？",
            "We can do this two ways:\n1. Fast path\n2. Full rewrite\nWhich option do you prefer?",
            "Option A: keep SQLite\nOption B: migrate to Postgres",
            "已完成分析，要我直接修改這三個檔案嗎？",
            "Everything is staged. Should I proceed with the deploy?",
        ] {
            let d = c.classify(sample);
            assert!(d.should_nudge, "expected nudge for {sample:?}, got {d:?}");
        }
    }

    #[test]
    fn heuristic_classifier_negative_and_fail_closed_cases() {
        let c = HeuristicQuestionClassifier;
        for sample in [
            "Done! All 42 tests pass.",
            "修改完成了，還有什麼需要幫忙的嗎？",
            "All checks are green. Let me know if you need anything else!",
            "請先手動執行以下指令：\n`! idp login`\n然後再告訴我結果。",
            "! git push origin main\nRun manually in your shell.",
            "I intentionally fell back to plain text instead of AskUserQuestion due to permission rules.",
            "",
        ] {
            let d = c.classify(sample);
            assert!(
                !d.should_nudge,
                "expected NO nudge for {sample:?}, got {d:?}"
            );
        }
    }

    #[test]
    fn debounce_anti_loop_and_user_input_cancellation() {
        let mut engine = AutoNudgeEngine::default();
        engine.set_debounce(Duration::from_millis(100));
        let t0 = Instant::now();

        let turn1 = AssistantTurn {
            turn_key: "turn-1".into(),
            text: "請選擇：\n1. A\n2. B\n要選哪個？".into(),
            used_ask_user_question: false,
        };

        // Working -> Done schedules a pending nudge.
        engine.observe(1, Program::Claude, State::Working, None, 0, t0);
        engine.observe(1, Program::Claude, State::Done, None, 0, t0);
        assert!(engine.has_pending(1));

        // Too early -> None.
        assert!(engine
            .evaluate_due(
                1,
                t0 + Duration::from_millis(50),
                State::Done,
                None,
                0,
                Some(&turn1)
            )
            .is_none());

        // Due -> fires once.
        let fired = engine.evaluate_due(
            1,
            t0 + Duration::from_millis(120),
            State::Done,
            None,
            0,
            Some(&turn1),
        );
        assert!(fired.is_some());
        assert_eq!(engine.nudge_count(1), 1);

        // Consecutive Working -> Done without human input -> anti-loop blocks second nudge!
        let t1 = t0 + Duration::from_millis(200);
        engine.observe(1, Program::Claude, State::Working, None, 0, t1);
        engine.observe(1, Program::Claude, State::Done, None, 0, t1);
        assert!(!engine.has_pending(1), "anti-loop blocks consecutive nudge");

        // Human types (user_input_seq = 1) -> resets anti-loop, schedules on next Working -> Done.
        let t2 = t0 + Duration::from_millis(300);
        engine.observe(1, Program::Claude, State::Working, None, 1, t2);
        engine.observe(1, Program::Claude, State::Done, None, 1, t2);
        assert!(engine.has_pending(1));

        // Human types again during debounce (user_input_seq = 2) -> cancels pending nudge!
        let turn2 = AssistantTurn {
            turn_key: "turn-2".into(),
            text: "Option A or Option B?".into(),
            used_ask_user_question: false,
        };
        assert!(engine
            .evaluate_due(
                1,
                t2 + Duration::from_millis(120),
                State::Done,
                None,
                2,
                Some(&turn2)
            )
            .is_none());
        assert_eq!(engine.nudge_count(1), 1);
    }
}
