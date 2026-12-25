//! The rush inside `Rusterm.app` (#207, docs/bundled-rush.md): what
//! `scripts/bundle-app.sh` and `scripts/package-dmg.sh` put into the app and
//! check before they do. Stand-ins only: no network, no real home folder.

#[path = "support/home.rs"]
mod home;

mod bundle_support;

use bundle_support::{script, text, Stand};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn ok(output: &Output) {
    assert!(output.status.success(), "{}", text(output));
}

fn helper(app: &Path) -> PathBuf {
    app.join("Contents/Helpers/rush")
}

fn run(program: &str, args: &[&str]) -> Output {
    Command::new(program).args(args).output().unwrap()
}

#[test]
fn a_staged_app_has_the_rush_of_the_pair() {
    let stand = Stand::new("stage");
    let (output, stage) = stand.stage(None, true);
    ok(&output);
    let rush = helper(&stage.join("Rusterm.app"));
    assert!(rush.is_file());
    let report = run(rush.to_str().unwrap(), &["--version", "--json"]);
    assert!(text(&report).contains(&stand.commit), "{}", text(&report));
    // The staged app does not touch the install folders.
    assert!(!stand.root.join(".local").exists());
    assert!(!stand.root.join("Applications").exists());
}

#[test]
fn the_preview_app_has_it_too_also_with_a_space_in_its_name() {
    let stand = Stand::new("preview");
    let (output, stage) = stand.stage(Some("--preview"), true);
    ok(&output);
    assert!(helper(&stage.join("Rusterm Preview.app")).is_file());
}

#[test]
fn a_build_makes_both_programs_and_puts_rush_into_the_app() {
    let stand = Stand::new("build");
    fs::remove_file(stand.rush_target.join("release/rush")).unwrap();
    fs::remove_file(stand.target.join("release/rusterm")).unwrap();
    let (output, stage) = stand.stage(None, false);
    ok(&output);
    assert!(helper(&stage.join("Rusterm.app")).is_file());
}

#[test]
fn a_rush_of_another_version_or_commit_stops_the_script_and_no_app_is_made() {
    for (tag, version, sha_of_other, said) in [
        ("version", "9.9.9", false, "Rush version mismatch"),
        ("commit", "0.7.1", true, "Rush revision mismatch"),
    ] {
        let stand = Stand::new(tag);
        let sha = if sha_of_other {
            "0".repeat(40)
        } else {
            stand.commit.clone()
        };
        stand.programs(version, &sha, "");
        // A version is only compared when the tag is known: use the pair of a checkout.
        let pair = stand.rusterm_src.join("rush.pair");
        fs::write(
            &pair,
            format!(
                "tag=v{}\ncommit={}\n",
                bundle_support::cargo_version(),
                stand.commit
            ),
        )
        .unwrap();
        let stage = stand.root.join("stage");
        let mut command = stand.command(&["--skip-build", "--stage-dir", stage.to_str().unwrap()]);
        // The pair, not an override: the remote is the Rush source.
        command
            .env_remove("RUSH_DIR")
            .env("RUSH_REMOTE", &stand.rush_src);
        let output = command.output().unwrap();
        assert!(!output.status.success(), "{}", text(&output));
        assert!(text(&output).contains(said), "{}", text(&output));
        assert!(!stage.join("Rusterm.app").exists());
    }
}

#[test]
fn the_app_only_channels_leave_the_rush_of_the_user_alone() {
    let stand = Stand::new("apponly");
    let local = stand.root.join(".local/bin");
    fs::create_dir_all(&local).unwrap();
    fs::write(local.join("rush"), "users rush").unwrap();
    for channel in ["--app-only", "--preview"] {
        let output = stand.command(&[channel, "--skip-build"]).output().unwrap();
        ok(&output);
    }
    assert_eq!(
        fs::read_to_string(local.join("rush")).unwrap(),
        "users rush"
    );
    assert!(helper(&stand.root.join("Applications/Rusterm.app")).is_file());
    assert!(helper(&stand.root.join("Applications/Rusterm Preview.app")).is_file());
}

