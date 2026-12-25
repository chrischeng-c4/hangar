//! Types a message into a tab, next to a draft of the user and never into it.
//! The rules are in `docs/message-and-draft.md`.

use std::io;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crate::caller::Outcome;
use crate::control::Call;
use crate::input;
use crate::input_box::{self, Content, InputBox};
use crate::last_keys::{Drawn, LastKeys};
use crate::terminal::{Prompt, State};
use crate::transport::{Now, SessionTransport, Steps};

const CTRL_S: &[u8] = b"\x13";
const ENTER: &[u8] = b"\r";
/// Without a key and without a change for this long, the box is as it looks.
const QUIET: Duration = Duration::from_millis(150);
/// How long a key may take until the screen shows what it did.
const SHOWS: Duration = Duration::from_millis(1500);
/// The same for the draft that comes back.
const COMES_BACK: Duration = Duration::from_secs(1);
const LOOK_AGAIN: Duration = Duration::from_millis(30);
/// What the user typed last can look like the message, for example as a mark
/// with the same number of lines. Then the message comes [`QUIET`] later at
/// the least, so this is longer.
const BEFORE_ENTER: Duration = Duration::from_millis(200);
/// No try starts later. The sender has 15 s in all.
const WAITS: Duration = Duration::from_secs(5);
const NEXT_TRY: Duration = Duration::from_millis(250);
/// A Claude Code whose box is there for so long after a text goes on.
const STAYS: Duration = Duration::from_secs(2);

/// The tab, for the one who types into it.
pub(crate) trait Tab {
    fn look(&mut self) -> io::Result<Now>;
    /// One write of its own.
    fn write(&mut self, bytes: &[u8]) -> io::Result<()>;
    /// An error when the tab was closed.
    fn pause(&mut self, pause: Duration) -> io::Result<()>;
    fn now(&self) -> Instant;
    /// The keys that went through this window did not end with Enter.
    fn half_written(&self) -> bool;
    /// What was typed last, as far as it is known here.
    fn last_keys(&self) -> LastKeys {
        LastKeys::default()
    }
    /// All of it is in the box, or it is done with.
    fn keys_are_drawn(&mut self) {}
    /// The shell shows an empty prompt, so the reported program has ended.
    fn at_prompt(&mut self) -> bool;
    fn to_bottom(&mut self);
}

#[derive(Clone, Debug)]
pub struct Message {
    pub text: String,
    /// The sender wants a bracketed paste in any program.
    pub paste: bool,
    /// It has begun with the first key that is typed for it.
    pub(crate) call: Call,
    /// When it came. Letters of the user before that can still be on their way.
    pub(crate) came: Instant,
    pub(crate) whom: For,
}

/// Which program a message may reach.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum For {
    /// Also a shell.
    #[default]
    Anyone,
    /// Nothing is typed unless Claude Code runs in the tab.
    Claude,
    /// The same, and the text is typed as keys, with Enter or without.
    ClaudeKeys { enter: bool },
}

/// What became of a draft in the box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Draft {
    None,
    Restored,
    Stashed,
    /// Something covers the box.
    Unknown,
}

/// Why a message was not sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Question,
    TwoDrafts,
    ShellMode,
    NoBox,
    HalfWritten,
    /// Nobody can see whether another draft is stashed.
    Menu,
    /// The box was not the same for a short time.
    Typing,
    /// The user typed a text that the box does not show.
    NotDrawn,
    Full,
    NoText,
    NoStash,
    NotShown,
    QuestionCame,
    OtherInput,
    /// The same behind the message, so an Enter there has sent it.
    TypedBehind,
    StillThere,
    Ended,
    Gone,
    NoAnswer,
    /// The connection was lost after something was typed.
    Unknown,
}

impl Why {
    /// It can be over soon without the sender, so it is tried again.
    pub(crate) fn passes(self) -> bool {
        matches!(
            self,
            Self::Question
                | Self::TwoDrafts
                | Self::ShellMode
                | Self::NoBox
                | Self::Menu
                | Self::Typing
                | Self::NotDrawn
                | Self::HalfWritten
                | Self::Full
        )
    }

