//! No name value is written outside `src/names.rs`: a rename changes one file.
use std::path::Path;

/// The string literals of the program code of `source`: comments and
/// `#[cfg(test)]` items are left out. Each comes with its line and the code
/// just before it.
fn literals(source: &str) -> Vec<(usize, String, String)> {
    let text: Vec<char> = source.chars().collect();
    let mut found = Vec::new();
    let (mut at, mut line, mut depth) = (0, 1, 0usize);
    // The depth at which a `#[cfg(test)]` item began.
    let mut test: Option<usize> = None;
    let mut code = String::new();
    while at < text.len() {
        let c = text[at];
        let next = text.get(at + 1).copied().unwrap_or(' ');
        if c == '/' && next == '/' {
            while at < text.len() && text[at] != '\n' {
                at += 1;
            }
            continue;
        }
        if c == '/' && next == '*' {
            while at + 1 < text.len() && !(text[at] == '*' && text[at + 1] == '/') {
                line += usize::from(text[at] == '\n');
                at += 1;
            }
            at += 2;
            continue;
        }
        let word_before = at > 0 && (text[at - 1].is_alphanumeric() || text[at - 1] == '_');
        let hashes = text[at + 1..].iter().take_while(|&&c| c == '#').count();
        let raw = c == 'r' && !word_before && text.get(at + 1 + hashes) == Some(&'"');
        if c == '"' || raw {
            let start = line;
            let mut value = String::new();
            at += if raw { hashes + 2 } else { 1 };
            while at < text.len() {
                if text[at] == '"'
                    && (!raw || text[at + 1..].iter().take(hashes).all(|&c| c == '#'))
                {
                    at += if raw { hashes + 1 } else { 1 };
                    break;
                }
                if text[at] == '\\' && !raw {
                    value.push(text[at]);
                    at += 1;
                }
                line += usize::from(text[at] == '\n');
                value.push(text[at]);
                at += 1;
            }
            if test.is_none() {
                found.push((start, value, code.trim_end().to_owned()));
            }
            continue;
        }
        // A char literal, so that `'"'` and `'{'` are not read as code.
        if c == '\'' && (next == '\\' || text.get(at + 2) == Some(&'\'')) {
            at += 2;
            while at < text.len() && text[at] != '\'' {
                at += 1;
            }
            at += 1;
            continue;
        }
        line += usize::from(c == '\n');
        code.push(c);
        if code.ends_with("#[cfg(test)]") && test.is_none() {
            test = Some(depth);
        }
        match c {
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if test == Some(depth) {
                    test = None;
                }
            }
            ';' if test == Some(depth) => test = None,
            _ => {}
        }
        at += 1;
    }
    found
}

/// MCP tool names and protocol fields (`rusterm_…`, `rustermd_protocol`) are
/// written where they are defined.
fn without_identifiers(value: &str) -> String {
    let mut rest = value.to_lowercase();
    for prefix in ["rusterm_", "rustermd_"] {
        rest = rest.replace(prefix, "");
    }
    rest
}

fn check(dir: &Path, wrong: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            check(&path, wrong);
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if name == "names.rs" || name.ends_with("_tests.rs") || !name.ends_with(".rs") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        for (line, value, before) in literals(&source) {
            // Thread names are internal.
            if !before.ends_with(".name(") && without_identifiers(&value).contains("rusterm") {
                wrong.push(format!("{}:{line}: {value:?}", path.display()));
            }
        }
    }
}

#[test]
fn the_scan_reads_code_and_skips_comments_and_tests() {
    let source = "// \"no\"\nfn f() { g('\"', \"a\") }\n#[cfg(test)]\nmod t { const X: &str = \"b\"; }\n#[cfg(test)]\nuse x;\nconst Y: &str = r#\"c\"d\"#;";
    let values: Vec<String> = literals(source).into_iter().map(|l| l.1).collect();
    assert_eq!(values, ["a", "c\"d"]);
}

