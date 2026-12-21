//! The pull request line of the Tab Inspector (issue 65, window part). The
//! lookup is `pull_request`; this module asks it for the selected tab only,
//! keeps the answer for that tab, and draws the section at the end of the
//! Overview (`docs/inspector.md` 3.2, `docs/pull-request-lookup.md`).
//!
//! Nothing polls. The answer is asked for when the Inspector is shown and the
//! tab is selected, when the folder or branch changes, and when a request
//! finishes (`PullLines::start`'s `wake`). A cached answer that expires while the
//! tab stays selected is asked again at its expiry time, from a timer thread
//! that sleeps until then.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use surface::{Align, Edges, Length, Node, Role, Style};
use surface_material::MaterialSymbol;

use crate::inspector::{fitted, one_line};
use crate::look::{DONE, ERROR, ON_SURFACE, ON_SURFACE_VARIANT, RUNNING, SURFACE_HIGH};
use crate::process_page::InspectorPage;
use crate::pull_request::{
    checkout_for, ChecksState, Clock, Lookup, Lookups, Provider, PullRequest, Quiet, ReviewState,
    Settings, Status,
};
use crate::view::{group, medium, symbol, text, V};
use crate::{action, Program, Rusterm, Session};

/// The longest link that is opened.
const LINK_LIMIT: usize = 2048;

/// The answer for one tab: its folder and branch, and what the lookup said.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// The folder that was asked.
    pub folder: PathBuf,
    /// The branch of the tab when it was asked.
    pub branch: Option<String>,
    /// GitHub, GitLab, or `None` when the folder has no known host.
    pub provider: Option<Provider>,
    /// The host of the folder's remote, for the link check. Empty without one.
    pub host: String,
    /// The answer of the lookup.
    pub lookup: Lookup,
}

/// Owns the lookup of the window. `wake` is called on the worker thread when a
/// request finishes and when an answer expires; it must only wake the window.
pub struct PullLines {
    lookups: Lookups,
    ttl: Duration,
    clock: Arc<dyn Clock>,
    /// The clock time at which each cached answer expires.
    expiries: HashMap<Key, Duration>,
    timer: Timer,
}

type Key = (PathBuf, Option<String>);

impl PullLines {
    pub fn start(settings: Settings, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let ttl = settings.ttl;
        let clock = settings.clock.clone();
        let timer_wake = wake.clone();
        Self {
            lookups: Lookups::new(settings, wake),
            ttl,
            clock,
            expiries: HashMap::new(),
            timer: Timer::start(move || timer_wake()),
        }
    }

    /// The answer for `folder` on `branch`, when the lookup has one now. `None`
    /// while the request is pending: the window then shows nothing, and `wake`
    /// is called when the answer is in. Never waits for a program.
    pub fn ask(&mut self, folder: &Path, branch: Option<&str>) -> Option<Line> {
        let key: Key = (folder.to_path_buf(), branch.map(str::to_owned));
        let now = self.clock.now();
        self.expiries.retain(|_, at| *at > now);
        let answer = match self.lookups.request(folder) {
            Status::Pending => None,
            Status::Ready(lookup) => {
                // The expiry counts from when the answer came in, which can be
                // long before this ask when the answer was cached.
                if let Some(at) = self.lookups.fetched_at(folder) {
                    self.expiries.insert(key.clone(), at + self.ttl);
                }
                let checkout = checkout_for(folder);
                Some(Line {
                    folder: folder.to_path_buf(),
                    branch: key.1.clone(),
                    provider: checkout.as_ref().and_then(|c| c.provider),
                    host: checkout.map(|c| c.host).unwrap_or_default(),
                    lookup,
                })
            }
        };
        self.rearm();
        answer
    }

    /// Waits until the started requests have finished. For tests.
    pub fn settle(&self) {
        self.lookups.settle();
    }

    /// The clock time at which the next cached answer expires.
    pub fn next_expiry(&self) -> Option<Duration> {
        self.expiries.values().min().copied()
    }

    /// The timer wakes the window at the earliest expiry, and no other time.
    fn rearm(&self) {
        let next = self
            .next_expiry()
            .map(|at| Instant::now() + at.saturating_sub(self.clock.now()));
        self.timer.at(next);
    }
}

/// A thread that calls `tick` when the time it was given has come. Setting a
/// new time replaces the old one; no time means no call.
struct Timer {
    ask: mpsc::Sender<Option<Instant>>,
}