#[test]
fn the_app_passes_codesign_and_rush_keeps_its_identifier() {
    let stand = Stand::new("sign");
    let (output, stage) = stand.stage(None, true);
    ok(&output);
    let app = stage.join("Rusterm.app");
    let verify = run(
        "/usr/bin/codesign",
        &["--verify", "--deep", "--strict", app.to_str().unwrap()],
    );
    ok(&verify);
    let shown = run(
        "/usr/bin/codesign",
        &["-d", "-vv", helper(&app).to_str().unwrap()],
    );
    assert!(
        text(&shown).contains("Identifier=com.faberline.rush"),
        "{}",
        text(&shown)
    );
    let shown = run("/usr/bin/codesign", &["-d", "-vv", app.to_str().unwrap()]);
    assert!(
        text(&shown).contains("Identifier=com.faberline.rusterm"),
        "{}",
        text(&shown)
    );
}

#[test]
fn the_licences_go_with_the_app() {
    let stand = Stand::new("licences");
    let fine = stand.crate_folder("fine", &[("LICENSE-MIT", "Fine MIT text\n")]);
    let font = stand.crate_folder("font", &[("assets/Font-LICENSE.txt", "The font text\n")]);
    let above = stand.crate_folder("above/member", &[]);
    fs::write(above.parent().unwrap().join("LICENSE"), "Shared licence\n").unwrap();
    fs::create_dir_all(above.parent().unwrap().join(".git")).unwrap();
    stand.metadata(
        &stand.rusterm_src,
        &[
            ("fine", "1.0.0", "MIT", &fine),
            ("font", "2.0.0", "OFL-1.1", &font),
        ],
    );
    stand.metadata(&stand.rush_src, &[("member", "0.1.0", "MIT", &above)]);
    let fonts = stand.rusterm_src.join("assets/fonts");
    fs::create_dir_all(&fonts).unwrap();
    fs::write(fonts.join("Mono-OFL.txt"), "Mono OFL text\n").unwrap();
    // The font itself is not a licence, although its name has "ofl" in it.
    fs::write(fonts.join("RobotoFlex-Regular.ttf"), "font bytes").unwrap();
    let (output, stage) = stand.stage(None, true);
    ok(&output);
    let licences = stage.join("Rusterm.app/Contents/Resources/Licenses");
    assert_eq!(
        fs::read_to_string(licences.join("rusterm-LICENSE")).unwrap(),
        "The rusterm licence text\n"
    );
    assert_eq!(
        fs::read_to_string(licences.join("rush-LICENSE")).unwrap(),
        "The rush licence text\n"
    );
    assert_eq!(
        fs::read_to_string(licences.join("Mono-OFL.txt")).unwrap(),
        "Mono OFL text\n"
    );
    assert!(!licences.join("RobotoFlex-Regular.ttf").exists());
    let all = fs::read_to_string(licences.join("THIRD-PARTY.txt")).unwrap();
    for needle in [
        "fine 1.0.0",
        "Fine MIT text",
        "font 2.0.0",
        "The font text",
        "member 0.1.0",
        "Shared licence",
    ] {
        assert!(
            all.contains(needle),
            "THIRD-PARTY.txt lacks {needle}:\n{all}"
        );
    }
}

#[test]
fn a_crate_without_a_licence_text_stops_the_build_and_names_the_crate() {
    let stand = Stand::new("nolicence");
    let bare = stand.crate_folder("bare", &[("README.md", "no licence here\n")]);
    stand.metadata(&stand.rusterm_src, &[("bare", "3.1.4", "MIT", &bare)]);
    let (output, stage) = stand.stage(None, true);
    assert!(!output.status.success(), "{}", text(&output));
    assert!(text(&output).contains("bare 3.1.4"), "{}", text(&output));
    assert!(
        text(&output).contains("no licence text"),
        "{}",
        text(&output)
    );
    assert!(!stage.join("Rusterm.app").exists());
}

