# AGENTS.md

## What hangar is

hangar is a macOS terminal app written in Rust that manages many AI agents. Each tab is a working folder plus a program (`claude`, `codex`, `agy` or a shell), and tabs are grouped into workspaces. It is built on Weave (`weave-desktop`, experimental) and the Surface component library. See README.md for the details.

## Order of work for each change

Follow these steps in this order for every change:

1. **Issue.** Look for an open GitHub issue that already covers the work. If there is none, open one with `gh issue create`. It states the goal, the scope and acceptance criteria that a test can check.
2. **Docs.** Update `docs/` (and README.md if it is affected) to describe the change.
3. **Design.** If the change is visible to the user, update the Claude Design canvas "Hangar Design" first: https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy (one artboard for each screen; the artboard links are in `docs/auto-nudge.md`, `docs/md3-adoption.md` and `docs/system-metrics.md`). A change with no visible effect skips this step. The Stitch project is only a reference now and is not updated.
4. **TDD.** Write the tests first. Run them and confirm that they fail because the behavior is missing. Commit the tests, then write the code until they pass. Do not weaken or remove a test to make it pass. A bug fix starts with a test that shows the bug.

## Build and test

- The toolchain is pinned in `rust-toolchain.toml` (1.99.1). Only rustup's `cargo` reads that file.
- CI runs `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings` and `cargo test --workspace --locked`. There is no coverage threshold. Keep these passing.
- Development run: `cargo run`. When Cargo's `build.build-dir` is set per checkout, no `--target-dir` is needed. If a target dir is needed, use the folder of this checkout: `cargo run --target-dir /tmp/cargo-target/hangar-<worktree or main>`.
- Install the app, `rush` and the `hangar` CLI with `./scripts/bundle-app.sh`. Use `--skip-build` to package an existing release binary. `./scripts/bundle-app.sh --print-target-dirs` prints the target folders of this checkout without building.
- Signing: the script signs `Hangar.app` and `~/.local/bin/rush` with the identity in `HANGAR_SIGN_IDENTITY` (default `Hangar Local Signing`). It falls back to ad-hoc signing with a warning when the identity is not in the keychain. Keep a fixed identity: macOS ties privacy grants to the designated requirement, and an ad-hoc signature changes it with every build, so the grants are asked again. Create the identity once with `./scripts/create-signing-identity.sh`; the install never creates it. `./scripts/bundle-app.sh --print-sign-identity` prints the identity that would be used, or `adhoc`. Do not create certificates or change the keychain from a test; the tests in `tests/bundle_signing.rs` stub `security` and `codesign` on `PATH`.
- Keep build output under `/tmp/cargo-target/`, as README.md describes. Each checkout uses its own folder, `/tmp/cargo-target/<repo>-<worktree or branch name>`, so two checkouts never share one.
