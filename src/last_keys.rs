//! What the user typed last into a tab, to tell whether the input box shows it
//! yet (#265). The rules are in `docs/message-and-draft.md`, "Keys that are
//! not drawn yet".

use std::time::{Duration, Instant};

use crate::deliver::letters;

/// After this long a key that the box cannot prove is taken for drawn.
const NO_PROOF: Duration = Duration::from_secs(1);
/// A text that is not in the box stops a message that came within this time.
const MISSING: Duration = Duration::from_secs(10);
/// So many letters of a run are compared.
const RUN: usize = 32;
/// So many letters before the run are kept, to see what is no proof.
const BEFORE: usize = 256;

/// Whether the last keys are drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Drawn {
    Yes,
    /// It looks so, or nothing can be seen of the last key.
    NoProof,
    /// A text is not in the box.
    Missing,
}

/// It holds what the user typed, so it has no `Debug`.
#[derive(Clone, Default)]
pub(crate) struct LastKeys {
    /// The end of all text, with the run at its end.
    typed: String,
    /// How many characters of it are the run: text without another key in it.
    run: usize,
    /// The run is a paste, which can be shown as a mark.
    paste: bool,
    /// Another key came after the run.
    other: bool,
    /// When the last key was written. `None` when all of them are drawn.
    at: Option<Instant>,
}

impl LastKeys {
    /// `bytes` were written to the tab, as one write.
    pub(crate) fn note(&mut self, bytes: &[u8], at: Instant) {
        if bytes.is_empty() || is_report(bytes) {
            return;
        }
        let text = std::str::from_utf8(bytes).unwrap_or("\0");
        let pasted = text
            .strip_prefix("\x1b[200~")
            .and_then(|text| text.strip_suffix("\x1b[201~"));
        if pasted.is_some() || self.paste || self.other || self.at.is_none() {
            (self.run, self.paste, self.other) = (0, pasted.is_some(), false);
        }
        self.at = Some(at);
        match pasted {
            None if text.contains(char::is_control) => self.other = true,
            _ => self.add(pasted.unwrap_or(text)),
        }
    }

    /// The `bytes` that were noted last are no text for the box: they answer a
    /// question, or they are the wheel.
    pub(crate) fn no_text(&mut self, bytes: &[u8]) {
        self.other |= !bytes.is_empty() && !is_report(bytes);
    }

    fn add(&mut self, text: &str) {
        self.typed.push_str(text);
        self.run += text.chars().count();
        let more = self.typed.chars().count().saturating_sub(BEFORE + RUN);
        if let Some((at, _)) = self.typed.char_indices().nth(more) {
            self.typed.drain(..at);
        }
        self.run = self.run.min(BEFORE + RUN);
    }

    /// Everything is drawn. The text stays, for what is typed next.
    pub(crate) fn are_drawn(&mut self) {
        self.at = None;
    }

    /// `before_cursor` is the text of the box in front of the cursor.
    pub(crate) fn drawn(&self, before_cursor: &str) -> Drawn {
        if self.at.is_none() {
            return Drawn::Yes;
        }
        if self.other {
            return Drawn::NoProof;
        }
        let run = self.typed.chars().count() - self.run;
        let run: String = self.typed.chars().skip(run).collect();
        let (all, _) = letters(&self.typed);
        let count = letters(&run).0.chars().count().min(RUN);
        let start = all.char_indices().rev().take(count).last();
        let run_shown = &all[start.map_or(all.len(), |(at, _)| at)..];
        if run_shown.is_empty() {
            return Drawn::NoProof;
        }
        let (seen, _) = letters(before_cursor);
        if !seen.ends_with(run_shown) {
            let mark = seen.rfind('[').map(|at| &seen[at..]).filter(|mark| {
                mark.ends_with(']')
                    && (mark.starts_with("[Pastedtext#") || mark.starts_with("[Image#"))
            });
            return match mark {
                Some(_) if self.paste => Drawn::NoProof,
                _ => Drawn::Missing,
            };
        }
        // Blanks and symbols are not compared.
        let last = run.chars().next_back().map(String::from);
        let ends = last.is_some_and(|last| !letters(&last).0.is_empty());
        let mut of_run = run_shown.chars();
        let first = of_run.next();
        let one = of_run.all(|letter| Some(letter) == first);
        // The box may have ended with it before.
        let end = all.char_indices().next_back().map_or(0, |(at, _)| at);
        let again = all[..end].contains(run_shown);
        match ends && !one && !again {
            true => Drawn::Yes,
            false => Drawn::NoProof,
        }
    }