#[test]
fn a_program_with_the_home_folder_in_it_stops_the_script() {
    for (which, said) in [("rusterm", "rusterm"), ("rush", "rush")] {
        let stand = Stand::new(&format!("home-{which}"));
        let home = stand.root.display().to_string();
        let made = stand.root.join("made");
        if which == "rusterm" {
            stand.programs(
                "0.7.1",
                &stand.commit.clone(),
                &format!("{home}/.cargo/registry/x.rs"),
            );
        } else {
            let json = stand.rush_json("0.7.1", &stand.commit);
            let rush =
                bundle_support::compile(&made, "rush", &json, &format!("{home}/src/main.rs"));
            fs::copy(rush, stand.rush_target.join("release/rush")).unwrap();
        }
        let (output, stage) = stand.stage(None, true);
        assert!(!output.status.success(), "{}", text(&output));
        let said_text = text(&output);
        assert!(
            said_text.contains("home folder") && said_text.contains(said),
            "{said_text}"
        );
        assert!(!stage.join("Rusterm.app").exists());
    }
}

#[test]
fn both_builds_remap_the_home_folder_and_keep_flags_of_the_user() {
    let stand = Stand::new("remap");
    fs::remove_file(stand.rush_target.join("release/rush")).unwrap();
    fs::remove_file(stand.target.join("release/rusterm")).unwrap();
    let stage = stand.root.join("stage");
    let output = stand
        .command(&["--stage-dir", stage.to_str().unwrap()])
        .env("RUSTFLAGS", "-C debuginfo=0")
        .output()
        .unwrap();
    ok(&output);
    let log = fs::read_to_string(stand.root.join("cargo-build.log")).unwrap();
    let builds: Vec<&str> = log.lines().filter(|l| l.starts_with("BUILD")).collect();
    assert_eq!(builds.len(), 2, "{log}");
    let home = stand.root.display().to_string();
    for line in builds {
        assert!(
            line.contains(&format!("--remap-path-prefix={home}=")),
            "no remap in {line}"
        );
        assert!(
            line.contains("debuginfo=0"),
            "the flags of the user are gone: {line}"
        );
        assert!(line.contains("-ffile-prefix-map="), "no C remap in {line}");
    }
}

/// The app that `package-dmg.sh` is given: made by the script, then changed.
fn packaged(stand: &Stand, change: impl FnOnce(&Path)) -> Output {
    let (output, stage) = stand.stage(None, true);
    ok(&output);
    let app = stage.join("Rusterm.app");
    change(&app);
    Command::new("/bin/bash")
        .arg(script("package-dmg.sh"))
        .arg(&app)
        .env("HOME", &stand.root)
        .output()
        .unwrap()
}

#[test]
fn an_app_without_rush_cannot_go_into_a_dmg() {
    let stand = Stand::new("dmg-norush");
    let output = packaged(&stand, |app| fs::remove_file(helper(app)).unwrap());
    assert!(!output.status.success(), "{}", text(&output));
    assert!(text(&output).contains("no rush"), "{}", text(&output));
}

#[test]
fn an_app_with_the_home_folder_in_a_program_cannot_go_into_a_dmg() {
    let stand = Stand::new("dmg-home");
    let home = stand.root.display().to_string();
    let output = packaged(&stand, |app| {
        let program = app.join("Contents/MacOS/rusterm");
        let mut bytes = fs::read(&program).unwrap();
        bytes.extend_from_slice(home.as_bytes());
        fs::write(&program, bytes).unwrap();
    });
    assert!(!output.status.success(), "{}", text(&output));
    assert!(text(&output).contains("home folder"), "{}", text(&output));
}

