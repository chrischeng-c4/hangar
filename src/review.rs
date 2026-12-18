//! Agent-agnostic read-only code review runner and structured findings state.
//!
//! Supports `claude` (`claude -p`), `codex` (`codex exec --ephemeral --sandbox read-only`),
//! and `agy` (`agy -p`) without vendor-specific dotfiles or permission hooks.

use std::path::Path;
use std::process::Command;

use serde::Deserialize;

/// Read-only CLI runner used for single-shot code review.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReviewAgent {
    #[default]
    Claude,
    Codex,
    Agy,
}

impl ReviewAgent {
    pub fn label(self) -> &'static str {
        match self {
            ReviewAgent::Claude => "claude",
            ReviewAgent::Codex => "codex",
            ReviewAgent::Agy => "agy",
        }
    }

    /// Non-interactive read-only CLI invocation (`(program, args)`).
    pub fn command_spec(self, prompt: &str) -> (String, Vec<String>) {
        match self {
            ReviewAgent::Claude => (
                "claude".to_owned(),
                vec!["-p".to_owned(), prompt.to_owned()],
            ),
            ReviewAgent::Codex => (
                "codex".to_owned(),
                vec![
                    "exec".to_owned(),
                    "--ephemeral".to_owned(),
                    "--sandbox".to_owned(),
                    "read-only".to_owned(),
                    prompt.to_owned(),
                ],
            ),
            ReviewAgent::Agy => ("agy".to_owned(), vec!["-p".to_owned(), prompt.to_owned()]),
        }
    }

    pub fn badge(self) -> &'static str {
        match self {
            ReviewAgent::Claude => "claude -p",
            ReviewAgent::Codex => "codex exec --sandbox read-only",
            ReviewAgent::Agy => "agy -p",
        }
    }
}

/// Severity of a code review finding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    High,
    Medium,
    Low,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Severity::High => "High",
            Severity::Medium => "Medium",
            Severity::Low => "Low",
        }
    }

    fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "high" | "critical" | "error" => Severity::High,
            "medium" | "med" | "warn" | "warning" => Severity::Medium,
            _ => Severity::Low,
        }
    }
}

/// One structured code review finding card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub id: u64,
    pub severity: Severity,
    pub file: String,
    pub line: Option<u32>,
    pub title: String,
    pub rationale: String,
    pub prompt: String,
    pub archived: bool,
}

impl Finding {
    pub fn location(&self) -> String {
        match self.line {
            Some(line) => format!("{}:{line}", self.file),
            None => self.file.clone(),
        }
    }
}

/// Per-session review state, including active and archived rounds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReviewState {
    pub agent: ReviewAgent,
    pub findings: Vec<Finding>,
    pub next_id: u64,
    pub running: bool,
    pub error: Option<String>,
}

impl ReviewState {
    pub fn active_findings(&self) -> Vec<&Finding> {
        self.findings.iter().filter(|f| !f.archived).collect()
    }

    pub fn archived_count(&self) -> usize {
        self.findings.iter().filter(|f| f.archived).count()
    }

    pub fn archive(&mut self, id: u64) {
        if let Some(finding) = self.findings.iter_mut().find(|f| f.id == id) {
            finding.archived = true;
        }
    }

    /// Archives all currently active findings and appends a new round.
    pub fn replace_round(&mut self, next: Vec<Finding>) {
        for existing in &mut self.findings {
            existing.archived = true;
        }
        self.findings.extend(next);
    }
}

#[derive(Deserialize)]
struct RawFinding {
    #[serde(default)]
    severity: String,
    #[serde(default)]
    file: String,
    #[serde(default)]
    line: Option<u32>,
    #[serde(default)]
    title: String,
    #[serde(default)]
    rationale: String,
    #[serde(default)]
    prompt: String,
}

