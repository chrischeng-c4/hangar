//! The side of a control command that asks: `rusterm`, `rusterm wt new` and
//! the MCP tools. A command without an answer can have been carried out all the
//! same, so an error says which of the two it is, or that nobody knows (#354).
//! The rules are in `docs/control-plane.md`.

use std::fmt;
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::names::{APP, CLI};

/// What became of a command that ended with an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    NotDone,
    /// It can have been carried out, or a part of it.
    Unknown,
}

impl Outcome {
    /// The exit code of the command.
    pub(crate) fn exit_code(self) -> i32 {
        match self {
            Self::NotDone => 1,
            Self::Unknown => 3,
        }
    }

    /// What an error of a window says that has no field for it (before #354).
    fn of_an_older_window(error: &str) -> Self {
        let nothing = ["nothing was done", "nothing was typed"];
        let late = error.starts_with("timed out waiting for ")
            && !nothing.iter().any(|said| error.ends_with(said));
        let doubt = [
            "UI is shutting down",
            "may have arrived",
            "may have been sent",
            "still in the input box after Enter",
            "the line of --cmd was not typed",
        ];
        match late || doubt.iter().any(|said| error.contains(said)) {
            true => Self::Unknown,
            false => Self::NotDone,
        }
    }
}

/// Why a command has no result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failed {
    pub outcome: Outcome,
    why: String,
    look: &'static [Look],
}

/// Where to look before a second try.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Look {
    /// A command without the name of the program, and the MCP tool for it.
    At(&'static str, &'static str),
    Git,
    Window,
}

impl Failed {
    /// The same error with more around its reason.
    pub(crate) fn explained(self, more: impl FnOnce(String) -> String) -> Self {
        Self {
            why: more(self.why),
            ..self
        }
    }

    /// The text for an agent that has the MCP tools.
    pub(crate) fn for_tools(&self) -> String {
        self.text(true)
    }

    fn text(&self, tools: bool) -> String {
        // The window has said it already.
        let said = self.why.contains("before you try again");
        if self.look.is_empty() || said {
            return self.why.clone();
        }
        let places: Vec<String> = self
            .look
            .iter()
            .map(|look| match look {
                Look::At(_, tool) if tools => format!("`{tool}`"),
                Look::At(command, _) => format!("`{CLI} {command}`"),
                Look::Git => "`git worktree list`".to_owned(),
                Look::Window => format!("the {APP} window"),
            })
            .collect();
        let places = places.join(" and ");
        let end = match self.why.contains('\n') {
            true => "\n",
            false => ". ",
        };
        format!("{}{end}Look at {places} before you try again.", self.why)
    }
}

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text(false))
    }
}

/// An error from before the window was asked.
impl From<String> for Failed {
    fn from(why: String) -> Self {
        Self {
            outcome: Outcome::NotDone,
            why,
            look: &[],
        }
    }
}

impl From<&str> for Failed {
    fn from(why: &str) -> Self {
        why.to_owned().into()
    }
}

/// The error as an object: `--json` for the case "not known", and each MCP tool.
pub(crate) fn as_json(outcome: Outcome, error: &str) -> Value {
    json!({ "outcome": outcome, "error": error })
}

/// A command that changes nothing can always be sent again. A tab without a
/// shell can get one from `tab.read`, but only one.
pub(crate) fn only_reads(method: &str, params: &Value) -> bool {
    match method {
        "profile.current" | "profile.list" | "workspace.list" | "workspace.discover"
        | "tab.list" | "tab.closed" | "tab.status" | "tab.read" | "tab.wait" | "msg.history" => {
            true
        }
        "config.auto_nudge" => params["enabled"].is_null(),
        _ => false,
    }
}

