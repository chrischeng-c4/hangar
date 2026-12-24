#!/bin/bash
# Looks for the old name of the app in every file, also in the documents.
# This is tests/names.rs without Cargo and without the crate, which builds only
# on macOS, so it can run on Linux for each change. See docs/ci.md.
set -euo pipefail
cd "$(dirname "$0")/.."

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
CARGO_MANIFEST_DIR="$PWD" rustc --edition 2021 --test -o "$work/names" tests/names.rs
"$work/names"