#[test]
fn every_name_value_is_in_the_names_module() {
    let mut wrong = Vec::new();
    check(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut wrong,
    );
    wrong.sort();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The files that are about the old app: they read, move or try its
/// installation, or test that. `names.rs` holds both sets of names.
const ABOUT_THE_OLD_APP: [&str; 22] = [
    "scripts/rename-code.py",
    // Saves the records of a rush daemon that the old app started.
    "scripts/rush-migrate.py",
    "scripts/try-rename.sh",
    "src/move_in.rs",
    "src/move_view.rs",
    "src/move_view_tests.rs",
    "src/names.rs",
    "src/old_install.rs",
    "src/old_rush.rs",
    "src/old_rush_tests.rs",
    "src/resume_guard_tests.rs",
    "tests/fixtures/rename/",
    "tests/move_in.rs",
    "tests/names.rs",
    "tests/old_install.rs",
    "tests/rename_code.rs",
    "tests/rename_compare.rs",
    "tests/rename_recordings.rs",
    "tests/rename_rush.rs",
    "tests/rename_standin.rs",
    "tests/rename_trial.rs",
    // The trial of the move from the old app.
    "tests/trial_move.rs",
];

/// What other files may say: a file and the words in it.
const ALLOWED: &[(&str, &str)] = &[
    // The certificate keeps its name: it also signs rush.
    ("scripts/bundle-app.sh", SIGNING_IDENTITY),
    ("scripts/create-signing-identity.sh", SIGNING_IDENTITY),
    ("scripts/names.sh", SIGNING_IDENTITY),
    ("tests/bundle_names.rs", SIGNING_IDENTITY),
    ("tests/bundle_signing.rs", SIGNING_IDENTITY),
    ("tests/signing_setup.rs", SIGNING_IDENTITY),
    // The history: a design system, a session, and a mistake of old versions.
    ("src/dialog.rs", "Hangar Material: Quit"),
    ("src/look.rs", "design system \"Hangar"),
    ("src/processes.rs", "changed by hangar:console"),
    ("src/resume_once.rs", "an older Hangar could save"),
    // The refusal of the move, a build of the old name, and old tabs.
    ("src/cli.rs", "Refusal::HangarRuns"),
    ("src/restart.rs", "\"hangard_protocol\""),
    ("src/rush_bridge.rs", "/tmp/hangar-rush-501/shims"),
    ("src/rush_bridge.rs", "Support/hangar"),
    ("src/rush_bridge.rs", "/Users/a/.hangar"),
    ("src/rush_bridge.rs", "/Users/a/hangar/bin"),
    ("src/rush_bridge.rs", "\"HANGAR_\""),
    // The rush folder of the old app, and a folder of the user with the word.
    ("src/rush_bridge.rs", "\"/tmp/hangar-rush-501\","),
    ("src/rush_bridge.rs", "/Users/a/work/hangar/rush"),
    // Models a tab of the old app and an installation of it, beside Rusterm.
    ("tests/beside_old_app.rs", "Support/hangar/rush"),
    ("tests/beside_old_app.rs", "contains(\"Support/hangar\")"),
    ("tests/beside_old_app.rs", "\"HANGAR_SESSION_ID\""),
    ("tests/beside_old_app.rs", "\"HANGAR_SOCKET\""),
    ("tests/beside_old_app.rs", "\"HANGAR_WORKSPACE\""),
    ("tests/beside_old_app.rs", "\"HANGAR_AGENT_BRIEF\""),
    ("tests/beside_old_app.rs", "\"HANGAR_ANYTHING_ELSE\""),
    ("tests/beside_old_app.rs", "starts_with(\"HANGAR_\")"),
    (
        "tests/beside_old_app.rs",
        "(\"Hangar\", \"hangar\"), (\"Hangar Preview\", \"hangar-preview\")",
    ),
    ("tests/beside_old_app.rs", "\".hangar/profiles/"),
    ("tests/beside_old_app.rs", "alias h=hangar"),
    ("tests/beside_old_app.rs", "[mcp_servers.hangar]"),
    ("tests/beside_old_app.rs", "contains(\"hangar\")"),
];
const SIGNING_IDENTITY: &str = "Hangar Local Signing";

/// Whether `line` of `file` still has the old name beside what it may say.
fn has_old_name(file: &str, line: &str) -> bool {
    let mut rest = line.to_owned();
    for (_, words) in ALLOWED.iter().filter(|(allowed, _)| *allowed == file) {
        rest = rest.replace(words, "");
    }
    rest.to_lowercase().contains("hangar")
}

#[test]
fn a_test_beside_the_old_app_may_say_only_what_it_models() {
    let file = "tests/beside_old_app.rs";
    for line in [
        r#".env("HANGAR_SOMETHING_NEW", "x")"#,
        r#"home.join("Library/Application Support/hangar-preview/rush")"#,
    ] {
        assert!(has_old_name(file, line), "{line}");
    }
}

/// The other lines of the tree that have the old name.
fn old_names(root: &Path, dir: &str, wrong: &mut Vec<String>) {
    let path = root.join(dir);
    if path.is_dir() {
        let mut inside: Vec<String> = std::fs::read_dir(&path)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        inside.sort();
        for name in inside {
            old_names(root, &format!("{dir}/{name}"), wrong);
        }
        return;
    }
    if ABOUT_THE_OLD_APP.iter().any(|about| dir.starts_with(about)) {
        return;
    }
    // A picture or a font has no names.
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    for (at, line) in text.lines().enumerate() {
        if has_old_name(dir, line) {
            wrong.push(format!("{dir}:{}: {}", at + 1, line.trim()));
        }
    }
}

/// The files outside `src/` that are compiled into the program as text: what
/// the program says to agents.
fn texts_in_the_program(dir: &Path) -> std::collections::BTreeSet<String> {
    let mut found = std::collections::BTreeSet::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(texts_in_the_program(&path));
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap_or_default();
        for rest in source.split("include_str!(\"").skip(1) {
            let name = rest.split('"').next().unwrap();
            found.insert(name.trim_start_matches("../").to_owned());
        }
    }
    found
}