fn where_to_look(method: &str, params: &Value) -> &'static [Look] {
    const TABS: Look = Look::At("tab list", "rusterm_list_tabs");
    const SCREEN: Look = Look::At("tab read <id>", "rusterm_read_screen");
    match method {
        "app.restart" | "tty.run" => &[Look::Window],
        "tab.send" => &[SCREEN],
        "msg.send" => &[Look::At("msg history", "rusterm_message_history"), SCREEN],
        "tab.open" if !params["worktree"].is_null() => &[TABS, Look::Git],
        "tab.close" | "tab.reopen" => &[TABS, Look::At("tab closed", "rusterm_list_closed_tabs")],
        "tab.auto_nudge" => &[Look::At("tab status <id>", "rusterm_tab_status")],
        "profile.select" => &[Look::At("profile list", "rusterm_list_profiles")],
        "config.auto_nudge" => &[Look::At("config auto-nudge", "rusterm_config_auto_nudge")],
        _ if method.starts_with("workspace.") => &[Look::At("ws list", "rusterm_list_workspaces")],
        _ => &[TABS],
    }
}

/// What is known of a command before its answer.
struct Asked {
    only_reads: bool,
    look: &'static [Look],
}

impl Asked {
    fn failed(&self, outcome: Outcome, why: String) -> Failed {
        match outcome {
            Outcome::NotDone => why.into(),
            Outcome::Unknown if self.only_reads => {
                format!("{why}. The command only reads, so it can be sent again.").into()
            }
            Outcome::Unknown => Failed {
                outcome,
                why,
                look: self.look,
            },
        }
    }

    /// There is no answer that says what became of it.
    fn lost(&self, what: String) -> Failed {
        let why = match self.only_reads {
            true => what,
            false => format!("{what}, so nobody knows whether the command was carried out"),
        };
        self.failed(Outcome::Unknown, why)
    }

    fn read(&self, line: &[u8]) -> Result<Value, Failed> {
        let answer: Value = serde_json::from_slice(line).unwrap_or_default();
        match answer["ok"].as_bool() {
            Some(true) => Ok(answer["result"].clone()),
            Some(false) => {
                let why = answer["error"].as_str();
                let why = why.unwrap_or(concat!("unknown error from ", crate::names::app!()));
                let outcome = match answer["outcome"].as_str() {
                    Some("not_done") => Outcome::NotDone,
                    // Also one that only a later version knows.
                    Some(_) => Outcome::Unknown,
                    None => Outcome::of_an_older_window(why),
                };
                Err(self.failed(outcome, why.to_owned()))
            }
            None => Err(self.lost(format!("{APP} gave an answer that cannot be read"))),
        }
    }
}

/// Sends one request to the window at `socket` and waits for its answer.
/// `waiting` is called once when that takes long, but not for `tty.run`, which
/// takes as long as its user needs.
pub(crate) fn ask(
    socket: &Path,
    method: &str,
    params: Value,
    waiting: &mut dyn FnMut(),
) -> Result<Value, Failed> {
    let asked = Asked {
        only_reads: only_reads(method, &params),
        look: where_to_look(method, &params),
    };
    let stream = crate::peer::connect(socket).map_err(|err| match err.kind() {
        _ if crate::peer::refused(&err) => err.to_string(),
        ErrorKind::NotFound | ErrorKind::ConnectionRefused => format!(
            "{APP} is not running (could not connect to {}). Launch {APP}.app first.",
            socket.display()
        ),
        _ => format!(
            "{APP} is not running (could not connect to {}: {err}). Launch {APP}.app first.",
            socket.display()
        ),
    })?;
    let limits = crate::control::limits();
    let start = Instant::now();
    // A terminal waits for its user, but not to be asked for.
    let ordinary = method != "tty.run";
    let mut waits = Waits {
        end: start + limits.caller,
        say: ordinary.then(|| start + limits.still_waiting),
        waiting,
    };

    let mut request = json!({ "id": 1, "method": method, "params": params }).to_string();
    request.push('\n');
    let all = request.len();
    let (sent, late) = write_all(&stream, request.as_bytes(), &mut waits);
    let answer = match late {
        true => Err(Lost::Late),
        // Also when it was not taken: the window can have said why.
        false => read_line(&stream, ordinary.then_some(waits)),
    };
    let lost = match answer {
        Ok(line) => return asked.read(&line),
        Err(lost) => lost,
    };
    if was_not_whole(sent, all) {
        return Err(format!("{APP} did not take the request; nothing was done").into());
    }
    Err(asked.lost(match lost {
        Lost::Late => format!("{APP} did not answer in {} s", limits.caller.as_secs_f32()),
        Lost::Ended => format!("{APP} closed the connection before it answered"),
    }))
}