    /// Whether the time says that these keys are done with, for a message that
    /// `came` then.
    pub(crate) fn are_old(&self, drawn: Drawn, came: Instant, now: Instant) -> bool {
        let Some(at) = self.at else {
            return true;
        };
        match drawn {
            Drawn::Yes => true,
            Drawn::NoProof => now >= at + NO_PROOF,
            Drawn::Missing => came >= at + MISSING,
        }
    }
}

/// Reports of the focus and of the mouse, which change no text.
fn is_report(bytes: &[u8]) -> bool {
    let starts = [&b"\x1b[I"[..], b"\x1b[O", b"\x1b[<", b"\x1b[M"];
    starts.iter().any(|start| bytes.starts_with(start))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(keys: &[&str]) -> LastKeys {
        let mut last = LastKeys::default();
        let at = Instant::now();
        keys.iter().for_each(|key| last.note(key.as_bytes(), at));
        last
    }

    #[test]
    fn a_text_in_front_of_the_cursor_is_a_proof() {
        for (keys, seen) in [
            (&["o", "k"][..], "ok"),
            (&["o", "k"], "my draft ok"),
            (&["!", "l", "s"], "!ls"),
            (&["標", "題"], "標\n題"),
            (&["cafe", "\u{301}"], "caf\u{e9}"),
            (&["\x1b[200~one\rtwo\x1b[201~"], "one\ntwo"),
            (&["\x1b[D", "xy", "\x1b[I"], "helxy"),
        ] {
            let last = after(keys);
            assert_eq!(last.drawn(seen), Drawn::Yes, "{keys:?}");
            assert_eq!(last.drawn(""), Drawn::Missing, "{keys:?}");
        }
        let long = "one two three four five six seven eight nine";
        assert_eq!(after(&[long]).drawn(long), Drawn::Yes);
        assert_eq!(after(&[long]).drawn("one two three four"), Drawn::Missing);
        assert_eq!(after(&[]).drawn(""), Drawn::Yes);
    }

    #[test]
    fn what_may_have_been_there_before_is_no_proof() {
        let ha = "ha".repeat(20);
        for (keys, seen) in [
            (&["o"][..], "hello"),
            (&["a", "a", "a"], "aaa"),
            (&["ok "], "ok"),
            (&["ok 👍"], "ok"),
            (&[" "], ""),
            (&["👍"], ""),
            (&["abc", "\x1b[C", "abc"], "abc"),
            (&["yes", "\r", "yes"], "yes"),
            (&[ha.as_str()], ha.as_str()),
            (&["\x1b[200~1\r2\r3\x1b[201~"], "[Pasted text #1 +2 lines]"),
            (&["\x1b[200~/tmp/a.png\x1b[201~"], "[Image #1]"),
            (&["ok", "\x7f"], "o"),
            (&["ok", "\r"], ""),
            (&["ok", "\t"], "ok"),
            (&["ok", "\x1b"], "ok"),
        ] {
            assert_eq!(after(keys).drawn(seen), Drawn::NoProof, "{keys:?}");
        }
    }

    #[test]
    fn a_mouse_button_is_a_key_and_other_reports_are_not() {
        for button in ["\x1b[<0;9;3M", "\x1b[<0;9;3m", "\x1b[<18;9;3M", "\x1b[M )#"] {
            let last = after(&["hello world", button]);
            assert_eq!(last.drawn("hello"), Drawn::NoProof, "{button:?}");
        }
        for report in [
            "\x1b[<65;9;3M",
            "\x1b[<35;9;3M",
            "\x1b[<32;9;3M",
            "\x1b[Ma)#",
            "\x1b[O",
        ] {
            let last = after(&["hello world", report]);
            assert_eq!(last.drawn("hello"), Drawn::Missing, "{report:?}");
        }
    }

    #[test]
    fn a_shorter_end_is_a_proof_when_it_says_enough() {
        assert_eq!(after(&["ihello"]).drawn("hello"), Drawn::Yes);
        assert_eq!(after(&["ihe"]).drawn("he"), Drawn::Yes);
        // Too little, and what may be only the first part.
        for (keys, seen) in [("io", "o"), ("iaaa", "aaa"), ("xabcab", "xab")] {
            assert_eq!(after(&[keys]).drawn(seen), Drawn::Missing, "{keys}");
        }
    }

    #[test]
    fn an_unseen_sign_of_the_shell_mode_is_not_hidden() {
        for keys in [
            &["!\x1b[200~ls\x1b[201~"][..],
            &["!", "\t"],
            &["!", "\x1b[C"],
            &["!", " "],
            &["!", "\r"],
            &["!", "l", "\x7f", "\r"],
            &["!ls\\", "\r"],
        ] {
            assert_eq!(after(keys).drawn(""), Drawn::Missing, "{keys:?}");
            assert_ne!(after(keys).drawn("!ls"), Drawn::Missing, "{keys:?}");
        }
        for keys in [&["!ls", "\r"][..], &["!ls", "\t", "\x1b[13u"], &["!ls\r"]] {
            assert_eq!(after(keys).drawn(""), Drawn::NoProof, "{keys:?}");
        }
        assert_eq!(after(&["!\x1b[200~ls\x1b[201~"]).drawn("!ls"), Drawn::Yes);
    }

    #[test]
    fn an_answer_to_a_question_is_not_looked_for() {
        let mut last = after(&["1"]);
        assert_eq!(last.drawn(""), Drawn::Missing);
        last.no_text(b"\x1b[<64;3;4M");
        assert_eq!(last.drawn(""), Drawn::Missing);
        last.no_text(b"1");
        assert_eq!(last.drawn(""), Drawn::NoProof);
        last.note(b"ok", Instant::now());
        assert_eq!(last.drawn(""), Drawn::Missing);
        assert_eq!(last.drawn("ok"), Drawn::Yes);
    }

    #[test]
    fn a_text_behind_a_mark_or_another_key_is_looked_for() {
        let paste = "\x1b[200~1\r2\r3\x1b[201~";
        let mark = "[Pasted text #1 +2 lines]";
        for key in [paste, "\x13", "\x7f"] {
            let last = after(&[key, "xy"]);
            assert_eq!(last.drawn(mark), Drawn::Missing);
            assert_eq!(last.drawn(&format!("{mark}xy")), Drawn::Yes);
        }
    }

    #[test]
    fn what_is_drawn_is_not_looked_for_again() {
        let mut last = after(&["ok"]);
        last.are_drawn();
        assert_eq!(last.drawn(""), Drawn::Yes);
        last.note(b"go", Instant::now());
        assert_eq!(last.drawn("ok"), Drawn::Missing);
        assert_eq!(last.drawn("okgo"), Drawn::Yes);
        // It is still known that this was typed.
        last.note(b"\x1b[C", Instant::now());
        last.note(b"ok", Instant::now());
        assert_eq!(last.drawn("ok"), Drawn::NoProof);
    }

    #[test]
    fn a_long_text_is_not_kept() {
        let mut last = after(&["標題 "; 400]);
        last.note("x".repeat(5000).as_bytes(), Instant::now());
        assert_eq!(last.typed.chars().count(), BEFORE + RUN);
        assert_eq!(last.run, BEFORE + RUN);
    }

    #[test]
    fn the_time_counts_only_without_a_proof() {
        let last = after(&["ok"]);
        let at = last.at.unwrap();
        let old = |drawn, came: u64, now: u64| {
            let after = |ms| at + Duration::from_millis(ms);
            last.are_old(drawn, after(came), after(now))
        };
        assert!(old(Drawn::Yes, 0, 0));
        assert!(!old(Drawn::NoProof, 0, 999) && old(Drawn::NoProof, 0, 1000));
        // A message does not outlast it by its own tries.
        assert!(!old(Drawn::Missing, 9_999, 60_000));
        assert!(old(Drawn::Missing, 10_000, 10_000));
    }
}