#[test]
fn the_notices_of_rush_are_taken_as_they_are_when_its_tag_has_them() {
    let mut stand = Stand::new("notices");
    // A crate of rush without a text would stop the build, but rush's own list is used instead.
    let bare = stand.crate_folder("bare", &[("README.md", "no licence here\n")]);
    stand.metadata(&stand.rush_src, &[("bare", "1.0.0", "MIT", &bare)]);
    fs::write(
        stand.rush_src.join("THIRD_PARTY_NOTICES"),
        "Rush lists its crates\n",
    )
    .unwrap();
    // The checkout must stay clean, so the file is committed.
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .arg("-C")
            .arg(&stand.rush_src)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .status()
            .unwrap();
        assert!(status.success());
    };
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "notices"]);
    let head = String::from_utf8(
        Command::new("git")
            .arg("-C")
            .arg(&stand.rush_src)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    stand.commit = head.trim().to_owned();
    stand.programs("0.7.1", &stand.commit.clone(), "");
    let (output, stage) = stand.stage(None, true);
    ok(&output);
    let licences = stage.join("Rusterm.app/Contents/Resources/Licenses");
    assert_eq!(
        fs::read_to_string(licences.join("rush-THIRD_PARTY_NOTICES")).unwrap(),
        "Rush lists its crates\n"
    );
}

#[test]
fn a_listed_crate_without_a_text_gets_the_standard_text_and_the_file_says_so() {
    let stand = Stand::new("standard");
    // `taffy` is in licenses/no-text-in-package.txt, and its package has no licence file.
    let taffy = stand.crate_folder("taffy", &[("README.md", "no licence here\n")]);
    stand.metadata(&stand.rusterm_src, &[("taffy", "0.7.7", "MIT", &taffy)]);
    let (output, stage) = stand.stage(None, true);
    ok(&output);
    let all =
        fs::read_to_string(stage.join("Rusterm.app/Contents/Resources/Licenses/THIRD-PARTY.txt"))
            .unwrap();
    for needle in [
        "taffy 0.7.7",
        "has no licence file",
        "standard text of MIT",
        "Copyright (c) the authors of taffy",
    ] {
        assert!(
            all.contains(needle),
            "THIRD-PARTY.txt lacks {needle}:\n{all}"
        );
    }
}

#[test]
fn every_crate_in_the_list_of_the_missing_has_a_standard_text_to_use() {
    // The list names crates of this repo's own lock file only.
    let list =
        fs::read_to_string(bundle_support::repo_root().join("licenses/no-text-in-package.txt"))
            .unwrap();
    let lock = fs::read_to_string(bundle_support::repo_root().join("Cargo.lock")).unwrap();
    for name in list
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        assert!(
            lock.contains(&format!("name = \"{name}\"")),
            "{name} is not in Cargo.lock any more"
        );
    }
    for id in ["MIT", "Zlib", "Apache-2.0", "CC0-1.0"] {
        assert!(
            bundle_support::repo_root()
                .join(format!("licenses/spdx/{id}.txt"))
                .is_file(),
            "{id}"
        );
    }
}

#[test]
fn the_app_names_the_commit_of_its_rush() {
    let stand = Stand::new("sha");
    let (output, stage) = stand.stage(None, true);
    ok(&output);
    let sha = stage.join("Rusterm.app/Contents/Resources/rush.sha");
    assert_eq!(fs::read_to_string(sha).unwrap().trim(), stand.commit);
}

