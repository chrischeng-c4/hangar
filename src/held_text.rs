//! Texts for a tab whose Claude is not ready yet (#217). They are held here,
//! and never typed into the shell. The rules are in docs/restart-window.md,
//! "Resume a tab when it is first shown".

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::deliver::{self, Message};
use crate::names::CLI;
use crate::sessions::{Sessions, Tab};
use crate::start_on_show::{text_wait, Told};
use crate::{control, delivery, keep_message, settle_message, MsgRecord, Post};
use crate::{Program, Rusterm};

const NEXT_TRY: Duration = Duration::from_millis(250);

/// The tabs whose Claude was asked for and has not reported, by tab id. A tab
/// stays until its last text is typed too, so that texts keep their order.
pub(crate) type Awaited = HashMap<String, Awaits>;

pub(crate) struct Awaits {
    until: Instant,
    texts: Vec<Held>,
    /// The window looks again when the time is over.
    timed: bool,
    /// Claude has reported.
    ready: bool,
    /// A thread types the text that was the first one.
    typing: Option<History>,
}

impl Awaits {
    fn waits(&self) -> bool {
        self.typing.is_some() || !self.texts.is_empty() || Instant::now() < self.until
    }
}

pub(crate) struct Held {
    pub(crate) text: String,
    pub(crate) enter: bool,
    pub(crate) paste: bool,
    pub(crate) history: History,
}

/// Where the sender finds what became of a text: the answer came before that.
pub(crate) enum History {
    Has(u64),
    /// Only a text that was not sent is put there.
    IfItFails(MsgRecord),
}

enum Now {
    Waits,
    Ready,
    WillNotCome(&'static str),
}

impl Rusterm {
    /// The conversation of the tab is to be resumed in it.
    pub(crate) fn await_claude(&mut self, tab_id: &str) {
        let until = Instant::now() + text_wait();
        let new = || Awaits {
            until,
            texts: Vec::new(),
            timed: false,
            ready: false,
            typing: None,
        };
        let awaits = self.awaited.entry(tab_id.to_owned());
        let awaits = awaits.or_insert_with(new);
        // One of an earlier start.
        if !awaits.waits() {
            *awaits = new();
        }
    }

    /// Whether a text for the tab must wait: its terminal is a shell, or there
    /// is none, but Claude Code is to come. A program that has not reported in
    /// its time may never do so, and gets its texts as before.
    pub(crate) fn text_must_wait(&self, tab_id: &str) -> bool {
        self.awaited
            .get(tab_id)
            .is_some_and(|awaits| awaits.waits())
            || self
                .place_of(tab_id)
                .is_some_and(|place| self.tab_at(place).not_started())
    }

    /// Takes a text for the tab, and starts the tab if nobody has.
    pub(crate) fn hold_text(&mut self, tab_id: &str, held: Held, sessions: &Sessions) {
        self.start_tab(tab_id, None, sessions);
        // It is there already, unless the tab was closed right now.
        self.await_claude(tab_id);
        let tx = self.starts.tx.clone();
        let Some(awaits) = self.awaited.get_mut(tab_id) else {
            return;
        };
        awaits.texts.push(held);
        if awaits.timed {
            return;
        }
        let Some(tx) = tx else {
            return;
        };
        let left = awaits.until.saturating_duration_since(Instant::now());
        let timer = std::thread::Builder::new().name("held-text-time".into());
        let started = timer.spawn(move || {
            std::thread::sleep(left);
            tx.send(Told::TextsAreLate);
        });
        match started {
            Ok(_) => awaits.timed = true,
            Err(error) => eprintln!("{CLI}: a held text has no time limit: {error}"),
        }
    }

    fn look_for_claude(&self, tab_id: &str, awaits: &Awaits, sessions: &Sessions) -> Now {
        let Some(place) = self.place_of(tab_id) else {
            return Now::WillNotCome("the tab was closed");
        };
        let tab = self.tab_at(place);
        let live = tab.live.and_then(|id| sessions.live(id));
        let ended = tab.exit.is_some() || live.as_ref().is_some_and(|live| live.exit().is_some());
        if ended {
            return Now::WillNotCome("its shell has ended");
        }
        let reports = live.as_ref().is_some_and(|live| live.reports());
        if tab.reported && tab.program == Program::Claude && reports {
            return Now::Ready;
        }
        if awaits.ready {
            return Now::WillNotCome("Claude has ended");
        }
        if tab.starting.is_none() {
            let failed = |id| matches!(sessions.tab(id), Some(Tab::Failed(_)) | None);
            if tab.live.is_none_or(failed) {
                return Now::WillNotCome("its shell did not start");
            }
            if !tab.has_conversation() || self.notice(tab_id).is_some() {
                return Now::WillNotCome("its conversation was not resumed");
            }
        }
        if Instant::now() >= awaits.until {
            return Now::WillNotCome("Claude was not ready in time");
        }
        Now::Waits
    }

