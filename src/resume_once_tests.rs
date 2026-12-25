use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use weave_desktop::testing::Harness;
use weave_desktop::{Setup, WeaveApp};
use weave_reactive::signal;

use super::*;
use crate::home::Alone;
use crate::sessions::Sessions;
use crate::{
    reopen_closed_tab_now, view_of, Clipboard, ClosedTab, Program, Session, Shared, Status,
    Workspace,
};

/// A tab without a shell that holds the conversation `id`.
fn tab(name: &str, id: &str) -> Session {
    let mut session = Session::new("~", None, Program::Claude, Status::Idle);
    session.session_name = Some(name.to_owned());
    session.claude_session_id = Some(id.to_owned());
    session
}

fn rusterm(tabs: Vec<Session>) -> Rusterm {
    Rusterm::new(vec![Workspace::new("home", tabs)])
}

type Held = (Option<String>, Option<String>, bool);

/// Id, name and whether it is resuming, of each tab.
fn held(rusterm: &Rusterm) -> Vec<Held> {
    rusterm.workspaces[0]
        .sessions
        .iter()
        .map(|s| {
            (
                s.claude_session_id.clone(),
                s.session_name.clone(),
                s.resume_pending,
            )
        })
        .collect()
}

fn resumed(name: &str, id: &str) -> Held {
    (Some(id.to_owned()), Some(name.to_owned()), true)
}

fn plain(name: &str) -> Held {
    (None, Some(name.to_owned()), false)
}

type Kept = Rc<RefCell<Option<(Shared, Rc<Sessions>)>>>;

/// A window over `shown` whose shells cannot be started: what a tab holds
/// does not depend on them.
fn open(shown: Rusterm) -> (Harness, Shared, Rc<Sessions>) {
    let kept: Kept = Rc::default();
    let out = Rc::clone(&kept);
    let harness = Harness::open(1280., 800., move |wake| {
        WeaveApp::new(
            move || wake.wake(),
            move |cx: &mut Setup| {
                let (woken, _) = cx.channel();
                let (answered, _) = cx.channel();
                let (telemetry, _) = cx.channel();
                let (sys, _) = cx.channel();
                let sessions = Rc::new(Sessions::new(
                    || {
                        // It knows no `claude`.
                        let mut options = crate::terminal::SpawnOptions::new("/bin/sh", "/tmp")
                            .env("PATH", "/usr/bin:/bin");
                        options.alone();
                        Ok(crate::Launch {
                            options,
                            fallback: false,
                        })
                    },
                    Clipboard::memory(),
                    woken,
                    answered,
                    telemetry,
                    sys,
                    Arc::new(|_, _| {}),
                ));
                let state = signal(shown);
                *out.borrow_mut() = Some((state, Rc::clone(&sessions)));
                view_of(cx, state, Some(sessions), None)
            },
        )
    });
    let (state, sessions) = kept.borrow().clone().unwrap();
    (harness, state, sessions)
}

/// What the tabs hold after the resume of a launch.
fn launched(tabs: Vec<Session>) -> Rusterm {
    let (_harness, _, sessions) = open(rusterm(Vec::new()));
    let mut shown = rusterm(tabs);
    shown.resume_every_tab(&sessions);
    shown
}

#[test]
fn two_tabs_with_one_conversation_resume_it_once() {
    let mut second = tab("b", "x");
    second.pinned = true;
    let shown = launched(vec![tab("a", "x"), second]);
    assert_eq!(held(&shown), [resumed("a", "x"), plain("b")]);
    let second = &shown.workspaces[0].sessions[1];
    assert!(second.pinned);
    assert_eq!(second.program, Program::Shell);
}

#[test]
fn of_three_tabs_only_one_resumes() {
    let shown = launched(vec![tab("a", "x"), tab("b", "x"), tab("c", "x")]);
    assert_eq!(held(&shown), [resumed("a", "x"), plain("b"), plain("c")]);
}

#[test]
fn a_tab_that_was_not_resuming_goes_before_one_that_was() {
    let mut first = tab("a", "x");
    first.resume_pending = true;
    let shown = launched(vec![first, tab("b", "x")]);
    assert_eq!(held(&shown), [plain("a"), resumed("b", "x")]);
}

#[test]
fn a_tab_whose_shell_runs_keeps_the_conversation() {
    let mut second = tab("b", "x");
    second.live = Some(1);
    let shown = launched(vec![tab("a", "x"), second]);
    assert_eq!(held(&shown)[0], plain("a"));
    assert_eq!(held(&shown)[1].0.as_deref(), Some("x"));
}

#[test]
fn tabs_with_their_own_conversations_resume_as_before() {
    let shown = launched(vec![tab("a", "x"), tab("b", "y")]);
    assert_eq!(held(&shown), [resumed("a", "x"), resumed("b", "y")]);
}

#[test]
fn a_stop_names_the_tab_that_will_not_get_the_conversation() {
    let (mut a, mut b) = (tab("a", "x"), tab("b", "x"));
    (a.live, b.live) = (Some(1), Some(2));
    let missing = rusterm(vec![a, b]).not_resumable(&[]);
    assert_eq!((missing.names, missing.doubt), (vec!["b".to_owned()], true));
}

#[test]
fn a_reopened_tab_does_not_resume_a_conversation_that_is_open() {
    let mut shown = rusterm(vec![tab("a", "x")]);
    shown.closed_tabs.push(ClosedTab {
        workspace_name: "home".to_owned(),
        workspace_folder: None,
        tab_index: 1,
        session: tab("closed", "x"),
        closed_at: Instant::now(),
    });
    let (_harness, state, sessions) = open(shown);
    let reopened = reopen_closed_tab_now(state, &Some(sessions)).unwrap();
    assert!(!reopened.resumed_claude);
    state.0.with(|h| {
        assert_eq!(
            held(h),
            [
                (Some("x".to_owned()), Some("a".to_owned()), false),
                plain("closed")
            ]
        );
    });
}

#[test]
fn a_reopened_tab_keeps_the_effort_of_its_conversation() {
    let mut closed = tab("closed", "y");
    closed.efforts.insert("y".to_owned(), "max".to_owned());
    let mut shown = rusterm(vec![tab("a", "x")]);
    shown.closed_tabs.push(ClosedTab {
        workspace_name: "home".to_owned(),
        workspace_folder: None,
        tab_index: 1,
        session: closed,
        closed_at: Instant::now(),
    });
    let (_harness, state, sessions) = open(shown);
    reopen_closed_tab_now(state, &Some(sessions)).unwrap();
    let kept = state
        .0
        .with(|h| h.workspaces[0].sessions[1].efforts.clone());
    assert_eq!(kept.get("y").map(String::as_str), Some("max"));
}

#[test]
fn a_conversation_that_the_user_resumed_by_hand_is_in_the_tab() {
    let info = |id: &str, from: Option<&str>| crate::claude_session::ClaudeSessionInfo {
        id: id.to_owned(),
        name: None,
        resumed: from.map(str::to_owned),
    };
    assert!(super::took_up(&info("x", None), "x", "y"));
    assert!(super::took_up(&info("y", None), "x", "y"));
    // `--resume` made a new id for it.
    assert!(super::took_up(&info("new", Some("y")), "x", "y"));
    assert!(!super::took_up(&info("other", Some("z")), "x", "y"));
}