#[test]
fn a_rush_that_cannot_be_signed_leaves_the_installed_app_as_it_was() {
    let stand = Stand::new("halfway");
    let install = || {
        stand
            .command(&["--app-only", "--skip-build"])
            .output()
            .unwrap()
    };
    ok(&install());
    let contents = stand.root.join("Applications/Rusterm.app/Contents");
    let files = [
        "Info.plist",
        "MacOS/rusterm",
        "Helpers/rush",
        "Resources/rush.sha",
    ];
    let read = || files.map(|file| fs::read(contents.join(file)).unwrap());
    let before = read();
    stand.programs("0.7.1", &stand.commit, "another build");
    // The folder of the stand-in cargo comes first on the PATH of the script.
    let codesign = stand.root.join(".cargo/bin/codesign");
    bundle_support::write_executable(
        &codesign,
        "#!/bin/bash\nfor arg in \"$@\"; do\n\
         [ \"$arg\" = com.faberline.rush ] && { echo 'cannot sign' >&2; exit 1; }\n\
         done\nexec /usr/bin/codesign \"$@\"\n",
    );
    let output = install();
    assert!(!output.status.success(), "{}", text(&output));
    assert!(text(&output).contains("cannot sign"), "{}", text(&output));
    for (file, (old, new)) in files.iter().zip(before.iter().zip(read().iter())) {
        assert!(old == new, "{file} was changed");
    }
    // With a signature the same build goes in.
    fs::remove_file(codesign).unwrap();
    ok(&install());
    assert!(read()[1] != before[1], "the next build was not installed");
}