impl Timer {
    fn start(tick: impl Fn() + Send + 'static) -> Self {
        let (ask, asked) = mpsc::channel::<Option<Instant>>();
        let _ = thread::Builder::new()
            .name("pull request expiry".to_owned())
            .spawn(move || {
                let mut due: Option<Instant> = None;
                loop {
                    let next = match due {
                        None => asked.recv().map_err(|_| RecvTimeoutError::Disconnected),
                        Some(at) => {
                            asked.recv_timeout(at.saturating_duration_since(Instant::now()))
                        }
                    };
                    match next {
                        Ok(at) => due = at,
                        Err(RecvTimeoutError::Timeout) => {
                            due = None;
                            tick();
                        }
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            });
        Self { ask }
    }

    fn at(&self, due: Option<Instant>) {
        let _ = self.ask.send(due);
    }
}

// ---- Words -----------------------------------------------------------------

/// The words of a found pull request. Every state has words, so the state is
/// never shown by color alone.
#[derive(Debug, PartialEq)]
pub struct FoundWords {
    /// `#<number> <title>`, one line, without control characters.
    pub heading: String,
    /// The checks and the review state in words, separated by a dot.
    pub state: String,
}

pub fn found_words(pr: &PullRequest) -> FoundWords {
    let title = one_line(&pr.title, usize::MAX);
    let checks = match pr.checks {
        ChecksState::Passing => "Checks passing",
        ChecksState::Failing => "Checks failing",
        ChecksState::Pending => "Checks running",
        ChecksState::None => "No checks",
        ChecksState::Unknown => "Checks unknown",
    };
    let review = match pr.review {
        ReviewState::Approved => "Approved",
        ReviewState::ChangesRequested => "Changes requested",
        ReviewState::ReviewRequired => "Review required",
        ReviewState::None => "No review",
        ReviewState::Unknown => "Review unknown",
    };
    FoundWords {
        heading: format!("#{} {title}", pr.number),
        state: format!("{checks} · {review}"),
    }
}

/// The one quiet line for a problem. Plain words, not an error.
pub fn quiet_words(kind: Quiet, provider: Provider) -> String {
    let tool = match provider {
        Provider::GitHub => "gh",
        Provider::GitLab => "glab",
    };
    match kind {
        Quiet::ToolMissing => {
            format!("{tool} is not installed. Pull request status is unavailable.")
        }
        Quiet::SignedOut => format!("Not signed in to {tool}. Pull request status is unavailable."),
        Quiet::Offline => {
            "No connection to the host. Pull request status is unavailable.".to_owned()
        }
        Quiet::Timeout => "Pull request status timed out. It is asked again later.".to_owned(),
        Quiet::Unavailable => "Pull request status is unavailable.".to_owned(),
    }
}

/// The width of the quiet line's text, beside its icon, in the panel.
pub const QUIET_WIDTH: f32 = 264.;

/// The line that the window shows after an ask: the new answer when it is in;
/// otherwise the shown line, but only while it is for the same folder and
/// branch (a refresh keeps it); otherwise nothing.
pub fn replace_line(
    current: Option<Line>,
    folder: Option<&Path>,
    branch: Option<&str>,
    answer: Option<Line>,
) -> Option<Line> {
    answer.or_else(|| line_for(current.as_ref(), folder, branch).cloned())
}

/// `title` as one line that is at most `width` pixels wide at `size`.
pub fn title_line(title: &str, width: f32, size: f32) -> String {
    fitted(title, width, size)
}

/// `link` when it is an `https` link on `host`, without user information,
/// whitespace or control characters. The lookup already checks this; the
/// window checks it again before a line becomes a button.
pub fn safe_link(link: Option<&str>, host: &str) -> Option<String> {
    let url = link?;
    if host.is_empty()
        || url.len() > LINK_LIMIT
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let rest = url.strip_prefix("https://")?;
    let authority = rest.split('/').next()?;
    if authority.contains('@') {
        return None;
    }
    let link_host = authority.split(':').next()?;
    link_host.eq_ignore_ascii_case(host).then(|| url.to_owned())
}

// ---- The window ------------------------------------------------------------

/// The settings of the window: the programs and the search folders of
/// `Settings::default`, which uses the `PATH` of the app and the usual folders
/// of Homebrew and of `~/.local/bin`. No login shell is started.
pub(crate) fn settings() -> Settings {
    Settings::default()
}

impl Rusterm {
    /// The folder and branch of the agent tab whose Overview the Inspector
    /// shows. The window asks the lookup for this key only. A shell tab has
    /// none, so the lookup starts only when an agent starts in the tab. The
    /// Processes page has none either.
    pub(crate) fn pull_key(&self) -> Option<(PathBuf, Option<String>)> {
        let session = self.inspected()?;
        if session.program == Program::Shell || self.inspector_page != InspectorPage::Overview {
            return None;
        }
        Some((session.path.clone()?, session.branch.clone()))
    }
}

/// The answer that belongs to the selected folder and branch. An answer for
/// another tab, or for another branch of the same tab, is not shown.
pub fn line_for<'a>(
    line: Option<&'a Line>,
    folder: Option<&Path>,
    branch: Option<&str>,
) -> Option<&'a Line> {
    let line = line?;
    (Some(line.folder.as_path()) == folder && line.branch.as_deref() == branch).then_some(line)
}

