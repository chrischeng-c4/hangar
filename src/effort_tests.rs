//! The effort of a conversation is kept and said again when it is resumed
//! (#384, docs/restart-window.md).

use std::collections::BTreeMap;

use super::*;
use crate::context_usage::{Answer, Record, Usage};
use crate::effort::{level, LEVELS};
use crate::store::{Saved, SavedTab};

const ID: &str = "11111111-aaaa-4bbb-8ccc-000000000001";
const OTHER: &str = "22222222-aaaa-4bbb-8ccc-000000000002";

fn map(all: &[(&str, &str)]) -> BTreeMap<String, String> {
    all.iter()
        .map(|(id, word)| ((*id).to_owned(), (*word).to_owned()))
        .collect()
}

#[test]
fn the_levels_of_claude_code_and_nothing_else() {
    assert_eq!(LEVELS, ["low", "medium", "high", "xhigh", "max"]);
    for word in LEVELS {
        assert_eq!(level(word), Some(word));
    }
    for word in [
        "",
        "Medium",
        "max ",
        "ultracode",
        "none",
        "--x",
        "low;true",
        "low\r",
    ] {
        assert_eq!(level(word), None, "{word:?}");
    }
}

/// A window with one tab in which Claude runs the conversation `ID`.
fn running() -> Rusterm {
    let mut session = Session::new("~", None, Program::Claude, Status::Idle);
    session.live = Some(1);
    session.claude_session_id = Some(ID.to_owned());
    Rusterm::new(vec![Workspace::new("home", vec![session])])
}

fn record(session: &str, model: Option<&str>, effort: Option<&str>) -> Record {
    Record {
        session_id: session.to_owned(),
        used_percentage: None,
        tokens: None,
        model: model.map(str::to_owned),
        effort: effort.map(str::to_owned),
        cost_usd: None,
        written_at: 1,
    }
}

fn answer(effort: Option<&str>) -> Answer {
    Answer {
        tokens: Some(1),
        model: Some("Opus 5.6".to_owned()),
        effort: effort.map(str::to_owned),
    }
}