#[test]
fn temporary_files_of_a_run_that_was_stopped_are_removed() {
    let stand = Stand::new("leftover");
    let contents = stand.root.join("stage/Rusterm.app/Contents");
    // The folder, what is left there, and what is there after the next run.
    let folders = [
        ("Helpers", ".rush.tmp.1234", "rush"),
        ("MacOS", ".rusterm.tmp.1234", "rusterm"),
    ];
    for (folder, left, _) in folders {
        fs::create_dir_all(contents.join(folder)).unwrap();
        fs::write(contents.join(folder).join(left), "half a program").unwrap();
    }
    // A codesign that was stopped can leave this beside the program.
    fs::write(contents.join("MacOS/rusterm.cstemp"), "half a signature").unwrap();
    let resources = contents.join("Resources");
    fs::create_dir_all(&resources).unwrap();
    fs::write(resources.join(".AppIcon.icns.tmp.1234"), "half an icon").unwrap();
    let (output, _) = stand.stage(None, true);
    ok(&output);
    let names = |folder: &Path| -> Vec<_> {
        fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect()
    };
    for (folder, _, program) in folders {
        assert_eq!(names(&contents.join(folder)), [program]);
    }
    let left: Vec<_> = names(&resources)
        .into_iter()
        .filter(|name| name.contains("tmp"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn a_second_install_of_the_same_rush_keeps_the_one_before() {
    let stand = Stand::new("twice");
    let local = stand.root.join(".local/bin");
    let old = format!(
        "#!/bin/sh\necho '{}'\n",
        stand.rush_json("0.7.0", &"0".repeat(40))
    );
    bundle_support::write_executable(&local.join("rush"), &old);
    for _ in 0..2 {
        ok(&stand.command(&["--skip-build"]).output().unwrap());
        let report = run(
            local.join("rush").to_str().unwrap(),
            &["--version", "--json"],
        );
        assert!(text(&report).contains(&stand.commit), "{}", text(&report));
        assert_eq!(
            fs::read_to_string(local.join("rush.previous")).ok(),
            Some(old.clone())
        );
    }
}

#[test]
fn an_installed_rush_that_hangs_does_not_stop_the_install() {
    let stand = Stand::new("hangs");
    let local = stand.root.join(".local/bin");
    let hangs = "#!/bin/sh\nexec sleep 120\n";
    bundle_support::write_executable(&local.join("rush"), hangs);
    let started = std::time::Instant::now();
    ok(&stand.command(&["--skip-build"]).output().unwrap());
    assert!(
        started.elapsed().as_secs() < 120,
        "the install waited for the old rush"
    );
    // It does not say its commit, so it is kept as another version.
    assert_eq!(
        fs::read_to_string(local.join("rush.previous")).unwrap(),
        hangs
    );
    let report = run(
        local.join("rush").to_str().unwrap(),
        &["--version", "--json"],
    );
    assert!(text(&report).contains(&stand.commit), "{}", text(&report));
}

#[test]
fn an_app_with_the_checkout_in_a_program_cannot_go_into_a_dmg() {
    let stand = Stand::new("dmg-checkout");
    let output = packaged(&stand, |app| {
        let rush = helper(app);
        let mut bytes = fs::read(&rush).unwrap();
        bytes.extend_from_slice(bundle_support::repo_root().as_os_str().as_encoded_bytes());
        fs::write(&rush, bytes).unwrap();
    });
    assert!(!output.status.success(), "{}", text(&output));
    assert!(
        text(&output).contains("rush program contains the path"),
        "{}",
        text(&output)
    );
}

#[test]
fn an_app_that_does_not_name_the_commit_of_its_rush_cannot_go_into_a_dmg() {
    let stand = Stand::new("dmg-sha");
    let output = packaged(&stand, |app| {
        fs::remove_file(app.join("Contents/Resources/rush.sha")).unwrap();
    });
    assert!(!output.status.success(), "{}", text(&output));
    assert!(text(&output).contains("rush.sha"), "{}", text(&output));
}

/// A stand-in checkout of Surface with the data folders `data`, linked in.
fn surface(stand: &Stand, data: &[&str]) {
    let material = stand.crate_folder("surface/crates/surface-material", &[]);
    let root = stand.root.join("stand/crates/surface");
    fs::create_dir_all(root.join(".git")).unwrap();
    fs::write(root.join("LICENSE"), "Surface licence\n").unwrap();
    for name in data {
        let folder = root.join("third-party").join(name);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("LICENSE-APACHE"), format!("Text of {name}\n")).unwrap();
    }
    // A crate there has its own entry in the metadata when it is linked in.
    let krate = root.join("third-party/some-crate");
    fs::create_dir_all(&krate).unwrap();
    fs::write(krate.join("Cargo.toml"), "").unwrap();
    stand.metadata(
        &stand.rusterm_src,
        &[("surface-material", "0.1.0", "MIT", &material)],
    );
}

const DATA: [&str; 2] = ["material-symbols", "androidx-loading-contours"];

#[test]
fn the_licences_of_data_inside_a_crate_go_with_the_app() {
    let stand = Stand::new("data");
    surface(&stand, &DATA);
    let (output, stage) = stand.stage(None, true);
    ok(&output);
    let file = stage.join("Rusterm.app/Contents/Resources/Licenses/THIRD-PARTY.txt");
    let all = fs::read_to_string(file).unwrap();
    for needle in [
        "Surface licence",
        "Text of material-symbols",
        "Text of androidx-loading-contours",
        "Copyright Google LLC",
        "Copyright 2024 The Android Open Source Project",
    ] {
        assert!(
            all.contains(needle),
            "THIRD-PARTY.txt lacks {needle}:\n{all}"
        );
    }
}

#[test]
fn data_that_is_missing_or_not_listed_stops_the_build() {
    for (tag, data, said) in [
        ("data-gone", &DATA[..1], "androidx-loading-contours"),
        (
            "data-new",
            &[DATA[0], DATA[1], "new-icons"][..],
            "new-icons",
        ),
    ] {
        let stand = Stand::new(tag);
        surface(&stand, data);
        let (output, stage) = stand.stage(None, true);
        assert!(!output.status.success(), "{}", text(&output));
        assert!(text(&output).contains(said), "{}", text(&output));
        assert!(!stage.join("Rusterm.app").exists());
    }
}

#[test]
fn metadata_without_a_root_package_stops_the_build() {
    let stand = Stand::new("noroot");
    let file = stand.root.join("stand/rusterm-src.json");
    for body in [
        "",
        "{}",
        "{\"packages\":[],\"resolve\":{\"root\":null,\"nodes\":[]}}",
    ] {
        fs::write(&file, body).unwrap();
        let (output, stage) = stand.stage(None, true);
        assert!(!output.status.success(), "{body}: {}", text(&output));
        assert!(
            text(&output).contains("no root package"),
            "{}",
            text(&output)
        );
        assert!(!stage.join("Rusterm.app").exists());
    }
}
