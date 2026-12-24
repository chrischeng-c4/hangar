//! CI runs the tests in two parts (#260). Together the parts of
//! `scripts/test-part.sh` have to run what `cargo test --workspace` runs, each
//! target once, and the workflow has to run both.

use std::collections::BTreeMap;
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
