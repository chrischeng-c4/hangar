//! Types a message into a tab, next to a draft of the user and never into it.
//! The rules are in `docs/message-and-draft.md`.

use std::io;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::transport::Now;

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
    /// The shell shows an empty prompt, so the reported program has ended.
    fn at_prompt(&mut self) -> bool;
    fn to_bottom(&mut self);
}

#[derive(Clone, Debug)]
pub(crate) struct Message {
    pub(crate) text: String,
    /// The sender wants a bracketed paste in any program.
    pub(crate) paste: bool,
    /// The sender does not wait any more.
    pub(crate) gone: Arc<AtomicBool>,
}

/// What became of a draft in the box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Draft {
    None,
    Restored,
    Stashed,
    /// Something covers the box.
    Unknown,
}

/// Why a message was not sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Why {
    Question,
    TwoDrafts,
    ShellMode,
    NoBox,
    HalfWritten,
    NoStash,
    NotShown,
    OtherInput,
    StillThere,
    Ended,
    Gone,
    NoAnswer,
}

impl Why {
    /// It can be over soon without the sender, so it is tried again.
    pub(crate) fn passes(self) -> bool {
        false
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Sent(Draft),
    /// `stashed`: the draft of the user was put aside, or may have been.
    Not {
        why: Why,
        stashed: bool,
    },
}

/// Whether a line is half written after `bytes` of the user.
pub(crate) fn half_written_after(before: bool, _bytes: &[u8]) -> bool {
    before
}

/// Tries once.
pub(crate) fn try_now(tab: &mut dyn Tab, message: &Message) -> Answer {
    let _ = tab.write(message.text.as_bytes());
    let _ = tab.write(b"\r");
    Answer::Sent(Draft::None)
}

#[cfg(test)]
#[path = "../tests/support/fake_claude.rs"]
pub(crate) mod fake_claude;

#[cfg(test)]
mod tests {
    use super::fake_claude::FakeClaude;
    use super::*;
    use crate::terminal::{program_status_from_vt, snapshot_from_vt};

    /// A tab with the stand-in. Time passes only in the pauses.
    struct Model {
        claude: FakeClaude,
        typed: u64,
        half: bool,
        time: Instant,
        writes: Vec<Vec<u8>>,
        /// Somebody else types after this many writes.
        other_after: Option<usize>,
        /// Instead of the stand-in: a program that draws this.
        screen: Option<String>,
        broken: bool,
        prompt: bool,
    }

    impl Model {
        fn new(claude: FakeClaude) -> Self {
            Self {
                claude,
                typed: 7,
                half: false,
                time: Instant::now(),
                writes: Vec::new(),
                other_after: None,
                screen: None,
                broken: false,
                prompt: false,
            }
        }

        fn send(&mut self, text: &str) -> Answer {
            try_now(self, &message(text))
        }
    }

    fn message(text: &str) -> Message {
        Message {
            text: text.into(),
            paste: false,
            gone: Arc::default(),
        }
    }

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
            if self.broken {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            let screen = self.screen.clone().unwrap_or_else(|| self.claude.screen());
            let (columns, rows) = (self.claude.columns as u16, self.claude.rows as u16);
            Ok(Now {
                screen: Arc::new(snapshot_from_vt(columns, rows, screen.as_bytes())),
                exit: None,
                status: program_status_from_vt(screen.as_bytes()),
                typed: self.typed,
            })
        }

        fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.writes.push(bytes.to_vec());
            self.typed += 1;
            self.claude.key(bytes);
            if self.other_after == Some(self.writes.len()) {
                self.typed += 1;
            }
            Ok(())
        }

        fn pause(&mut self, pause: Duration) -> io::Result<()> {
            self.time += pause;
            Ok(())
        }

        fn now(&self) -> Instant {
            self.time
        }

        fn half_written(&self) -> bool {
            self.half
        }

        fn at_prompt(&mut self) -> bool {
            self.prompt
        }

        fn to_bottom(&mut self) {}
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

    #[test]
    fn a_draft_is_there_again_and_the_message_was_sent_alone() {
        for draft in [
            "my draft",
            "one\ntwo\n",
            "!ls -la",
            "/co",
            "a\nb\nc\nd\ne\nf",
            "a draft\n1\n2\n3",
        ] {
            for working in [false, true] {
                let mut claude = FakeClaude::with_draft(draft);
                claude.working = working;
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
        for (claude, why) in [
            (two, Why::TwoDrafts),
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
        assert_eq!(tab.send("hi"), not_and_stashed(Why::NotShown));
        assert!(tab.claude.question);
        assert!(tab.claude.sent.is_empty());
    }

    #[test]
    fn keys_of_another_client_stop_it_before_the_enter() {
        for (draft, writes) in [("", 1), ("my draft", 2)] {
            let mut tab = Model::new(FakeClaude::with_draft(draft));
            tab.other_after = Some(writes);
            let Answer::Not { why, stashed } = tab.send("hi") else {
                panic!("sent");
            };
            assert_eq!((why, stashed), (Why::OtherInput, !draft.is_empty()));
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
            assert_eq!(tab.send("hi"), Answer::Not { why, stashed });
            assert_eq!(tab.claude.draft(), "hi");
            assert_eq!(tab.writes.last().map(Vec::as_slice), Some(&b"\r"[..]));
            assert!(tab.writes.len() <= 3, "{:?}", tab.writes);
        }
    }

    #[test]
    fn a_sender_that_is_gone_takes_its_message_with_it() {
        let mut tab = Model::new(FakeClaude::with_draft("my draft"));
        let mut message = message("hi");
        message.gone = Arc::new(AtomicBool::new(true));
        assert_eq!(try_now(&mut tab, &message), not(Why::Gone));
        assert!(tab.writes.is_empty());
    }

    #[test]
    fn without_an_answer_nothing_is_typed() {
        let mut tab = Model::new(FakeClaude::default());
        tab.broken = true;
        assert_eq!(tab.send("hi"), not(Why::NoAnswer));
        assert!(tab.writes.is_empty());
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

    /// A pasted `/help` opens a page in the place of the box.
    #[test]
    fn a_box_that_is_gone_after_the_enter_is_said() {
        let mut claude = FakeClaude::with_draft("my draft");
        claude.asks_after_enter = true;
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
        // Mouse and focus reports are no keys.
        for report in [&b"\x1b[<0;3;4M"[..], b"\x1b[M #$", b"\x1b[I", b"\x1b[O"] {
            assert!(after(&[b"a", report]));
            assert!(!after(&[b"a", b"\r", report]));
        }
    }
}