    fn text(self) -> &'static str {
        match self {
            Self::Question => "the program waits for an answer of the user",
            Self::TwoDrafts => "the input box has a draft, and another one is stashed",
            Self::ShellMode => "the input box is in shell mode",
            Self::NoBox => "the input box cannot be read",
            Self::HalfWritten => {
                "a line may be half written in this program; Enter or Ctrl+C there ends it"
            }
            Self::Menu => "a menu is open at the input box, so a stashed draft would not be seen",
            Self::Typing => "the input box changes all the time",
            Self::NotDrawn => {
                "what the user typed last is not to be seen in the input box yet; \
                wait 10 s and send it again"
            }
            Self::Full => "too much input waits for this tab",
            Self::NoText => "the message has no text that can be pasted; send keys with --no-enter",
            Self::QuestionCame => {
                "a question came up while the message was typed, so Enter was not pressed"
            }
            Self::Unknown => {
                "the connection was lost while the message was typed; it may have been sent"
            }
            Self::NoStash => "Ctrl+S did not put the draft aside",
            Self::NotShown => {
                "the input box does not hold exactly the message, so Enter was not pressed"
            }
            Self::OtherInput => "something else typed into the tab, so Enter was not pressed",
            Self::TypedBehind => {
                "something else typed into the tab behind the message, so Enter was not pressed; \
                 the message may have been sent with that"
            }
            Self::StillThere => "the message is still in the input box after Enter",
            Self::Ended => "the program has ended, or the tab was closed",
            Self::Gone => "the sender did not wait",
            Self::NoAnswer => concat!(
                crate::names::daemon!(),
                " did not answer, so the message was not typed"
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Sent(Draft),
    /// `stashed`: the draft of the user was put aside, or may have been.
    Not {
        why: Why,
        stashed: bool,
    },
}

impl Answer {
    /// Why it was not sent, for the sender.
    pub(crate) fn reason(self) -> Option<String> {
        let Self::Not { why, stashed } = self else {
            return None;
        };
        let stashed = match (stashed, why) {
            (false, _) => "",
            (true, Why::NoStash) => {
                ". If the draft of the user is stashed, Ctrl+S brings it back once the box is empty"
            }
            (true, _) => {
                ". The draft of the user is stashed; Ctrl+S brings it back once the box is empty"
            }
        };
        Some(format!("{}{stashed}", why.text()))
    }

    /// The same, and whether it can have been sent all the same. Claude Code
    /// can take an Enter later than anybody looks.
    pub(crate) fn not_sent(self) -> Option<(String, Outcome)> {
        let outcome = match self {
            Self::Not {
                why: Why::Unknown | Why::StillThere | Why::TypedBehind,
                ..
            } => Outcome::Unknown,
            _ => Outcome::NotDone,
        };
        Some((self.reason()?, outcome))
    }

    /// What became of the draft of the user.
    pub(crate) fn draft(self) -> Option<&'static str> {
        match self {
            Self::Sent(Draft::Restored) => Some("restored"),
            Self::Sent(Draft::Stashed) => Some("stashed"),
            Self::Sent(Draft::Unknown) => Some("unknown"),
            Self::Sent(Draft::None) | Self::Not { .. } => None,
        }
    }
}

/// Whether a line is half written after `bytes` of the user.
pub(crate) fn half_written_after(before: bool, bytes: &[u8]) -> bool {
    // ⌘V without a text is an empty paste.
    if matches!(bytes, b"" | b"\x1b[200~\x1b[201~") {
        return before;
    }
    // Enter and Ctrl+C, also as the Kitty keyboard protocol writes them.
    if matches!(bytes, b"\x03" | b"\x1b[13u" | b"\x1b[99;5u") {
        return false;
    }
    // Escape and Enter make a new line in the text.
    if bytes.ends_with(ENTER) && !bytes.ends_with(b"\x1b\r") {
        return false;
    }
    // Up, Down, Ctrl+P and Ctrl+N can bring back an older prompt.
    if matches!(
        bytes,
        b"\x1b[A"
            | b"\x1bOA"
            | b"\x1b[B"
            | b"\x1bOB"
            | b"\x10"
            | b"\x0e"
            | b"\x1b[112;5u"
            | b"\x1b[110;5u"
    ) {
        return true;
    }
    let paste = bytes.starts_with(b"\x1b[200~");
    // Reports of the mouse and the focus, Escape, other arrows, page keys.
    let other = bytes[0] == 0x1b && !paste;
    let control = matches!(bytes, [0..=8 | 11..=31 | 127]);
    before || !(other || control)
}

/// The writes for a program without a box that can be read.
pub(crate) fn steps(text: &str, paste: bool, enter: bool, now: &Now) -> Steps {
    let claude = now.is_claude_code();
    let long = text.contains('\n') || text.len() > 32;
    let bytes = if paste || (claude && now.screen.bracketed_paste && long) {
        input::paste(text, true)
    } else {
        text.as_bytes().to_vec()
    };
    let pause = match bytes.len() {
        257.. => Duration::from_millis(80),
        33.. => Duration::from_millis(50),
        _ if claude || paste => Duration::from_millis(50),
        _ => Duration::ZERO,
    };
    let mut steps = vec![(Duration::ZERO, bytes)];
    if enter {
        steps.push((pause, ENTER.to_vec()));
    }
    steps
}

/// Tries until the message is sent, or until it is clear that it will not be.
/// It waits, so the thread that draws does not call it.
pub(crate) fn deliver(to: &dyn SessionTransport, message: &Message) -> Answer {
    deliver_until(to, message, Instant::now())
}

/// The same, until `end` when that is later.
pub(crate) fn deliver_until(to: &dyn SessionTransport, message: &Message, end: Instant) -> Answer {
    let end = end.max(Instant::now() + WAITS);
    loop {
        let answer = to.deliver(message.clone());
        match answer {
            Answer::Not { why, .. } if why.passes() && Instant::now() < end => {
                std::thread::sleep(NEXT_TRY);
            }
            Answer::Sent(_) => {
                to.acknowledge_status();
                return answer;
            }
            Answer::Not { .. } => return answer,
        }
    }
}

/// Waits until it is clear that Claude Code has outlived the text before: while
/// it shuts down, its box and its report can stay for a moment. It works since
/// that text, which `worked` says it did not before; or its box and its report
/// stay for [`STAYS`]. After `until` it does not wait for a box that is gone.
pub(crate) fn outlived(tab: &mut dyn Tab, worked: bool, until: Instant) -> Result<(), Why> {
    let end = until.max(tab.now() + 2 * STAYS);
    let mut since = None;
    loop {
        let now = tab.look().map_err(|error| match error.kind() {
            io::ErrorKind::Interrupted | io::ErrorKind::BrokenPipe => Why::Ended,
            _ => Why::NoAnswer,
        })?;
        if now.exit.is_some() || !now.is_claude_code() || tab.at_prompt() {
            return Err(Why::Ended);
        }
        let there = now.screen.bracketed_paste && input_box::read(&now.screen).is_some();
        if there && !asks(&now) {
            let since = *since.get_or_insert(tab.now());
            if (works(&now) && !worked) || tab.now() - since >= STAYS {
                return Ok(());
            }
        } else if tab.now() >= end {
            return Err(if asks(&now) {
                Why::Question
            } else {
                Why::NoBox
            });
        } else {
            since = None;
            // The box is below what the user looks at.
            if now.screen.scroll_offset > 0 && !asks(&now) {
                tab.to_bottom();
            }
        }
        tab.pause(NEXT_TRY).map_err(|_| Why::Ended)?;
    }
}

fn works(now: &Now) -> bool {
    let status = now.status.as_ref();
    status.is_some_and(|status| status.state == State::Working)
}

/// Says for the next text whether Claude Code is at work without this one. Only
/// the look that the Enter or the held keys are based on says it: in an older
/// one it may not have begun yet (#326).
fn note_work(message: &Message, now: &Now) {
    message.call.idle.store(!works(now), Ordering::Release);
}

/// Whether Claude Code was at work before the Enter of this message, or before
/// its keys. When neither was typed nobody knows, and it counts as working.
pub(crate) fn worked(message: &Call) -> bool {
    !message.idle.load(Ordering::Acquire)
}

/// How far a message is.
#[derive(Default)]
struct Course {
    /// `Ctrl+S` was pressed for a draft.
    stashed: bool,
    typed: bool,
    entered: bool,
}

/// Tries once.
pub(crate) fn try_now(tab: &mut dyn Tab, message: &Message) -> Answer {
    let mut course = Course::default();
    let not = attempt(tab, message, &mut course).unwrap_or_else(|error| {
        // The tab was closed, or there was no answer.
        Err(match (error.kind(), course.typed, course.entered) {
            (_, _, true) => Why::Unknown,
            (io::ErrorKind::Interrupted, _, false) => Why::Ended,
            (_, true, false) => Why::Unknown,
            (_, false, false) => Why::NoAnswer,
        })
    });
    not.map_or_else(
        |why| Answer::Not {
            why,
            stashed: course.stashed,
        },
        Answer::Sent,
    )
}

/// The inner result says what became of the message, the outer one that the
/// tab did not answer.
fn attempt(
    tab: &mut dyn Tab,
    message: &Message,
    course: &mut Course,
) -> io::Result<Result<Draft, Why>> {
    if message.call.is_gone() {
        return Ok(Err(Why::Gone));
    }
    if let For::ClaudeKeys { enter } = message.whom {
        return keys(tab, message, enter, course);
    }
    let mut now = tab.look()?;
    let mut missing = false;
    let text = message.text.replace(['\x1b', '\x03'], "");
    if now.exit.is_none() && now.is_claude_code() {
        if text.trim().is_empty() {
            return Ok(Err(Why::NoText));
        }
        if !asks(&now) {
            if now.screen.scroll_offset > 0 {
                tab.to_bottom();
            }
            match settled(tab, message.came)? {
                Ok(quiet) => (now, missing) = quiet,
                Err(why) => return Ok(Err(why)),
            }
        }
    }
    if now.exit.is_some() {
        return Ok(Err(Why::Ended));
    }
    if now
        .status
        .as_ref()
        .is_none_or(|status| status.app.is_none())
    {
        return as_before(tab, message, &now, course);
    }
    if asks(&now) {
        return Ok(Err(question(tab, message)));
    }
    if !now.is_claude_code() {
        if tab.half_written() && !tab.at_prompt() {
            return Ok(Err(Why::HalfWritten));
        }
        return as_before(tab, message, &now, course);
    }
    let Some(found) = input_box::read(&now.screen).filter(|_| now.screen.bracketed_paste) else {
        if tab.at_prompt() {
            return as_before(tab, message, &now, course);
        }
        return Ok(Err(Why::NoBox));
    };
    let mut writes = now.typed;
    match (&found.content, found.stashed) {
        (Content::Shell, _) => return Ok(Err(Why::ShellMode)),
        (Content::Draft(_), true) => return Ok(Err(Why::TwoDrafts)),
        (Content::Empty, _) => {}
        (Content::Draft(_), false) if found.menu => return Ok(Err(Why::Menu)),
        (Content::Draft(_), false) => {
            if !message.call.begin() {
                return Ok(Err(Why::Gone));
            }
            course.stashed = true;
            tab.write(CTRL_S)?;
            writes += 1;
            let aside = |found: Option<&InputBox>| {
                found.is_some_and(|b| b.stashed && b.content == Content::Empty)
            };
            let (seen, after) = until(tab, SHOWS, aside)?;
            if !seen {
                return Ok(Err(Why::NoStash));
            }
            if after.typed != writes {
                return Ok(Err(Why::OtherInput));
            }
        }
    }

    if !course.stashed && !message.call.begin() {
        return Ok(Err(Why::Gone));
    }
    // Always as a paste: typed letters are commands in vim mode.
    course.typed = true;
    // An Enter right behind a backslash only makes a new line.
    let end = if text.ends_with('\\') { " " } else { "" };
    tab.write(&input::paste(&format!("{text}{end}"), true))?;
    writes += 1;
    let shown = |found: Option<&InputBox>| found.is_some_and(|b| holds(b, &text));
    let (seen, mut now) = until(tab, SHOWS, shown)?;
    if seen {
        tab.pause(BEFORE_ENTER)?;
        now = tab.look()?;
    }
    let there = input_box::read(&now.screen);
    // First: an Enter of the others can have sent it. Behind this nobody else
    // has typed, so without the Enter below it is certain that it is not sent.
    if now.typed != writes {
        return Ok(Err(Why::TypedBehind));
    }
    if asks(&now) {
        return Ok(Err(Why::QuestionCame));
    }
    // Letters that never came can stand in front of what is in view.
    let whole = |b: &InputBox| holds(b, &text) && !(missing && b.cut);
    let Some(there) = there.filter(whole) else {
        return Ok(Err(Why::NotShown));
    };
    note_work(message, &now);
    course.entered = true;
    tab.write(ENTER)?;
    // Another text is not enough: it can be a new line or a suggestion.
    let stash = found.stashed || course.stashed;
    let left = |now: Option<&InputBox>| match now {
        Some(b) if b.content == Content::Empty => true,
        Some(b) if !stash || b.stashed => false,
        Some(_) if there.stashed => true,
        // A menu for the message hid the stash. While one is open, only the
        // draft itself shows that the message is gone.
        Some(b) => b.content != there.content && (!b.menu || b.content == found.content),
        None => true,
    };
    if !until(tab, SHOWS, left)?.0 {
        return Ok(Err(Why::StillThere));
    }
    // It is sent. What goes wrong from here on is about the draft only.
    let draft = match course.stashed {
        true => give_back(tab, &found.content).unwrap_or(Draft::Unknown),
        false => Draft::None,
    };
    tab.keys_are_drawn();
    Ok(Ok(draft))
}

pub(crate) fn asks(now: &Now) -> bool {
    let status = now.status.as_ref();
    status.is_some_and(|status| status.app.is_some() && status.state == State::Blocked)
}

/// Looks until the last key is on the screen: a while without a key and
/// without another box, and the box shows what the user typed last. Also says
/// whether a text is missing there that may still come.
fn settled(tab: &mut dyn Tab, came: Instant) -> io::Result<Result<(Now, bool), Why>> {
    let end = tab.now() + SHOWS;
    // Later keys of this window stay behind the message.
    let keys = tab.last_keys();
    let mut before = tab.look()?;
    loop {
        tab.pause(QUIET)?;
        let now = tab.look()?;
        let same = input_box::read(&now.screen) == input_box::read(&before.screen);
        // Without a box there is nothing to compare.
        let text = input_box::before_cursor(&now.screen).filter(|_| !asks(&now));
        let drawn = text.map(|text| keys.drawn(&text));
        let done = drawn.is_none_or(|drawn| keys.are_old(drawn, came, tab.now()));
        let missing = drawn == Some(Drawn::Missing);
        // The keys behind the message go on until the next try.
        if missing && !done {
            return Ok(Err(Why::NotDrawn));
        }
        if same && done && now.typed == before.typed {
            if drawn.is_some() && !missing {
                tab.keys_are_drawn();
            }
            let hides = drawn.is_some_and(|drawn| keys.may_hide(drawn, tab.now()));
            return Ok(Ok((now, hides)));
        }
        if tab.now() >= end {
            return Ok(Err(Why::Typing));
        }
        before = now;
    }
}

/// Sees that the draft is back in the box, and helps once.
fn give_back(tab: &mut dyn Tab, draft: &Content) -> io::Result<Draft> {
    let back = |found: Option<&InputBox>| {
        found.is_some_and(|b| {
            // Its menu can be open again.
            let whole = matches!(b.content, Content::Draft(_)) && !b.menu;
            !b.stashed && (whole || b.content == *draft)
        })
    };
    let (seen, now) = until(tab, COMES_BACK, back)?;
    if seen {
        return Ok(Draft::Restored);
    }
    match input_box::read(&now.screen) {
        Some(b) if b.stashed && b.content == Content::Empty => {
            tab.write(CTRL_S)?;
            Ok(match until(tab, COMES_BACK, back)?.0 {
                true => Draft::Restored,
                false => Draft::Stashed,
            })
        }
        Some(b) if b.stashed => Ok(Draft::Stashed),
        _ => Ok(Draft::Unknown),
    }
}

/// Looks until the box is as `wanted`, but not longer than `limit`. Also gives
/// the last look.
fn until(
    tab: &mut dyn Tab,
    limit: Duration,
    wanted: impl Fn(Option<&InputBox>) -> bool,
) -> io::Result<(bool, Now)> {
    let end = tab.now() + limit;
    loop {
        let now = tab.look()?;
        let seen = wanted(input_box::read(&now.screen).as_ref());
        if seen || tab.now() >= end {
            return Ok((seen, now));
        }
        tab.pause(LOOK_AGAIN)?;
    }
}

/// Whether the box holds `text` and nothing else. Claude Code breaks the lines
/// and writes `[Pasted text #1 +4 lines]` for a long text.
fn holds(found: &InputBox, text: &str) -> bool {
    let Content::Draft(seen) = &found.content else {
        return false;
    };
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let command = text.strip_prefix('!');
    if found.shell != command.is_some() {
        return false;
    }
    let ((seen, symbols), (whole, mut own)) = (letters(seen), letters(command.unwrap_or(&text)));
    let added = symbols.iter().any(|symbol| {
        let at = own.iter().position(|c| c == symbol);
        at.map(|at| own.swap_remove(at)).is_none()
    });
    if added {
        return false;
    }
    if found.cut {
        // Only the end is in view.
        return !seen.is_empty() && whole.ends_with(&seen);
    }
    let new_lines = text.trim_end().matches('\n').count();
    seen == whole || (symbols.is_empty() && is_mark_of(&seen, new_lines, &text))
}

/// Whether `seen` is one mark in the place of a text with so many new lines.
fn is_mark_of(seen: &str, new_lines: usize, text: &str) -> bool {
    let Some(mark) = seen.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
        return false;
    };
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if let Some(image) = mark.strip_prefix("Image#") {
        return number(image) && new_lines == 0;
    }
    let Some(mark) = mark.strip_prefix("Pastedtext#") else {
        return false;
    };
    match mark.split_once('+') {
        None => number(mark) && new_lines == 0,
        Some((n, lines)) => {
            let lines = lines.trim_end_matches(char::is_alphabetic).parse();
            // A new line at the end may count or not.
            let all = text.matches('\n').count();
            number(n) && lines.is_ok_and(|n: usize| (new_lines..=all).contains(&n))
        }
    }
}

