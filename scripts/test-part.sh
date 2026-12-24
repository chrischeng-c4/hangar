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
part_1="bundle_script daemon_reopen hive move_in rush_pair start_on_show window_redraws"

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

cargo test --workspace --locked "${targets[@]}"
# Cargo does not run doc tests together with chosen targets.
[[ "$part" != 1 ]] || cargo test --workspace --locked --doc
