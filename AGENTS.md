# AGENTS.md

## What hangar is

hangar is a macOS terminal app written in Rust that manages many AI agents. Each tab is a working folder plus a program (`claude`, `codex`, `agy` or a shell), and tabs are grouped into workspaces. It is built on Weave (`weave-desktop`, experimental) and the Surface component library. See README.md for the details.

## Order of work for each change

Every iteration follows these six steps, in this order. A step is done before the next one starts.

1. **Epic and issues.** Each iteration has a GitHub epic with its goal, scope and order of work, and sub-issues with acceptance criteria that a test can check. Look for an open epic and open issues that already cover the work before you create new ones.
2. **Docs.** Write or update the spec, the design and the reasons for important decisions in `docs/`, and in README.md if it is affected.
3. **Claude Design.** If the change is visible to the user, update the Claude Design canvas "Hangar Design" first: https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy (one artboard for each screen; the artboard links are in `docs/auto-nudge.md`, `docs/md3-adoption.md` and `docs/system-metrics.md`). The user approves the design before step 4. A change with no visible effect skips this step, and the pull request says so. The Stitch project is only a reference now and is not updated.
4. **TDD.** Write the tests first, from the acceptance criteria. Run them and confirm that they fail because the behavior is missing. Commit the tests, then write the code until they pass. Do not weaken or remove a test to make it pass. A bug fix starts with a test that shows the bug. A documentation-only change needs no TDD.
5. **Review.** Someone who did not write the change (another person or another session) checks the diff, the tests and steps 1 to 4. Problems are fixed before the review counts as passed. A documentation-only change needs a review too.
6. **Merge.** Merge only after the required checks and the review have passed.

Closing issues, the 1.0.0 tag, deployments, repo settings and rulesets stay with the user.

## Build and test

- The toolchain is pinned in `rust-toolchain.toml` (1.99.1). Only rustup's `cargo` reads that file.
- CI runs `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings` and `cargo test --workspace --locked`. There is no coverage threshold. Keep these passing.
- Development run: `cargo run`. When Cargo's `build.build-dir` is set per checkout, no `--target-dir` is needed. If a target dir is needed, use the folder of this checkout: `cargo run --target-dir /tmp/cargo-target/hangar-<worktree or main>`.
- Install the app, `rush` and the `hangar` CLI with `./scripts/bundle-app.sh`. Use `--skip-build` to package an existing release binary. `./scripts/bundle-app.sh --print-target-dirs` prints the target folders of this checkout without building.
- Signing: the script signs `Hangar.app` and `~/.local/bin/rush` with the identity in `HANGAR_SIGN_IDENTITY` (default `Hangar Local Signing`). It falls back to ad-hoc signing with a warning when the identity is not in the keychain. Keep a fixed identity: macOS ties privacy grants to the designated requirement, and an ad-hoc signature changes it with every build, so the grants are asked again. Create the identity once with `./scripts/create-signing-identity.sh`; the install never creates it. `./scripts/bundle-app.sh --print-sign-identity` prints the identity that would be used, or `adhoc`. Do not create certificates or change the keychain from a test; the tests in `tests/bundle_signing.rs` stub `security` and `codesign` on `PATH`.
- Keep build output under `/tmp/cargo-target/`, as README.md describes. Each checkout uses its own folder, `/tmp/cargo-target/<repo>-<worktree or branch name>`, so two checkouts never share one.
