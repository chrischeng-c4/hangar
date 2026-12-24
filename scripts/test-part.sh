#!/bin/bash
# Run one of the two parts of the tests. CI runs both at the same time (#260).
# Together they run what `cargo test --workspace --locked` runs.
# Usage: test-part.sh [--list] 1|2
#   --list  Print what the part runs, one target on each line, and run nothing.
set -euo pipefail
cd "$(dirname "$0")/.."

# Part 1 is the unit tests, the doc tests and these files. Part 2 is every other
# file in tests/, so a new file needs no change here. When the parts need
# clearly different times on CI, move a file.
part_1="bundle_rush bundle_script control_starts daemon_reopen hive move_in rush_pair start_on_show window_redraws"

list=""
if [[ "${1:-}" == "--list" ]]; then
    list=1
    shift
fi
part="${1:-}"
if [[ $# -ne 1 || ! "$part" =~ ^[12]$ ]]; then
    echo "usage: test-part.sh [--list] 1|2" >&2
    exit 1
fi

targets=()
if [[ "$part" == 1 ]]; then
    targets+=(--lib --bins)
    for name in $part_1; do
        targets+=(--test "$name")
    done
else
    for file in tests/*.rs; do
        name="$(basename "$file" .rs)"
        [[ " $part_1 " == *" $name "* ]] || targets+=(--test "$name")
    done
fi

if [[ -n "$list" ]]; then
    printf '%s\n' "${targets[@]}" | sed -e '/^--test$/{' -e 'N' -e 's/\n/ /' -e '}'
    [[ "$part" != 1 ]] || echo "--doc"
    exit 0
fi

# A failure does not stop what is behind it, so one run shows every failure
# (#290). The part still fails, with the status of the first step that failed.
status=0
cargo test --workspace --locked --no-fail-fast "${targets[@]}" || status=$?
if [[ "$part" == 1 ]]; then
    # Cargo does not run doc tests together with chosen targets.
    doc_status=0
    cargo test --workspace --locked --no-fail-fast --doc || doc_status=$?
    [[ "$status" != 0 ]] || status=$doc_status
fi
exit "$status"