/// Parses structured JSON (raw or fenced ```json) or markdown bullet findings.
pub fn parse_findings(raw: &str, next_id: &mut u64) -> Vec<Finding> {
    if let Some(json_slice) = extract_json_array(raw) {
        if let Ok(items) = serde_json::from_str::<Vec<RawFinding>>(json_slice) {
            return items
                .into_iter()
                .filter(|item| !item.title.trim().is_empty() || !item.file.trim().is_empty())
                .map(|item| {
                    let id = *next_id;
                    *next_id += 1;
                    let prompt = if item.prompt.trim().is_empty() {
                        item.rationale.clone()
                    } else {
                        item.prompt
                    };
                    Finding {
                        id,
                        severity: Severity::parse(&item.severity),
                        file: item.file,
                        line: item.line,
                        title: item.title,
                        rationale: item.rationale,
                        prompt,
                        archived: false,
                    }
                })
                .collect();
        }
    }

    // Markdown bullet fallback: `- [Severity] path/to/file:line - Title: Rationale`
    let mut findings = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim().trim_start_matches(['-', '*', '•']).trim();
        let Some(rest) = trimmed.strip_prefix('[') else {
            continue;
        };
        let Some((sev, after_sev)) = rest.split_once(']') else {
            continue;
        };
        let after_sev = after_sev.trim();
        let (loc, detail) = after_sev
            .split_once(" — ")
            .or_else(|| after_sev.split_once(" - "))
            .unwrap_or((after_sev, ""));
        let (file, line_no) = match loc.trim().rsplit_once(':') {
            Some((f, n)) if n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty() => {
                (f.to_owned(), n.parse::<u32>().ok())
            }
            _ => (loc.trim().to_owned(), None),
        };
        let (title, rationale) = detail
            .split_once(':')
            .map(|(t, r)| (t.trim().to_owned(), r.trim().to_owned()))
            .unwrap_or_else(|| (detail.trim().to_owned(), String::new()));
        if file.is_empty() && title.is_empty() {
            continue;
        }
        let id = *next_id;
        *next_id += 1;
        let prompt = if rationale.is_empty() {
            title.clone()
        } else {
            rationale.clone()
        };
        findings.push(Finding {
            id,
            severity: Severity::parse(sev),
            file,
            line: line_no,
            title,
            rationale,
            prompt,
            archived: false,
        });
    }
    findings
}

fn extract_json_array(raw: &str) -> Option<&str> {
    let start = raw.find('[')?;
    let end = raw.rfind(']')?;
    (start < end).then(|| &raw[start..=end])
}

/// Formats a finding into a concise prompt suitable for pasting into the Chat PTY.
pub fn format_paste_prompt(finding: &Finding) -> String {
    let loc = finding.location();
    let mut text = format!(
        "Fix [{}] {} — {}",
        finding.severity.label(),
        loc,
        finding.title
    );
    if !finding.rationale.trim().is_empty() {
        text.push('\n');
        text.push_str(finding.rationale.trim());
    }
    if !finding.prompt.trim().is_empty() && finding.prompt.trim() != finding.rationale.trim() {
        text.push('\n');
        text.push_str(finding.prompt.trim());
    }
    text
}

/// Runs the selected read-only review agent in `dir` and parses its findings.
pub fn run_review(agent: ReviewAgent, dir: &Path, diff_summary: &str) -> Result<String, String> {
    run_bound(agent, dir, diff_summary, &Default::default())
}
pub(crate) fn run_bound(
    agent: ReviewAgent,
    dir: &Path,
    diff_summary: &str,
    binding: &crate::profiles::Binding,
) -> Result<String, String> {
    let prompt = format!(
        "Review the current git changes in this worktree (read-only). Return ONLY a JSON array of findings with keys: severity (high|medium|low), file, line, title, rationale, prompt.\n\n{diff_summary}"
    );
    let (program, args) = agent.command_spec(&prompt);
    let mut cmd = Command::new(&program);
    if agent == ReviewAgent::Claude && binding.auth_source != crate::profiles::AuthSource::Native {
        let path = crate::hive::config::Provider::Claude.installed_path();
        binding.probe(&path, dir)?;
        cmd = Command::new(path);
        binding.configure(&mut cmd)?;
    }
    let output = cmd
        .args(&args)
        .current_dir(dir)
        .output()
        .map_err(|e| format!("failed to start {program}: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() {
            format!("{program} exited with {}", output.status)
        } else {
            stderr
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
