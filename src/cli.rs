//! CLI client for Hangar's local Control Plane (`hangar tab ...`, `hangar msg ...`, `hangar mcp`).

use serde_json::{json, Value};

use crate::control::{
    ControlClient, ControlError, DEFAULT_HISTORY_LIMIT, DEFAULT_READ_LINES,
    DEFAULT_WAIT_TIMEOUT_SEC,
};

/// Caller identity automatically read from Hangar-injected environment variables.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallerContext {
    pub workspace: Option<String>,
    pub session_id: Option<u64>,
    pub from_label: Option<String>,
}

impl CallerContext {
    pub fn from_env() -> Self {
        let workspace = std::env::var("HANGAR_WORKSPACE")
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let session_id = std::env::var("HANGAR_SESSION_ID")
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok());
        let from_label = workspace.clone();
        Self {
            workspace,
            session_id,
            from_label,
        }
    }
}

/// Parsed CLI command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    TabList {
        json: bool,
    },
    TabStatus {
        target: String,
        json: bool,
    },
    TabRead {
        target: String,
        lines: usize,
        json: bool,
    },
    TabSend {
        target: String,
        text: String,
        submit: bool,
        json: bool,
    },
    TabWait {
        target: String,
        states: Vec<String>,
        timeout_sec: u64,
        json: bool,
    },
    MsgSend {
        to: String,
        message: String,
        when_idle: bool,
        json: bool,
    },
    MsgHistory {
        workspace: Option<String>,
        session_id: Option<u64>,
        limit: usize,
        json: bool,
    },
    Mcp,
}

/// Parses CLI arguments (excluding `argv[0]`). Returns `Ok(None)` when the
/// arguments belong to the GUI launcher rather than a CLI subcommand.
pub fn parse_args(args: &[String]) -> Result<Option<Command>, String> {
    let Some(first) = args.first().map(String::as_str) else {
        return Ok(None);
    };
    match first {
        "mcp" => {
            if args.len() > 1 {
                return Err(format!("unexpected argument for `hangar mcp`: {}", args[1]));
            }
            Ok(Some(Command::Mcp))
        }
        "tab" => parse_tab(&args[1..]).map(Some),
        "msg" => parse_msg(&args[1..]).map(Some),
        _ => Ok(None),
    }
}

fn parse_tab(args: &[String]) -> Result<Command, String> {
    let Some(sub) = args.first().map(String::as_str) else {
        return Err("usage: hangar tab <list|status|read|send|wait> ...".to_owned());
    };
    let rest = &args[1..];
    match sub {
        "list" => {
            let mut json = false;
            for arg in rest {
                if arg == "--json" {
                    json = true;
                } else {
                    return Err(format!("unknown flag for `hangar tab list`: {arg}"));
                }
            }
            Ok(Command::TabList { json })
        }
        "status" => {
            let mut target = None;
            let mut json = false;
            for arg in rest {
                if arg == "--json" {
                    json = true;
                } else if arg.starts_with("--") {
                    return Err(format!("unknown flag for `hangar tab status`: {arg}"));
                } else if target.is_none() {
                    target = Some(arg.clone());
                } else {
                    return Err(format!("unexpected positional argument: {arg}"));
                }
            }
            let target = target.ok_or("usage: hangar tab status <target> [--json]")?;
            Ok(Command::TabStatus { target, json })
        }
        "read" => {
            let mut target = None;
            let mut lines = DEFAULT_READ_LINES;
            let mut json = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--json" => json = true,
                    "--lines" => {
                        i += 1;
                        let val = rest.get(i).ok_or("--lines requires a number")?;
                        lines = val
                            .parse()
                            .map_err(|_| format!("invalid --lines value: {val}"))?;
                    }
                    flag if flag.starts_with("--") => {
                        return Err(format!("unknown flag for `hangar tab read`: {flag}"));
                    }
                    pos if target.is_none() => target = Some(pos.to_owned()),
                    pos => return Err(format!("unexpected positional argument: {pos}")),
                }
                i += 1;
            }
            let target = target.ok_or("usage: hangar tab read <target> [--lines N] [--json]")?;
            Ok(Command::TabRead {
                target,
                lines,
                json,
            })
        }
        "send" => {
            let mut positionals = Vec::new();
            let mut submit = true;
            let mut json = false;
            for arg in rest {
                match arg.as_str() {
                    "--json" => json = true,
                    "--no-submit" => submit = false,
                    flag if flag.starts_with("--") => {
                        return Err(format!("unknown flag for `hangar tab send`: {flag}"));
                    }
                    pos => positionals.push(pos.to_owned()),
                }
            }
            if positionals.len() < 2 {
                return Err(
                    "usage: hangar tab send <target> <text> [--no-submit] [--json]".to_owned(),
                );
            }
            let target = positionals.remove(0);
            let text = positionals.join(" ");
            Ok(Command::TabSend {
                target,
                text,
                submit,
                json,
            })
        }
        "wait" => {
            let mut target = None;
            let mut states = Vec::new();
            let mut timeout_sec = DEFAULT_WAIT_TIMEOUT_SEC;
            let mut json = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--json" => json = true,
                    "--states" => {
                        i += 1;
                        let val = rest.get(i).ok_or("--states requires a comma list")?;
                        states = val
                            .split(',')
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                            .collect();
                    }
                    "--timeout" => {
                        i += 1;
                        let val = rest.get(i).ok_or("--timeout requires seconds")?;
                        timeout_sec = val
                            .parse()
                            .map_err(|_| format!("invalid --timeout value: {val}"))?;
                    }
                    flag if flag.starts_with("--") => {
                        return Err(format!("unknown flag for `hangar tab wait`: {flag}"));
                    }
                    pos if target.is_none() => target = Some(pos.to_owned()),
                    pos => return Err(format!("unexpected positional argument: {pos}")),
                }
                i += 1;
            }
            let target = target.ok_or(
                "usage: hangar tab wait <target> [--states done,waiting,failed] [--timeout 300] [--json]",
            )?;
            Ok(Command::TabWait {
                target,
                states,
                timeout_sec,
                json,
            })
        }
        other => Err(format!(
            "unknown `hangar tab` subcommand {other:?}; expected list, status, read, send, or wait"
        )),
    }
}

