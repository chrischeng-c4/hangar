//! Unit tests of the Tab Inspector (#63): the clock of the status line, the
//! width rule and the text of the lines.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::inspector::{elapsed, fits, next_change, one_line, width_of, Ticker};
use crate::terminal::{ProgramStatus, State};
use crate::{Program, Rusterm, Session, Status, Workspace};

const SECOND: Duration = Duration::from_secs(1);

fn report(state: State, app: &str) -> ProgramStatus {
    ProgramStatus {
        state,
        app: Some(app.to_owned()),
        kind: None,
        title: None,
        message: None,
        progress: None,
        subtasks: 0,
    }
}

/// A window with one shell tab, and the clock that the test moves.
fn clocked() -> (Rusterm, Rc<Cell<Instant>>) {
    let mut session = Session::new("~/dev/a", None, Program::Shell, Status::Idle);
    session.live = Some(0);
    let mut rusterm = Rusterm::new(vec![Workspace::new("w", vec![session])]);
    let now = Rc::new(Cell::new(Instant::now()));
    let read = Rc::clone(&now);
    rusterm.clock = Rc::new(move || read.get());
    (rusterm, now)
}

fn shown(rusterm: &Rusterm) -> &Session {
    &rusterm.workspaces[0].sessions[0]
}

#[test]
fn status_since_changes_only_on_status_change() {
    let (mut rusterm, now) = clocked();
    let start = now.get();
    assert!(!shown(&rusterm).reported);
    assert_eq!(shown(&rusterm).status_since, None);

    let working = report(State::Working, "claude-code");
    rusterm.session_changed(0, None, Some(&working), None, false);
    assert!(shown(&rusterm).reported);
    assert_eq!(shown(&rusterm).status_since, Some(start));

    // The same state again, with other words, keeps the time.
    now.set(start + 90 * SECOND);
    let mut again = working.clone();
    again.title = Some("Other words".to_owned());
    rusterm.session_changed(0, None, Some(&again), None, false);
    assert_eq!(shown(&rusterm).status_since, Some(start));

    rusterm.session_changed(
        0,
        None,
        Some(&report(State::Blocked, "claude-code")),
        None,
        false,
    );
    assert_eq!(shown(&rusterm).status_since, Some(start + 90 * SECOND));

    // Without a report there is no state and no time.
    rusterm.session_changed(0, None, None, None, false);
    assert!(!shown(&rusterm).reported);
    assert_eq!(shown(&rusterm).status_since, None);
}

#[test]
fn a_first_report_of_idle_is_a_change_of_the_window() {
    // Idle is also what a shell without a report has, so the report itself
    // has to count.
    let (rusterm, _now) = clocked();
    let idle = report(State::Idle, "");
    assert!(rusterm.is_outdated(0, None, Some(&idle), None));
}

#[test]
fn elapsed_time_is_in_words() {
    let since = Instant::now();
    let after = |seconds: u64| elapsed(since, since + Duration::from_secs(seconds));
    assert_eq!(after(0), "now");
    assert_eq!(after(59), "now");
    assert_eq!(after(60), "1 min");
    assert_eq!(after(3599), "59 min");
    assert_eq!(after(3600), "1 h");
    assert_eq!(after(86_399), "23 h");
    assert_eq!(after(86_400), "1 d");
}

#[test]
fn the_next_redraw_is_when_the_words_change() {
    let since = Instant::now();
    let next = |seconds: u64| next_change(since, since + Duration::from_secs(seconds)) - since;
    assert_eq!(next(0), Duration::from_secs(60));
    assert_eq!(next(61), Duration::from_secs(120));
    assert_eq!(next(3601), Duration::from_secs(7200));
}

#[test]
fn the_ticker_wakes_at_the_time_asked_and_not_without_one() {
    let (send, ticks) = std::sync::mpsc::channel();
    let ticker = Ticker::start(move || {
        let _ = send.send(());
    });
    assert!(ticks.recv_timeout(Duration::from_millis(100)).is_err());
    ticker.at(Some(Instant::now() + Duration::from_millis(30)));
    ticks.recv_timeout(5 * SECOND).expect("a tick");
    assert!(
        ticks.recv_timeout(Duration::from_millis(200)).is_err(),
        "one tick for one time"
    );
    ticker.at(Some(Instant::now() + Duration::from_millis(200)));
    ticker.at(None);
    assert!(ticks.recv_timeout(Duration::from_millis(400)).is_err());
}

#[test]
fn the_panel_needs_sixty_columns_beside_it() {
    assert!(fits(1280., 13.), "the default font at 1280 px");
    assert!(!fits(900., 13.));
    assert!(!fits(1280., 28.), "a large font");
    // 264 sidebar, 8 margin, 16 inset, 320 panel, 8 gap and 60 cells of 7.8.
    assert!(fits(1116., 13.));
    assert!(!fits(1115., 13.));
}

#[test]
fn a_line_has_no_line_breaks_or_control_characters_and_is_cut() {
    assert_eq!(one_line("a\nb\r\n\tc\u{1b}[0m\u{7}", 40), "a b c [0m");
    assert_eq!(one_line("  spaced  ", 40), "spaced");
    assert_eq!(one_line("abcdefgh", 4), "abcd…");
    assert_eq!(one_line("長長長", 4), "長長…");
    // Characters that change the direction of the text are left out.
    assert_eq!(one_line("a\u{202e}b", 40), "ab");
}

#[test]
fn an_old_file_means_a_closed_inspector() {
    let saved: crate::store::Saved =
        serde_json::from_value(serde_json::json!({ "selected": 0, "workspaces": [] })).unwrap();
    assert!(!saved.inspector_open);
    assert!(!serde_json::to_string(&saved)
        .unwrap()
        .contains("inspector_open"));
}

/// The letters of Latin, Greek and Cyrillic, one by one and in a run, in both
/// weights of the UI font.
#[test]
fn no_letter_is_wider_than_its_estimate() {
    use surface::{FontFamily, Style, TextMeasurer as _};
    let mut fonts = surface_wgpu::TextSystem::default();
    for font in crate::fonts() {
        fonts.add_font(font);
    }
    let letters = [
        '\u{c0}'..='\u{1c3}',
        '\u{370}'..='\u{45f}',
        '\u{1ea0}'..='\u{1eff}',
    ];
    let letters = letters.into_iter().flatten().filter(|c| c.is_alphabetic());
    let mut wrong = Vec::new();
    for letter in (' '..='~').chain(letters) {
        for weight in [400, 500] {
            let style = Style::default()
                .font_family(FontFamily::Named(crate::look::UI_FONT_FAMILY.to_owned()))
                .font_size(1000.)
                .line_height(1400.)
                .font_weight(weight)
                .text_style();
            for text in [letter.to_string(), letter.to_string().repeat(10)] {
                let (real, _) = fonts.measure_text(&text, &style, None);
                let estimate = width_of(&text, 1000.);
                if real > estimate + 1. {
                    wrong.push(format!("{text} {weight}: {real} > {estimate}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
