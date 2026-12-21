//! `scripts/rename-code.py`, the script of Rename 8 (docs/rename.md, section 7).
//! It runs on a small tree of its own and never on this repository.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const MANIFEST: &str = "[package]\nname = \"hangar\"\nversion = \"0.6.2\"\n\n[dependencies]\n";
const LOCK: &str = "# Generated\nversion = 4\n\n[[package]]\nname = \"alpha\"\nversion = \"1.0.0\"\n\n\
                    [[package]]\nname = \"hangar\"\nversion = \"0.6.2\"\ndependencies = [\n \"alpha\",\n]\n\n\
                    [[package]]\nname = \"libc\"\nversion = \"0.2.0\"\n";

struct Tree(PathBuf);

impl Tree {
    fn new(tag: &str, files: &[(&str, &str)]) -> Self {
        let root = std::env::temp_dir().join(format!("rename-code-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let tree = Self(root);
        tree.write("Cargo.toml", MANIFEST);
        tree.write("Cargo.lock", LOCK);
        for (name, text) in files {
            tree.write(name, text);
        }
        tree
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.0.join(name)).unwrap()
    }

    fn run(&self) -> Output {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/rename-code.py");
        Command::new("/usr/bin/python3")
            .arg("-B")
            .arg(script)
            .arg("--no-fmt")
            .arg(&self.0)
            .output()
            .expect("run python3")
    }

    fn renamed(&self) -> String {
        let out = self.run();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    /// The script refuses, names `why`, and leaves every file as it was.
    fn refused(&self, name: &str, why: &str) {
        let before = self.read(name);
        let out = self.run();
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{err}");
        assert!(err.contains(why) && err.contains(name), "{err}");
        assert_eq!(self.read(name), before);
        assert_eq!(self.read("Cargo.toml"), MANIFEST);
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// What the script makes of one file.
fn becomes(tag: &str, name: &str, before: &str, after: &str) {
    let tree = Tree::new(tag, &[(name, before)]);
    tree.renamed();
    assert_eq!(tree.read(name), after);
}

#[test]
fn identifiers_change_in_each_form() {
    becomes(
        "identifiers",
        "src/lib.rs",
        "use hangar::x;\nstruct Hangar;\nconst HANGAR: u8 = 1;\nfn a_tab_of_hangard(hangar: &Hangar) { hangar.go(); }\n",
        "use rusterm::x;\nstruct Rusterm;\nconst RUSTERM: u8 = 1;\nfn a_tab_of_rustermd(rusterm: &Rusterm) { rusterm.go(); }\n",
    );
}

#[test]
fn values_stay() {
    let text = concat!(
        "const A: &str = \"hangar\";\n",
        "const B: &str = r#\"{\"hangard_protocol\":2, \"x\":\"Hangar\"}\"#;\n",
        "const C: &[u8] = b\"/tmp/hangar-pty\";\n",
        "const D: &str = env!(\"CARGO_BIN_EXE_hangar\");\n",
        "const E: &str = \"a \\\" hangar // no comment\";\n",
        "const F: char = '\"'; const G: &str = \"hangar_open_tab\";\n",
    );
    becomes("values", "src/lib.rs", text, text);
}

#[test]
fn a_format_string_follows_its_variable() {
    let tree = Tree::new(
        "format",
        &[(
            "src/lib.rs",
            "fn f(hangar: u8) { println!(\"hangar {hangar} {hangar:?} {{hangar}} {other}\"); }\n",
        )],
    );
    let printed = tree.renamed();
    assert_eq!(
        tree.read("src/lib.rs"),
        "fn f(rusterm: u8) { println!(\"hangar {rusterm} {rusterm:?} {{hangar}} {other}\"); }\n"
    );
    assert!(
        printed.contains("src/lib.rs:1: string"),
        "each changed string is printed: {printed}"
    );
}

#[test]
fn braces_around_a_name_that_is_no_variable_stay() {
    let text = "const URL: &str = \"https://x/{hangar}\";\n";
    becomes("braces", "src/lib.rs", text, text);
}

#[test]
fn the_path_of_a_renamed_test_in_a_string_follows_it() {
    becomes(
        "testpath",
        "src/lib.rs",
        "fn a_worker_of_hangard() { run(\"tests::a_worker_of_hangard\", \"a::hangar_other\"); }\n",
        "fn a_worker_of_rustermd() { run(\"tests::a_worker_of_rustermd\", \"a::hangar_other\"); }\n",
    );
}

#[test]
fn comments_change_words_and_keep_values() {
    becomes(
        "comments",
        "src/lib.rs",
        "//! Hangar starts hangard, and hangar waits. See [`Hangar`] and `is_hangar_shims`.\n\
         /* Hangar's /* hangard */ */\n\
         // `hangar tty`, HANGAR_SOCKET, /tmp/hangar-ctl-<uid>.sock, Hangar.app, `hangar_open_tab`, hangar-preview\n\
         // Hangar 0.6.2, hangard 0.3.0, an old hangard and an old Hangar stay.\n\
         // https://github.com/chrischeng-c4/hangar/issues/1\n\
         fn is_hangar_shims() {}\nstruct Hangar;\n",
        "//! Rusterm starts rustermd, and rusterm waits. See [`Rusterm`] and `is_rusterm_shims`.\n\
         /* Rusterm's /* rustermd */ */\n\
         // `hangar tty`, HANGAR_SOCKET, /tmp/hangar-ctl-<uid>.sock, Hangar.app, `hangar_open_tab`, hangar-preview\n\
         // Hangar 0.6.2, hangard 0.3.0, an old hangard and an old Hangar stay.\n\
         // https://github.com/chrischeng-c4/hangar/issues/1\n\
         fn is_rusterm_shims() {}\nstruct Rusterm;\n",
    );
}

#[test]
fn a_file_of_the_old_installation_keeps_the_old_app() {
    let tree = Tree::new(
        "old",
        &[
            (
                "tests/move_in.rs",
                "// Hangar was opened.\nuse hangar::a;\nfn open_hangar() { let hangar = 1; hangar::b(hangar); Refusal::HangarRuns; }\n",
            ),
            (
                "src/cli.rs",
                "fn f(r: Refusal) { matches!(r, Refusal::HangarRuns); hangar_main(); }\n",
            ),
        ],
    );
    tree.renamed();
    assert_eq!(
        tree.read("tests/move_in.rs"),
        "// Hangar was opened.\nuse rusterm::a;\nfn open_hangar() { let hangar = 1; rusterm::b(hangar); Refusal::HangarRuns; }\n"
    );
    assert_eq!(
        tree.read("src/cli.rs"),
        "fn f(r: Refusal) { matches!(r, Refusal::HangarRuns); rusterm_main(); }\n"
    );
}

#[test]
fn the_window_in_a_file_of_the_move_changes() {
    becomes(
        "window",
        "src/move_view.rs",
        "use crate::Hangar;\nfn show(hangar: &mut Hangar) { hangar.old_hangard(); }\n",
        "use crate::Rusterm;\nfn show(rusterm: &mut Rusterm) { rusterm.old_hangard(); }\n",
    );
}

#[test]
fn a_field_that_is_written_to_a_file_is_refused() {
    let tree = Tree::new(
        "serde",
        &[(
            "src/store.rs",
            "#[derive(Clone, Serialize)]\nstruct Saved { hangard: u32 }\n",
        )],
    );
    tree.refused("src/store.rs", "hangard");
}

#[test]
fn a_new_name_that_exists_already_is_refused() {
    let tree = Tree::new(
        "taken",
        &[
            ("src/a.rs", "struct Hangar;\n"),
            ("src/b.rs", "fn f() { let rusterm = 1; let hangar = 2; }\n"),
        ],
    );
    tree.refused("src/b.rs", "rusterm");
    assert_eq!(tree.read("src/a.rs"), "struct Hangar;\n");
}

#[test]
fn the_package_changes_and_the_program_keeps_its_name() {
    let tree = Tree::new("cargo", &[("tests/hangar_ui.rs", "use hangar::x;\n")]);
    tree.renamed();
    let manifest = tree.read("Cargo.toml");
    assert!(manifest.starts_with(
        "[package]\nname = \"rusterm\"\nversion = \"0.6.2\"\n\n\
         # The program gets its new name in Rename 9 (docs/rename.md).\n\
         [[bin]]\nname = \"hangar\"\npath = \"src/main.rs\"\n\n[dependencies]\n"
    ));
    // Cargo keeps the packages in the order of their names.
    let lock = tree.read("Cargo.lock");
    assert!(!lock.contains("hangar"), "{lock}");
    assert!(
        lock.find("\"libc\"") < lock.find("\"rusterm\""),
        "the lock file is not sorted: {lock}"
    );
    assert!(lock.starts_with("# Generated\nversion = 4\n\n[[package]]\nname = \"alpha\""));
    assert!(!tree.0.join("tests/hangar_ui.rs").exists());
    assert_eq!(tree.read("tests/rusterm_ui.rs"), "use rusterm::x;\n");
}

#[test]
fn a_second_run_changes_nothing() {
    let tree = Tree::new(
        "twice",
        &[
            ("src/lib.rs", "// Hangar\nstruct Hangar; // `hangar tab`\n"),
            ("src/move_in.rs", "// Hangar\nfn open_hangar() {}\n"),
        ],
    );
    tree.renamed();
    let once: Vec<String> = ["src/lib.rs", "src/move_in.rs", "Cargo.toml", "Cargo.lock"]
        .map(|name| tree.read(name))
        .to_vec();
    tree.renamed();
    let twice: Vec<String> = ["src/lib.rs", "src/move_in.rs", "Cargo.toml", "Cargo.lock"]
        .map(|name| tree.read(name))
        .to_vec();
    assert_eq!(once, twice);
}

#[test]
fn lifetimes_characters_and_raw_names_are_read_right() {
    becomes(
        "tokens",
        "src/lib.rs",
        "fn f<'a>(x: &'a str) -> char { let _ = ('\\'', b'\"', '\\u{1F600}', br##\"hangar \"# \"##); hangar(x) }\n",
        "fn f<'a>(x: &'a str) -> char { let _ = ('\\'', b'\"', '\\u{1F600}', br##\"hangar \"# \"##); rusterm(x) }\n",
    );
}

#[test]
fn a_comment_keeps_a_name_that_is_also_a_value() {
    becomes(
        "value-in-comment",
        "src/lib.rs",
        "// The field `hangard_protocol` and the function `ask_hangard`.\n\
         fn ask_hangard(hangard_protocol: u32) { json[\"hangard_protocol\"] = hangard_protocol; }\n",
        "// The field `hangard_protocol` and the function `ask_rustermd`.\n\
         fn ask_rustermd(rustermd_protocol: u32) { json[\"hangard_protocol\"] = rustermd_protocol; }\n",
    );
}

// ----- The points of the first review ----------------------------------------

#[test]
fn a_source_for_the_old_app_below_fixtures_stays() {
    // scripts/try-rename.sh builds it inside a clone of 0.6.2.
    let text = "use hangar::Launch;\nstruct Hangar;\n// Hangar\n";
    becomes("fixtures", "tests/fixtures/rename/w.rs", text, text);
}

#[test]
fn every_written_name_is_refused() {
    for (tag, text) in [
        ("w1", "#[derive(Serialize)]\nenum E { Hangar = 1, Other = 2 }\n"),
        ("w2", "#[derive(Serialize)]\nstruct S<F: Fn(u8) -> u8> { hangard: u32, f: F }\n"),
        ("w3", "#[derive(Debug, serde::Deserialize)]\npub struct S { #[serde(default)] pub hangard: u32 }\n"),
        ("w4", "#[derive(Deserialize)]\nenum E { A, HangardGone(u8) }\n"),
        ("w5", "#[derive(Serialize)]\nstruct S<T> where T: Fn(u8) { a: T, pub(crate) hangard: u8 }\n"),
        ("w6", "#[derive(Serialize)]\nstruct S { a: A }\n#[derive(Serialize)]\nenum E { A { hangard: u8 } }\n"),
    ] {
        Tree::new(tag, &[("src/x.rs", text)]).refused("src/x.rs", "written to a file");
    }
}

#[test]
fn a_type_that_is_not_written_changes_and_its_names_are_printed() {
    let tree = Tree::new(
        "printed",
        &[(
            "src/x.rs",
            "use serde::Serialize;\n#[derive(Debug)]\nenum E { HangarRuns, B }\nstruct S { hangard: u8 }\n",
        )],
    );
    let printed = tree.renamed();
    assert_eq!(
        tree.read("src/x.rs"),
        "use serde::Serialize;\n#[derive(Debug)]\nenum E { RustermRuns, B }\nstruct S { rustermd: u8 }\n"
    );
    assert!(
        printed.contains("src/x.rs:3: field or variant HangarRuns"),
        "{printed}"
    );
    assert!(
        printed.contains("src/x.rs:4: field or variant hangard"),
        "{printed}"
    );
}

#[test]
fn the_window_is_known_by_its_type_with_a_path_too() {
    becomes(
        "window-path",
        "src/move_view.rs",
        "fn arrive(hangar: &mut crate::Hangar) { hangar.go(); f(\"{hangar}\"); }\n",
        "fn arrive(rusterm: &mut crate::Rusterm) { rusterm.go(); f(\"{rusterm}\"); }\n",
    );
}

#[test]
fn each_file_of_the_old_installation_is_known() {
    for name in [
        "src/old_install.rs",
        "src/old_rush.rs",
        "tests/old_install.rs",
        "src/move_in.rs",
    ] {
        becomes(
            "old-files",
            name,
            "// Hangar, see hangar::a\nfn find_hangar() { let hangar = 1; f(\"{hangar}\"); hangar::a(); }\n",
            "// Hangar, see rusterm::a\nfn find_hangar() { let hangar = 1; f(\"{hangar}\"); rusterm::a(); }\n",
        );
    }
}

#[test]
fn folders_below_src_and_the_build_script_are_read() {
    let tree = Tree::new(
        "folders",
        &[
            ("src/hive/a/b.rs", "struct Hangar;\n"),
            ("build.rs", "fn hangar_revision() {}\n"),
            ("tests/support/mod.rs", "use hangar::x;\n"),
        ],
    );
    tree.renamed();
    assert_eq!(tree.read("src/hive/a/b.rs"), "struct Rusterm;\n");
    assert_eq!(tree.read("build.rs"), "fn rusterm_revision() {}\n");
    assert_eq!(tree.read("tests/support/mod.rs"), "use rusterm::x;\n");
}

#[test]
fn a_comment_keeps_visible_text_and_product_names() {
    becomes(
        "visible",
        "src/lib.rs",
        "/// The press of a \"Restart Hangar\" button, `hangard • live`, `Hangar Material: Quit\n\
         /// & Daemon`. The Hangar Preview bundle, a Cargo.toml named hangar, \"Hangar\n\
         /// Material\" is the design system. But Hangar goes on.\n\
         fn f() {}\n",
        "/// The press of a \"Restart Hangar\" button, `hangard • live`, `Hangar Material: Quit\n\
         /// & Daemon`. The Hangar Preview bundle, a Cargo.toml named hangar, \"Hangar\n\
         /// Material\" is the design system. But Rusterm goes on.\n\
         fn f() {}\n",
    );
}

#[test]
fn a_comment_about_an_older_app_stays() {
    becomes(
        "older",
        "src/lib.rs",
        "// The old `hangard` stops, an older Hangar, the previous hangard, an old [`Hangar`].\n// A bold Hangar, an old\n// Hangar.\n",
        "// The old `hangard` stops, an older Hangar, the previous hangard, an old [`Hangar`].\n// A bold Rusterm, an old\n// Hangar.\n",
    );
}

#[test]
fn a_comment_follows_paths_of_the_code() {
    becomes(
        "paths",
        "src/lib.rs",
        "// [`crate::Hangar`], `&Hangar`, `Hangar::tabs`, `hangar::notify`, hangar::fonts, `Hangar::is_hangar()`\n\
         struct Hangar;\nfn is_hangar() {}\n",
        "// [`crate::Rusterm`], `&Rusterm`, `Rusterm::tabs`, `rusterm::notify`, rusterm::fonts, `Rusterm::is_rusterm()`\n\
         struct Rusterm;\nfn is_rusterm() {}\n",
    );
}

#[test]
fn code_after_a_nested_comment_is_code() {
    becomes(
        "nested",
        "src/lib.rs",
        "/* a /* b */ \"Hangar */ struct Hangar; /* \" */\n",
        "/* a /* b */ \"Hangar */ struct Rusterm; /* \" */\n",
    );
}

#[test]
fn what_stays_is_printed() {
    let tree = Tree::new(
        "left",
        &[
            (
                "src/cli.rs",
                "// `hangar tab`\nfn f() { Refusal::HangarRuns; }\n",
            ),
            ("src/move_in.rs", "enum Refusal { HangarRuns }\n"),
            (
                "src/x.rs",
                "fn in_hangard() { run([\"--exact\", \"in_hangard\"]); let _ = \"${hangar}\"; }\n",
            ),
        ],
    );
    let printed = tree.renamed();
    for line in [
        "src/cli.rs:1: comment left: // `hangar tab`",
        "src/x.rs:1: string left: \"in_hangard\" names in_hangard",
        "kept, shared with a file of the old installation: HangarRuns",
    ] {
        assert!(printed.contains(line), "{line} is not in: {printed}");
    }
    assert!(
        tree.read("src/x.rs").contains("\"${hangar}\""),
        "no format string"
    );
}

#[test]
fn a_manifest_or_a_file_in_the_way_is_refused() {
    let tree = Tree::new("both", &[("tests/hangar_ui.rs", "use hangar::x;\n")]);
    tree.write("tests/rusterm_ui.rs", "");
    tree.refused("tests/rusterm_ui.rs", "exists already");
    assert_eq!(tree.read("tests/hangar_ui.rs"), "use hangar::x;\n");

    let tree = Tree::new("bin", &[("src/a.rs", "struct Hangar;\n")]);
    tree.write(
        "Cargo.toml",
        &format!("{MANIFEST}\n[[bin]]\nname = \"x\"\n"),
    );
    let out = tree.run();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("Cargo.toml"));
    assert_eq!(tree.read("src/a.rs"), "struct Hangar;\n");
}

#[test]
fn an_open_quote_does_not_reach_the_next_paragraph() {
    becomes(
        "quote",
        "src/lib.rs",
        "// A 5\" pipe of Hangar\n// and Hangar\n//\n// \"Hangar\" and Hangar\n",
        "// A 5\" pipe of Hangar\n// and Rusterm\n//\n// \"Hangar\" and Rusterm\n",
    );
}

// ----- The points of the second review ---------------------------------------

#[test]
fn a_written_name_behind_an_unusual_head_is_refused() {
    for (tag, name, text) in [
        (
            "u1",
            "src/x.rs",
            "#[derive(Serialize)]\nstruct S<const N: usize> where [u8; N]: Sized { hangard: u32 }\n",
        ),
        (
            "u2",
            "src/x.rs",
            "#[derive(Serialize)]\n#[doc = concat!{\"a\"}]\nstruct S { hangard: u32 }\n",
        ),
        (
            "u3",
            "src/move_view.rs",
            "#[derive(Serialize)]\nstruct Note { hangar: u8 }\nfn arrive(hangar: &mut crate::Hangar) {}\n",
        ),
    ] {
        Tree::new(tag, &[(name, text)]).refused(name, "written to a file");
    }
}

#[test]
fn a_derive_counts_for_its_own_type_only() {
    becomes(
        "own-derive",
        "src/x.rs",
        "#[derive(Serialize)]\nstruct A(u8);\n#[derive(Debug)]\nstruct B { hangard: u8 }\n",
        "#[derive(Serialize)]\nstruct A(u8);\n#[derive(Debug)]\nstruct B { rustermd: u8 }\n",
    );
}

#[test]
fn a_shell_variable_in_a_string_is_no_variable_of_the_code() {
    becomes(
        "shell",
        "src/x.rs",
        "fn f(hangar: u8) { sh(\"${hangar}\"); g(\"{hangar}\"); }\n",
        "fn f(rusterm: u8) { sh(\"${hangar}\"); g(\"{rusterm}\"); }\n",
    );
}

#[test]
fn a_single_word_in_backquotes_is_the_command_or_the_program() {
    becomes(
        "backquotes",
        "src/x.rs",
        "// `hangar` starts `hangard`, see is_hangar_shims.\nfn is_hangar_shims() {}\n",
        "// `hangar` starts `rustermd`, see is_rusterm_shims.\nfn is_rusterm_shims() {}\n",
    );
}