/// The section of the Overview. Agent tabs only (`docs/inspector.md` 1.1).
pub(crate) fn section(app: &Rusterm, session: &Session) -> Option<V> {
    if session.program == Program::Shell {
        return None;
    }
    let line = line_for(
        app.pull_line.as_ref(),
        session.path.as_deref(),
        session.branch.as_deref(),
    )?;
    let row = match &line.lookup {
        Lookup::Found(pr) => found(pr, &line.host),
        Lookup::Quiet(kind) => {
            let provider = line.provider.unwrap_or(Provider::GitHub);
            let words = quiet_words(*kind, provider);
            Some(quiet(&words))
        }
        Lookup::None => None,
    }?;
    Some(group(
        "",
        Style::column().gap(6.),
        [medium("PULL REQUEST", 11., ON_SURFACE_VARIANT), row],
    ))
}

/// Width of the text inside the button: the panel less its padding, the
/// button's padding and the icon.
const TEXT_WIDTH: f32 = 320. - 2. * 16. - 2. * 12. - 16. - 8.;

fn found(pr: &PullRequest, host: &str) -> Option<V> {
    let words = found_words(pr);
    let (art, color) = match pr.checks {
        ChecksState::Passing => (MaterialSymbol::CheckCircle, DONE),
        ChecksState::Failing => (MaterialSymbol::Error, ERROR),
        ChecksState::Pending => (MaterialSymbol::Sync, RUNNING),
        ChecksState::None => (MaterialSymbol::Remove, ON_SURFACE_VARIANT),
        ChecksState::Unknown => (MaterialSymbol::Help, ON_SURFACE_VARIANT),
    };
    let title = fitted(&words.heading, TEXT_WIDTH, 13.);
    let head = group(
        "",
        Style::row().gap(8.).align(Align::Center).shrink(0.),
        [
            symbol("inspector-pr-icon", art, color),
            medium(&title, 13., ON_SURFACE),
        ],
    );
    let body = group(
        "",
        Style::column().gap(6.),
        [head, text(&words.state, 11., ON_SURFACE_VARIANT)],
    );
    let style = Style::column()
        .gap(6.)
        .width(Length::Px(320. - 2. * 16.))
        .padding_edges(Edges {
            left: 12.,
            right: 12.,
            top: 10.,
            bottom: 10.,
        })
        .radius(12.)
        .background(SURFACE_HIGH);
    let name = format!("Pull request #{}", pr.number);
    Some(match safe_link(pr.link.as_deref(), host) {
        Some(url) => V::new(
            Node::new(Role::Button, format!("{name}, open in the browser"))
                .id("inspector-pr-line")
                .styled(style),
        )
        .children([body])
        .cursor(surface_app::CursorStyle::Pointer)
        .on_press(action(move || {
            crate::links::open_target(&crate::links::LinkTarget::Url(url.clone()));
        })),
        None => V::new(
            Node::new(Role::Group, &name)
                .id("inspector-pr-line")
                .styled(style),
        )
        .children([body]),
    })
}

fn quiet(words: &str) -> V {
    let row = Style::row().gap(8.).align(Align::Center);
    V::new(
        Node::new(Role::Group, words)
            .id("inspector-pr-line")
            .styled(row),
    )
    .children([
        symbol(
            "inspector-pr-icon",
            MaterialSymbol::Info,
            ON_SURFACE_VARIANT,
        ),
        group(
            "",
            Style::column().width(Length::Px(QUIET_WIDTH)),
            [text(words, 11., ON_SURFACE_VARIANT)],
        ),
    ])
}

/// Sets the shown line of the window after an ask for `key`.
pub(crate) fn show_answer(
    app: &mut Rusterm,
    key: Option<(PathBuf, Option<String>)>,
    answer: Option<Line>,
) {
    let (folder, branch) = match &key {
        Some((folder, branch)) => (Some(folder.as_path()), branch.as_deref()),
        None => (None, None),
    };
    app.pull_line = replace_line(app.pull_line.take(), folder, branch, answer);
}