/// `text` without blanks and without what has no width. Symbols such as emoji
/// come apart from the letters: the screen does not keep all parts of a joined
/// one. Letters are composed, as Claude Code does it.
pub(crate) fn letters(text: &str) -> (String, Vec<char>) {
    let no_width = |c| matches!(c, '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}');
    let symbol = |c: &char| matches!(c, '\u{2600}'..='\u{27bf}' | '\u{1f000}'..='\u{1faff}');
    let text = objc2_foundation::NSString::from_str(text).precomposedStringWithCanonicalMapping();
    let text = text.to_string();
    let kept = |c: &char| !c.is_whitespace() && !c.is_control() && !no_width(*c);
    (
        text.chars().filter(|c| kept(c) && !symbol(c)).collect(),
        text.chars().filter(symbol).collect(),
    )
}

/// The last report says that the program waits for an answer. The answer can
/// have ended it.
fn question(tab: &mut dyn Tab, message: &Message) -> Why {
    if message.whom != For::Anyone && tab.at_prompt() {
        return Why::Ended;
    }
    Why::Question
}

/// Keys that waited for Claude Code. Where it asks something they would be an
/// answer, so they need an input box.
fn keys(
    tab: &mut dyn Tab,
    message: &Message,
    enter: bool,
    course: &mut Course,
) -> io::Result<Result<Draft, Why>> {
    let now = tab.look()?;
    if now.exit.is_some() || !now.is_claude_code() {
        return Ok(Err(Why::Ended));
    }
    if asks(&now) {
        return Ok(Err(question(tab, message)));
    }
    if !now.screen.bracketed_paste || input_box::read(&now.screen).is_none() {
        let ended = tab.at_prompt();
        return Ok(Err(if ended { Why::Ended } else { Why::NoBox }));
    }
    if !message.call.begin() {
        return Ok(Err(Why::Gone));
    }
    let writes = match (message.text.is_empty(), enter) {
        (true, true) => vec![(Duration::ZERO, ENTER.to_vec())],
        (true, false) => Steps::new(),
        _ => steps(&message.text, message.paste, enter, &now),
    };
    note_work(message, &now);
    course.typed = true;
    for (pause, bytes) in writes {
        tab.pause(pause)?;
        tab.write(&bytes)?;
    }
    Ok(Ok(Draft::None))
}

/// For a program that is not Claude Code, such as a shell.
fn as_before(
    tab: &mut dyn Tab,
    message: &Message,
    now: &Now,
    course: &mut Course,
) -> io::Result<Result<Draft, Why>> {
    if message.whom != For::Anyone {
        return Ok(Err(Why::Ended));
    }
    if !message.call.begin() {
        return Ok(Err(Why::Gone));
    }
    course.typed = true;
    for (pause, bytes) in steps(&message.text, message.paste, true, now) {
        tab.pause(pause)?;
        tab.write(&bytes)?;
    }
    if now.screen.scroll_offset > 0 {
        tab.to_bottom();
    }
    Ok(Ok(Draft::None))
}

/// A tab that is reached without a queue. Each call waits.
pub(crate) struct Direct<'a> {
    pub(crate) to: &'a dyn SessionTransport,
    pub(crate) half_written: bool,
}

impl Tab for Direct<'_> {
    fn look(&mut self) -> io::Result<Now> {
        self.to.sync_state()?;
        let screen = self.to.snapshot();
        let (exit, status) = self.to.program_status();
        Ok(Now {
            screen,
            exit,
            status,
            typed: self.to.user_input_seq(),
        })
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.to.write_user(bytes)
    }

    fn pause(&mut self, pause: Duration) -> io::Result<()> {
        std::thread::sleep(pause);
        Ok(())
    }

    fn now(&self) -> Instant {
        Instant::now()
    }

    fn half_written(&self) -> bool {
        self.half_written
    }

    fn at_prompt(&mut self) -> bool {
        self.to.prompt() == Prompt::Ready
    }

    fn to_bottom(&mut self) {
        self.to.scroll_to_bottom();
    }
}

/// A tab that is only looked at, each time in its turn of the queue. The screen
/// that the window has can be an old one when the tab is not shown.
pub(crate) struct Watched<'a> {
    pub(crate) to: &'a dyn SessionTransport,
    /// Gone when the tab is closed. Its shell can run on.
    pub(crate) call: &'a Call,
}

impl Watched<'_> {
    /// `None` when the turn did not come, or without an answer.
    fn ask(&self) -> io::Result<Option<Now>> {
        let (tell, seen) = std::sync::mpsc::channel();
        let make = Box::new(move |now: &Now| {
            let _ = tell.send(Now {
                screen: std::sync::Arc::clone(&now.screen),
                exit: now.exit,
                status: now.status.clone(),
                typed: now.typed,
            });
            Steps::new()
        });
        self.to.write_checked(0, make, Box::new(|_| {}))?;
        Ok(seen.recv().ok())
    }
}

impl Tab for Watched<'_> {
    fn look(&mut self) -> io::Result<Now> {
        // Once more without an answer: a shell that is gone says so then.
        let now = match self.ask()? {
            None => self.ask()?,
            now => now,
        };
        if self.call.is_gone() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        now.ok_or(io::ErrorKind::TimedOut.into())
    }

    fn write(&mut self, _: &[u8]) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn pause(&mut self, pause: Duration) -> io::Result<()> {
        std::thread::sleep(pause);
        Ok(())
    }

    fn now(&self) -> Instant {
        Instant::now()
    }

    fn half_written(&self) -> bool {
        false
    }

    fn at_prompt(&mut self) -> bool {
        self.to.prompt() == Prompt::Ready
    }

    fn to_bottom(&mut self) {
        self.to.scroll_to_bottom();
    }
}

#[cfg(test)]
#[path = "../tests/support/fake_claude.rs"]
pub(crate) mod fake_claude;

#[cfg(test)]
mod tests {
    use super::fake_claude::FakeClaude;
    use super::*;
    use crate::terminal::{program_status_from_vt, snapshot_from_vt};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    /// A tab with the stand-in. Time passes only in the pauses.
    struct Model {
        claude: FakeClaude,
        typed: u64,
        half: bool,
        last_keys: LastKeys,
        time: Instant,
        writes: Vec<Vec<u8>>,
        /// Somebody else types after this many writes.
        other_after: Option<usize>,
        /// Instead of the stand-in: a program that draws this.
        screen: Option<String>,
        /// No answer after this many writes.
        broken_after: Option<usize>,
        /// This write arrives, and its answer is lost.
        lost_write: Option<usize>,
        prompt: bool,
        /// The user has scrolled up, and sees older lines.
        scrolled: usize,
        /// How long the program needs to draw, and what it drew when.
        lag: Duration,
        drawn: Vec<(Instant, FakeClaude)>,
        /// It draws nothing before.
        hangs_until: Option<Instant>,
        /// The sender goes away in the first pause.
        leaves: Option<Arc<AtomicBool>>,
        /// How often it was looked at, and in which look the program is at work
        /// for the first time. A question is answered by then.
        looks: usize,
        works_from: Option<usize>,
        /// How many writes there were before that look.
        worked_after: Option<usize>,
    }

    impl Model {
        fn new(claude: FakeClaude) -> Self {
            let time = Instant::now();
            Self {
                drawn: vec![(time, claude.clone())],
                lag: Duration::from_millis(8),
                hangs_until: None,
                claude,
                typed: 7,
                half: false,
                last_keys: LastKeys::default(),
                time,
                writes: Vec::new(),
                other_after: None,
                screen: None,
                broken_after: None,
                lost_write: None,
                prompt: false,
                scrolled: 0,
                leaves: None,
                looks: 0,
                works_from: None,
                worked_after: None,
            }
        }

        /// The user types this right now.
        fn user(&mut self, keys: &str) {
            self.last_keys.note(keys.as_bytes(), self.time);
            self.other(keys);
        }

        /// The same through another client, so nobody here knows the keys.
        fn other(&mut self, keys: &str) {
            self.typed += 1;
            self.claude.key(keys.as_bytes());
            self.drawn.push((self.time, self.claude.clone()));
        }

        fn send(&mut self, text: &str) -> Answer {
            self.try_since(text, self.time)
        }

        fn try_since(&mut self, text: &str, came: Instant) -> Answer {
            let message = Message {
                came,
                ..message(text)
            };
            try_now(self, &message)
        }

        /// With all tries, as [`deliver_until`] does it.
        fn deliver(&mut self, text: &str) -> Answer {
            let came = self.time;
            loop {
                let answer = self.try_since(text, came);
                let again = matches!(answer, Answer::Not { why, .. } if why.passes());
                if !again || self.time >= came + WAITS {
                    return answer;
                }
                self.time += NEXT_TRY;
            }
        }
    }

