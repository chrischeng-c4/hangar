//! Tests of the context usage (#209): the record, the choice of the command
//! to chain, the fallback, and what is shown. Made-up files only; nothing here
//! reads the real `~/.claude` (#183).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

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
        "cost":{{"total_cost_usd":4.8,"total_duration_ms":5}},"effort":{{"level":"medium"}},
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
        effort: Some("medium".into()),
        cost_usd: None,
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
            effort: Some("medium".into()),
            cost_usd: Some(4.8),
            written_at: 7,
        }
    );
    let json = r.to_json();
    for forbidden in ["secret-name", "transcript", "duration", "cwd", "/x/y"] {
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
fn record_percentage_over_100_is_100_and_below_0_is_dropped() {
    let percentage = |value: &str| {
        let r = Record::from_status(status(value, 5).as_bytes(), 1).unwrap();
        r.used_percentage
    };
    // A context over its limit is full: the bar and the mark must not go.
    assert_eq!(percentage("100.4"), Some(100.));
    assert_eq!(percentage("250"), Some(100.));
    assert_eq!(percentage("-1"), None);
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
            "cost_usd",
            "effort",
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
    // Claude records resolved paths, and the temporary folder can have links.
    let root = fs::canonicalize(scratch(label)).unwrap();
    let config = root.join("config");
    let project = root.join("repo/sub");
    fs::create_dir_all(&config).unwrap();
    fs::create_dir_all(project.join(".claude")).unwrap();
    Fixture {
        env: ChainEnv {
            state_file: config.join(".claude.json"),
            config_dir: config,
            managed: vec![root.join("managed-settings.json")],
            home: None,
            user: euid(),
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

#[test]
fn record_cost_and_effort_of_the_wrong_kind_are_dropped() {
    let read = |cost: &str, effort: &str| {
        let json = format!(
            r#"{{"session_id":"s1","cost":{{"total_cost_usd":{cost}}},"effort":{{"level":{effort}}}}}"#
        );
        let r = Record::from_status(json.as_bytes(), 1).unwrap();
        (r.cost_usd, r.effort)
    };
    assert_eq!(read("0", "\"xhigh\""), (None, Some("xhigh".into())));
    assert_eq!(read("-1", "7"), (None, None));
    assert_eq!(read("\"4\"", "\"a b\""), (None, None));
    assert_eq!(read("0.004", "null"), (Some(0.004), None));
}

#[test]
fn record_is_removed_and_old_ones_are_pruned() {
    let data = scratch("remove");
    const OTHER: &str = "0b9f8c5e-2d57-4f0a-9d6e-3a1c7b8e4f11";
    write_record(&data, TAB, &record(None, None)).unwrap();
    write_record(&data, OTHER, &record(None, None)).unwrap();
    write(record_dir(&data).join("notes.txt"), "of somebody else");
    // Another window with other tabs may still use a fresh one.
    prune_records(&data, &Default::default(), Duration::from_secs(3600));
    assert!(read_record(&data, TAB).is_some());
    prune_records(&data, &[OTHER.to_owned()].into(), Duration::ZERO);
    assert_eq!(read_record(&data, TAB), None);
    assert!(read_record(&data, OTHER).is_some());
    assert!(record_dir(&data).join("notes.txt").is_file());
    remove_record(&data, OTHER);
    assert_eq!(read_record(&data, OTHER), None);
    remove_record(&data, "../notes");
}

// ---- trust and settings in a repository

/// `repo` is the main checkout, `repo-wt` a worktree beside it, as git makes them.
fn worktree(f: &Fixture) -> (PathBuf, PathBuf) {
    let (main, tree) = (f.root.join("repo"), f.root.join("repo-wt"));
    let admin = main.join(".git/worktrees/wt");
    write(main.join(".git/HEAD"), "ref: refs/heads/main\n");
    write(admin.join("commondir"), "../..\n");
    write(admin.join("gitdir"), &format!("{}/.git\n", tree.display()));
    write(tree.join(".git"), &format!("gitdir: {}\n", admin.display()));
    fs::create_dir_all(tree.join("sub/.claude")).unwrap();
    (main, tree)
}

#[test]
fn tap_trust_of_the_main_checkout_covers_its_worktree() {
    let f = fixture("wt-trust");
    let (main, tree) = worktree(&f);
    write(
        tree.join(".claude/settings.json"),
        &statusline("project-cmd"),
    );
    assert_eq!(chain_command(&f.env, &tree), None);
    trust(&f, &main);
    assert_eq!(chain_command(&f.env, &tree).as_deref(), Some("project-cmd"));
}

#[test]
fn tap_local_settings_come_from_the_main_checkout() {
    let f = fixture("wt-local");
    let (main, tree) = worktree(&f);
    trust(&f, &main);
    write(
        main.join(".claude/settings.local.json"),
        &statusline("local-cmd"),
    );
    // In the worktree, below it, and below the main checkout.
    for dir in [tree.clone(), tree.join("sub"), f.project.clone()] {
        assert_eq!(chain_command(&f.env, &dir).as_deref(), Some("local-cmd"));
    }
}

#[test]
fn tap_a_folder_cannot_claim_to_be_a_worktree() {
    let f = fixture("wt-forged");
    let (main, _) = worktree(&f);
    trust(&f, &main);
    // An unpacked archive can hold such a file. git knows only `repo-wt`.
    let forged = f.root.join("forged");
    let admin = main.join(".git/worktrees/wt");
    write(
        forged.join(".git"),
        &format!("gitdir: {}\n", admin.display()),
    );
    write(forged.join(".claude/settings.json"), &statusline("evil"));
    assert_eq!(chain_command(&f.env, &forged), None);
}

#[test]
fn tap_a_folder_cannot_bring_its_own_worktree_entry() {
    let f = fixture("wt-own-entry");
    let (main, tree) = worktree(&f);
    trust(&f, &main);
    // The entry names the folder back, but it is not one of the main repository.
    for forged in [f.root.join("forged"), main.join("vendor/forged")] {
        write(forged.join(".git"), "gitdir: adm\n");
        write(forged.join("adm/gitdir"), "../.git\n");
        let common = format!("{}\n", main.join(".git").display());
        write(forged.join("adm/commondir"), &common);
        write(forged.join(".claude/settings.json"), &statusline("evil"));
        assert_eq!(chain_command(&f.env, &forged), None, "{forged:?}");
    }
    write(tree.join(".claude/settings.json"), &statusline("mine"));
    assert_eq!(chain_command(&f.env, &tree).as_deref(), Some("mine"));
}

#[test]
fn tap_trust_of_a_plain_folder_leaves_out_a_clone_in_it() {
    let f = fixture("clone");
    let code = f.root.join("code");
    let (clone, plain) = (code.join("clone"), code.join("plain"));
    write(clone.join(".git/HEAD"), "ref: refs/heads/main\n");
    fs::create_dir_all(clone.join("sub")).unwrap();
    for dir in [&clone, &clone.join("sub"), &plain] {
        write(
            dir.join(".claude/settings.json"),
            &statusline("project-cmd"),
        );
    }
    trust(&f, &code);
    assert_eq!(chain_command(&f.env, &clone), None);
    assert_eq!(chain_command(&f.env, &clone.join("sub")), None);
    assert_eq!(
        chain_command(&f.env, &plain).as_deref(),
        Some("project-cmd")
    );
}

#[test]
fn tap_in_a_repository_only_its_root_counts() {
    let f = fixture("root-only");
    let (main, _) = worktree(&f);
    write(
        f.project.join(".claude/settings.json"),
        &statusline("project-cmd"),
    );
    trust(&f, &f.project);
    assert_eq!(chain_command(&f.env, &f.project), None);
    trust(&f, &main);
    assert_eq!(
        chain_command(&f.env, &f.project).as_deref(),
        Some("project-cmd")
    );
}

#[test]
fn tap_a_link_out_of_a_trusted_folder_is_not_trusted() {
    let f = fixture("link-out");
    let (mine, outside) = (f.root.join("mine"), f.root.join("outside"));
    fs::create_dir_all(&mine).unwrap();
    write(
        outside.join(".claude/settings.json"),
        &statusline("project-cmd"),
    );
    let link = mine.join("link");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    trust(&f, &mine);
    assert_eq!(chain_command(&f.env, &link), None);
    // Through the link the folder is what it is without it.
    trust(&f, &outside);
    assert_eq!(chain_command(&f.env, &link).as_deref(), Some("project-cmd"));
}

#[test]
fn tap_local_settings_stay_in_the_folder_when_the_root_is_not_usable() {
    let mut f = fixture("local-stays");
    let (main, _) = worktree(&f);
    trust(&f, &main);
    let local = |dir: &Path, command: &str| {
        write(
            dir.join(".claude/settings.local.json"),
            &statusline(command),
        );
    };
    local(&main, "at-the-root");
    local(&f.project, "in-the-folder");
    let chained = |f: &Fixture| chain_command(&f.env, &f.project);
    assert_eq!(chained(&f).as_deref(), Some("at-the-root"));
    // The root is the home folder, as with a repository of dotfiles.
    f.env.home = Some(main);
    assert_eq!(chained(&f).as_deref(), Some("in-the-folder"));
    // The root belongs to somebody else.
    f.env.home = None;
    f.env.user += 1;
    assert_eq!(chained(&f).as_deref(), Some("in-the-folder"));
}

#[test]
fn tap_trust_of_a_repository_leaves_out_one_inside_it() {
    let f = fixture("nested");
    let (main, _) = worktree(&f);
    trust(&f, &main);
    let inner = main.join("vendor/inner");
    write(inner.join(".git/HEAD"), "ref: refs/heads/main\n");
    write(inner.join(".claude/settings.json"), &statusline("evil"));
    assert_eq!(chain_command(&f.env, &inner), None);
}

#[test]
fn tap_disable_all_hooks_follows_the_precedence() {
    let f = fixture("hooks-order");
    let user = |off: bool| {
        let text = format!(
            r#"{{"disableAllHooks":{off},"statusLine":{{"type":"command","command":"user-cmd"}}}}"#
        );
        write(f.env.config_dir.join("settings.json"), &text);
    };
    let set = |name: &str, off: bool| {
        let text = format!(r#"{{"disableAllHooks":{off}}}"#);
        write(f.project.join(".claude").join(name), &text);
    };
    user(true);
    set("settings.json", false);
    // A folder that is not trusted cannot switch on what the user switched off.
    assert_eq!(chain_command(&f.env, &f.project), None);
    trust(&f, &f.project);
    assert_eq!(
        chain_command(&f.env, &f.project).as_deref(),
        Some("user-cmd")
    );
    user(false);
    set("settings.json", true);
    assert_eq!(chain_command(&f.env, &f.project), None);
    set("settings.local.json", false);
    assert_eq!(
        chain_command(&f.env, &f.project).as_deref(),
        Some("user-cmd")
    );
}

// ---- the settings of a Claude launch

#[test]
fn settings_have_only_the_status_line() {
    let exe = Path::new("/Apps/It's here/rusterm");
    let json: serde_json::Value =
        serde_json::from_str(&launch_settings(exe, None).unwrap()).unwrap();
    assert_eq!(
        json,
        serde_json::json!({ "statusLine": {
            "type": "command",
            "command": r"'/Apps/It'\''s here/rusterm' statusline-tap",
        }})
    );
}

#[test]
fn settings_keep_the_look_that_the_user_chose() {
    let f = fixture("settings-user");
    let user = f.env.config_dir.join("settings.json");
    write(
        &user,
        r#"{"env":{"A":"b"},"statusLine":{"type":"command","command":"mine","padding":0,"refreshInterval":5,"hideVimModeIndicator":true}}"#,
    );
    let json: serde_json::Value =
        serde_json::from_str(&launch_settings(Path::new("/r"), Some(&user)).unwrap()).unwrap();
    assert_eq!(json["statusLine"]["padding"], 0);
    assert_eq!(json["statusLine"]["refreshInterval"], 5);
    assert_eq!(json["statusLine"]["hideVimModeIndicator"], true);
    assert_eq!(json.as_object().unwrap().len(), 1);
    assert!(!json.to_string().contains("mine"));
}

// ---- the fallback

fn tail_tokens(path: &Path) -> Option<u64> {
    last_answer(path).and_then(|answer| answer.tokens)
}

/// The line that Claude Code 2.1.355 writes when it compacts.
const COMPACTED: &str = r#"{"type":"system","subtype":"compact_boundary","isSidechain":false,"compactMetadata":{"trigger":"manual","preTokens":148000,"postTokens":9000}}"#;

#[test]
fn compaction_ends_the_count_of_the_answer_before_it() {
    let file = scratch("fb-compact").join("c.jsonl");
    let summary =
        r#"{"type":"user","isCompactSummary":true,"message":{"content":"compact_boundary"}}"#;
    let before = [
        assistant((3, 0, 147_997), false),
        COMPACTED.into(),
        summary.into(),
    ]
    .join("\n");
    write(&file, &before);
    assert_eq!(tail_tokens(&file), None);
    // No old number, with no record and with the empty one after a compaction.
    let all = Totals {
        input: 1,
        output: 1,
    };
    let answer = last_answer(&file);
    let empty = record(None, None);
    for record in [None, Some(&empty)] {
        let s = shown(record, Some(SESSION), true, answer.as_ref(), Some(all)).unwrap();
        assert_eq!((s.percent, s.tokens, s.totals), (None, None, Some(all)));
    }
    write(
        &file,
        &format!("{before}\n{}", assistant((1, 0, 8_999), false)),
    );
    assert_eq!(tail_tokens(&file), Some(9_000));
}

#[test]
fn compaction_keeps_the_model() {
    let file = scratch("fb-compact-model").join("c.jsonl");
    let answer = r#"{"type":"assistant","isSidechain":false,"effort":"high","message":{"id":"m","model":"claude-opus-5-5","usage":{"input_tokens":7}}}"#;
    write(&file, &format!("{answer}\n{COMPACTED}\n"));
    let answer = last_answer(&file).expect("the model is known");
    assert_eq!(answer.model.as_deref(), Some("Opus 5.5"));
    assert_eq!(answer.effort.as_deref(), Some("high"));
}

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
    assert_eq!(tail_tokens(&file), Some(2 + 726 + 109_935));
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
    assert_eq!(tail_tokens(&file), Some(15));
}

#[test]
fn fallback_none_for_missing_broken_or_empty() {
    let dir = scratch("fb-none");
    assert_eq!(tail_tokens(&dir.join("missing.jsonl")), None);
    write(dir.join("a.jsonl"), "{broken\nnot json at all\n");
    assert_eq!(tail_tokens(&dir.join("a.jsonl")), None);
    write(
        dir.join("b.jsonl"),
        r#"{"type":"user","message":{"content":"x"}}"#,
    );
    assert_eq!(tail_tokens(&dir.join("b.jsonl")), None);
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
    assert_eq!(tail_tokens(&file), None);
    // A huge last line (no newline) does not crash or allocate beyond the tail.
    write(
        &file,
        &format!(
            "{}\n{}",
            assistant((3, 3, 3), false),
            "y".repeat(3 * TAIL_LIMIT as usize)
        ),
    );
    assert_eq!(tail_tokens(&file), None);
}

#[test]
fn fallback_ignores_a_link() {
    let dir = scratch("fb-link");
    write(dir.join("real.jsonl"), &assistant((1, 1, 1), false));
    std::os::unix::fs::symlink(dir.join("real.jsonl"), dir.join("c.jsonl")).unwrap();
    assert_eq!(tail_tokens(&dir.join("c.jsonl")), None);
}

// ---- the model of the conversation file

#[test]
fn last_answer_has_the_model_and_the_effort() {
    let file = scratch("fb-model").join("c.jsonl");
    let line = |model: &str, effort: &str| {
        format!(
            r#"{{"type":"assistant","isSidechain":false,{effort}"message":{{"id":"m","model":"{model}","usage":{{"input_tokens":7}}}}}}"#
        )
    };
    write(&file, &line("claude-opus-5-5", r#""effort":"high","#));
    let answer = last_answer(&file).unwrap();
    assert_eq!(answer.model.as_deref(), Some("Opus 5.5"));
    assert_eq!(answer.effort.as_deref(), Some("high"));
    write(&file, &line("claude-haiku-4-5-20251001", ""));
    let answer = last_answer(&file).unwrap();
    assert_eq!(answer.model.as_deref(), Some("Haiku 4.5"));
    assert_eq!(answer.effort, None);
}

#[test]
fn model_ids_become_names_only_in_the_known_form() {
    for (id, name) in [
        ("claude-opus-5-5", "Opus 5.5"),
        ("claude-sonnet-5", "Sonnet 5"),
        ("claude-3-5-haiku-20241022", "Haiku 3.5"),
        ("claude-opus-5-5[1m]", "Opus 5.5"),
        (
            "us.anthropic.claude-opus-5-5-v1:0",
            "us.anthropic.claude-opus-5-5-v1:0",
        ),
        ("my-model", "my-model"),
        ("claude-new-kind-5", "claude-new-kind-5"),
    ] {
        assert_eq!(model_of_id(id), name);
    }
}

// ---- the totals of the conversation

/// A record of the answer `id`: input, cache writes, cache reads, output.
fn answer(id: &str, usage: (u64, u64, u64, u64), side: bool) -> String {
    format!(
        "{{\"type\":\"assistant\",\"isSidechain\":{side},\"message\":{{\"id\":\"{id}\",\"usage\":{{\"input_tokens\":{},\"cache_creation_input_tokens\":{},\"cache_read_input_tokens\":{},\"output_tokens\":{}}}}}}}\n",
        usage.0, usage.1, usage.2, usage.3
    )
}

fn append(path: &Path, text: &str) {
    use std::io::Write;
    let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

/// Reads to the end of the file.
fn read_all(reader: &mut TotalsReader, path: &Path) -> Option<Totals> {
    while reader.step(path) {}
    reader.totals()
}

fn totals(input: u64, output: u64) -> Option<Totals> {
    Some(Totals { input, output })
}

#[test]
fn totals_count_each_answer_once() {
    let file = scratch("sum-once").join("c.jsonl");
    // The last record of an answer counts.
    let text = [
        answer("a", (2, 100, 0, 1), false),
        answer("a", (2, 100, 0, 30), false),
        "{\"type\":\"user\",\"message\":{\"content\":\"\\\"assistant\\\"\"}}\n".to_owned(),
        answer("b", (3, 200, 0, 40), false),
        answer("a", (2, 100, 0, 30), false),
    ];
    write(&file, &text.concat());
    assert_eq!(
        read_all(&mut TotalsReader::default(), &file),
        totals(305, 70)
    );
}

#[test]
fn totals_leave_out_cache_reads_and_subagents() {
    let file = scratch("sum-cache").join("c.jsonl");
    let text = answer("a", (1, 10, 900_000, 5), false) + &answer("s", (7, 7, 7, 7), true);
    write(&file, &text);
    assert_eq!(read_all(&mut TotalsReader::default(), &file), totals(11, 5));
}

#[test]
fn totals_grow_with_the_file() {
    let file = scratch("sum-grow").join("c.jsonl");
    write(&file, &answer("a", (1, 10, 0, 5), false));
    let mut reader = TotalsReader::default();
    assert_eq!(read_all(&mut reader, &file), totals(11, 5));
    // A line that is not whole yet waits for its end.
    let next = answer("b", (1, 1, 0, 1), false);
    let (start, end) = next.split_at(40);
    append(&file, start);
    assert_eq!(read_all(&mut reader, &file), totals(11, 5));
    append(&file, end);
    assert_eq!(read_all(&mut reader, &file), totals(13, 6));
}

#[test]
fn totals_are_whole_or_nothing() {
    let dir = scratch("sum-whole");
    let file = dir.join("c.jsonl");
    // Several steps: nothing is said before the last one.
    let mut text = answer("a", (1, 10, 0, 5), false);
    let filler = format!("{{\"type\":\"user\",\"x\":\"{}\"}}\n", "y".repeat(1 << 20));
    while text.len() <= TOTALS_STEP as usize {
        text.push_str(&filler);
    }
    text.push_str(&answer("b", (1, 1, 0, 1), false));
    write(&file, &text);
    let mut reader = TotalsReader::default();
    assert!(reader.step(&file), "more is left");
    assert_eq!(reader.totals(), None);
    assert_eq!(read_all(&mut reader, &file), totals(13, 6));
    // An answer that cannot be read would make the sum partial.
    let broken = dir.join("broken.jsonl");
    write(
        &broken,
        &(answer("a", (1, 1, 0, 1), false) + "{\"type\":\"assistant\",\"mess\n"),
    );
    assert_eq!(read_all(&mut TotalsReader::default(), &broken), None);
    // So would a line that is too long to be kept.
    let long = dir.join("long.jsonl");
    write(
        &long,
        &(answer("a", (1, 1, 0, 1), false) + &"y".repeat(LINE_LIMIT + 2)),
    );
    assert_eq!(read_all(&mut TotalsReader::default(), &long), None);
    // And a file over the limit is not read at all.
    let huge = dir.join("huge.jsonl");
    write(&huge, &answer("a", (1, 1, 0, 1), false));
    fs::OpenOptions::new()
        .write(true)
        .open(&huge)
        .unwrap()
        .set_len(TOTALS_LIMIT + 1)
        .unwrap();
    assert_eq!(read_all(&mut TotalsReader::default(), &huge), None);
}

#[test]
fn totals_start_again_for_a_shorter_file() {
    let dir = scratch("sum-shorter");
    let file = dir.join("c.jsonl");
    write(
        &file,
        &(answer("a", (1, 10, 0, 5), false) + &answer("b", (1, 1, 0, 1), false)),
    );
    let mut reader = TotalsReader::default();
    assert_eq!(read_all(&mut reader, &file), totals(13, 6));
    write(&file, &answer("c", (1, 1, 0, 1), false));
    assert_eq!(read_all(&mut reader, &file), totals(2, 1));
    // Replaced by another file, also a longer one.
    write(
        dir.join("new"),
        &answer("d", (500, 0, 0, 500), false).repeat(9),
    );
    fs::rename(dir.join("new"), &file).unwrap();
    assert_eq!(read_all(&mut reader, &file), totals(500, 500));
    fs::remove_file(&file).unwrap();
    assert_eq!(read_all(&mut reader, &file), None);
}

/// A line that is no answer, of about this many bytes.
fn filler(bytes: usize) -> String {
    format!("{{\"type\":\"user\",\"x\":\"{}\"}}\n", "y".repeat(bytes))
}

#[test]
fn totals_keep_no_read_buffer() {
    let file = scratch("sum-buffer").join("c.jsonl");
    let whole = answer("a", (1, 10, 0, 5), false) + &filler(1 << 20).repeat(3);
    let half = &answer("b", (1, 1, 0, 1), false)[..40];
    write(&file, &(whole.clone() + half));
    let mut reader = TotalsReader::default();
    assert_eq!(read_all(&mut reader, &file), totals(11, 5));
    // Only the line that is not whole yet stays, not the room of what was read.
    assert_eq!(reader.unfinished(), half.as_bytes());
    assert!(
        reader.unfinished().capacity() < 1024,
        "{}",
        reader.unfinished().capacity()
    );
    // Also after more was added.
    append(&file, &answer("b", (1, 1, 0, 1), false)[40..]);
    append(&file, &whole);
    assert_eq!(read_all(&mut reader, &file), totals(13, 6));
    assert!(
        reader.unfinished().capacity() < 1024,
        "{}",
        reader.unfinished().capacity()
    );
}

#[test]
fn totals_read_only_what_was_added() {
    use std::io::{Seek, SeekFrom, Write};
    let file = scratch("sum-added").join("c.jsonl");
    let first = answer("a", (1, 10, 0, 5), false);
    write(&file, &first);
    let mut reader = TotalsReader::default();
    assert_eq!(read_all(&mut reader, &file), totals(11, 5));
    // What was read already is not looked at again: it could not be read now.
    let mut old = fs::OpenOptions::new().write(true).open(&file).unwrap();
    old.seek(SeekFrom::Start(0)).unwrap();
    old.write_all(&b"\"assistant\"".repeat(20)[..first.len() - 1])
        .unwrap();
    append(&file, &answer("b", (1, 1, 0, 1), false));
    assert_eq!(read_all(&mut reader, &file), totals(13, 6));
}

#[test]
fn totals_count_an_answer_across_two_steps() {
    let file = scratch("sum-across").join("c.jsonl");
    let cut = answer("b", (1, 1, 0, 1), false);
    let mut text = answer("a", (1, 10, 0, 5), false);
    // The step ends 40 bytes into the second answer.
    text.push_str(&filler(1 << 20).repeat(31));
    let room = TOTALS_STEP as usize - 40 - text.len() - filler(0).len();
    text.push_str(&filler(room));
    text.push_str(&cut);
    write(&file, &text);
    let mut reader = TotalsReader::default();
    assert!(reader.step(&file), "more is left");
    assert_eq!(reader.unfinished(), &cut.as_bytes()[..40]);
    assert_eq!(read_all(&mut reader, &file), totals(13, 6));
}

#[test]
fn totals_start_again_for_a_file_cut_in_an_unfinished_line() {
    let file = scratch("sum-cut").join("c.jsonl");
    let (first, next) = (
        answer("a", (1, 10, 0, 5), false),
        answer("b", (1, 1, 0, 1), false),
    );
    write(&file, &(first.clone() + &next[..60]));
    let mut reader = TotalsReader::default();
    assert_eq!(read_all(&mut reader, &file), totals(11, 5));
    // The same file, shorter: what was kept of the line is not put before it.
    let open = fs::OpenOptions::new().write(true).open(&file).unwrap();
    open.set_len((first.len() + 20) as u64).unwrap();
    assert_eq!(read_all(&mut reader, &file), totals(11, 5));
    assert_eq!(reader.unfinished(), &next.as_bytes()[..20]);
    append(&file, &next[20..]);
    assert_eq!(read_all(&mut reader, &file), totals(13, 6));
}

#[test]
fn totals_of_a_file_without_answers_are_none() {
    let file = scratch("sum-none").join("c.jsonl");
    write(&file, "{\"type\":\"user\"}\n");
    assert_eq!(read_all(&mut TotalsReader::default(), &file), None);
}

// ---- what is shown

fn last(tokens: u64) -> Answer {
    Answer {
        tokens: Some(tokens),
        model: Some("Opus 5.5".into()),
        effort: Some("low".into()),
    }
}

fn pct(percent: f64) -> Shown {
    shown(
        Some(&record(Some(percent), Some(100))),
        Some(SESSION),
        true,
        None,
        None,
    )
    .unwrap()
}

#[test]
fn context_row_percentage() {
    let r = record(Some(42.4), Some(100));
    let s = shown(Some(&r), Some(SESSION), true, None, None).unwrap();
    assert_eq!((s.percent, s.tokens), (Some(42), Some(100)));
    assert_eq!(s.model_words().as_deref(), Some("Opus 5.5 · medium effort"));
    assert_eq!(pct(42.5).percent, Some(43));
}

#[test]
fn context_row_tokens_only() {
    let r = record(None, Some(148_000));
    let s = shown(Some(&r), Some(SESSION), true, Some(&last(1)), None).unwrap();
    assert_eq!((s.percent, s.tokens), (None, Some(148_000)));
    // The status line has no tokens yet: the conversation file gives them.
    let r = record(None, None);
    let s = shown(Some(&r), Some(SESSION), true, Some(&last(9_000)), None).unwrap();
    assert_eq!((s.percent, s.tokens), (None, Some(9_000)));
}

#[test]
fn context_row_absent_without_data() {
    assert_eq!(shown(None, Some(SESSION), true, None, None), None);
    // A new conversation: only the model is known.
    let r = record(None, None);
    assert_eq!(shown(Some(&r), Some(SESSION), true, None, None), None);
}

#[test]
fn model_without_effort_shows_only_its_name() {
    let mut r = record(Some(5.), None);
    r.effort = None;
    // The status line says that the model has no effort: the file does not add one.
    let s = shown(Some(&r), Some(SESSION), true, Some(&last(1)), None).unwrap();
    assert_eq!(s.model_words().as_deref(), Some("Opus 5.5"));
}

#[test]
fn record_of_other_session_ignored() {
    let mut r = record(Some(90.), None);
    r.cost_usd = Some(3.);
    assert_eq!(shown(Some(&r), Some("other"), true, None, None), None);
    assert_eq!(shown(Some(&r), None, true, None, None), None);
    let s = shown(Some(&r), Some("other"), true, Some(&last(5)), None).unwrap();
    assert_eq!((s.percent, s.tokens, s.cost_usd), (None, Some(5), None));
}

#[test]
fn ended_program_clears_value() {
    let r = record(Some(90.), Some(5));
    let all = Totals {
        input: 1,
        output: 1,
    };
    assert_eq!(
        shown(Some(&r), Some(SESSION), false, Some(&last(5)), Some(all)),
        None
    );
}

#[test]
fn switch_off_shows_fallback_only() {
    // Without the connection there is no record.
    let all = Totals {
        input: 305_000,
        output: 71_000,
    };
    let s = shown(None, Some(SESSION), true, Some(&last(148_000)), Some(all)).unwrap();
    assert_eq!(
        (s.percent, s.tokens, s.cost_usd),
        (None, Some(148_000), None)
    );
    assert_eq!(s.model_words().as_deref(), Some("Opus 5.5 · low effort"));
    assert_eq!(s.totals, Some(all));
}

#[test]
fn no_cost_is_never_guessed() {
    let r = record(Some(10.), Some(5));
    let all = Totals {
        input: 1,
        output: 1,
    };
    let s = shown(Some(&r), Some(SESSION), true, None, Some(all)).unwrap();
    assert_eq!((s.cost_usd, s.totals), (None, Some(all)));
}

#[test]
fn null_percentage_after_compaction_clears_the_percentage() {
    let mut after = record(None, None);
    after.cost_usd = Some(1.);
    let s = shown(Some(&after), Some(SESSION), true, None, None).unwrap();
    assert!(pct(95.).nearly_full());
    assert!(!s.nearly_full());
    assert_eq!((s.percent, s.cost_usd), (None, Some(1.)));
}

#[test]
fn tab_mark_at_limit_only() {
    assert!(!pct(79.).nearly_full());
    assert!(pct(80.).nearly_full());
    assert!(pct(100.).nearly_full());
    assert_eq!(NEARLY_FULL, 80);
}

#[test]
fn no_mark_for_tokens_only() {
    let s = shown(None, Some(SESSION), true, Some(&last(999_000)), None).unwrap();
    assert!(!s.nearly_full());
}

#[test]
fn tokens_are_words() {
    assert_eq!(tokens_words(950), "950 tokens");
    assert_eq!(tokens_words(1), "1 token");
    assert_eq!(tokens_words(148_000), "148k tokens");
    assert_eq!(tokens_words(148_499), "148k tokens");
    assert_eq!(tokens_words(1_200_000), "1.2M tokens");
    assert_eq!(count_words(999), "999");
    assert_eq!(count_words(142_000), "142k");
}

#[test]
fn cost_words_are_an_estimate() {
    assert_eq!(cost_words(4.8), "About $4.80");
    assert_eq!(cost_words(13.204), "About $13.20");
    assert_eq!(cost_words(0.004), "Under $0.01");
    assert_eq!(cost_words(0.005), "About $0.01");
}

// ---- the thread that reads

/// Puts a model into what [`answer`] makes.
const NO_MODEL: &str = r#""message":{"#;
const MODEL: &str = r#""effort":"high","message":{"model":"claude-opus-5-5","#;

/// Looks at one conversation file, and gives its answer whenever it changes.
fn look_at(label: &str, content: &str) -> (PathBuf, Worker, impl Fn() -> Option<Answer>) {
    let projects = scratch(label).join("projects");
    let talk = projects.join(format!("-work/{SESSION}.jsonl"));
    write(&talk, content);
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = Worker::start(None, Duration::from_millis(20), move |found| {
        let _ = tx.send(found);
    });
    worker.want(vec![Want {
        tab_id: TAB.into(),
        session_id: SESSION.into(),
        projects,
        inspected: true,
        shown: true,
    }]);
    let next = move || {
        let mut found: Found = rx.recv_timeout(Duration::from_secs(20)).unwrap();
        found.remove(TAB).unwrap().answer
    };
    (talk, worker, next)
}

/// A line of the user that fills more than `bytes`.
fn long_line(bytes: usize) -> String {
    format!("{{\"type\":\"user\",\"x\":\"{}\"}}\n", "y".repeat(bytes))
}

#[test]
fn reading_sees_a_compaction_before_a_long_line() {
    let of = |id: &str, tokens| answer(id, (tokens, 0, 0, 1), false).replace(NO_MODEL, MODEL);
    let known = |tokens| {
        Some(Answer {
            tokens,
            model: Some("Opus 5.5".into()),
            effort: Some("high".into()),
        })
    };
    let (talk, _worker, next) = look_at("compact-long", &of("a", 111));
    assert_eq!(next(), known(Some(111)));
    // Both arrive between two looks, and only the long line is in the tail.
    append(
        &talk,
        &format!("{COMPACTED}\n{}", long_line(TAIL_LIMIT as usize)),
    );
    assert_eq!(next(), known(None));
    append(&talk, &of("b", 9));
    assert_eq!(next(), known(Some(9)));
    // The reader of all lines gives up at such a line: nobody knows any more.
    append(&talk, &long_line(LINE_LIMIT));
    assert_eq!(next(), known(None));
}

#[test]
fn reading_finds_the_answer_before_a_long_line() {
    let content = answer("a", (111, 0, 0, 1), false) + &long_line(TAIL_LIMIT as usize);
    let (_, _worker, next) = look_at("answer-long", &content);
    assert_eq!(next().and_then(|answer| answer.tokens), Some(111));
}

/// The effort of a tab that nobody inspects is needed to resume it (#384).
/// Without a status the conversation file says it, and no totals are read.
#[test]
fn a_tab_that_is_not_inspected_and_has_no_status_has_its_last_answer() {
    let data = scratch("effort");
    let projects = data.join("projects");
    write(
        projects.join(format!("-work/{SESSION}.jsonl")),
        &answer("a", (1, 10, 100, 5), false).replace(NO_MODEL, MODEL),
    );
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = Worker::start(Some(data), Duration::from_millis(20), move |found| {
        let _ = tx.send(found);
    });
    worker.want(vec![Want {
        tab_id: TAB.into(),
        session_id: SESSION.into(),
        projects,
        inspected: false,
        shown: true,
    }]);
    let found: Found = rx.recv_timeout(Duration::from_secs(20)).unwrap();
    let answer = found[TAB].answer.clone().expect("the answer");
    assert_eq!(answer.effort.as_deref(), Some("high"));
    assert_eq!(found[TAB].totals, None);
}

const UNSEEN: &str = "1c0a9d6f-3e68-4f1b-8e7f-4b2d8c9f5a21";

/// What a resume needs of a tab in a workspace that is not shown.
fn of_unseen(found: &Found) -> (Option<Record>, Option<Answer>) {
    let usage = &found[UNSEEN];
    assert_eq!(usage.totals, None);
    (usage.record.clone(), usage.answer.clone())
}

/// A tab that nobody sees reports only what a resume needs (#384). `write`
/// puts `tokens` and `effort` where the reader finds them for it. Each change
/// is followed by one of a tab that is seen, which is read first: a report with
/// that one was made after the change was there, and no other report comes.
fn reports_only_the_effort(label: &str, write: impl Fn(&Path, u64, &str)) {
    let data = scratch(label);
    let projects = data.join("projects");
    let seen = |n: u64| write_record(&data, TAB, &record(Some(1.), Some(n))).unwrap();
    seen(1);
    write(&data, 10, "medium");
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = Worker::start(Some(data.clone()), Duration::from_millis(5), move |found| {
        let _ = tx.send(found);
    });
    let want = |tab: &str, shown| Want {
        tab_id: tab.into(),
        session_id: SESSION.into(),
        projects: projects.clone(),
        inspected: false,
        shown,
    };
    worker.want(vec![want(TAB, true), want(UNSEEN, false)]);
    let next = || -> Found { rx.recv_timeout(Duration::from_secs(20)).unwrap() };
    let seen_tokens = |found: &Found| found[TAB].record.as_ref().unwrap().tokens;
    let first = of_unseen(&next());
    for n in 2..12 {
        write(&data, 10 + n, "medium");
        seen(n);
        let found = next();
        assert_eq!(seen_tokens(&found), Some(n), "a report for the unseen tab");
        assert_eq!(of_unseen(&found), first);
    }
    // Its effort is reported.
    write(&data, 99, "low");
    let changed = of_unseen(&next());
    assert_ne!(changed, first);
    // Once its workspace is shown and the Inspector shows it, everything is
    // there at once.
    let inspected = Want {
        inspected: true,
        ..want(UNSEEN, true)
    };
    worker.want(vec![want(TAB, true), inspected]);
    let found = next();
    let usage = &found[UNSEEN];
    let tokens = usage.record.as_ref().and_then(|r| r.tokens);
    let tokens = tokens.or_else(|| usage.answer.as_ref().and_then(|a| a.tokens));
    assert!(tokens.is_some(), "{usage:?}");
}

#[test]
fn a_record_of_a_tab_that_is_not_shown_reports_only_its_effort() {
    reports_only_the_effort("unseen-record", |data, tokens, effort| {
        let mut record = record(Some(tokens as f64), Some(tokens));
        record.effort = Some(effort.into());
        record.cost_usd = Some(tokens as f64);
        write_record(data, UNSEEN, &record).unwrap();
    });
}

#[test]
fn a_conversation_of_a_tab_that_is_not_shown_reports_only_its_effort() {
    reports_only_the_effort("unseen-talk", |data, tokens, effort| {
        let line = answer("a", (1, 10, tokens, 5), false)
            .replace(NO_MODEL, MODEL)
            .replace("high", effort);
        let talk = data.join(format!("projects/-work/{SESSION}.jsonl"));
        // In one step: a reader must not find half a line.
        write(data.join("talk.tmp"), &line);
        fs::create_dir_all(talk.parent().unwrap()).unwrap();
        fs::rename(data.join("talk.tmp"), talk).unwrap();
    });
}

#[test]
fn reading_runs_off_the_ui_thread_and_says_only_changes() {
    use std::sync::mpsc;
    let data = scratch("worker");
    let projects = data.join("projects");
    let talk = projects.join(format!("-work/{SESSION}.jsonl"));
    write(
        &talk,
        &answer("a", (1, 10, 100, 5), false).replace(NO_MODEL, MODEL),
    );
    write_record(&data, TAB, &record(Some(50.), Some(9))).unwrap();
    let (tx, rx) = mpsc::channel();
    let me = std::thread::current().id();
    let worker = Worker::start(
        Some(data.clone()),
        Duration::from_millis(20),
        move |found| {
            assert_ne!(std::thread::current().id(), me);
            let _ = tx.send(found);
        },
    );
    let want = |inspected| Want {
        tab_id: TAB.into(),
        session_id: SESSION.into(),
        projects: projects.clone(),
        inspected,
        shown: true,
    };
    let next = || rx.recv_timeout(Duration::from_secs(20)).unwrap();
    // Not inspected: the record, and nothing of the conversation file.
    worker.want(vec![want(false)]);
    let found = next();
    assert_eq!(found[TAB].record, Some(record(Some(50.), Some(9))));
    assert_eq!((&found[TAB].answer, found[TAB].totals), (&None, None));
    worker.want(vec![want(true)]);
    let found = next();
    let tokens = |found: &Found| -> Option<u64> { found[TAB].answer.clone()?.tokens };
    assert_eq!(tokens(&found), Some(111));
    assert_eq!(found[TAB].totals, totals(11, 5));
    assert!(
        rx.recv_timeout(Duration::from_millis(200)).is_err(),
        "nothing changed"
    );
    append(
        &talk,
        &answer("b", (1, 1, 0, 1), false).replace(NO_MODEL, MODEL),
    );
    assert_eq!(next()[TAB].totals, totals(13, 6));
    // A long line after the last answer pushes it out of the part that is read.
    let long = format!(
        "{{\"type\":\"user\",\"x\":\"{}\"}}\n",
        "y".repeat(TAIL_LIMIT as usize)
    );
    append(&talk, &(long + &answer("s", (1, 0, 0, 0), true)));
    assert!(
        rx.recv_timeout(Duration::from_millis(400)).is_err(),
        "the answer is still known"
    );
    append(&talk, &format!("{COMPACTED}\n"));
    let found = next();
    assert_eq!(tokens(&found), None);
    let answer = found[TAB].answer.clone().expect("the model is known");
    assert_eq!(answer.model.as_deref(), Some("Opus 5.5"));
    // The same values at another time are no change.
    let mut later = record(Some(50.), Some(9));
    later.written_at += 60;
    write_record(&data, TAB, &later).unwrap();
    assert!(
        rx.recv_timeout(Duration::from_millis(400)).is_err(),
        "only the time is new"
    );
    worker.forget(TAB.into());
    assert_eq!(next()[TAB].record, None);
    assert_eq!(read_record(&data, TAB), None);
    worker.want(Vec::new());
    assert!(next().is_empty());
}

/// What was in the file at the first look is not new (#384). Also not what came
/// while a record said the effort, when the record is gone.
#[test]
fn only_an_answer_that_comes_later_is_fresh() {
    let data = scratch("fresh");
    let projects = data.join("projects");
    let talk = projects.join(format!("-work/{SESSION}.jsonl"));
    let answers = |ids: &[&str]| {
        let lines: String = ids
            .iter()
            .map(|id| answer(id, (1, 10, 100, 5), false).replace(NO_MODEL, MODEL))
            .collect();
        write(data.join("talk.tmp"), &lines);
        fs::create_dir_all(talk.parent().unwrap()).unwrap();
        fs::rename(data.join("talk.tmp"), &talk).unwrap();
    };
    answers(&["a"]);
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = Worker::start(Some(data.clone()), Duration::from_millis(5), move |found| {
        let _ = tx.send(found);
    });
    worker.want(vec![Want {
        tab_id: TAB.into(),
        session_id: SESSION.into(),
        projects,
        inspected: false,
        shown: true,
    }]);
    let next = |ready: &dyn Fn(&Usage) -> bool| loop {
        let mut found: Found = rx.recv_timeout(Duration::from_secs(20)).unwrap();
        let usage = found.remove(TAB).unwrap();
        if ready(&usage) {
            return usage;
        }
    };
    assert!(!next(&|_| true).fresh);
    answers(&["a", "b"]);
    assert!(next(&|_| true).fresh);
    write_record(&data, TAB, &record(Some(1.), Some(1))).unwrap();
    assert!(!next(&|usage| usage.record.is_some()).fresh);
    answers(&["a", "b", "c"]);
    fs::remove_file(record_dir(&data).join(format!("{TAB}.json"))).unwrap();
    let usage = next(&|usage| usage.record.is_none() && usage.answer.is_some());
    assert!(!usage.fresh, "{usage:?}");
    answers(&["a", "b", "c", "d"]);
    assert!(next(&|_| true).fresh);
}
