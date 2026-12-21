//! Adapters for the unmodified official CLIs. A clean process exit is not a verdict.
use std::path::Path;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::config::{Profile, Provider};
use super::{error, process, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Done,
    Reject,
    Blocked,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub status: Verdict,
    pub summary: String,
}

fn output_schema() -> String {
    json!({"type":"object","additionalProperties":false,
        "properties":{"status":{"type":"string","enum":["done","reject","blocked"]},"summary":{"type":"string"}},
        "required":["status","summary"]}).to_string()
}

impl Profile {
    fn command(&self, cwd: &Path) -> Result<Command> {
        let mut cmd = process::command(&self.binary, cwd);
        if let Some(dir) = &self.config_dir {
            match self.provider {
                Provider::Claude => {
                    cmd.env("CLAUDE_CONFIG_DIR", dir);
                }
                Provider::Codex => {
                    cmd.env("CODEX_HOME", dir);
                }
                Provider::Agy => {}
            }
        } else if self.provider == Provider::Claude
            && self.binding.auth_source != crate::profiles::AuthSource::Native
        {
            self.binding.configure(&mut cmd)?;
        }
        Ok(cmd)
    }

    /// Probe with the same executable, HOME and profile as the task, discarding
    /// account metadata. An inaccessible login must not trigger a provider swap.
    pub fn probe(&self, cwd: &Path, cancel: &AtomicBool) -> Result<()> {
        let mut cmd = self.command(cwd)?;
        cmd.args(match self.provider {
            Provider::Claude => &["auth", "status", "--json"][..],
            Provider::Codex => &["login", "status"],
            Provider::Agy => &["login", "--status"],
        });
        let data = process::run(&mut cmd, &[], Duration::from_secs(8), cancel, |_, _| {})?;
        if !data.status.success()
            || (self.provider == Provider::Claude
                && !serde_json::from_str::<Value>(&data.stdout)
                    .is_ok_and(|v| v["loggedIn"] == true))
        {
            return Err(format!(
                "{} login unavailable. Check the CLI account and Keychain access.",
                self.provider.name()
            ));
        }
        if self.provider == Provider::Claude
            && self.config_dir.is_none()
            && self.binding.auth_source != crate::profiles::AuthSource::Native
        {
            self.binding.check_status(data.stdout.as_bytes())?;
            self.binding.require_key()?;
        }
        Ok(())
    }

    fn setup(
        &self,
        dir: &Path,
        scratch: &Path,
        write: bool,
        prompt: &str,
    ) -> Result<(Command, String)> {
        let mut cmd = self.command(dir)?;
        let schema = output_schema();
        let mut input = prompt.to_owned();
        match self.provider {
            Provider::Claude => {
                cmd.args([
                    "-p",
                    "--verbose",
                    "--output-format",
                    "stream-json",
                    "--json-schema",
                    &schema,
                    "--restricted",
                    "--strict-mcp-config",
                    "--disable-slash-commands",
                    "--permission-prompts",
                    "none",
                    "--permission-mode",
                    if write { "acceptEdits" } else { "dontAsk" },
                    "--tools",
                    if write {
                        "Read,Glob,Grep,Edit,Write,StructuredOutput"
                    } else {
                        "Read,Glob,Grep,StructuredOutput"
                    },
                ]);
            }
            Provider::Codex => {
                let path = scratch.join("schema.json");
                std::fs::write(&path, schema).map_err(error)?;
                cmd.args([
                    "exec",
                    "--json",
                    "--disable",
                    "multi_agent",
                    "--disable",
                    "multi_agent_v2",
                    "--sandbox",
                    if write {
                        "workspace-write"
                    } else {
                        "read-only"
                    },
                    "--output-schema",
                ])
                .arg(path);
            }
            Provider::Agy => {
                let mut deny = vec!["command(*)", "mcp(*)"];
                if !write {
                    deny.push("write_file(*)");
                }
                let settings = json!({"permissions":{"deny":deny}});
                cmd.args([
                    "--input-format",
                    "stream-json",
                    "--output-format",
                    "stream-json",
                    "--json-schema",
                    &schema,
                    "--sandbox",
                    "--disable-slash-commands",
                    "--mode",
                    if write { "accept-edits" } else { "plan" },
                    "--settings",
                    &settings.to_string(),
                ]);
                // Stream input is print mode with a single stdin turn. The prompt
                // is never an option, shell fragment, or visible in process lists.
                input = json!({"event":"user","message":{"content":prompt}}).to_string();
            }
        }
        if !self.model.is_empty() {
            cmd.arg("--model").arg(&self.model);
        }
        if self.provider == Provider::Codex {
            cmd.arg("-");
        }
        input.push('\n');
        Ok((cmd, input))
    }

