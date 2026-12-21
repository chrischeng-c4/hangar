//! The changes line runs git in a folder that an agent can write to, so git
//! must not start any program that the repository's own configuration names.

mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use rusterm::worktree_diff::{inspect, DiffBase};
use support::Scratch;

fn git(dir: &Path, args: &[&str]) {
    let done = Command::new("/usr/bin/git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git runs");
    assert!(done.status.success(), "git {args:?}: {done:?}");
}

#[test]
fn no_program_of_the_repository_configuration_is_started() {
    let scratch = Scratch::new("git-helpers");
    let root = std::fs::canonicalize(&scratch.0).unwrap();
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    std::fs::write(
        repo.join(".gitattributes"),
        "*.txt filter=mark diff=mark\n*.bin filter=a=b\n",
    )
    .unwrap();
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    std::fs::write(repo.join("b.bin"), "one\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "first"]);

    let marker = root.join("marker");
    let helper = root.join("helper.sh");
    std::fs::write(
        &helper,
        format!("#!/bin/sh\necho ran >> '{}'\ncat\n", marker.display()),
    )
    .unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let helper = helper.to_str().unwrap();
    for key in [
        "core.fsmonitor",
        "core.pager",
        "diff.external",
        "diff.mark.command",
        "diff.mark.textconv",
        "filter.mark.clean",
        "filter.mark.smudge",
        "filter.a=b.clean",
    ] {
        git(&repo, &["config", key, helper]);
    }
    git(&repo, &["config", "filter.mark.required", "true"]);
    std::fs::write(repo.join("a.txt"), "two\n").unwrap();
    std::fs::write(repo.join("b.bin"), "two\nthree\n").unwrap();

    let diff = inspect(&repo, DiffBase::Head).expect("the changes are read");

    assert!(!marker.exists(), "git started a program of the repository");
    assert_eq!(diff.files.len(), 2);
    assert_eq!((diff.total_additions, diff.total_deletions), (3, 2));
}

#[test]
fn an_untracked_link_to_a_device_does_not_hold_up_the_count() {
    let scratch = Scratch::new("git-special");
    let repo = std::fs::canonicalize(&scratch.0).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["commit", "-qm", "first", "--allow-empty"]);
    std::os::unix::fs::symlink("/dev/zero", repo.join("endless")).unwrap();

    let diff = inspect(&repo, DiffBase::Head).expect("the changes are read");

    assert_eq!(diff.total_additions, 0);
}