    fn message(text: &str) -> Message {
        Message {
            text: text.into(),
            paste: false,
            call: Call::default(),
            came: Instant::now(),
            whom: For::Anyone,
        }
    }

    fn held(tab: &mut Model, text: &str, whom: For) -> Answer {
        let message = Message {
            whom,
            ..message(text)
        };
        try_now(tab, &message)
    }

    const KEYS: For = For::ClaudeKeys { enter: true };

    fn not(why: Why) -> Answer {
        Answer::Not {
            why,
            stashed: false,
        }
    }

    fn not_and_stashed(why: Why) -> Answer {
        Answer::Not { why, stashed: true }
    }

    impl Tab for Model {
        fn look(&mut self) -> io::Result<Now> {
            self.looks += 1;
            if self.works_from == Some(self.looks) {
                self.worked_after = Some(self.writes.len());
                let drawn = self.drawn.iter_mut().map(|(_, claude)| claude);
                for claude in drawn.chain([&mut self.claude]) {
                    (claude.question, claude.working) = (false, true);
                }
            }
            if self.broken_after.is_some_and(|n| self.writes.len() >= n) {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            // The first one was there before.
            let mut seen = self.drawn.iter().skip(1);
            let hangs = self.hangs_until.is_some_and(|until| self.time < until);
            let seen = seen.rfind(|(at, _)| !hangs && *at + self.lag <= self.time);
            let claude = &seen.unwrap_or(&self.drawn[0]).1;
            let screen = self.screen.clone().unwrap_or_else(|| claude.screen());
            let (columns, rows) = (self.claude.columns as u16, self.claude.rows as u16);
            let mut seen = snapshot_from_vt(columns, rows, screen.as_bytes());
            if self.scrolled > 0 {
                seen = snapshot_from_vt(columns, rows, b"\x1b[?2004holder lines");
                seen.scroll_offset = self.scrolled;
            }
            Ok(Now {
                screen: Arc::new(seen),
                exit: None,
                status: program_status_from_vt(screen.as_bytes()),
                typed: self.typed,
            })
        }

        fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.writes.push(bytes.to_vec());
            self.last_keys.note(bytes, self.time);
            self.typed += 1;
            self.claude.key(bytes);
            self.drawn.push((self.time, self.claude.clone()));
            if self.other_after == Some(self.writes.len()) {
                self.typed += 1;
            }
            if self.lost_write == Some(self.writes.len()) {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            Ok(())
        }

        fn pause(&mut self, pause: Duration) -> io::Result<()> {
            if let Some(gone) = self.leaves.take() {
                gone.store(true, Ordering::SeqCst);
            }
            self.time += pause;
            Ok(())
        }

        fn now(&self) -> Instant {
            self.time
        }

        fn half_written(&self) -> bool {
            self.half
        }

        fn last_keys(&self) -> LastKeys {
            self.last_keys.clone()
        }

        fn keys_are_drawn(&mut self) {
            self.last_keys.are_drawn();
        }

        fn at_prompt(&mut self) -> bool {
            self.prompt
        }

        fn to_bottom(&mut self) {
            self.scrolled = 0;
        }
    }

    #[test]
    fn an_empty_box_gets_the_message_without_ctrl_s() {
        for text in ["hi", "[Message from x] line one\nline two", "標題 ⚠️ é ok"] {
            let mut tab = Model::new(FakeClaude::default());
            assert_eq!(tab.send(text), Answer::Sent(Draft::None));
            assert_eq!(tab.claude.sent, [text]);
            assert_eq!(tab.claude.stash_keys, 0);
        }
    }

    /// A tab whose screen does not say where the cursor is after `writes`
    /// writes and `looks` more looks.
    struct NoCursor {
        tab: Model,
        writes: usize,
        looks: usize,
    }

    impl Tab for NoCursor {
        fn look(&mut self) -> io::Result<Now> {
            let mut now = self.tab.look()?;
            if self.tab.writes.len() < self.writes {
                return Ok(now);
            }
            if self.looks == 0 {
                Arc::make_mut(&mut now.screen).cursor_cell = None;
            } else if input_box::read(&now.screen).is_some_and(|b| holds(&b, "hi")) {
                // Only the looks that show the message count.
                self.looks -= 1;
            }
            Ok(now)
        }
        fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.tab.write(bytes)
        }
        fn pause(&mut self, pause: Duration) -> io::Result<()> {
            self.tab.pause(pause)
        }
        fn now(&self) -> Instant {
            self.tab.now()
        }
        fn half_written(&self) -> bool {
            self.tab.half_written()
        }
        fn at_prompt(&mut self) -> bool {
            self.tab.at_prompt()
        }
        fn to_bottom(&mut self) {
            self.tab.to_bottom();
        }
    }

    #[test]
    fn enter_is_not_pressed_when_the_screen_does_not_say_where_the_cursor_is() {
        // The paste is the first write, or the second behind a stash. The Enter
        // comes after two looks that show the message.
        for (draft, writes, looks, reason) in [
            ("", 0, 0, Why::NoBox),
            ("", 1, 0, Why::NotShown),
            ("", 1, 1, Why::NotShown),
            ("my draft", 0, 0, Why::NoBox),
            ("my draft", 1, 0, Why::NoStash),
            ("my draft", 2, 0, Why::NotShown),
            ("my draft", 2, 1, Why::NotShown),
        ] {
            let claude = match draft {
                "" => FakeClaude::default(),
                draft => FakeClaude::with_draft(draft),
            };
            let tab = Model::new(claude);
            let mut tab = NoCursor { tab, writes, looks };
            let answer = try_now(&mut tab, &message("hi"));
            let what = format!("{draft:?}, {writes}, {looks}: {answer:?}");
            assert!(
                matches!(answer, Answer::Not { why, .. } if why == reason),
                "{what}"
            );
            assert_eq!(tab.looks, 0, "{what}");
            assert!(tab.tab.claude.sent.is_empty(), "{what}");
            assert!(!tab.tab.writes.iter().any(|w| w == ENTER), "{what}");
        }
    }

    /// What the user typed right before is not on the screen yet.
    #[test]
    fn the_last_keys_of_the_user_are_not_sent_with_the_message() {
        let long = "a\nb\nc\nd\ne\nf";
        for lag in [8, 60, 400] {
            for keys in ["ok", "!", "\x1b[200~1\n2\n3\n4\n5\n6\x1b[201~"] {
                for text in ["ok then", long] {
                    let mut tab = Model::new(FakeClaude::default());
                    tab.lag = Duration::from_millis(lag);
                    tab.user(keys);
                    let answer = tab.send(text);
                    let sent = &tab.claude.sent;
                    let what = format!("{lag} ms, {keys:?}, {text:?}: {answer:?} {sent:?}");
                    match answer {
                        Answer::Sent(_) => assert_eq!(sent, &[text], "{what}"),
                        Answer::Not { .. } => assert!(sent.is_empty(), "{what}"),
                    }
                    // In shell mode nothing is typed at all.
                    if lag < 100 && keys != "!" {
                        assert_eq!(answer, Answer::Sent(Draft::Restored), "{what}");
                    } else if lag < 100 {
                        assert_eq!(answer, not(Why::ShellMode), "{what}");
                    }
                }
            }
        }
    }

    /// All of them are clearly later than two looks at the box are apart.
    const LATE: [u64; 4] = [200, 400, 900, 1300];

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn letters_that_are_drawn_late_are_a_draft() {
        let long = "a\nb\nc\nd\ne\nf";
        for lag in LATE {
            for keys in [
                &["o", "k"][..],
                &["!", "l", "s"],
                &["標題", "一"],
                &["cafe", "\u{301}"],
                &["o", "k", " "],
                &["\x1b[200~see this\x1b[201~"],
                &["\x1b[200~1\n2\n3\n4\n5\n6\x1b[201~"],
                &["\x1b[200~1\n2\n3\n4\n5\n6\x1b[201~", "x", "y"],
            ] {
                for text in ["ok then", long] {
                    let mut tab = Model::new(FakeClaude::default());
                    tab.lag = ms(lag);
                    keys.iter().for_each(|key| tab.user(key));
                    let draft = tab.claude.draft();
                    let answer = tab.deliver(text);
                    let what = format!("{lag} ms, {keys:?}, {text:?}");
                    assert_eq!(answer, Answer::Sent(Draft::Restored), "{what}");
                    assert_eq!(tab.claude.sent, [text], "{what}");
                    assert_eq!(tab.claude.draft(), draft, "{what}");
                }
            }
        }
    }

    /// The box does not tell them from what was there before.
    #[test]
    fn a_blank_or_an_emoji_that_is_drawn_late_is_a_draft() {
        for lag in [200, 400, 900] {
            for key in [" ", "👍"] {
                let mut tab = Model::new(FakeClaude::default());
                tab.lag = ms(lag);
                tab.user(key);
                let answer = tab.deliver("hi");
                assert_eq!(answer, Answer::Sent(Draft::Restored), "{lag} {key:?}");
                assert_eq!(tab.claude.sent, ["hi"], "{lag} {key:?}");
                assert_eq!(tab.claude.draft(), key);
            }
        }
    }

    #[test]
    fn letters_that_are_not_drawn_at_all_stop_the_message() {
        for keys in ["ok", "o", "標題", "\x1b[200~1\n2\n3\n4\n5\n6\x1b[201~"] {
            let mut tab = Model::new(FakeClaude::default());
            tab.lag = Duration::from_secs(3600);
            tab.user(keys);
            let start = tab.time;
            let answer = tab.send("hi");
            assert!(tab.writes.is_empty(), "{keys:?}: {:?}", tab.writes);
            let Answer::Not { why, stashed } = answer else {
                panic!("sent");
            };
            assert!(why.passes() && !stashed, "{keys:?}: {why:?}");
            let reason = answer.reason().unwrap();
            assert!(
                reason.contains("not to be seen in the input box"),
                "{reason}"
            );
            assert!(reason.contains("wait 10 s and send it again"), "{reason}");
            // The keys behind it wait for so long.
            assert!(tab.time - start <= QUIET, "{:?}", tab.time - start);
            assert_eq!(tab.deliver("hi"), answer);
            assert!(tab.writes.is_empty(), "{keys:?}: {:?}", tab.writes);
        }
    }