/// The window carries out no part of a request. Only the end of the line can be
/// missing: a window takes the end of the connection for it.
fn was_not_whole(sent: usize, all: usize) -> bool {
    sent + 1 < all
}

fn is_late(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
}

/// How long the caller waits.
struct Waits<'a> {
    end: Instant,
    /// When `waiting` is to be called. Taken when it was.
    say: Option<Instant>,
    waiting: &'a mut dyn FnMut(),
}

impl Waits<'_> {
    /// Until there is something to do. A limit of zero would be an error.
    fn next(&self) -> Option<Duration> {
        let next = self.say.map_or(self.end, |say| say.min(self.end));
        let left = next.saturating_duration_since(Instant::now());
        Some(left.max(Duration::from_millis(1)))
    }

    /// Called when nothing has come or gone. Whether the time is over.
    fn is_over(&mut self) -> bool {
        let now = Instant::now();
        if now >= self.end {
            return true;
        }
        if self.say.take_if(|say| now >= *say).is_some() {
            (self.waiting)();
        }
        false
    }
}

enum Lost {
    Late,
    Ended,
}

// macOS refuses a new limit when the other side has closed. A write fails then
// and a read does not wait, so both go on without it.

/// How much was sent, and whether the time was over.
fn write_all(mut stream: &UnixStream, bytes: &[u8], waits: &mut Waits) -> (usize, bool) {
    let mut sent = 0;
    while sent < bytes.len() {
        let _ = stream.set_write_timeout(waits.next());
        match stream.write(&bytes[sent..]) {
            Ok(more) if more > 0 => sent += more,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) if is_late(&error) => {
                if waits.is_over() {
                    return (sent, true);
                }
            }
            Ok(_) | Err(_) => return (sent, false),
        }
    }
    (sent, false)
}

/// The limit holds for the whole line. What has arrived is read also when the
/// time is over: this process can be the one that was held back.
fn read_line(mut stream: &UnixStream, mut waits: Option<Waits>) -> Result<Vec<u8>, Lost> {
    let mut line = Vec::new();
    let mut part = [0; 16 * 1024];
    loop {
        if let Some(waits) = &waits {
            let _ = stream.set_read_timeout(waits.next());
        }
        match stream.read(&mut part) {
            Ok(0) => return Err(Lost::Ended),
            Ok(more) => {
                line.extend_from_slice(&part[..more]);
                if let Some(end) = line.iter().position(|byte| *byte == b'\n') {
                    line.truncate(end);
                    return Ok(line);
                }
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) if is_late(&error) => {
                if waits.as_mut().is_some_and(Waits::is_over) {
                    return Err(Lost::Late);
                }
            }
            Err(_) => return Err(Lost::Ended),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_without_only_its_last_byte_can_be_carried_out() {
        for (sent, nothing) in [(0, true), (8, true), (9, false), (10, false)] {
            assert_eq!(was_not_whole(sent, 10), nothing, "{sent}");
        }
    }

    #[test]
    fn the_places_to_look_at_are_commands_and_tools() {
        let tools = crate::mcp::tool_definitions();
        let has = |name: &str| tools.as_array().unwrap().iter().any(|t| t["name"] == name);
        let none = json!({});
        let worktree = json!({ "worktree": "side" });
        for (method, params) in [
            ("tab.open", &worktree),
            ("tab.close", &none),
            ("tab.send", &none),
            ("tab.auto_nudge", &none),
            ("msg.send", &none),
            ("workspace.create", &none),
            ("profile.select", &none),
            ("config.auto_nudge", &none),
        ] {
            for look in where_to_look(method, params) {
                let Look::At(command, tool) = look else {
                    continue;
                };
                assert!(has(tool), "{method}: {tool}");
                let line = format!("{CLI} {}", command.replace("<id>", "3"));
                let line: Vec<String> = line.split(' ').map(str::to_owned).collect();
                let parsed = crate::cli::parse_command(&line, None).expect("a command");
                assert!(parsed.is_ok(), "{command}: {parsed:?}");
            }
        }
    }
}
