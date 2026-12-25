//! CI runs the tests in two parts (#260). Together the parts of
//! `scripts/test-part.sh` have to run what `cargo test --workspace` runs, each
//! target once, and the workflow has to run both.

#[path = "support/home.rs"]
mod home;

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

const PARTS: [&str; 2] = ["1", "2"];

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn part(args: &[&str]) -> Output {
    Command::new(root().join("scripts/test-part.sh"))
        .args(args)
        .output()
        .expect("scripts/test-part.sh starts")
}

fn listed(name: &str) -> Vec<String> {
    let output = part(&["--list", name]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// What `cargo test --workspace` runs, as the arguments that select it.
fn targets() -> Vec<String> {
    let output = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--no-deps",
            "--offline",
            "--format-version",
            "1",
        ])
        .current_dir(root())
        .output()
        .expect("cargo starts");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let mut wanted = Vec::new();
    for package in metadata["packages"].as_array().unwrap() {
        for target in package["targets"].as_array().unwrap() {
            let name = target["name"].as_str().unwrap();
            match target["kind"][0].as_str().unwrap() {
                "lib" => wanted.extend(["--lib".to_owned(), "--doc".to_owned()]),
                "bin" => wanted.push("--bins".to_owned()),
                "test" => wanted.push(format!("--test {name}")),
                "custom-build" => {}
                other => panic!("scripts/test-part.sh has no part for the {other} {name}"),
            }
        }
    }
    wanted.sort();
    wanted.dedup();
    wanted
}

#[test]
fn the_parts_run_each_target_once() {
    let mut times = BTreeMap::new();
    for name in PARTS {
        for target in listed(name) {
            *times.entry(target).or_insert(0) += 1;
        }
    }
    let wanted: BTreeMap<String, i32> = targets().into_iter().map(|t| (t, 1)).collect();
    assert_eq!(times, wanted);
}

#[test]
fn an_unknown_part_is_refused() {
    for args in [&[][..], &["3"], &["--list"], &["--list", "0"]] {
        let output = part(args);
        assert!(!output.status.success(), "{args:?}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("usage: test-part.sh"), "{args:?}: {error}");
    }
}

#[test]
fn the_workflow_runs_both_parts_and_the_gate_waits_for_them() {
    let workflow = std::fs::read_to_string(root().join(".github/workflows/ci.yml")).unwrap();
    for line in [
        "        part: [1, 2]\n",
        "      fail-fast: false\n",
        "      - run: ./scripts/test-part.sh ${{ matrix.part }}\n",
        "    needs: [linux, files, lint, test-workspace]\n",
    ] {
        assert!(workflow.contains(line), "{line}");
    }
}

/// A stand-in for `cargo` on `PATH`, so that the script runs without building the
/// workspace. Each target the script asks for goes to `$FAKE_CARGO_LOG` as the
/// script names it (`--lib`, `--bins`, `--test NAME`, `--doc`). A target named in
/// `$FAKE_CARGO_FAIL` fails with status 101, as cargo does. Without
/// `--no-fail-fast` the run stops at the first failure.
const FAKE_CARGO: &str = r##"#!/bin/bash
runs=()
no_fail_fast=0
args=("$@")
for ((i = 0; i < ${#args[@]}; i++)); do
    case "${args[$i]}" in
        --no-fail-fast) no_fail_fast=1 ;;
        --doc|--lib|--bins) runs+=("${args[$i]}") ;;
        --test) i=$((i + 1)); runs+=("--test ${args[$i]}") ;;
    esac
done
status=0
for run in "${runs[@]}"; do
    echo "$run" >> "$FAKE_CARGO_LOG"
    key="${run#--test }"
    if [[ " $FAKE_CARGO_FAIL " == *" $key "* ]]; then
        status=101
        [[ $no_fail_fast == 1 ]] || break
    fi
done
exit $status
"##;

struct PartRun {
    output: Output,
    runs: Vec<String>,
}

fn run_part_with_fake_cargo(label: &str, part: &str, fail: &[&str]) -> PartRun {
    let dir = std::env::temp_dir().join(format!("ci-parts-{}-{label}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let cargo = dir.join("cargo");
    std::fs::write(&cargo, FAKE_CARGO).unwrap();
    std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
    let log = dir.join("runs.txt");
    let path = format!(
        "{}:{}",
        dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let output = Command::new(root().join("scripts/test-part.sh"))
        .arg(part)
        .env("PATH", path)
        .env("FAKE_CARGO_LOG", &log)
        .env("FAKE_CARGO_FAIL", fail.join(" "))
        .output()
        .expect("scripts/test-part.sh starts");
    let runs = std::fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    let _ = std::fs::remove_dir_all(&dir);
    PartRun { output, runs }
}

fn stderr(run: &PartRun) -> String {
    String::from_utf8_lossy(&run.output.stderr).into_owned()
}

#[test]
fn a_failed_test_file_does_not_stop_the_other_files_of_its_part() {
    let run = run_part_with_fake_cargo("part-2", "2", &["menu_height"]);
    assert_eq!(run.output.status.code(), Some(101), "{}", stderr(&run));
    assert_eq!(run.runs, listed("2"));
}

#[test]
fn the_doc_tests_of_part_1_run_when_a_test_of_part_1_failed() {
    let run = run_part_with_fake_cargo("part-1-test", "1", &["hive"]);
    assert_eq!(run.output.status.code(), Some(101), "{}", stderr(&run));
    assert_eq!(run.runs, listed("1"));
}

#[test]
fn a_failed_doc_test_fails_part_1_and_the_tests_still_run() {
    let run = run_part_with_fake_cargo("part-1-doc", "1", &["--doc"]);
    assert_eq!(run.output.status.code(), Some(101), "{}", stderr(&run));
    assert_eq!(run.runs, listed("1"));
}

#[test]
fn a_clean_part_passes_and_runs_each_target_once() {
    let run = run_part_with_fake_cargo("clean", "1", &[]);
    assert_eq!(run.output.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(run.runs, listed("1"));
}