/// The rename is complete, also in comments (docs/rename.md, 2.7).
#[test]
fn the_old_name_is_only_where_the_old_app_is_meant() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut wrong = Vec::new();
    for top in [
        ".github",
        "Cargo.lock",
        "Cargo.toml",
        "build.rs",
        "rush.pair",
        "scripts",
        "src",
        "tests",
    ] {
        old_names(root, top, &mut wrong);
    }
    let texts = texts_in_the_program(&root.join("src"));
    assert!(texts.contains("docs/agent-guide.md"), "{texts:?}");
    for text in texts {
        old_names(root, &text, &mut wrong);
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    for (file, words) in ALLOWED {
        let text = std::fs::read_to_string(root.join(file)).unwrap();
        assert!(text.contains(words), "{file} no longer says {words:?}");
    }
}

/// The version, the rush build and the names belong together: rush 0.7.1 is
/// the first one that reads the new variables.
#[test]
fn the_version_the_rush_build_and_the_names_changed_together() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let read = |name: &str| std::fs::read_to_string(root.join(name)).unwrap();
    assert_eq!(rusterm::names::CURRENT, rusterm::names::NEW);
    assert_eq!(env!("CARGO_PKG_VERSION"), "0.7.1");
    let pair = read("rush.pair");
    assert!(pair.contains("\ntag=v0.7.1\n"), "{pair}");
    assert!(
        pair.contains("\ncommit=5890618e1fb2d7e28111c982e9f234eac0a18b2f\n"),
        "{pair}"
    );
    assert!(read("scripts/names.sh").contains("NAMES_BUILT_PROGRAM=\"rusterm\""));
}
