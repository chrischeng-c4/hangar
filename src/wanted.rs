//! What was pressed in the telemetry panel and is not in the news of
//! `rustermd` yet (docs/window-and-rustermd.md, "Small waits").

use crate::rush_bridge::{SessionTelemetry, TelemetrySnapshot};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Switch {
    Gate(usize),
    /// The trace of the tab with this name in rush.
    Debug(String, bool),
}

impl Switch {
    fn is_for_the_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Gate(_), Self::Gate(_)) => true,
            (Self::Debug(a, _), Self::Debug(b, _)) => a == b,
            _ => false,
        }
    }

    fn is_in(&self, news: &TelemetrySnapshot) -> bool {
        match self {
            Self::Gate(limit) => news.gate_limit == *limit,
            Self::Debug(tab, on) => news.debug_trace_for(tab) == *on,
        }
    }

    pub(crate) fn put_into(&self, news: &mut TelemetrySnapshot) {
        match self {
            Self::Gate(limit) => news.gate_limit = *limit,
            Self::Debug(tab, on) => match news.sessions.iter_mut().find(|s| s.id == *tab) {
                Some(entry) => entry.debug_trace = *on,
                None => news.sessions.push(SessionTelemetry {
                    id: tab.clone(),
                    active_cmds: 0,
                    total_calls: 0,
                    debug_trace: *on,
                }),
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    /// Nobody has answered.
    Sent,
    /// The next news can still be from before the answer.
    Answered,
    /// They were, or rush has refused.
    LastChance,
}

/// The newest value of each switch, by the number of its request.
#[derive(Clone, Debug, Default)]
pub(crate) struct Wanted(Vec<(u64, Switch, Way)>);

impl Wanted {
    pub(crate) fn add(&mut self, number: u64, switch: Switch) {
        self.0.retain(|(_, old, _)| !old.is_for_the_same(&switch));
        self.0.push((number, switch, Way::Sent));
    }

    /// The request with this number has its answer, or was given up.
    pub(crate) fn answered(&mut self, number: u64) {
        for (_, _, way) in self.0.iter_mut().filter(|(n, ..)| *n == number) {
            *way = Way::Answered;
        }
    }

    /// Puts what was pressed over older news.
    pub(crate) fn correct(&mut self, news: &mut TelemetrySnapshot) {
        self.0.retain_mut(|(_, switch, way)| {
            let over = match way {
                Way::Sent => false,
                Way::Answered => switch.is_in(news),
                Way::LastChance => true,
            };
            if over {
                return false;
            }
            if *way == Way::Answered {
                *way = Way::LastChance;
            }
            switch.put_into(news);
            true
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate(wanted: &mut Wanted, limit: usize) -> usize {
        let mut news = TelemetrySnapshot {
            gate_limit: limit,
            ..Default::default()
        };
        wanted.correct(&mut news);
        news.gate_limit
    }

    #[test]
    fn a_value_holds_until_its_own_answer_and_one_more_piece_of_news() {
        let mut wanted = Wanted::default();
        wanted.add(1, Switch::Gate(5));
        wanted.add(2, Switch::Gate(6));
        wanted.answered(1);
        // The same value can be an older one, so it does not count yet.
        assert_eq!([6, 5, 4].map(|n| gate(&mut wanted, n)), [6; 3]);
        wanted.answered(2);
        assert_eq!([4, 4].map(|n| gate(&mut wanted, n)), [6, 4]);
    }

    #[test]
    fn a_value_that_has_arrived_does_not_hide_a_later_one() {
        let mut wanted = Wanted::default();
        wanted.add(1, Switch::Gate(6));
        wanted.answered(1);
        assert_eq!([6, 9].map(|n| gate(&mut wanted, n)), [6, 9]);
    }

    #[test]
    fn each_tab_has_its_own_trace() {
        let mut wanted = Wanted::default();
        wanted.add(1, Switch::Debug("a".into(), true));
        wanted.add(2, Switch::Debug("b".into(), false));
        let mut news = TelemetrySnapshot::default();
        Switch::Debug("b".into(), true).put_into(&mut news);
        wanted.correct(&mut news);
        assert!(news.debug_trace_for("a") && !news.debug_trace_for("b"));
    }
}