    /// The box ends with the second `abc` before it is drawn.
    #[test]
    fn a_text_that_was_typed_before_is_no_proof() {
        for lag in [200, 400, 900] {
            let mut tab = Model::new(FakeClaude::default());
            tab.lag = ms(lag);
            tab.user("my abc");
            tab.time += Duration::from_secs(5);
            tab.user("\x13");
            tab.user("abc");
            assert_eq!(tab.deliver("hi"), not(Why::TwoDrafts), "{lag}");
            assert_eq!(tab.claude.stash, Some(("my abc".into(), false)));
            assert_eq!(tab.claude.draft(), "abc");
            assert!(tab.writes.is_empty(), "{:?}", tab.writes);
        }
    }

    #[test]
    fn a_letter_that_switches_the_box_is_waited_for() {
        for lag in LATE {
            for (key, why) in [("!", Why::ShellMode), ("/", Why::Menu), ("@src", Why::Menu)] {
                let mut tab = Model::new(FakeClaude::default());
                tab.lag = ms(lag);
                tab.user(key);
                assert_eq!(tab.deliver("ls"), not(why), "{lag} {key}");
                assert!(tab.writes.is_empty(), "{:?}", tab.writes);
            }
        }
    }

    #[test]
    fn a_text_that_is_broken_into_rows_is_found() {
        for (columns, keys) in [
            (24, "one two three four five six seven eight"),
            (24, "標題一二三四五六七八九十甲乙丙丁"),
            (25, "a標題一二三四五六七八九十甲乙丙丁"),
        ] {
            let mut claude = FakeClaude::default();
            claude.columns = columns;
            let mut tab = Model::new(claude);
            tab.lag = ms(400);
            keys.chars().for_each(|key| tab.user(&key.to_string()));
            assert_eq!(tab.deliver("hi"), Answer::Sent(Draft::Restored), "{keys}");
            assert_eq!(tab.claude.sent, ["hi"], "{keys}");
            assert_eq!(tab.claude.draft(), keys);
        }
    }

    /// Only its end is in view, so nobody sees the letters in front of it, or
    /// that the box is in shell mode.
    #[test]
    fn a_tall_message_behind_letters_of_a_claude_that_hangs_gets_no_enter() {
        let tall = format!("{}\nb\nc\nd", "word ".repeat(150));
        for key in ["!", "ok"] {
            let mut tab = Model::new(FakeClaude::default());
            tab.hangs_until = Some(tab.time + ms(11_500));
            tab.user(key);
            tab.time += Duration::from_secs(11);
            assert!(matches!(tab.deliver(&tall), Answer::Not { .. }), "{key}");
            assert!(tab.claude.sent.is_empty(), "{key}: {:?}", tab.claude.sent);
        }
    }

    /// It moves the cursor, and all of the text is in view.
    #[test]
    fn a_click_into_a_draft_does_not_stop_a_message() {
        let click = ["\x1b[<0;9;20M", "\x1b[<0;9;20m"];
        for (later, text) in [(2, "hi"), (3600, "hi"), (3600, &tall())] {
            let mut tab = Model::new(FakeClaude::default());
            tab.user("hello world");
            click.iter().for_each(|report| tab.user(report));
            tab.claude.back = 6;
            tab.other("");
            tab.time += Duration::from_secs(later);
            let answer = tab.send(text);
            assert_eq!(answer, Answer::Sent(Draft::Restored), "{later} s");
            assert_eq!(tab.claude.sent, [text]);
            assert_eq!(tab.claude.draft(), "hello world");
        }
    }

    /// Longer than the box is high, so that only its end is in view.
    fn tall() -> String {
        format!("{}\nb\nc\nd", "word ".repeat(150))
    }

    #[test]
    fn a_command_of_vim_does_not_stop_a_tall_message_for_ever() {
        for (later, sent) in [(30, false), (61, true)] {
            let mut claude = FakeClaude::default();
            claude.normal_mode = true;
            let mut tab = Model::new(claude);
            tab.user("j");
            tab.time += Duration::from_secs(later);
            let answer = tab.send(&tall());
            assert_eq!(matches!(answer, Answer::Sent(_)), sent, "{later} s");
            assert_eq!(tab.claude.sent.len(), usize::from(sent));
        }
    }

    /// Of a tall message nobody sees that the box is in shell mode.
    #[test]
    fn a_sign_of_the_shell_mode_that_is_drawn_late_is_not_hidden_by_a_later_key() {
        for keys in [
            &["!\x1b[200~ls\x1b[201~"][..],
            &["!", "\t"],
            &["!", "\x1b[C"],
            &["!", " "],
            &["!", "l", "s", "\x7f"],
        ] {
            for stall in [1100, 1700, 2400] {
                let mut tab = Model::new(FakeClaude::default());
                tab.hangs_until = Some(tab.time + ms(stall));
                keys.iter().for_each(|key| tab.user(key));
                let draft = tab.claude.draft();
                let answer = tab.deliver(&tall());
                let what = format!("{keys:?}, {stall} ms: {answer:?}");
                // Alone, or not at all.
                let alone = tab.claude.sent.iter().all(|sent| *sent == tall());
                assert!(alone, "{what}: {:?}", tab.claude.sent);
                assert_eq!(tab.claude.draft(), draft, "{what}");
            }
        }
    }

    #[test]
    fn a_shell_command_of_the_user_that_was_sent_does_not_stop_a_message() {
        let mut tab = Model::new(FakeClaude::default());
        ["!", "l", "s", "\r"].iter().for_each(|key| tab.user(key));
        assert_eq!(tab.send("hi"), Answer::Sent(Draft::None));
        assert_eq!(tab.claude.sent, ["!ls", "hi"]);
    }

    /// The `i` is a command and not in the box.
    #[test]
    fn a_text_behind_a_command_of_vim_is_found() {
        let mut claude = FakeClaude::default();
        claude.normal_mode = true;
        let mut tab = Model::new(claude);
        "ihello".chars().for_each(|key| tab.user(&key.to_string()));
        assert_eq!(tab.send("hi"), Answer::Sent(Draft::Restored));
        assert_eq!(tab.claude.sent, ["hi"]);
        assert_eq!(tab.claude.draft(), "hello");
    }

    /// In the normal mode of vim they are commands.
    #[test]
    fn letters_that_draw_nothing_stop_a_message_only_for_some_seconds() {
        for (normal_mode, key) in [(true, "j"), (false, "?")] {
            let mut claude = FakeClaude::default();
            claude.normal_mode = normal_mode;
            let mut tab = Model::new(claude);
            tab.user(key);
            assert!(matches!(tab.send("hi"), Answer::Not { .. }), "{key}");
            assert!(tab.writes.is_empty(), "{:?}", tab.writes);
            tab.time += Duration::from_secs(11);
            assert_eq!(tab.send("hi"), Answer::Sent(Draft::None), "{key}");
            assert_eq!(tab.claude.sent, ["hi"]);
        }
    }

    /// `Ctrl+S` in a box that is empty by then would bring back a stash.
    #[test]
    fn a_deletion_that_is_drawn_late_is_waited_for() {
        for lag in [200, 400, 900] {
            let mut tab = Model::new(FakeClaude::with_draft("x"));
            tab.lag = ms(lag);
            tab.user("\x7f");
            assert_eq!(tab.deliver("hi"), Answer::Sent(Draft::None), "{lag}");
            assert_eq!(tab.claude.sent, ["hi"]);
            assert_eq!(tab.claude.stash_keys, 0);
        }
    }

    #[test]
    fn an_enter_or_a_stash_of_the_user_that_is_drawn_late_is_waited_for() {
        for lag in [200, 400, 900] {
            let mut tab = Model::new(FakeClaude::with_draft("my draft"));
            tab.lag = ms(lag);
            tab.user("\r");
            assert_eq!(tab.deliver("hi"), Answer::Sent(Draft::None), "{lag}");
            assert_eq!(tab.claude.sent, ["my draft", "hi"]);
            assert_eq!(tab.claude.stash_keys, 0);

            let mut tab = Model::new(FakeClaude::with_draft("my draft"));
            tab.lag = ms(lag);
            tab.user("\x13");
            tab.user("x");
            assert_eq!(tab.deliver("hi"), not(Why::TwoDrafts), "{lag}");
            assert_eq!(tab.claude.stash, Some(("my draft".into(), false)));
            assert_eq!(tab.claude.draft(), "x");
        }
    }

    /// How long it takes to send `hi`.
    fn takes(tab: &mut Model) -> Duration {
        let start = tab.time;
        assert!(matches!(tab.send("hi"), Answer::Sent(_)));
        tab.time - start
    }

    #[test]
    fn a_key_that_draws_nothing_delays_a_message_by_a_second_at_most() {
        let usual = takes(&mut Model::new(FakeClaude::default()));
        for key in ["\x1b[A", "\x1b[C"] {
            let mut tab = Model::new(FakeClaude::default());
            tab.user(key);
            let time = takes(&mut tab);
            assert!(time > ms(1000) && time <= usual + ms(1000), "{time:?}");
            // It is not waited for again.
            assert_eq!(takes(&mut tab), usual);
        }
        // Reports of the focus and the mouse are no keys.
        for report in ["\x1b[I", ""] {
            let mut tab = Model::new(FakeClaude::default());
            tab.user(report);
            assert_eq!(takes(&mut tab), usual, "{report:?}");
        }
    }

    #[test]
    fn letters_that_are_in_the_box_do_not_delay_a_message() {
        let usual = takes(&mut Model::new(FakeClaude::with_draft("my draft")));
        // In the middle of the text too.
        for (before, draft) in [("", "my draft ok"), ("\x1b[D\x1b[D", "my dra okft")] {
            let mut tab = Model::new(FakeClaude::with_draft("my draft"));
            tab.user(before);
            tab.user(" ok");
            let time = takes(&mut tab);
            assert!(time <= usual + ms(150), "{time:?}, not {usual:?}");
            assert_eq!(tab.claude.draft(), draft);
        }
    }

    #[test]
    fn a_stash_that_the_user_makes_right_before_is_not_lost() {
        let mut tab = Model::new(FakeClaude::with_draft("my draft"));
        tab.lag = Duration::from_millis(60);
        tab.user("\x13");
        tab.user("x");
        assert_eq!(tab.send("hi"), not(Why::TwoDrafts));
        assert_eq!(tab.claude.stash, Some(("my draft".into(), false)));
        assert_eq!(tab.claude.draft(), "x");
    }