    pub fn execute(
        &self,
        task: Invocation<'_>,
        mut progress: impl FnMut(String),
    ) -> Result<Report> {
        let Invocation {
            dir,
            scratch,
            write,
            prompt,
            timeout,
            cancel,
        } = task;
        let (mut cmd, input) = self.setup(dir, scratch, write, prompt)?;
        let mut log = Events::default();
        let result = process::run(
            &mut cmd,
            input.as_bytes(),
            timeout,
            cancel,
            |stderr, bytes| {
                if !stderr {
                    log.chunk(self.provider, bytes, &mut progress);
                }
            },
        )?;
        log.chunk(self.provider, b"\n", &mut progress);
        // Antigravity reports a headless refusal on stderr and still exits 0.
        // The other providers use structured events, and their stderr may
        // quote ordinary command output.
        if !result.status.success() || (self.provider == Provider::Agy && denied(&result.stderr)) {
            return Err(failure(
                &result.stderr,
                &format!("{} exited with {}", self.provider.name(), result.status),
            ));
        }
        log.report()
    }
}

pub struct Invocation<'a> {
    pub dir: &'a Path,
    pub scratch: &'a Path,
    pub write: bool,
    pub prompt: &'a str,
    pub timeout: Duration,
    pub cancel: &'a AtomicBool,
}

fn denied(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    [
        "permission denied",
        "permission_denied",
        "denied permission",
        "requires approval",
        "approval required",
        "soft-denied",
        "not allowed in headless",
        "denied in headless",
        "requires permission",
        "permission was denied",
        "tool denied",
        "tool was denied",
    ]
    .iter()
    .any(|m| lower.contains(m))
}

fn failure(s: &str, default: &str) -> String {
    let lower = s.to_ascii_lowercase();
    if denied(s) || lower.contains("permission") {
        return "CLI permission needed. Resolve in the original CLI, then resume.".into();
    }
    if [
        "rate limit",
        "rate_limit",
        "quota",
        "usage limit",
        "too many requests",
        "credit balance",
    ]
    .iter()
    .any(|p| lower.contains(p))
    {
        return "Quota or rate limit reached. Waiting for the selected profile.".into();
    }
    if ["login", "sign in", "unauthorized", "authenticat"]
        .iter()
        .any(|p| lower.contains(p))
    {
        return "CLI authentication unavailable. Check the selected profile.".into();
    }
    default.to_owned()
}

#[derive(Default)]
struct Events {
    partial: Vec<u8>,
    fault: Option<String>,
    complete: bool,
    report: Option<Value>,
}

impl Events {
    fn chunk(&mut self, provider: Provider, bytes: &[u8], progress: &mut impl FnMut(String)) {
        for part in bytes.split_inclusive(|b| *b == b'\n') {
            if self.fault.is_some() {
                return;
            }
            if self.partial.len() + part.len() > 4 * 1024 * 1024 {
                self.fault = Some("Oversize CLI event".into());
                return;
            }
            self.partial.extend_from_slice(part);
            if !part.ends_with(b"\n") {
                continue;
            }
            if !self.partial.iter().all(u8::is_ascii_whitespace) {
                match serde_json::from_slice::<Value>(&self.partial) {
                    Ok(event) if event.is_object() => self.event(provider, event, progress),
                    _ => self.fault = Some("Invalid CLI event".into()),
                }
            }
            self.partial.clear();
        }
    }