thread_local! {
    /// The answer came after the first look at the conversation.
    static FRESH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// What the reader found for the tab, and what is kept after it.
fn noted(app: &mut Rusterm, record: Option<Record>, answer: Option<Answer>) {
    let tab_id = app.workspaces[0].sessions[0].tab_id.clone();
    let usage = Usage {
        session_id: ID.to_owned(),
        record,
        answer,
        fresh: FRESH.get(),
        totals: None,
    };
    app.context = [(tab_id, usage)].into();
    app.note_efforts();
}

fn kept(app: &Rusterm) -> BTreeMap<String, String> {
    app.workspaces[0].sessions[0].efforts.clone()
}

#[test]
fn the_last_known_level_of_the_conversation_is_kept() {
    let mut app = running();
    noted(&mut app, None, Some(answer(Some("medium"))));
    assert_eq!(kept(&app), map(&[(ID, "medium")]));
    // The status of Claude Code is newer than the answer, as in the Inspector.
    noted(
        &mut app,
        Some(record(ID, Some("Opus 5.6"), Some("low"))),
        Some(answer(Some("medium"))),
    );
    assert_eq!(kept(&app), map(&[(ID, "low")]));
    // Nothing is known: what was known stays.
    noted(&mut app, None, None);
    assert_eq!(kept(&app), map(&[(ID, "low")]));
    // A record of another conversation says nothing about this one.
    noted(
        &mut app,
        Some(record(OTHER, Some("Opus 5.6"), Some("max"))),
        None,
    );
    assert_eq!(kept(&app), map(&[(ID, "low")]));
}

#[test]
fn a_level_that_is_not_listed_is_forgotten() {
    for record in [
        record(ID, Some("Opus 5.6"), Some("ultra")),
        // The model has no levels.
        record(ID, Some("Haiku 5.5"), None),
    ] {
        let mut app = running();
        noted(&mut app, None, Some(answer(Some("medium"))));
        noted(&mut app, Some(record), None);
        assert_eq!(kept(&app), map(&[]));
    }
}

#[test]
fn a_tab_without_claude_keeps_what_it_has() {
    let mut app = running();
    app.workspaces[0].sessions[0].program = Program::Shell;
    noted(&mut app, None, Some(answer(Some("medium"))));
    assert_eq!(kept(&app), map(&[]));
}

fn saved_tab(app: &Rusterm) -> SavedTab {
    app.saved().active.workspaces[0].tabs[0].clone()
}

#[test]
fn the_level_is_saved_for_the_conversations_that_the_tab_holds() {
    let mut app = running();
    let tab = &mut app.workspaces[0].sessions[0];
    tab.waiting_claude_session_id = Some(OTHER.to_owned());
    tab.efforts = map(&[(ID, "low"), (OTHER, "max"), ("gone", "high")]);
    let saved = saved_tab(&app);
    assert_eq!(saved.claude_efforts, map(&[(ID, "low"), (OTHER, "max")]));

    let text = serde_json::to_string(&app.saved()).unwrap();
    let read: Saved = serde_json::from_str(&text).unwrap();
    let again = Rusterm::restored(&read, |folder| folder.display().to_string());
    assert_eq!(kept(&again), saved.claude_efforts);
}

#[test]
fn a_file_without_the_field_is_read_and_only_listed_levels_are() {
    let old = r#"{"folder":null,"claude_session_id":"x"}"#;
    let old: SavedTab = serde_json::from_str(old).unwrap();
    assert_eq!(old.claude_efforts, map(&[]));
    // A file without a level is written as before.
    assert!(!serde_json::to_string(&old)
        .unwrap()
        .contains("claude_efforts"));

    let changed = r#"{"folder":null,"claude_session_id":"x",
        "claude_efforts":{"x":"low; true","y":"low"}}"#;
    let changed: SavedTab = serde_json::from_str(changed).unwrap();
    let session = crate::saved_tab_session(&changed, "~".to_owned());
    assert_eq!(session.efforts, map(&[("y", "low")]));
}

#[test]
fn tabs_of_every_workspace_are_read_and_only_the_inspected_one_in_full() {
    let mut app = running();
    let mut other = Session::new("~", None, Program::Claude, Status::Idle);
    other.live = Some(2);
    other.claude_session_id = Some(OTHER.to_owned());
    app.workspaces.push(Workspace::new("other", vec![other]));
    let wants = crate::context_view::wanted(&app, std::path::Path::new("/h"));
    let ids: Vec<&str> = wants.iter().map(|want| want.session_id.as_str()).collect();
    assert_eq!(ids, [ID, OTHER]);
    assert!(!wants[1].inspected);
    let shown: Vec<bool> = wants.iter().map(|want| want.shown).collect();
    assert_eq!(shown, [true, false]);
}

/// Without a record the file holds the answer from before `/effort` until the
/// next one comes. That old one fills an empty place and nothing else.
#[test]
fn an_answer_that_was_there_before_does_not_change_a_kept_level() {
    let mut app = running();
    noted(&mut app, None, Some(answer(Some("high"))));
    assert_eq!(kept(&app), map(&[(ID, "high")]), "an empty place is filled");
    app.workspaces[0].sessions[0].efforts = map(&[(ID, "low")]);
    for old in [answer(Some("high")), answer(None)] {
        noted(&mut app, None, Some(old));
        assert_eq!(kept(&app), map(&[(ID, "low")]));
    }
    FRESH.set(true);
    noted(&mut app, None, Some(answer(Some("medium"))));
    assert_eq!(kept(&app), map(&[(ID, "medium")]));
    noted(&mut app, None, Some(answer(None)));
    assert_eq!(kept(&app), map(&[]), "a new answer without one");
    FRESH.set(false);
}