    #[test]
    fn an_enter_of_the_user_right_before_is_waited_for() {
        let mut tab = Model::new(FakeClaude::with_draft("my draft"));
        tab.lag = Duration::from_millis(60);
        tab.user("\r");
        assert_eq!(tab.send("hi"), Answer::Sent(Draft::None));
        assert_eq!(tab.claude.sent, ["my draft", "hi"]);
        assert_eq!(tab.claude.stash_keys, 0);
    }

    /// Without the blank the Enter makes a new line.
    #[test]
    fn a_message_that_ends_with_a_backslash_is_sent() {
        let mut tab = Model::new(FakeClaude::with_draft("my draft"));
        assert_eq!(tab.send("C:\\"), Answer::Sent(Draft::Restored));
        assert_eq!(tab.claude.sent, ["C:\\ "]);
    }

    #[test]
    fn an_enter_that_takes_a_suggestion_is_not_taken_for_sent() {
        for (draft, stashed) in [("", false), ("my draft", true)] {
            let mut claude = FakeClaude::with_draft(draft);
            claude.enter_completes = true;
            let mut tab = Model::new(claude);
            let why = Why::StillThere;
            assert_eq!(tab.send("hi"), Answer::Not { why, stashed });
            assert!(tab.claude.sent.is_empty());
        }
    }

    /// The menu that is still open hides the stash.
    #[test]
    fn a_suggestion_with_an_open_menu_is_not_taken_for_sent() {
        for inline in [false, true] {
            let mut claude = FakeClaude::with_draft("my draft");
            (claude.enter_completes, claude.inline) = (true, inline);
            let mut tab = Model::new(claude);
            let answer = tab.send("look at @src/del");
            assert_eq!(answer, not_and_stashed(Why::StillThere));
            assert!(tab.claude.sent.is_empty());
        }
    }

    /// Symbols are not compared in their order, but none may be added.
    #[test]
    fn a_symbol_of_the_user_is_not_sent_with_the_message() {
        let long = "👍\nb\nc\nd\ne\nf";
        for (typed, text) in [
            ("👍", "ok"),
            ("✔ ", "ok"),
            ("👍", "ok 👍"),
            ("👍", long),
            ("👍", "a\nb\nc\nd\ne\nf"),
        ] {
            let mut tab = Model::new(FakeClaude::default());
            tab.lag = Duration::from_millis(400);
            tab.other(typed);
            let answer = tab.send(text);
            assert_eq!(answer, not(Why::NotShown), "{typed:?} {text:?}");
            assert!(tab.claude.sent.is_empty());
        }
    }

    #[test]
    fn a_message_with_the_words_of_the_draft_is_sent() {
        let mut tab = Model::new(FakeClaude::with_draft("go on"));
        assert_eq!(tab.send("go on"), Answer::Sent(Draft::Restored));
        assert_eq!(tab.claude.sent, ["go on"]);
        assert_eq!(tab.claude.draft(), "go on");
    }

    #[test]
    fn a_message_without_text_is_refused_before_the_first_key() {
        for text in ["\x1b", "\x03", " \n", "\x1b \x1b"] {
            let mut tab = Model::new(FakeClaude::with_draft("my draft"));
            assert_eq!(tab.send(text), not(Why::NoText), "{text:?}");
            assert!(tab.writes.is_empty());
        }
        let why = not(Why::NoText).reason().unwrap();
        assert!(why.contains("--no-enter") && !Why::NoText.passes(), "{why}");
    }

    #[test]
    fn a_shell_command_is_sent_as_one() {
        let mut tab = Model::new(FakeClaude::with_draft("my draft"));
        assert_eq!(tab.send("!ls"), Answer::Sent(Draft::Restored));
        assert_eq!(tab.claude.sent, ["!ls"]);
    }

    #[test]
    fn a_mark_that_is_broken_into_two_rows_is_one() {
        let mut claude = FakeClaude::default();
        claude.columns = 24;
        let mut tab = Model::new(claude);
        let text = (0..120).map(|n| format!("{n}\n")).collect::<String>() + "end";
        assert_eq!(tab.send(&text), Answer::Sent(Draft::None));
        assert_eq!(tab.claude.sent, [text]);
    }

    /// The question and the draft are on the screen together.
    #[test]
    fn a_question_above_a_draft_is_a_question() {
        let mut claude = FakeClaude::with_draft("my draft");
        (claude.question, claude.inline) = (true, true);
        let mut tab = Model::new(claude);
        assert_eq!(tab.send("hi"), not(Why::Question));
        assert!(tab.writes.is_empty());
    }

    #[test]
    fn a_draft_is_there_again_and_the_message_was_sent_alone() {
        for draft in [
            "my draft",
            "one\ntwo\n",
            "!ls -la",
            "look at /tmp/x now",
            "a\nb\nc\nd\ne\nf",
            "a draft\n1\n2\n3",
        ] {
            for (working, inline) in [(false, false), (true, false), (false, true), (true, true)] {
                let mut claude = FakeClaude::with_draft(draft);
                (claude.working, claude.inline) = (working, inline);
                let mut tab = Model::new(claude);
                assert_eq!(tab.send("the message"), Answer::Sent(Draft::Restored));
                assert_eq!(tab.claude.sent, ["the message"], "{draft:?}");
                assert_eq!(tab.claude.draft(), draft);
                assert_eq!(tab.claude.stash, None);
                assert_eq!(tab.claude.stash_keys, 1);
            }
        }
    }

    #[test]
    fn a_tall_draft_and_a_named_narrow_window_work_too() {
        let mut claude = FakeClaude::default();
        claude.columns = 24;
        claude.name = "rusterm:context-usage".into();
        claude.text = (0..14).map(|n| format!("row {n}\n")).collect();
        let draft = claude.text.clone();
        let mut tab = Model::new(claude);
        let text = "a message that is longer than this narrow window is wide";
        assert_eq!(tab.send(text), Answer::Sent(Draft::Restored));
        assert_eq!(tab.claude.sent, [text]);
        assert_eq!(tab.claude.text, draft);
    }

    /// Claude Code shows them as `[Pasted text #1 +5 lines]`, or cuts them.
    #[test]
    fn a_long_message_is_recognised() {
        let tall = format!("{}\nb\nc\nd", "word ".repeat(150));
        for text in ["a\nb\nc\nd\ne\nf", &"word ".repeat(300), &tall] {
            for draft in ["", "a\nb\nc\nd\ne\nf"] {
                let mut tab = Model::new(FakeClaude::with_draft(draft));
                assert!(matches!(tab.send(text), Answer::Sent(_)), "{text}");
                assert_eq!(tab.claude.sent, [text]);
                assert_eq!(tab.claude.draft(), draft);
            }
        }
    }

    /// Typed letters are commands there, and the mode cannot be seen.
    #[test]
    fn in_normal_mode_of_vim_a_short_message_arrives_as_text() {
        let mut claude = FakeClaude::with_draft("my draft");
        claude.normal_mode = true;
        let mut tab = Model::new(claude);
        assert_eq!(tab.send("dd"), Answer::Sent(Draft::Restored));
        assert_eq!(tab.claude.sent, ["dd"]);
        assert_eq!(tab.claude.draft(), "my draft");
    }

    #[test]
    fn a_stash_of_the_user_is_not_lost_when_the_box_is_empty() {
        let mut claude = FakeClaude::default();
        claude.stash = Some(("older".into(), false));
        let mut tab = Model::new(claude);
        assert_eq!(tab.send("hi"), Answer::Sent(Draft::None));
        assert_eq!(tab.claude.sent, ["hi"]);
        assert_eq!(tab.claude.draft(), "older");
        assert_eq!(tab.claude.stash_keys, 0);
    }

    #[test]
    fn when_it_is_not_safe_no_key_is_pressed() {
        let mut two = FakeClaude::with_draft("newer");
        two.stash = Some(("older".into(), false));
        let mut question = FakeClaude::with_draft("abc");
        question.question = true;
        let mut shell = FakeClaude::default();
        shell.shell = true;
        let mut below = two.clone();
        below.inline = true;
        for (claude, why) in [
            (two, Why::TwoDrafts),
            (below, Why::TwoDrafts),
            (question, Why::Question),
            (shell, Why::ShellMode),
        ] {
            let mut tab = Model::new(claude);
            assert_eq!(tab.send("hi"), not(why));
            assert!(tab.writes.is_empty(), "{why:?}: {:?}", tab.writes);
            assert!(why.passes(), "{why:?}");
        }
        let mut tab = Model::new(FakeClaude::default());
        tab.screen = Some("\x1b]7501;app=claude-code:state=idle\x07 1. Yes".into());
        assert_eq!(tab.send("hi"), not(Why::NoBox));
        assert!(tab.writes.is_empty() && Why::NoBox.passes());
    }

    /// It covers the row that says "draft stashed".
    #[test]
    fn a_draft_with_an_open_menu_is_left_alone() {
        for inline in [false, true] {
            let mut claude = FakeClaude::with_draft("/co");
            claude.inline = inline;
            claude.stash = Some(("older".into(), false));
            let mut tab = Model::new(claude);
            assert_eq!(tab.send("hi"), not(Why::Menu));
            assert!(tab.writes.is_empty() && Why::Menu.passes());
            // Closed, and nothing is stashed.
            tab.claude.menu_closed = true;
            tab.claude.stash = None;
            tab.user("");
            assert_eq!(tab.send("hi"), Answer::Sent(Draft::Restored));
            assert_eq!(tab.claude.draft(), "/co");
        }
    }

    #[test]
    fn a_message_that_opens_a_menu_is_sent() {
        for text in ["/help", "look at @src/del"] {
            for inline in [false, true] {
                for draft in ["", "my draft"] {
                    let mut claude = FakeClaude::with_draft(draft);
                    claude.inline = inline;
                    let mut tab = Model::new(claude);
                    assert!(matches!(tab.send(text), Answer::Sent(_)), "{text}, {draft}");
                    assert_eq!(tab.claude.sent, [text]);
                    assert_eq!(tab.claude.draft(), draft);
                }
            }
        }
    }

    /// The screen keeps only a part of it.
    #[test]
    fn an_emoji_of_several_parts_is_recognised() {
        let mut claude = FakeClaude::with_draft("my draft");
        claude.drops_joined = true;
        let mut tab = Model::new(claude);
        let text = "ok 👩\u{200d}💻 ⚠\u{fe0f} 🇹🇼 end";
        assert_eq!(tab.send(text), Answer::Sent(Draft::Restored));
        assert_eq!(tab.claude.sent, [text]);
    }