    fn event(&mut self, p: Provider, v: Value, progress: &mut impl FnMut(String)) {
        let kind = v[if p == Provider::Agy { "event" } else { "type" }]
            .as_str()
            .unwrap_or_default();
        // Only expose activity labels. Tool arguments and raw transcripts may
        // contain source code, authentication metadata or other private data.
        let action = match p {
            Provider::Claude => v.pointer("/message/content/0/name"),
            Provider::Codex => v.pointer("/item/type"),
            Provider::Agy => v.pointer("/step_update/tool_name"),
        }
        .and_then(Value::as_str)
        .unwrap_or(kind);
        if !action.is_empty()
            && action.len() < 80
            && action
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
        {
            progress(action.into());
        }
        match (p, kind) {
            (Provider::Claude, "result") => {
                let refused = v["permission_denials"]
                    .as_array()
                    .is_some_and(|a| !a.is_empty());
                if v["is_error"] == true || v["subtype"] != "success" {
                    // Never search the whole event. Its field names alone
                    // mention permissions.
                    let detail = ["subtype", "result", "error", "errors"]
                        .map(|k| &v[k])
                        .into_iter()
                        .filter(|d| !d.is_null())
                        .map(Value::to_string)
                        .collect::<Vec<_>>()
                        .join("\n");
                    let default = "Claude did not complete the task";
                    let reason = failure(&detail, default);
                    if !refused || reason != default {
                        self.fault = Some(reason);
                    }
                }
                if refused && self.fault.is_none() {
                    self.fault = Some(failure("permission denied", ""));
                }
                self.complete = true;
                self.report = v.get("structured_output").cloned();
            }
            (Provider::Claude, "system") if v["subtype"] == "permission_denied" => {
                self.fault = Some("Claude requested permission".into());
            }
            (Provider::Codex, "item.completed") if v["item"]["type"] == "agent_message" => {
                self.report = v["item"]["text"]
                    .as_str()
                    .and_then(|s| serde_json::from_str(s).ok());
            }
            // Command output is data. It may quote any error text.
            (Provider::Codex, "item.completed") if v["item"]["status"] == "declined" => {
                self.fault = Some("Codex tool permission denied".into());
            }
            (Provider::Codex, "turn.completed") => self.complete = true,
            (Provider::Agy, "step_update") if !v["step_update"]["tool_info"]["error"].is_null() => {
                let e = v["step_update"]["tool_info"]["error"].to_string();
                if denied(&e) || e.to_ascii_lowercase().contains("denied") {
                    self.fault = Some("Antigravity tool permission denied".into());
                }
            }
            (Provider::Agy, "result") => {
                if v["result"]["status"] != "SUCCESS" {
                    self.fault = Some(failure(
                        &v["result"].to_string(),
                        "Antigravity did not complete the task",
                    ));
                }
                self.complete = true;
                self.report = v["result"].get("structured_output").cloned();
            }
            (_, "error" | "turn.failed") => {
                self.fault = Some(failure(&v.to_string(), "Provider returned an error"))
            }
            _ => {}
        }
    }

