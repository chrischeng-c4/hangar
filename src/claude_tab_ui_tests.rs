//! The setting "Rusterm Skills and Startup Text", rendered headless, and what
//! the tabs that are opened afterwards get.

use super::restart_ui_tests::{open, press, rusterm, sessions_of, state_of};
use super::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use weave_desktop::testing::Harness;

fn data(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join(format!("rt-cu-{}-{name}", std::process::id()))
        .join("Library/Application Support/rusterm");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    restart_window::set_test_dir(Some(dir.clone()));
    dir
}

#[test]
fn the_card_has_the_approved_words() {
    assert_eq!(claude_tab::TITLE, "Rusterm Skills and Startup Text");
    assert_eq!(
        claude_tab::TEXT,
        "Gives Claude Code the Rusterm skill /rusterm:new-wt and a short text about Rusterm tabs. \
Applies to tabs you open afterwards. Open tabs and running sessions keep what they have."
    );
}

#[test]
fn the_switch_is_on_by_default_and_what_is_chosen_is_kept() {
    let data = data("switch");
    let mut shown = rusterm();
    assert!(!shown.plain_terminal);
    shown.app_settings_open = true;
    let (mut harness, kept) = open(shown);
    assert!(press(&mut harness, "app-claude-off"), "no Off");
    let state = state_of(&kept);
    assert!(state.0.with(|h| h.plain_terminal));
    let saved = state.0.with(Rusterm::saved);
    assert!(saved.plain_terminal);
    let text = serde_json::to_string(&saved).unwrap();
    let back: Saved = serde_json::from_str(&text).unwrap();
    assert!(Rusterm::restored(&back, |p| p.display().to_string()).plain_terminal);

    assert!(press(&mut harness, "app-claude-on"), "no On");
    assert!(state.0.with(|h| !h.plain_terminal));
    assert!(data.join("claude-plugin/skills/new-wt/SKILL.md").is_file());
    let text = serde_json::to_string(&state.0.with(Rusterm::saved)).unwrap();
    assert!(
        !text.contains("plain_terminal"),
        "the default is not written"
    );
    restart_window::set_test_dir(None);
}

/// The environment that a program in a new tab sees.
fn environment_of_a_new_tab(plain: bool, out: &Path) -> String {
    let script = format!("env > '{}.part' && mv '{0}.part' '{0}'", out.display());
    let got = out.to_owned();
    let mut harness = Harness::open(400., 300., move |wake| {
        WeaveApp::new(
            move || wake.wake(),
            move |cx| {
                let (woken, _) = cx.channel();
                let (answered, _) = cx.channel();
                let (telemetry, _) = cx.channel();
                let (system, _) = cx.channel();
                let sessions = Sessions::new(
                    move || {
                        let mut options = terminal::SpawnOptions::new("/bin/sh", "/");
                        options.args = vec!["-c".into(), script.clone().into()];
                        Ok(Launch {
                            options,
                            fallback: false,
                        })
                    },
                    Clipboard::memory(),
                    woken,
                    answered,
                    telemetry,
                    system,
                    Arc::new(|_, _| {}),
                );
                sessions.set_plain_terminal(plain);
                sessions.open(Some(Path::new("/")), Some("ws"));
                for _ in 0..500 {
                    if got.is_file() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                view_of(cx, signal(rusterm()), Some(Rc::new(sessions)), None)
            },
        )
    });
    harness.draw();
    fs::read_to_string(out).expect("the tab ran")
}

#[test]
fn a_new_tab_gets_the_plugin_when_on_and_nothing_when_off() {
    let data = data("tab");
    let plugin = format!("{}", data.join("claude-plugin").display());
    let on = environment_of_a_new_tab(false, &data.join("on"));
    let dirs = on
        .lines()
        .find(|line| line.starts_with("CLAUDE_CODE_PLUGIN_DIRS="))
        .expect("no plugin folder");
    assert!(dirs.ends_with(&plugin), "{dirs}");

    // The status line of Claude is connected with the same switch.
    let settings = concat!(names::var!("CLAUDE_SETTINGS"), "=");
    let line = on.lines().find_map(|line| line.strip_prefix(settings));
    let json: serde_json::Value = serde_json::from_str(line.expect("no settings")).unwrap();
    let command = json["statusLine"]["command"].as_str().unwrap();
    assert!(command.ends_with("' statusline-tap"), "{command}");

    let off = environment_of_a_new_tab(true, &data.join("off"));
    assert!(!off.contains(&plugin));
    assert!(!off.contains(settings));
    let context = format!("{}=0", names::var!("AGENT_CONTEXT"));
    assert!(off.lines().any(|line| line == context));
    restart_window::set_test_dir(None);
}

#[test]
fn a_restored_window_applies_the_switch_to_the_tabs_it_starts_again() {
    let data = data("restored");
    let mut shown = rusterm();
    shown.plain_terminal = true;
    let (_harness, kept) = open(shown);
    let sessions = sessions_of(&kept);
    sessions.apply_claude_switch(&state_of(&kept).0.with(Rusterm::saved));
    assert!(sessions.is_plain_terminal());
    assert!(!data.join("claude-plugin").exists(), "off writes nothing");
    restart_window::set_test_dir(None);
}
