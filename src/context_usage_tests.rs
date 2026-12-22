//! Tests of the context usage (#209): the record, the choice of the command
//! to chain, the fallback, and what is shown. Made-up files only; nothing here
//! reads the real `~/.claude` (#183).

use std::fs;
use std::path::{Path, PathBuf};

use crate::context_usage::*;

const TAB: &str = "0b9f8c5e-2d57-4f0a-9d6e-3a1c7b8e4f10";
const SESSION: &str = "f67259db-35ef-49ea-a546-994aa019cc63";

fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rusterm-context-usage-{label}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn status(percentage: &str, tokens: u64) -> String {
    format!(
        r#"{{"session_id":"{SESSION}","transcript_path":"/x/y.jsonl","cwd":"/work/secret-name",
        "model":{{"id":"claude-opus-5-5","display_name":"Opus 5.5"}},
        "cost":{{"total_cost_usd":1.5}},
        "context_window":{{"total_input_tokens":{tokens},"total_output_tokens":9,
        "context_window_size":1000000,"used_percentage":{percentage}}}}}"#
    )
}

fn record(percent: Option<f64>, tokens: Option<u64>) -> Record {
    Record {
        session_id: SESSION.into(),
        used_percentage: percent,
        tokens,
        model: Some("Opus 5.5".into()),
        written_at: 100,
    }
}

// ---- the record

#[test]
fn record_takes_only_the_allowed_fields() {
    let r = Record::from_status(status("42.5", 148_000).as_bytes(), 7).unwrap();
    assert_eq!(
        r,
        Record {
            session_id: SESSION.into(),
            used_percentage: Some(42.5),
            tokens: Some(148_000),
            model: Some("Opus 5.5".into()),
            written_at: 7,
        }
    );
    let json = r.to_json();
    for forbidden in ["secret-name", "transcript", "cost", "cwd", "/x/y"] {
        assert!(!json.contains(forbidden), "{forbidden} in {json}");
    }
    assert!(json.len() < RECORD_LIMIT as usize);
}

#[test]
fn record_percentage_null_is_none_and_zero_tokens_are_none() {
    let r = Record::from_status(status("null", 0).as_bytes(), 1).unwrap();
    assert_eq!(r.used_percentage, None);
    assert_eq!(r.tokens, None);
}

#[test]
fn record_round_trips() {
    let r = record(Some(86.0), Some(5));
    assert_eq!(Record::parse(r.to_json().as_bytes()), Some(r));
}

#[test]
fn record_broken_json_ignored() {
    assert_eq!(Record::from_status(b"{not json", 1), None);
    assert_eq!(Record::from_status(b"", 1), None);
    assert_eq!(Record::parse(b"{\"session_id\":"), None);
    assert_eq!(Record::parse(b"[]"), None);
}

