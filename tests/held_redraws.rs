//! Surface can hold a redraw while no frame can be shown, and our wakes wait
//! with it (#233): 100 ms at most while the display is late, longer here to be
//! sure. The window of these tests has no host, so a test holds the wakes by
//! not taking them. Surface itself tests when it holds a redraw.

mod support;

use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use support::slow_app::{command, grid, wait, App};
use support::PATIENCE;
use surface_app::{Event, Key, KeyPress, KeyStroke, Modifiers};

const HOLDS: [Duration; 2] = [Duration::from_millis(100), Duration::from_secs(1)];

/// Sends a command as `rusterm` does. The window is not served meanwhile.
fn send(app: &App, method: &'static str, params: Value) -> Receiver<Result<Value, String>> {
    let (answer, answered) = mpsc::channel();
    let control = app.control.clone();
    let asked = params.clone();
    let before = rusterm::control::handed_on(&asked);
    std::thread::spawn(move || {
        // The first command is slow on its way, so a late one is always tested.
        if params["text"] == "one" {
            std::thread::sleep(Duration::from_millis(100));
        }
        let sent = rusterm::control::send_request(&control, method, params);
        let _ = answer.send(sent.map_err(|error| error.to_string()));
    });
    // The next command comes after this one is in the window's queue.
    let deadline = Instant::now() + PATIENCE;
    while rusterm::control::handed_on(&asked) == before {
        assert!(
            Instant::now() < deadline,
            "{method} {asked} did not reach the window: {:?}",
            answered.try_recv()
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    answered
}

/// Serves the window until the answer is there.
fn answer(app: &mut App, answered: &Receiver<Result<Value, String>>) -> Value {
    let deadline = Instant::now() + PATIENCE;
    loop {
        app.harness.take_wake(Duration::from_millis(5));
        if let Ok(answer) = answered.try_recv() {
            return answer.expect("an answer");
        }
        assert!(Instant::now() < deadline, "no answer");
    }
}

/// What the tab got, in its order.
fn got(app: &App, id: u64, last: &str) -> Vec<String> {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let lines = app.direct.tail_lines(id, 200).expect("tail");
        if lines.iter().any(|line| line == last) {
            return lines
                .into_iter()
                .filter(|line| line.starts_with("got-"))
                .collect();
        }
        assert!(Instant::now() < deadline, "no {last}: {lines:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn commands_that_waited_are_done_once_and_in_their_order() {
    for (round, hold) in HOLDS.into_iter().enumerate() {
        let mut app = App::open(&format!("held-commands-{round}"));
        app.second_tab();
        app.settle();
        let line = |text: &str| json!({"session_id": 0, "text": text, "enter": true});
        let list = send(&app, "tab.list", json!({}));
        let first = send(&app, "tab.send", line("one"));
        let second = send(&app, "tab.send", line("two"));
        std::thread::sleep(hold);
        for waiting in [&list, &first, &second] {
            assert!(waiting.try_recv().is_err(), "answered without the window");
        }
        assert_eq!(
            answer(&mut app, &list)["tabs"].as_array().unwrap().len(),
            2,
            "{hold:?}"
        );
        assert_eq!(answer(&mut app, &first)["sent"], true);
        assert_eq!(answer(&mut app, &second)["sent"], true);
        // A command that was done twice is typed before this later one.
        let end = send(&app, "tab.send", line("end"));
        assert_eq!(answer(&mut app, &end)["sent"], true);
        assert_eq!(
            got(&app, 0, "got-end"),
            ["got-one", "got-two", "got-end"],
            "{hold:?}"
        );
    }
}

#[test]
fn a_program_that_ended_meanwhile_is_shown_as_ended() {
    for (round, hold) in HOLDS.into_iter().enumerate() {
        let mut app = App::open(&format!("held-exit-{round}"));
        app.second_tab();
        app.settle();
        // The end of the input ends the program of the tab in view.
        app.direct.write_user(1, b"\x04").expect("write");
        // It has ended before the hold begins, however slow the shell is.
        let deadline = Instant::now() + PATIENCE;
        loop {
            let sessions = app.direct.status().expect("status").sessions;
            if sessions.iter().any(|s| s.id == 1 && s.exit.is_some()) {
                break;
            }
            assert!(Instant::now() < deadline, "no end: {sessions:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(hold);
        let deadline = Instant::now() + PATIENCE;
        loop {
            let asked = send(&app, "tab.status", json!({"session_id": 1}));
            let status = answer(&mut app, &asked);
            if !status["exit"].is_null() {
                break;
            }
            assert!(Instant::now() < deadline, "{hold:?}: {status}");
        }
        // The other tab goes on.
        app.print(0, "still");
    }
}

#[test]
fn a_quit_does_not_wait_for_what_is_held() {
    for (round, hold) in HOLDS.into_iter().enumerate() {
        let mut app = App::open(&format!("held-quit-{round}"));
        app.second_tab();
        app.settle();
        command(&mut app.harness, "[", true);
        app.print(1, "output");
        std::thread::sleep(hold);
        let runtime = app.harness.runtime_mut();
        assert!(!runtime.request_close().expect("a question"));
        app.harness.draw();
        let runtime = app.harness.runtime_mut();
        runtime.activate("quit-detach").expect("a press");
        assert!(runtime.take_close(), "{hold:?}: the window stays open");
        let status = app.direct.status().expect("status");
        assert_eq!(status.sessions.len(), 2, "the tabs go on");
        assert_eq!(status.layout.expect("a layout").workspaces[0].selected, 0);
    }
}

/// A change of tab is not drawn yet, and the next key is already there. The
/// host makes no layout for typed text (surface#590), so none is made here.
#[test]
fn a_key_right_after_a_change_of_tab_goes_to_the_new_tab() {
    let mut app = App::open("held-typing");
    app.second_tab();
    app.settle();
    for (round, (letter, to)) in [("[", 0), ("]", 1), ("[", 0)].into_iter().enumerate() {
        let other = 1 - to;
        app.print(other, &format!("noise{round}"));
        let press = KeyPress::new(
            Key::Character(letter.into()),
            Modifiers {
                meta: true,
                shift: true,
                ..Modifiers::default()
            },
        );
        let word = format!("word{round}");
        let runtime = app.harness.runtime_mut();
        if !runtime.key(&press).expect("key") {
            assert!(runtime.shortcut(&press).expect("shortcut"));
        }
        runtime
            .dispatch(Event::Text(word.clone()))
            .expect("the text is taken");
        let enter = KeyStroke::new(Some(Key::Enter), Modifiers::default());
        runtime.key_stroke(&enter, || None).expect("the key");
        let want = format!("got-{word}");
        assert!(got(&app, to, &want).contains(&want));
        let lines = app.direct.tail_lines(other, 200).expect("tail");
        assert!(!lines.contains(&want), "typed into the hidden tab");
        wait(&mut app.harness, "the new tab", |h| {
            grid(h, to).contains(&want)
        });
    }
}