fn parse_msg(args: &[String]) -> Result<Command, String> {
    let Some(sub) = args.first().map(String::as_str) else {
        return Err("usage: hangar msg <send|history> ...".to_owned());
    };
    let rest = &args[1..];
    match sub {
        "send" => {
            let mut positionals = Vec::new();
            let mut when_idle = false;
            let mut json = false;
            for arg in rest {
                match arg.as_str() {
                    "--when-idle" => when_idle = true,
                    "--json" => json = true,
                    flag if flag.starts_with("--") => {
                        return Err(format!("unknown flag for `hangar msg send`: {flag}"));
                    }
                    pos => positionals.push(pos.to_owned()),
                }
            }
            if positionals.len() < 2 {
                return Err(
                    "usage: hangar msg send <to> <message> [--when-idle] [--json]".to_owned(),
                );
            }
            let to = positionals.remove(0);
            let message = positionals.join(" ");
            Ok(Command::MsgSend {
                to,
                message,
                when_idle,
                json,
            })
        }
        "history" => {
            let mut workspace = None;
            let mut session_id = None;
            let mut limit = DEFAULT_HISTORY_LIMIT;
            let mut json = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--json" => json = true,
                    "--ws" | "--workspace" => {
                        i += 1;
                        let val = rest.get(i).ok_or("--ws requires a workspace name")?;
                        workspace = Some(val.clone());
                    }
                    "--session" => {
                        i += 1;
                        let val = rest.get(i).ok_or("--session requires a session id")?;
                        session_id = Some(
                            val.parse()
                                .map_err(|_| format!("invalid --session value: {val}"))?,
                        );
                    }
                    "--limit" => {
                        i += 1;
                        let val = rest.get(i).ok_or("--limit requires a number")?;
                        limit = val
                            .parse()
                            .map_err(|_| format!("invalid --limit value: {val}"))?;
                    }
                    flag => {
                        return Err(format!("unknown flag for `hangar msg history`: {flag}"));
                    }
                }
                i += 1;
            }
            Ok(Command::MsgHistory {
                workspace,
                session_id,
                limit,
                json,
            })
        }
        other => Err(format!(
            "unknown `hangar msg` subcommand {other:?}; expected send or history"
        )),
    }
}