    /// Claude Code composes them. File names of macOS come in parts.
    #[test]
    fn a_letter_that_comes_in_parts_is_recognised() {
        let mut claude = FakeClaude::with_draft("my draft");
        claude.composes = true;
        let mut tab = Model::new(claude);
        assert_eq!(tab.send("cafe\u{301}"), Answer::Sent(Draft::Restored));
        assert_eq!(tab.claude.sent, ["caf\u{e9}"]);
    }

    #[test]
    fn when_ctrl_s_means_something_else_nothing_more_is_typed() {
        let mut claude = FakeClaude::with_draft("my draft");
        claude.other_ctrl_s = true;
        let mut tab = Model::new(claude);
        assert_eq!(tab.send("hi"), not_and_stashed(Why::NoStash));
        assert_eq!(tab.writes, [b"\x13"]);
        assert_eq!(tab.claude.draft(), "my draft");
        assert!(!Why::NoStash.passes());
    }

    /// A late message must not be stashed over the draft.
    #[test]
    fn a_message_that_does_not_appear_gets_no_enter_and_no_second_ctrl_s() {
        let mut claude = FakeClaude::with_draft("my draft");
        claude.ignores_paste = true;
        let mut tab = Model::new(claude);
        assert_eq!(tab.send("hi"), not_and_stashed(Why::NotShown));
        assert_eq!(tab.writes.len(), 2, "{:?}", tab.writes);
        assert!(tab.claude.stash.is_some());
        assert!(tab.claude.sent.is_empty());
    }

    #[test]
    fn a_question_that_comes_up_meanwhile_gets_no_enter() {
        let mut claude = FakeClaude::with_draft("my draft");
        claude.asks_after_paste = true;
        let mut tab = Model::new(claude);
        assert_eq!(tab.send("hi"), not_and_stashed(Why::QuestionCame));
        assert!(tab.claude.question);
        assert!(tab.claude.sent.is_empty());
        assert!(!Why::QuestionCame.passes());
        // Nobody else typed, so there was no Enter.
        assert_eq!(outcome(Why::QuestionCame), Outcome::NotDone);
        assert_eq!(outcome(Why::NotShown), Outcome::NotDone);
    }

    fn outcome(why: Why) -> Outcome {
        not(why).not_sent().expect("a reason").1
    }

    /// It can be about the message, when the other keys had an Enter.
    #[test]
    fn a_question_behind_keys_of_another_client_leaves_it_open() {
        let mut claude = FakeClaude::default();
        claude.asks_after_paste = true;
        let mut tab = Model::new(claude);
        tab.other_after = Some(1);
        assert_eq!(tab.send("hi"), not(Why::TypedBehind));
    }

    #[test]
    fn keys_of_another_client_stop_it_before_the_enter() {
        for (draft, writes, reason, known) in [
            ("", 1, Why::TypedBehind, Outcome::Unknown),
            ("my draft", 2, Why::TypedBehind, Outcome::Unknown),
            // Before the message was typed.
            ("my draft", 1, Why::OtherInput, Outcome::NotDone),
        ] {
            let mut tab = Model::new(FakeClaude::with_draft(draft));
            tab.other_after = Some(writes);
            let Answer::Not { why, stashed } = tab.send("hi") else {
                panic!("sent");
            };
            assert_eq!((why, stashed), (reason, !draft.is_empty()));
            assert_eq!(outcome(why), known);
            assert!(tab.claude.sent.is_empty());
        }
    }

    #[test]
    fn a_draft_that_does_not_come_back_gets_one_more_ctrl_s() {
        let mut claude = FakeClaude::with_draft("my draft");
        claude.keeps_stash = true;
        let mut tab = Model::new(claude);
        assert_eq!(tab.send("hi"), Answer::Sent(Draft::Restored));
        assert_eq!(tab.claude.sent, ["hi"]);
        assert_eq!(tab.claude.draft(), "my draft");
        assert_eq!(tab.claude.stash_keys, 2);
    }

    #[test]
    fn an_enter_that_is_not_taken_is_said_and_not_repeated() {
        for (draft, stashed) in [("", false), ("my draft", true)] {
            let mut claude = FakeClaude::with_draft(draft);
            claude.ignores_enter = true;
            let mut tab = Model::new(claude);
            let why = Why::StillThere;
            let answer = tab.send("hi");
            assert_eq!(answer, Answer::Not { why, stashed });
            // Claude Code can still take it.
            let (_, outcome) = answer.not_sent().expect("a reason");
            assert_eq!(outcome, Outcome::Unknown);
            assert_eq!(tab.claude.draft(), "hi");
            assert_eq!(tab.writes.last().map(Vec::as_slice), Some(&b"\r"[..]));
            assert!(tab.writes.len() <= 3, "{:?}", tab.writes);
        }
    }

    #[test]
    fn a_sender_that_is_gone_takes_its_message_with_it() {
        let mut tab = Model::new(FakeClaude::with_draft("my draft"));
        let message = message("hi");
        message.call.gone.store(true, Ordering::SeqCst);
        assert_eq!(try_now(&mut tab, &message), not(Why::Gone));
        assert!(tab.writes.is_empty());
    }

    #[test]
    fn a_sender_that_leaves_before_the_first_key_takes_its_message_with_it() {
        for draft in ["", "my draft"] {
            let mut tab = Model::new(FakeClaude::with_draft(draft));
            let message = message("hi");
            tab.leaves = Some(Arc::clone(&message.call.gone));
            assert_eq!(try_now(&mut tab, &message), not(Why::Gone));
            assert!(tab.writes.is_empty(), "{:?}", tab.writes);
        }
    }

    #[test]
    fn without_an_answer_nothing_is_typed() {
        let mut tab = Model::new(FakeClaude::default());
        tab.broken_after = Some(0);
        assert_eq!(tab.send("hi"), not(Why::NoAnswer));
        assert!(tab.writes.is_empty());
        // After Ctrl+S the message is still not typed, later nobody knows.
        for (writes, why) in [(1, Why::NoAnswer), (2, Why::Unknown), (3, Why::Unknown)] {
            let mut tab = Model::new(FakeClaude::with_draft("my draft"));
            tab.broken_after = Some(writes);
            assert_eq!(tab.send("hi"), not_and_stashed(why), "{writes}");
        }
    }

    #[test]
    fn another_agent_gets_text_only_behind_an_enter() {
        let codex = |state: &str| {
            let mut tab = Model::new(FakeClaude::default());
            tab.screen = Some(format!("\x1b]7501;app=codex:state={state}\x07> "));
            tab
        };
        let mut tab = codex("idle");
        assert_eq!(tab.send("hi"), Answer::Sent(Draft::None));
        assert_eq!(tab.writes, [&b"hi"[..], b"\r"]);

        // The text, or its Enter, can have arrived.
        for write in [1, 2] {
            let mut tab = codex("idle");
            tab.lost_write = Some(write);
            assert_eq!(tab.send("hi"), not(Why::Unknown), "{write}");
            assert_eq!(tab.writes.len(), write);
        }

        let mut tab = codex("idle");
        tab.half = true;
        assert_eq!(tab.send("hi"), not(Why::HalfWritten));
        assert!(tab.writes.is_empty() && Why::HalfWritten.passes());

        let mut tab = codex("blocked");
        assert_eq!(tab.send("hi"), not(Why::Question));
        assert!(tab.writes.is_empty());
    }

    #[test]
    fn a_shell_gets_its_text_as_before() {
        let mut tab = Model::new(FakeClaude::default());
        tab.screen = Some("$ ec".into());
        tab.half = true;
        assert_eq!(tab.send("ho hi"), Answer::Sent(Draft::None));
        assert_eq!(tab.writes, [&b"ho hi"[..], b"\r"]);
    }

    /// Its last report can still be there.
    #[test]
    fn a_shell_after_an_agent_has_ended_gets_its_text() {
        for app in ["claude-code", "codex"] {
            let mut tab = Model::new(FakeClaude::default());
            tab.screen = Some(format!("\x1b]7501;app={app}:state=done\x07$ "));
            (tab.prompt, tab.half) = (true, true);
            assert_eq!(tab.send("ls"), Answer::Sent(Draft::None));
            assert_eq!(tab.writes, [&b"ls"[..], b"\r"]);
        }
    }

    #[test]
    fn a_text_for_claude_alone_never_goes_into_a_shell_or_another_agent() {
        let report = |app: &str| format!("\x1b]7501;app={app}:state=done\x07$ ");
        let asked = "\x1b]7501;app=claude-code:state=blocked\x07$ ".to_owned();
        for (screen, prompt) in [
            ("$ ".to_owned(), true),
            ("$ ".to_owned(), false),
            (report("claude-code"), true),
            (asked, true),
            (report("codex"), true),
            (report("codex"), false),
        ] {
            for whom in [For::Claude, KEYS] {
                let mut tab = Model::new(FakeClaude::default());
                (tab.screen, tab.prompt) = (Some(screen.clone()), prompt);
                let answer = held(&mut tab, "ls", whom);
                assert_eq!(answer, not(Why::Ended), "{screen:?} {prompt} {whom:?}");
                assert!(tab.writes.is_empty() && !Why::Ended.passes());
            }
        }
        let mut tab = Model::new(FakeClaude::with_draft("my draft"));
        let answer = held(&mut tab, "hi", For::Claude);
        assert_eq!(answer, Answer::Sent(Draft::Restored));
        assert_eq!(tab.claude.sent, ["hi"]);
    }

    #[test]
    fn keys_that_waited_need_an_input_box() {
        let mut asks = FakeClaude::default();
        asks.question = true;
        let mut page = FakeClaude::default();
        page.page = true;
        for (claude, why) in [(asks, Why::Question), (page, Why::NoBox)] {
            for text in ["", "1", "\x1b"] {
                let mut tab = Model::new(claude.clone());
                assert_eq!(held(&mut tab, text, KEYS), not(why));
                assert!(tab.writes.is_empty() && why.passes());
            }
        }
        let mut tab = Model::new(FakeClaude::default());
        let without = For::ClaudeKeys { enter: false };
        assert_eq!(held(&mut tab, "ab", without), Answer::Sent(Draft::None));
        assert_eq!(held(&mut tab, "", KEYS), Answer::Sent(Draft::None));
        assert_eq!(tab.writes, [&b"ab"[..], b"\r"]);
        assert_eq!(tab.claude.sent, ["ab"]);
    }

