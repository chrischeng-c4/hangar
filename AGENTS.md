# AGENTS.md

## What hangar is

hangar is a macOS terminal app written in Rust that manages many AI agents. Each tab is a working folder plus a program (`claude`, `codex`, `agy` or a shell), and tabs are grouped into workspaces. It is built on Weave (`weave-desktop`, experimental) and the Surface component library. See README.md for the details.

## Order of work for each change

Follow these steps in this order for every change:

1. **Issue.** Look for an open GitHub issue that already covers the work. If there is none, open one with `gh issue create`. It states the goal, the scope and acceptance criteria that a test can check.
2. **Docs.** Update `docs/` (and README.md if it is affected) to describe the change.
3. **Design.** If the change is visible to the user, update the Stitch project "Hangar Design" first. A change with no visible effect skips this step.
4. **TDD.** Write the tests first. Run them and confirm that they fail because the behavior is missing. Commit the tests, then write the code until they pass. Do not weaken or remove a test to make it pass. A bug fix starts with a test that shows the bug.

## Build and test

- The toolchain is pinned in `rust-toolchain.toml` (1.99.1). Only rustup's `cargo` reads that file.
- CI runs `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings` and `cargo llvm-cov --workspace --locked --fail-under-lines 95`. Keep these passing.
- Development run: `cargo run`. When Cargo's `build.build-dir` is set per checkout, no `--target-dir` is needed. If a target dir is needed, use the folder of this checkout: `cargo run --target-dir /tmp/cargo-target/hangar-<worktree or main>`.
- Install the app, `rush` and the `hangar` CLI with `./scripts/bundle-app.sh`. Use `--skip-build` to package an existing release binary. `./scripts/bundle-app.sh --print-target-dirs` prints the target folders of this checkout without building.
- Keep build output under `/tmp/cargo-target/`, as README.md describes. Each checkout uses its own folder, `/tmp/cargo-target/<repo>-<worktree or branch name>`, so two checkouts never share one.
