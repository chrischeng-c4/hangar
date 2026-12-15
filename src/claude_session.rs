//! Active Claude Code JSONL transcript discovery and assistant-turn extraction.
//!
//! Used by auto-nudge (#36) to read the latest assistant message cleanly from
//! `~/.claude/projects/<encoded-cwd>/*.jsonl` without terminal wrapping or ANSI
//! noise, with a fallback helper for trailing terminal lines when no JSONL
//! transcript is present.

use std::collections::hash_map::DefaultHasher;
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::Value;

/// Extracted latest assistant turn for a Claude Code session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssistantTurn {
    /// Stable identifier for anti-loop deduplication (JSONL `uuid` / `message.id`
    /// or content hash for fallback snapshots).
    pub turn_key: String,
    /// Plain assistant text concatenated across text content blocks.
    pub text: String,
    /// True when the assistant turn already invoked `AskUserQuestion`.
    pub used_ask_user_question: bool,
}

/// Encodes a working directory path to Claude Code's project directory name
/// under `~/.claude/projects/` (non-alphanumeric characters map to `-`).
pub fn encode_project_dir(cwd: &Path) -> String {
    cwd.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// Default Claude projects root (`$HOME/.claude/projects`).
pub fn default_projects_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".claude").join("projects"))
}

/// Resolves the latest assistant turn for `cwd` under `$HOME/.claude/projects`.
pub fn find_latest_assistant_turn(cwd: &Path) -> Option<AssistantTurn> {
    let base = default_projects_dir()?;
    find_latest_assistant_turn_in(&base, cwd)
}

/// Resolves the latest assistant turn for `cwd` under an explicit `projects_dir`
/// (configurable for isolated unit tests).
pub fn find_latest_assistant_turn_in(projects_dir: &Path, cwd: &Path) -> Option<AssistantTurn> {
    let dir = projects_dir.join(encode_project_dir(cwd));
    let mut best: Option<(SystemTime, PathBuf)> = None;
    for entry in std::fs::read_dir(&dir).ok()?.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        if best.as_ref().is_none_or(|(t, _)| modified >= *t) {
            best = Some((modified, path));
        }
    }
    let (_, path) = best?;
    extract_latest_assistant_turn_from_file(&path)
}

/// Reverse-scans a Claude Code `.jsonl` transcript file and extracts the latest
/// `type == "assistant"` record.
pub fn extract_latest_assistant_turn_from_file(path: &Path) -> Option<AssistantTurn> {
    let file = File::open(path).ok()?;
    let lines: Vec<String> = BufReader::new(file).lines().map_while(Result::ok).collect();
    for line in lines.iter().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if val.get("type").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        if let Some(turn) = parse_assistant_record(&val) {
            return Some(turn);
        }
    }
    None
}

fn parse_assistant_record(val: &Value) -> Option<AssistantTurn> {
    let message = val.get("message")?;
    let content = message.get("content")?;

    let mut used_ask_user_question = false;
    let mut text_parts: Vec<String> = Vec::new();

    match content {
        Value::String(s) => {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                text_parts.push(trimmed.to_owned());
            }
        }
        Value::Array(blocks) => {
            for block in blocks {
                match block.get("type").and_then(Value::as_str) {
                    Some("tool_use") => {
                        if block.get("name").and_then(Value::as_str) == Some("AskUserQuestion") {
                            used_ask_user_question = true;
                        }
                    }
                    Some("text") => {
                        if let Some(t) = block.get("text").and_then(Value::as_str) {
                            let trimmed = t.trim();
                            if !trimmed.is_empty() {
                                text_parts.push(trimmed.to_owned());
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => return None,
    }

    let text = text_parts.join("\n");
    if text.is_empty() && !used_ask_user_question {
        return None;
    }

    let turn_key = val
        .get("uuid")
        .and_then(Value::as_str)
        .or_else(|| message.get("id").and_then(Value::as_str))
        .map(str::to_owned)
        .unwrap_or_else(|| hash_text(&text));

    Some(AssistantTurn {
        turn_key,
        text,
        used_ask_user_question,
    })
}

/// Fallback extractor when no Claude Code JSONL transcript is available: builds
/// an [`AssistantTurn`] from trailing terminal snapshot lines.
pub fn from_tail_lines(lines: &[String]) -> Option<AssistantTurn> {
    let cleaned: Vec<String> = lines
        .iter()
        .map(|l| l.trim_end().to_owned())
        .filter(|l| !l.trim().is_empty())
        .collect();
    if cleaned.is_empty() {
        return None;
    }
    let tail_start = cleaned.len().saturating_sub(24);
    let text = cleaned[tail_start..].join("\n");
    Some(AssistantTurn {
        turn_key: format!("tail:{}", hash_text(&text)),
        text,
        used_ask_user_question: false,
    })
}

fn hash_text(text: &str) -> String {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_project_dir_matching_claude_code_convention() {
        assert_eq!(
            encode_project_dir(Path::new("/Users/alice/dev/my_app")),
            "-Users-alice-dev-my-app"
        );
    }

    #[test]
    fn extracts_latest_assistant_turn_and_detects_ask_user_question() {
        let tmp =
            std::env::temp_dir().join(format!("hangar-claude-session-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let cwd = Path::new("/tmp/sample/repo");
        let project_dir = tmp.join(encode_project_dir(cwd));
        std::fs::create_dir_all(&project_dir).unwrap();

        let jsonl = project_dir.join("session-1.jsonl");
        std::fs::write(
            &jsonl,
            concat!(
                r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"hi"}}"#,
                "\n",
                r#"{"type":"assistant","uuid":"a1","message":{"id":"msg_1","content":[{"type":"text","text":"請選擇：\n1. A\n2. B"}]}}"#,
                "\n",
                r#"{"type":"progress","data":"ignored"}"#,
                "\n"
            ),
        )
        .unwrap();

        let turn = find_latest_assistant_turn_in(&tmp, cwd).unwrap();
        assert_eq!(turn.turn_key, "a1");
        assert!(!turn.used_ask_user_question);
        assert!(turn.text.contains("請選擇"));

        // Append a newer turn that invokes AskUserQuestion.
        let mut content = std::fs::read_to_string(&jsonl).unwrap();
        content.push_str(
            r#"{"type":"assistant","uuid":"a2","message":{"id":"msg_2","content":[{"type":"text","text":"Picking option"},{"type":"tool_use","name":"AskUserQuestion","input":{}}]}}"#,
        );
        content.push('\n');
        std::fs::write(&jsonl, content).unwrap();

        let turn2 = find_latest_assistant_turn_in(&tmp, cwd).unwrap();
        assert_eq!(turn2.turn_key, "a2");
        assert!(turn2.used_ask_user_question);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn tail_lines_fallback_extracts_non_empty_trailing_text() {
        let lines = vec![
            "".into(),
            "Option A: fast".into(),
            "Option B: safe".into(),
            "Which option do you prefer?".into(),
            "   ".into(),
        ];
        let turn = from_tail_lines(&lines).unwrap();
        assert!(turn.turn_key.starts_with("tail:"));
        assert!(!turn.used_ask_user_question);
        assert!(turn.text.contains("Which option do you prefer?"));
    }
}