    fn report(self) -> Result<Report> {
        if let Some(e) = self.fault {
            return Err(e);
        }
        if !self.complete {
            return Err("Missing completion event".into());
        }
        let mut r: Report = serde_json::from_value(self.report.unwrap_or(Value::Null))
            .map_err(|_| "Missing or invalid structured worker verdict".to_owned())?;
        r.summary = process::excerpt(&r.summary, 8192);
        if r.summary.is_empty() {
            return Err("Missing worker summary".into());
        }
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn login_env_and_permissions_are_specific_to_the_worker() {
        let location = std::env::temp_dir().join(super::super::new_key().unwrap());
        std::fs::create_dir(&location).unwrap();
        for provider in Provider::ALL {
            let mut profile = Profile::new(provider);
            profile.model = "test-model".into();
            if provider != Provider::Agy {
                profile.config_dir = Some(location.clone());
            }
            for write in [false, true] {
                let (cmd, stdin) = profile
                    .setup(&location, &location, write, "a private goal")
                    .unwrap();
                let env: std::collections::HashMap<_, _> = cmd.get_envs().collect();
                let args = cmd
                    .get_args()
                    .map(|a| a.to_string_lossy())
                    .collect::<Vec<_>>()
                    .join(" ");
                assert!(!args.contains("private goal") && stdin.contains("private goal"));
                assert!(args.contains("--model test-model"));
                assert!(!args.contains("dangerously"));
                for name in [
                    "ANTHROPIC_API_KEY",
                    "OPENAI_API_KEY",
                    "GEMINI_API_KEY",
                    "CLAUDE_CODE_OAUTH_TOKEN",
                    "RUSTERM_SOCKET",
                ] {
                    assert!(!env.contains_key(OsStr::new(name)));
                }
                assert_eq!(
                    env.contains_key(OsStr::new("CODEX_HOME")),
                    provider == Provider::Codex
                );
                assert_eq!(
                    env.contains_key(OsStr::new("CLAUDE_CONFIG_DIR")),
                    provider == Provider::Claude
                );
                match provider {
                    Provider::Codex => assert!(args.contains(if write {
                        "workspace-write"
                    } else {
                        "read-only"
                    })),
                    Provider::Claude => assert_eq!(args.contains("Edit,Write"), write),
                    Provider::Agy => assert_eq!(args.contains("write_file(*)"), !write),
                }
            }
        }
        std::fs::remove_dir_all(location).unwrap();
    }

    #[test]
    fn provider_terminals_fail_closed_across_event_shapes() {
        use Provider::*;
        let events = [
            (
                Claude,
                json!({"type":"system","subtype":"permission_denied"}),
                "permission",
            ),
            (
                Claude,
                json!({"type":"result","subtype":"success","permission_denials":[{}]}),
                "permission",
            ),
            (
                Claude,
                json!({"type":"result","is_error":true,"result":"rate limit"}),
                "Quota",
            ),
            (
                Claude,
                json!({"type":"result","is_error":true,"result":"rate limit","permission_denials":[]}),
                "Quota",
            ),
            (
                Claude,
                json!({"type":"result","subtype":"error_max_turns","is_error":true,"permission_denials":[]}),
                "did not complete",
            ),
            (
                Codex,
                json!({"type":"item.completed","item":{"type":"command_execution","status":"completed","aggregated_output":"permission denied, requires approval"}}),
                "completion",
            ),
            (
                Codex,
                json!({"type":"turn.failed","error":"unauthorized"}),
                "authentication",
            ),
            (
                Codex,
                json!({"type":"error","message":"transport closed"}),
                "error",
            ),
            (
                Codex,
                json!({"type":"item.completed","item":{"status":"declined"}}),
                "permission",
            ),
            (
                Codex,
                json!({"type":"item.completed","item":{"type":"agent_message","text":"{}"}}),
                "completion",
            ),
            (
                Agy,
                json!({"event":"step_update","step_update":{"tool_info":{"error":{"type":"permission_denied"}}}}),
                "permission",
            ),
            (
                Agy,
                json!({"event":"result","result":{"status":"INTERRUPTED"}}),
                "complete",
            ),
            (
                Agy,
                json!({"event":"result","result":{"status":"SUCCESS","structured_output":{"status":"done","summary":" "}}}),
                "summary",
            ),
        ];
        for (p, v, reason) in events {
            let mut stream = Events::default();
            for part in format!("{v}\n").as_bytes().chunks(3) {
                stream.chunk(p, part, &mut |_| {});
            }
            let message = stream.report().unwrap_err();
            assert!(message.contains(reason), "{v}: {message}");
        }
        let mut stream = Events::default();
        stream.chunk(Codex, b"\nnot-json\n{}\n", &mut |_| {});
        assert!(stream.report().unwrap_err().contains("Invalid"));
        let mut oversized = Events::default();
        oversized.chunk(Claude, &vec![1; 4 * 1024 * 1024 + 1], &mut |_| {});
        assert!(oversized.report().unwrap_err().contains("Oversize"));
    }

    #[test]
    fn utf8_may_span_many_reads_and_activity_never_includes_tool_arguments() {
        let event = json!({"type":"assistant","message":{"content":[{"name":"Read","input":{"file_path":"private"}}]}});
        let result = json!({"type":"result","subtype":"success","structured_output":{"status":"done","summary":"測試成功"}});
        let mut log = Events::default();
        let mut labels = Vec::new();
        for b in format!("{event}\n{result}\n").as_bytes().chunks(1) {
            log.chunk(Provider::Claude, b, &mut |label| labels.push(label));
        }
        assert_eq!(labels, ["Read", "result"]);
        assert_eq!(log.report().unwrap().summary, "測試成功");
    }
}