/// Executes a parsed CLI command against `client` and returns formatted stdout.
pub fn execute(
    cmd: Command,
    client: &ControlClient,
    caller: &CallerContext,
) -> Result<String, ControlError> {
    match cmd {
        Command::TabList { json } => {
            let value = client.call("tab.list", json!({}))?;
            Ok(format_output(json, &value, format_tab_list))
        }
        Command::TabStatus { target, json } => {
            let value = client.call(
                "tab.status",
                json!({
                    "target": target,
                    "caller_workspace": caller.workspace,
                }),
            )?;
            Ok(format_output(json, &value, format_single_tab))
        }
        Command::TabRead {
            target,
            lines,
            json,
        } => {
            let value = client.call(
                "tab.read",
                json!({
                    "target": target,
                    "lines": lines,
                    "caller_workspace": caller.workspace,
                }),
            )?;
            Ok(format_output(json, &value, |v| {
                v.get("lines")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default()
            }))
        }
        Command::TabSend {
            target,
            text,
            submit,
            json,
        } => {
            let value = client.call(
                "tab.send",
                json!({
                    "target": target,
                    "text": text,
                    "submit": submit,
                    "caller_workspace": caller.workspace,
                }),
            )?;
            Ok(format_output(json, &value, |v| {
                let id = v["tab"]["session_id"].as_u64().unwrap_or(0);
                format!("sent to #{id}")
            }))
        }
        Command::TabWait {
            target,
            states,
            timeout_sec,
            json,
        } => {
            let value = client.call(
                "tab.wait",
                json!({
                    "target": target,
                    "states": states,
                    "timeout_sec": timeout_sec,
                    "caller_workspace": caller.workspace,
                }),
            )?;
            Ok(format_output(json, &value, |v| {
                let timed_out = v["timed_out"].as_bool().unwrap_or(false);
                let tab = &v["tab"];
                let status = tab["status"].as_str().unwrap_or("unknown");
                let id = tab["session_id"].as_u64().unwrap_or(0);
                if timed_out {
                    format!("timed out waiting for #{id} (status: {status})")
                } else {
                    format!("#{id} reached {status}")
                }
            }))
        }
        Command::MsgSend {
            to,
            message,
            when_idle,
            json,
        } => {
            let value = client.call(
                "msg.send",
                json!({
                    "to": to,
                    "message": message,
                    "from_session_id": caller.session_id,
                    "from_label": caller.from_label,
                    "caller_workspace": caller.workspace,
                    "deliver_when": if when_idle { "when_idle" } else { "immediate" },
                }),
            )?;
            Ok(format_output(json, &value, |v| {
                let Some(arr) = v.get("deliveries").and_then(Value::as_array) else {
                    return String::new();
                };
                arr.iter()
                    .map(|d| {
                        format!(
                            "{} -> {}:{} (#{})",
                            d["delivery_state"].as_str().unwrap_or("unknown"),
                            d["to_workspace"].as_str().unwrap_or(""),
                            d["to_name"].as_str().unwrap_or(""),
                            d["to_session_id"].as_u64().unwrap_or(0),
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }))
        }
        Command::MsgHistory {
            workspace,
            session_id,
            limit,
            json,
        } => {
            let value = client.call(
                "msg.history",
                json!({
                    "workspace": workspace,
                    "session_id": session_id,
                    "limit": limit,
                }),
            )?;
            Ok(format_output(json, &value, |v| {
                let Some(arr) = v.get("messages").and_then(Value::as_array) else {
                    return String::new();
                };
                arr.iter()
                    .map(|m| {
                        format!(
                            "#{} [{}] -> {}:{} (#{}): {}",
                            m["id"].as_u64().unwrap_or(0),
                            m["delivery_state"].as_str().unwrap_or(""),
                            m["to_workspace"].as_str().unwrap_or(""),
                            m["to_name"].as_str().unwrap_or(""),
                            m["to_session_id"].as_u64().unwrap_or(0),
                            m["message"].as_str().unwrap_or(""),
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }))
        }
        Command::Mcp => Err(ControlError::invalid_params(
            "run `hangar mcp` via mcp::serve_stdio",
        )),
    }
}

fn format_output(as_json: bool, value: &Value, human: impl FnOnce(&Value) -> String) -> String {
    if as_json {
        serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
    } else {
        human(value)
    }
}

fn format_tab_list(v: &Value) -> String {
    let Some(arr) = v.get("tabs").and_then(Value::as_array) else {
        return String::new();
    };
    arr.iter()
        .map(format_tab_line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn format_single_tab(v: &Value) -> String {
    format_tab_line(&v["tab"])
}

fn format_tab_line(t: &Value) -> String {
    format!(
        "#{:<3} {}:{}  [{} / {}]  {}",
        t["session_id"].as_u64().unwrap_or(0),
        t["workspace"].as_str().unwrap_or(""),
        t["name"].as_str().unwrap_or(""),
        t["program"].as_str().unwrap_or(""),
        t["status"].as_str().unwrap_or(""),
        t["folder"].as_str().unwrap_or(""),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|v| (*v).to_owned()).collect()
    }

    #[test]
    fn parses_all_cli_subcommands_and_flags() {
        assert_eq!(parse_args(&s(&[])).unwrap(), None);
        assert_eq!(parse_args(&s(&["--sample"])).unwrap(), None);
        assert_eq!(parse_args(&s(&["mcp"])).unwrap(), Some(Command::Mcp));
        assert_eq!(
            parse_args(&s(&["tab", "list", "--json"])).unwrap(),
            Some(Command::TabList { json: true })
        );
        assert_eq!(
            parse_args(&s(&[
                "tab",
                "wait",
                "devops:terraform",
                "--states",
                "done,waiting,failed",
                "--timeout",
                "45",
                "--json"
            ]))
            .unwrap(),
            Some(Command::TabWait {
                target: "devops:terraform".into(),
                states: vec!["done".into(), "waiting".into(), "failed".into()],
                timeout_sec: 45,
                json: true,
            })
        );
        assert_eq!(
            parse_args(&s(&[
                "msg",
                "send",
                "ui-platform",
                "please",
                "rebase",
                "--when-idle",
                "--json"
            ]))
            .unwrap(),
            Some(Command::MsgSend {
                to: "ui-platform".into(),
                message: "please rebase".into(),
                when_idle: true,
                json: true,
            })
        );
        assert_eq!(
            parse_args(&s(&[
                "msg",
                "history",
                "--ws",
                "devops",
                "--session",
                "19",
                "--limit",
                "20"
            ]))
            .unwrap(),
            Some(Command::MsgHistory {
                workspace: Some("devops".into()),
                session_id: Some(19),
                limit: 20,
                json: false,
            })
        );
    }
}