    /// How long it was looked at, and what came of it.
    fn outlives(tab: &mut Model, worked: bool) -> (Duration, Result<(), Why>) {
        let start = tab.time;
        let answer = outlived(tab, worked, start + Duration::from_secs(10));
        assert!(tab.writes.is_empty());
        (tab.time - start, answer)
    }

    #[test]
    fn a_claude_that_begins_to_work_has_outlived_the_text_before() {
        let mut claude = FakeClaude::default();
        claude.working = true;
        let mut tab = Model::new(claude);
        assert_eq!(outlives(&mut tab, false), (Duration::ZERO, Ok(())));
        // It did so before, which says nothing.
        assert_eq!(outlives(&mut tab, true), (STAYS, Ok(())));
        let mut tab = Model::new(FakeClaude::with_draft("my draft"));
        assert_eq!(outlives(&mut tab, false), (STAYS, Ok(())));
    }

    /// Tries until it is over, and says what the text knows of the work before.
    fn note_of(tab: &mut Model, text: &str, whom: For) -> (Answer, bool) {
        let message = Message {
            whom,
            ..message(text)
        };
        for _ in 0..20 {
            let answer = try_now(tab, &message);
            if !matches!(answer, Answer::Not { why, .. } if why.passes()) {
                return (answer, worked(&message.call));
            }
            tab.time += NEXT_TRY;
        }
        panic!("{text:?} is tried again and again");
    }

    /// Claude Code begins to work in each look in turn (#326). Before the Enter
    /// it is no sign that it has outlived the text, and after it, it is one.
    #[test]
    fn only_work_that_begins_after_the_enter_is_a_sign_of_life() {
        let keys = For::ClaudeKeys { enter: false };
        for (text, whom) in [("exit", For::Claude), ("", KEYS), ("\x04", keys)] {
            for asks in [false, true] {
                let (mut before, mut after) = (0, 0);
                // While it asks, no text goes in, so it has to answer soon.
                for look in 1..=if asks { 3 } else { 9 } {
                    let what = format!("{text:?}, asks: {asks}, look {look}");
                    let mut claude = FakeClaude::default();
                    claude.question = asks;
                    if whom == KEYS {
                        claude.text = "exit".into();
                    }
                    let mut tab = Model::new(claude);
                    tab.works_from = Some(look);
                    let (answer, worked) = note_of(&mut tab, text, whom);
                    assert_eq!(answer, Answer::Sent(Draft::None), "{what}");
                    let last = tab.writes.len();
                    let early = tab.worked_after.is_some_and(|writes| writes < last);
                    assert_eq!(worked, early, "{what}");
                    *if early { &mut before } else { &mut after } += 1;
                    // Now it works in any case.
                    tab.works_from = Some(tab.looks + 1);
                    tab.writes.clear();
                    let waits = if early { STAYS } else { Duration::ZERO };
                    assert_eq!(outlives(&mut tab, worked), (waits, Ok(())), "{what}");
                }
                assert!(
                    before > 0 && (asks || after > 0),
                    "{text:?} {before} {after}"
                );
            }
        }
    }

    #[test]
    fn a_text_that_got_no_enter_says_nothing_about_the_work() {
        let mut ignores = FakeClaude::default();
        ignores.ignores_paste = true;
        let mut asks = FakeClaude::default();
        asks.asks_after_paste = true;
        for (claude, why) in [(ignores, Why::NotShown), (asks, Why::QuestionCame)] {
            let mut tab = Model::new(claude);
            assert_eq!(note_of(&mut tab, "hi", For::Claude), (not(why), true));
        }
        let mut tab = Model::new(FakeClaude::default());
        assert_eq!(
            note_of(&mut tab, "\x1b", For::Claude),
            (not(Why::NoText), true)
        );
        tab.broken_after = Some(0);
        assert_eq!(
            note_of(&mut tab, "hi", For::Claude),
            (not(Why::NoAnswer), true)
        );
    }

    /// A Claude Code that was at work before the text, and asks again and again:
    /// it is alive, and the next text waits until it has worked for a while.
    #[test]
    fn a_question_that_comes_back_delays_the_next_text_and_does_not_refuse_it() {
        let mut works = FakeClaude::default();
        works.working = true;
        let mut asks = works.clone();
        asks.question = true;
        let mut tab = Model::new(works.clone());
        let start = tab.time;
        let after = Duration::from_millis;
        for (at, claude) in [(500, &asks), (1500, &works), (3000, &asks), (4000, &works)] {
            tab.drawn.push((start + after(at), claude.clone()));
        }
        let (time, answer) = outlives(&mut tab, true);
        assert_eq!(answer, Ok(()));
        assert!(
            time >= after(4000) + STAYS && time <= after(4000) + STAYS + 2 * NEXT_TRY,
            "{time:?}"
        );
    }

    #[test]
    fn a_view_that_is_scrolled_up_goes_down_for_the_next_text() {
        let mut tab = Model::new(FakeClaude::default());
        tab.scrolled = 9;
        let (time, answer) = outlives(&mut tab, false);
        assert_eq!((answer, tab.scrolled), (Ok(()), 0));
        assert!(time <= STAYS + NEXT_TRY, "{time:?}");
        // A question is left as the user sees it.
        let mut asks = FakeClaude::default();
        asks.question = true;
        let mut tab = Model::new(asks);
        tab.scrolled = 9;
        assert_eq!(outlives(&mut tab, false).1, Err(Why::Question));
        assert_eq!(tab.scrolled, 9);
    }

    #[test]
    fn a_box_that_goes_has_to_stay_again() {
        let mut tab = Model::new(FakeClaude::default());
        let mut page = FakeClaude::default();
        page.page = true;
        let after = |ms| tab.time + Duration::from_millis(ms);
        let drawn = [(after(1000), page), (after(3000), FakeClaude::default())];
        tab.drawn.extend(drawn);
        let (time, answer) = outlives(&mut tab, false);
        assert_eq!(answer, Ok(()));
        assert!(time >= Duration::from_secs(5), "{time:?}");
    }

    #[test]
    fn a_claude_that_has_ended_or_shows_no_box_gets_no_other_text() {
        let gone = |screen: &str, prompt| {
            let mut tab = Model::new(FakeClaude::default());
            (tab.screen, tab.prompt) = (Some(screen.to_owned()), prompt);
            outlives(&mut tab, false)
        };
        let ended = (Duration::ZERO, Err(Why::Ended));
        assert_eq!(gone("$ ", false), ended);
        // The report of its last answer stays.
        assert_eq!(
            gone("\x1b]7501;app=claude-code:state=done\x07$ ", true),
            ended
        );
        let mut asks = FakeClaude::default();
        asks.question = true;
        let mut page = FakeClaude::default();
        page.page = true;
        for (claude, why) in [(asks, Why::Question), (page, Why::NoBox)] {
            let (time, answer) = outlives(&mut Model::new(claude), false);
            assert_eq!((time, answer), (Duration::from_secs(10), Err(why)));
        }
    }

    /// A pasted `/help` opens a page in the place of the box.
    #[test]
    fn a_box_that_is_gone_after_the_enter_is_said() {
        let mut claude = FakeClaude::with_draft("my draft");
        claude.opens_page = true;
        let mut tab = Model::new(claude);
        assert_eq!(tab.send("/help"), Answer::Sent(Draft::Unknown));
        assert_eq!(tab.claude.sent, ["/help"]);
        assert_eq!(tab.claude.stash_keys, 1);
    }

    /// The rest of a command has to fit into 15 s with the wait.
    #[test]
    fn the_longest_try_ends_in_time() {
        let mut claude = FakeClaude::with_draft("my draft");
        (claude.keeps_stash, claude.ignores_enter) = (true, true);
        let mut tab = Model::new(claude);
        let start = tab.time;
        tab.send("hi");
        assert!(tab.time - start < Duration::from_secs(6));
    }

    /// The sender has 15 s. After that it hears nothing of the message.
    #[test]
    fn a_try_that_starts_last_ends_before_the_sender_gives_up() {
        let mut claude = FakeClaude::with_draft("my draft");
        claude.keeps_stash = true;
        let mut tab = Model::new(claude);
        tab.lag = Duration::from_millis(1400);
        let start = tab.time;
        let answer = tab.send("hi");
        assert!(matches!(answer, Answer::Sent(_)), "{answer:?}");
        // The most that each look may take, and not only here.
        let looks = QUIET + SHOWS * 4 + BEFORE_ENTER + COMES_BACK * 2;
        assert!(tab.time - start <= looks);
        let all = WAITS + NEXT_TRY + looks;
        assert!(all < Duration::from_secs(15), "{all:?}");
    }

    #[test]
    fn keys_that_end_with_enter_are_not_half_written() {
        let after = |keys: &[&[u8]]| {
            keys.iter()
                .fold(false, |half, key| half_written_after(half, key))
        };
        assert!(!after(&[]));
        assert!(after(&[b"a"]));
        assert!(!after(&[b"a", b"\r"]));
        assert!(!after(&[b"a", b"\x1b[13u"]));
        assert!(after(&[b"a", b"\x1b\r"]), "a new line in the text");
        assert!(after(&[b"\x1b[200~a\r\x1b[201~"]));
        // ⌘V with a picture (#301): Codex and Antigravity get no letter.
        assert!(!after(&[b"\x1b[200~\x1b[201~"]));
        assert!(after(&[b"a", b"\x1b[200~\x1b[201~"]));
        assert!(!after(&[b"a", b"\x03"]), "Ctrl+C clears the line");
        assert!(!after(&[b"a", b"\x1b[99;5u"]));
        // They bring back what was typed before.
        for key in [
            &b"\x1b[A"[..],
            b"\x1bOA",
            b"\x1b[B",
            b"\x1bOB",
            b"\x10",
            b"\x0e",
            b"\x1b[112;5u",
            b"\x1b[110;5u",
        ] {
            assert!(after(&[key]), "{key:?}");
            assert!(!after(&[key, b"\r"]));
        }
        let why = not(Why::HalfWritten).reason().unwrap();
        assert!(why.contains("Enter or Ctrl+C"), "{why}");
        // Mouse and focus reports, Escape, page keys, Ctrl+L.
        for report in [
            &b"\x1b[<0;3;4M"[..],
            b"\x1b[M #$",
            b"\x1b[I",
            b"\x1b[O",
            b"\x1b",
            b"\x1b[C",
            b"\x1b[5~",
            b"\x0c",
        ] {
            assert!(after(&[b"a", report]));
            assert!(!after(&[b"a", b"\r", report]));
        }
    }
}