    /// Whether [`Self::move_texts`] has something to do.
    pub(crate) fn texts_are_due(&self, sessions: &Sessions) -> bool {
        self.awaited.iter().any(|(tab, awaits)| {
            awaits.typing.is_none()
                && !matches!(self.look_for_claude(tab, awaits, sessions), Now::Waits)
        })
    }

    /// Types the next text of each tab whose Claude is ready, and drops the
    /// texts for a Claude that will not come.
    pub(crate) fn move_texts(&mut self, sessions: &Sessions) {
        let idle = self.awaited.iter().filter(|(_, a)| a.typing.is_none());
        let looks: Vec<_> = idle
            .map(|(tab, a)| (tab.clone(), self.look_for_claude(tab, a, sessions)))
            .collect();
        for (tab_id, now) in looks {
            match now {
                Now::Waits => {}
                Now::WillNotCome(why) => {
                    let dropped = self.awaited.remove(&tab_id);
                    for held in dropped.into_iter().flat_map(|awaits| awaits.texts) {
                        self.text_is_done(&tab_id, held.history, Some(why));
                    }
                }
                Now::Ready => self.type_next(&tab_id, sessions),
            }
        }
    }

    fn type_next(&mut self, tab_id: &str, sessions: &Sessions) {
        let place = self.place_of(tab_id);
        let live = place.and_then(|place| sessions.live(self.tab_at(place).live?));
        let tx = self.starts.tx.clone();
        let Some(awaits) = self.awaited.get_mut(tab_id) else {
            return;
        };
        awaits.ready = true;
        let (false, Some(live), Some(tx)) = (awaits.texts.is_empty(), live, tx) else {
            self.awaited.remove(tab_id);
            return;
        };
        let held = awaits.texts.remove(0);
        let until = awaits.until;
        let message = Message {
            text: held.text,
            paste: held.paste,
            call: control::Call::default(),
        };
        let post = Post::start(&live, &message.text, held.enter, held.paste, &message.call);
        let told = post.and_then(|post| {
            let tab_id = tab_id.to_owned();
            let typist = std::thread::Builder::new().name("held-text".into());
            let typed = typist.spawn(move || {
                let answer = type_until(post, &message, until);
                tx.send(Told::TextIsDone { tab_id, answer });
            });
            typed.map_err(|error| format!("cannot start a thread: {error}"))
        });
        match told {
            Ok(_) => awaits.typing = Some(held.history),
            Err(why) => self.text_is_done(tab_id, held.history, Some(&why)),
        }
    }

    /// The thread that typed a text has ended.
    pub(crate) fn heard_of_text(&mut self, tab_id: &str, answer: &serde_json::Value) {
        let typing = self.awaited.get_mut(tab_id).and_then(|a| a.typing.take());
        if let Some(history) = typing {
            let sent = answer["status"] == "delivered";
            let why = answer["reason"].as_str().unwrap_or("no reason is known");
            self.text_is_done(tab_id, history, (!sent).then_some(why));
        }
    }

    /// `why` it was not sent. The log does not get the text.
    fn text_is_done(&self, tab_id: &str, history: History, why: Option<&str>) {
        if let Some(why) = why {
            eprintln!("{CLI}: a text for the tab {tab_id} was not sent: {why}");
        }
        let place = self.place_of(tab_id);
        let number = place.and_then(|place| self.tab_at(place).live);
        match (history, why) {
            (History::Has(id), why) => settle_message(id, number, why),
            (History::IfItFails(record), Some(why)) => {
                keep_message(MsgRecord {
                    to_session_id: number.or(record.to_session_id),
                    status: "failed".to_owned(),
                    reason: Some(why.to_owned()),
                    ..record
                });
            }
            (History::IfItFails(_), None) => {}
        }
    }
}

/// What can pass by itself is tried again until the time is over, and once at
/// least.
fn type_until(post: Post, message: &Message, until: Instant) -> serde_json::Value {
    let to = Arc::clone(&post.to);
    let mut answer = post.finish(message);
    while matches!(answer, Ok(Some(deliver::Answer::Not { why, .. })) if why.passes())
        && Instant::now() < until
    {
        std::thread::sleep(NEXT_TRY);
        answer = Ok(Some(deliver::deliver(&*to, message)));
    }
    delivery(answer)
}
