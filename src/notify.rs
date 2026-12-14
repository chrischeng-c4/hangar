//! Rate-limited background notifications when an agent session transitions into
//! `Waiting` or `Done` while its tab is hidden or the Hangar window is unfocused.

use std::collections::HashMap;
use std::process::Command;
use std::time::{Duration, Instant};

use crate::live::SessionId;
use crate::{Session, Status};

/// Minimum interval between notifications for the same session.
pub const MIN_NOTIFY_INTERVAL: Duration = Duration::from_secs(5);

/// A sanitized desktop notification ready for delivery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    pub title: String,
    pub body: String,
}

/// Delivery sink for desktop notifications (swappable in tests).
pub trait Notifier: Send + Sync {
    fn send(&self, notification: &Notification);
}

/// Silent notifier used by tests and `--sample` / `--smoke` runs.
#[derive(Default)]
pub struct NoopNotifier;

impl Notifier for NoopNotifier {
    fn send(&self, _notification: &Notification) {}
}

/// Native macOS notification sender using `osascript` with argv parameters so
/// untrusted OSC 7501 strings are never interpolated into AppleScript source.
#[derive(Default)]
pub struct MacOsNotifier;

impl Notifier for MacOsNotifier {
    fn send(&self, notification: &Notification) {
        let title = sanitize(&notification.title);
        let body = sanitize(&notification.body);
        std::thread::spawn(move || {
            let _ = Command::new("/usr/bin/osascript")
                .args([
                    "-e",
                    "on run argv\ndisplay notification (item 2 of argv) with title (item 1 of argv)\nend run",
                    "--",
                    &title,
                    &body,
                ])
                .status();
        });
    }
}

fn sanitize(input: &str) -> String {
    input
        .chars()
        .filter(|c| !c.is_control())
        .take(240)
        .collect()
}

struct SessionState {
    last_status: Status,
    last_notified_at: Option<Instant>,
}

/// Tracks per-session transitions and rate-limits background notifications.
pub struct NotificationTracker {
    window_focused: bool,
    sessions: HashMap<SessionId, SessionState>,
}

impl Default for NotificationTracker {
    fn default() -> Self {
        Self {
            window_focused: true,
            sessions: HashMap::new(),
        }
    }
}

impl NotificationTracker {
    pub fn set_window_focused(&mut self, focused: bool) {
        self.window_focused = focused;
    }

    pub fn forget(&mut self, id: SessionId) {
        self.sessions.remove(&id);
    }

    /// Evaluates a session update at `now` and returns a [`Notification`] when
    /// a hidden tab (or unfocused window) transitions into `Waiting` or `Done`,
    /// respecting [`MIN_NOTIFY_INTERVAL`].
    pub fn check(
        &mut self,
        id: SessionId,
        is_active_tab: bool,
        session: &Session,
        now: Instant,
    ) -> Option<Notification> {
        let entry = self.sessions.entry(id).or_insert(SessionState {
            last_status: Status::Idle,
            last_notified_at: None,
        });
        let previous = entry.last_status;
        let current = session.status;
        entry.last_status = current;

        let notifiable = matches!(current, Status::Waiting | Status::Failed | Status::Done);
        if !notifiable || previous == current {
            return None;
        }
        // Do not notify when the user is already viewing this tab in the focused window.
        if is_active_tab && self.window_focused {
            return None;
        }
        if entry
            .last_notified_at
            .is_some_and(|at| now.saturating_duration_since(at) < MIN_NOTIFY_INTERVAL)
        {
            return None;
        }
        entry.last_notified_at = Some(now);

        let reason = match (current, session.block_kind) {
            (Status::Waiting, Some(kind)) => kind.label(),
            (Status::Waiting, None) => "Waiting",
            (Status::Failed, _) => "Failed",
            (Status::Done, _) => "Done",
            _ => unreachable!(),
        };
        let title = format!(
            "{} ({}) · {reason}",
            sanitize(session.name()),
            session.program.label()
        );
        let body = session
            .task_summary
            .as_deref()
            .map(sanitize)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| match current {
                Status::Waiting => "Waiting for reply".to_owned(),
                Status::Failed => "Agent reported error".to_owned(),
                Status::Done => "Session finished".to_owned(),
                _ => String::new(),
            });
        Some(Notification { title, body })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::BlockKind;
    use crate::Program;

    fn session(status: Status, kind: Option<BlockKind>, summary: Option<&str>) -> Session {
        let mut s = Session::new("~/dev/auth-service", Some("main"), Program::Agy, status);
        s.block_kind = kind;
        s.task_summary = summary.map(str::to_owned);
        s
    }

    #[test]
    fn notifies_once_on_background_transition_to_waiting_or_done() {
        let mut tracker = NotificationTracker::default();
        let t0 = Instant::now();

        // Active tab in focused window does not notify.
        let waiting = session(
            Status::Waiting,
            Some(BlockKind::Permission),
            Some("Allow cargo test?"),
        );
        assert!(tracker.check(1, true, &waiting, t0).is_none());

        // Hidden tab transitioning to Waiting notifies once.
        let n = tracker
            .check(2, false, &waiting, t0)
            .expect("background waiting notifies");
        assert_eq!(n.title, "auth-service (agy) · Permission");
        assert_eq!(n.body, "Allow cargo test?");

        // Repeated reports while still Waiting do not re-notify.
        assert!(tracker
            .check(2, false, &waiting, t0 + Duration::from_secs(1))
            .is_none());

        // Returning to Idle or Running never notifies.
        let idle = session(Status::Idle, None, None);
        assert!(tracker
            .check(2, false, &idle, t0 + Duration::from_secs(2))
            .is_none());

        // Rate-limited if transitioning again within MIN_NOTIFY_INTERVAL.
        let done = session(Status::Done, None, Some("All tests passed"));
        assert!(tracker
            .check(2, false, &done, t0 + Duration::from_secs(3))
            .is_none());

        // Fires once cooldown has elapsed.
        let n2 = tracker
            .check(2, false, &waiting, t0 + MIN_NOTIFY_INTERVAL)
            .expect("notifies after cooldown");
        assert_eq!(n2.title, "auth-service (agy) · Permission");
    }

    #[test]
    fn unfocused_window_notifies_even_for_active_tab() {
        let mut tracker = NotificationTracker::default();
        tracker.set_window_focused(false);
        let t0 = Instant::now();
        let done = session(Status::Done, None, None);
        let n = tracker
            .check(0, true, &done, t0)
            .expect("unfocused active tab notifies");
        assert_eq!(n.title, "auth-service (agy) · Done");
        assert_eq!(n.body, "Session finished");
    }
}