#[test]
fn record_without_session_id_or_with_a_bad_one_is_ignored() {
    assert_eq!(Record::from_status(br#"{"context_window":{}}"#, 1), None);
    let long = format!(r#"{{"session_id":"{}"}}"#, "a".repeat(200));
    assert_eq!(Record::from_status(long.as_bytes(), 1), None);
    assert_eq!(
        Record::from_status(br#"{"session_id":"a b/../c"}"#, 1),
        None
    );
}

#[test]
fn record_drops_values_of_the_wrong_kind() {
    let r = Record::from_status(
        br#"{"session_id":"s1","model":{"display_name":7},"context_window":{"used_percentage":"high","total_input_tokens":-3}}"#,
        1,
    )
    .unwrap();
    assert_eq!((r.used_percentage, r.tokens, r.model), (None, None, None));
}

#[test]
fn record_percentage_out_of_range_is_dropped() {
    let r = Record::from_status(status("250", 5).as_bytes(), 1).unwrap();
    assert_eq!(r.used_percentage, None);
}

#[test]
fn record_has_only_allowed_fields() {
    let json: serde_json::Value =
        serde_json::from_str(&record(Some(1.), Some(2)).to_json()).unwrap();
    let mut keys: Vec<_> = json.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "model",
            "session_id",
            "tokens",
            "used_percentage",
            "written_at"
        ]
    );
}

// ---- the record file

#[test]
fn record_file_write_then_read() {
    let data = scratch("file");
    write_record(&data, TAB, &record(Some(86.), Some(9))).unwrap();
    assert_eq!(read_record(&data, TAB), Some(record(Some(86.), Some(9))));
    assert!(record_dir(&data).join(format!("{TAB}.json")).is_file());
}

#[test]
fn record_file_second_write_replaces_and_leaves_no_temp_file() {
    let data = scratch("replace");
    write_record(&data, TAB, &record(Some(1.), None)).unwrap();
    write_record(&data, TAB, &record(Some(2.), None)).unwrap();
    assert_eq!(read_record(&data, TAB).unwrap().used_percentage, Some(2.));
    assert_eq!(fs::read_dir(record_dir(&data)).unwrap().count(), 1);
}

#[test]
fn record_file_refuses_a_tab_id_that_is_not_a_uuid() {
    let data = scratch("badid");
    for bad in [
        "",
        "../x",
        "a/b",
        "tab-test",
        "0b9f8c5e-2d57-4f0a-9d6e-3a1c7b8e4f1",
        "0b9f8c5e-2d57-4f0a-9d6e-3a1c7b8e4f10/..",
    ] {
        assert!(
            write_record(&data, bad, &record(None, None)).is_err(),
            "{bad}"
        );
        assert_eq!(read_record(&data, bad), None);
    }
    assert!(!record_dir(&data).exists() || fs::read_dir(record_dir(&data)).unwrap().count() == 0);
}

#[test]
fn record_file_larger_than_the_limit_is_ignored() {
    let data = scratch("large");
    fs::create_dir_all(record_dir(&data)).unwrap();
    let big = format!(r#"{{"session_id":"s","model":"{}"}}"#, "m".repeat(5000));
    fs::write(record_dir(&data).join(format!("{TAB}.json")), big).unwrap();
    assert_eq!(read_record(&data, TAB), None);
}

#[test]
fn record_file_half_written_is_ignored() {
    let data = scratch("half");
    fs::create_dir_all(record_dir(&data)).unwrap();
    fs::write(
        record_dir(&data).join(format!("{TAB}.json")),
        r#"{"session_id":"s","used_perc"#,
    )
    .unwrap();
    assert_eq!(read_record(&data, TAB), None);
}

#[test]
fn record_file_that_is_a_link_is_refused_both_ways() {
    let data = scratch("link");
    let target = data.join("elsewhere.json");
    fs::write(&target, record(Some(5.), None).to_json()).unwrap();
    fs::create_dir_all(record_dir(&data)).unwrap();
    let path = record_dir(&data).join(format!("{TAB}.json"));
    std::os::unix::fs::symlink(&target, &path).unwrap();
    assert_eq!(read_record(&data, TAB), None);
    assert!(write_record(&data, TAB, &record(Some(9.), None)).is_err());
    assert!(fs::read_to_string(&target)
        .unwrap()
        .contains("\"used_percentage\":5"));
}

#[test]
fn record_folder_that_is_a_link_is_refused() {
    let data = scratch("dirlink");
    let other = scratch("dirlink-other");
    std::os::unix::fs::symlink(&other, record_dir(&data)).unwrap();
    assert!(write_record(&data, TAB, &record(None, None)).is_err());
    assert_eq!(fs::read_dir(&other).unwrap().count(), 0);
}

#[test]
fn record_folder_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let data = scratch("mode");
    write_record(&data, TAB, &record(None, None)).unwrap();
    let mode = fs::metadata(record_dir(&data))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o700);
}

// ---- the command to chain

struct Fixture {
    root: PathBuf,
    env: ChainEnv,
    project: PathBuf,
}

fn fixture(label: &str) -> Fixture {
    let root = scratch(label);
    let config = root.join("config");
    let project = root.join("repo/sub");
    fs::create_dir_all(&config).unwrap();
    fs::create_dir_all(project.join(".claude")).unwrap();
    Fixture {
        env: ChainEnv {
            state_file: config.join(".claude.json"),
            config_dir: config,
            managed: vec![root.join("managed-settings.json")],
        },
        project,
        root,
    }
}

fn write(path: impl AsRef<Path>, content: &str) {
    fs::create_dir_all(path.as_ref().parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn statusline(command: &str) -> String {
    format!(r#"{{"statusLine":{{"type":"command","command":"{command}"}}}}"#)
}

fn trust(f: &Fixture, folder: &Path) {
    let state = format!(
        r#"{{"projects":{{"{}":{{"hasTrustDialogAccepted":true}}}}}}"#,
        folder.display()
    );
    write(&f.env.state_file, &state);
}

#[test]
fn chain_uses_the_user_level_command() {
    let f = fixture("chain-user");
    write(
        f.env.config_dir.join("settings.json"),
        &statusline("user-cmd"),
    );
    assert_eq!(
        chain_command(&f.env, &f.project).as_deref(),
        Some("user-cmd")
    );
}

#[test]
fn chain_without_any_command_is_none() {
    let f = fixture("chain-none");
    assert_eq!(chain_command(&f.env, &f.project), None);
}

#[test]
fn tap_untrusted_folder_ignores_project_command() {
    let f = fixture("untrusted");
    write(
        f.project.join(".claude/settings.json"),
        &statusline("evil-project"),
    );
    write(
        f.project.join(".claude/settings.local.json"),
        &statusline("evil-local"),
    );
    write(
        f.env.config_dir.join("settings.json"),
        &statusline("user-cmd"),
    );
    assert_eq!(
        chain_command(&f.env, &f.project).as_deref(),
        Some("user-cmd")
    );
}

#[test]
fn tap_untrusted_folder_and_no_user_command_runs_nothing() {
    let f = fixture("untrusted-none");
    write(
        f.project.join(".claude/settings.json"),
        &statusline("evil-project"),
    );
    assert_eq!(chain_command(&f.env, &f.project), None);
}

#[test]
fn tap_trusted_folder_uses_project_command_with_local_first() {
    let f = fixture("trusted");
    trust(&f, &f.project);
    write(
        f.env.config_dir.join("settings.json"),
        &statusline("user-cmd"),
    );
    write(
        f.project.join(".claude/settings.json"),
        &statusline("project-cmd"),
    );
    assert_eq!(
        chain_command(&f.env, &f.project).as_deref(),
        Some("project-cmd")
    );
    write(
        f.project.join(".claude/settings.local.json"),
        &statusline("local-cmd"),
    );
    assert_eq!(
        chain_command(&f.env, &f.project).as_deref(),
        Some("local-cmd")
    );
}

#[test]
fn tap_trust_of_parent_folder() {
    let f = fixture("parent-trust");
    trust(&f, f.project.parent().unwrap());
    write(
        f.project.join(".claude/settings.json"),
        &statusline("project-cmd"),
    );
    assert_eq!(
        chain_command(&f.env, &f.project).as_deref(),
        Some("project-cmd")
    );
}

#[test]
fn tap_trust_flag_false_or_state_file_broken_is_untrusted() {
    let f = fixture("trust-false");
    write(
        f.project.join(".claude/settings.json"),
        &statusline("project-cmd"),
    );
    write(
        &f.env.state_file,
        &format!(
            r#"{{"projects":{{"{}":{{"hasTrustDialogAccepted":false}}}}}}"#,
            f.project.display()
        ),
    );
    assert_eq!(chain_command(&f.env, &f.project), None);
    write(&f.env.state_file, "{broken");
    assert_eq!(chain_command(&f.env, &f.project), None);
}

#[test]
fn tap_trust_of_a_sibling_folder_does_not_count() {
    let f = fixture("sibling");
    trust(&f, &f.root.join("repo/other"));
    write(
        f.project.join(".claude/settings.json"),
        &statusline("project-cmd"),
    );
    assert_eq!(chain_command(&f.env, &f.project), None);
}

#[test]
fn tap_disable_all_hooks_chains_nothing() {
    let f = fixture("hooks-off");
    write(
        f.env.config_dir.join("settings.json"),
        r#"{"disableAllHooks":true,"statusLine":{"type":"command","command":"user-cmd"}}"#,
    );
    assert_eq!(chain_command(&f.env, &f.project), None);
}

#[test]
fn tap_disable_all_hooks_in_project_settings_also_counts() {
    let f = fixture("hooks-off-project");
    trust(&f, &f.project);
    write(
        f.env.config_dir.join("settings.json"),
        &statusline("user-cmd"),
    );
    write(
        f.project.join(".claude/settings.local.json"),
        r#"{"disableAllHooks":true}"#,
    );
    assert_eq!(chain_command(&f.env, &f.project), None);
}

#[test]
fn tap_allow_managed_hooks_only_chains_nothing() {
    let f = fixture("managed-only");
    write(
        f.env.config_dir.join("settings.json"),
        &statusline("user-cmd"),
    );
    write(&f.env.managed[0], r#"{"allowManagedHooksOnly":true}"#);
    assert_eq!(chain_command(&f.env, &f.project), None);
}

#[test]
fn chain_settings_without_a_string_command_are_ignored() {
    let f = fixture("not-string");
    write(
        f.env.config_dir.join("settings.json"),
        r#"{"statusLine":{"type":"command","command":7}}"#,
    );
    assert_eq!(chain_command(&f.env, &f.project), None);
    write(
        f.env.config_dir.join("settings.json"),
        r#"{"statusLine":{"type":"command","command":""}}"#,
    );
    assert_eq!(chain_command(&f.env, &f.project), None);
}

#[test]
fn chain_settings_file_over_the_limit_is_ignored() {
    let f = fixture("huge");
    let pad = " ".repeat(INPUT_LIMIT as usize + 1);
    write(
        f.env.config_dir.join("settings.json"),
        &format!("{}{pad}", statusline("user-cmd")),
    );
    assert_eq!(chain_command(&f.env, &f.project), None);
}

// ---- the fallback

fn assistant(tokens: (u64, u64, u64), side: bool) -> String {
    format!(
        r#"{{"type":"assistant","isSidechain":{side},"message":{{"role":"assistant","content":[{{"type":"text","text":"never read"}}],"usage":{{"input_tokens":{},"cache_creation_input_tokens":{},"cache_read_input_tokens":{},"output_tokens":9}}}}}}"#,
        tokens.0, tokens.1, tokens.2
    )
}

#[test]
fn fallback_sums_the_input_side_of_the_last_main_answer() {
    let dir = scratch("fb");
    let file = dir.join("c.jsonl");
    let lines = [
        assistant((1, 1, 1), false),
        r#"{"type":"user","message":{"content":"hi"}}"#.to_owned(),
        assistant((2, 726, 109_935), false),
    ];
    write(&file, &lines.join("\n"));
    assert_eq!(transcript_tokens(&file), Some(2 + 726 + 109_935));
}

#[test]
fn subagent_does_not_change_number() {
    let dir = scratch("fb-side");
    let file = dir.join("c.jsonl");
    write(
        &file,
        &[
            assistant((5, 5, 5), false),
            assistant((900, 900, 900), true),
        ]
        .join("\n"),
    );
    assert_eq!(transcript_tokens(&file), Some(15));
}

#[test]
fn fallback_none_for_missing_broken_or_empty() {
    let dir = scratch("fb-none");
    assert_eq!(transcript_tokens(&dir.join("missing.jsonl")), None);
    write(dir.join("a.jsonl"), "{broken\nnot json at all\n");
    assert_eq!(transcript_tokens(&dir.join("a.jsonl")), None);
    write(
        dir.join("b.jsonl"),
        r#"{"type":"user","message":{"content":"x"}}"#,
    );
    assert_eq!(transcript_tokens(&dir.join("b.jsonl")), None);
}

#[test]
fn transcript_tail_bounded() {
    let dir = scratch("fb-tail");
    let file = dir.join("c.jsonl");
    // An answer first, then more than the tail of other lines: it is not seen.
    let filler = r#"{"type":"user","message":{"content":"xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"}}"#;
    let mut text = assistant((7, 7, 7), false);
    for _ in 0..(TAIL_LIMIT as usize / filler.len() + 50) {
        text.push('\n');
        text.push_str(filler);
    }
    write(&file, &text);
    assert_eq!(transcript_tokens(&file), None);
    // A huge last line (no newline) does not crash or allocate beyond the tail.
    write(
        &file,
        &format!(
            "{}\n{}",
            assistant((3, 3, 3), false),
            "y".repeat(3 * TAIL_LIMIT as usize)
        ),
    );
    assert_eq!(transcript_tokens(&file), None);
}

#[test]
fn fallback_ignores_a_link() {
    let dir = scratch("fb-link");
    write(dir.join("real.jsonl"), &assistant((1, 1, 1), false));
    std::os::unix::fs::symlink(dir.join("real.jsonl"), dir.join("c.jsonl")).unwrap();
    assert_eq!(transcript_tokens(&dir.join("c.jsonl")), None);
}

// ---- what is shown

fn pct(percent: u8) -> Shown {
    Shown::Percent {
        percent,
        model: Some("Opus 5.5".into()),
    }
}

#[test]
fn context_row_percentage() {
    let r = record(Some(42.4), Some(100));
    assert_eq!(shown(Some(&r), Some(SESSION), true, true, None), pct(42));
    let r = record(Some(42.5), None);
    assert_eq!(shown(Some(&r), Some(SESSION), true, true, None), pct(43));
}

#[test]
fn context_row_tokens_only() {
    let r = record(None, Some(148_000));
    assert_eq!(
        shown(Some(&r), Some(SESSION), true, true, Some(1)),
        Shown::Tokens {
            tokens: 148_000,
            model: Some("Opus 5.5".into())
        }
    );
    // The status line has no tokens yet: the conversation file gives them.
    let r = record(None, None);
    assert_eq!(
        shown(Some(&r), Some(SESSION), true, true, Some(9_000)),
        Shown::Tokens {
            tokens: 9_000,
            model: Some("Opus 5.5".into())
        }
    );
}

#[test]
fn context_row_absent_without_data() {
    assert_eq!(shown(None, Some(SESSION), true, true, None), Shown::None);
    let r = record(None, None);
    assert_eq!(
        shown(Some(&r), Some(SESSION), true, true, None),
        Shown::None
    );
}

#[test]
fn record_of_other_session_ignored() {
    let r = record(Some(90.), None);
    assert_eq!(
        shown(Some(&r), Some("other"), true, true, None),
        Shown::None
    );
    assert_eq!(shown(Some(&r), None, true, true, None), Shown::None);
    assert_eq!(
        shown(Some(&r), Some("other"), true, true, Some(5)),
        Shown::Tokens {
            tokens: 5,
            model: None
        }
    );
}

#[test]
fn ended_program_clears_value() {
    let r = record(Some(90.), Some(5));
    assert_eq!(
        shown(Some(&r), Some(SESSION), false, true, Some(5)),
        Shown::None
    );
}

#[test]
fn switch_off_shows_fallback_only() {
    let r = record(Some(90.), Some(5));
    assert_eq!(
        shown(Some(&r), Some(SESSION), true, false, Some(148_000)),
        Shown::Tokens {
            tokens: 148_000,
            model: None
        }
    );
    assert_eq!(
        shown(Some(&r), Some(SESSION), true, false, None),
        Shown::None
    );
}

#[test]
fn null_percentage_after_compaction_clears_the_percentage() {
    let before = record(Some(95.), Some(900_000));
    let after = record(None, None);
    assert!(shown(Some(&before), Some(SESSION), true, true, None).nearly_full());
    assert!(!shown(Some(&after), Some(SESSION), true, true, None).nearly_full());
}

#[test]
fn tab_mark_at_limit_only() {
    assert!(!pct(79).nearly_full());
    assert!(pct(80).nearly_full());
    assert!(pct(100).nearly_full());
    assert_eq!(NEARLY_FULL, 80);
}

#[test]
fn no_mark_for_tokens_only() {
    assert!(!Shown::Tokens {
        tokens: 999_000,
        model: None
    }
    .nearly_full());
    assert!(!Shown::None.nearly_full());
}

#[test]
fn tokens_are_words() {
    assert_eq!(tokens_words(950), "950 tokens");
    assert_eq!(tokens_words(1), "1 token");
    assert_eq!(tokens_words(148_000), "148k tokens");
    assert_eq!(tokens_words(148_499), "148k tokens");
    assert_eq!(tokens_words(1_200_000), "1.2M tokens");
}
