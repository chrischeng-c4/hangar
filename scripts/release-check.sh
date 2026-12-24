#!/bin/bash
# Stop a release whose tag does not name this version of the app and the tag in rush.pair.
# Usage: release-check.sh <tag>
# RUSTERM_DIR names another checkout to read (tests).
set -euo pipefail
dir="${RUSTERM_DIR:-$(cd "$(dirname "$0")/.." && pwd)}"
tag="${1:-}"

fail() {
    echo "error: $*" >&2
    exit 1
}

[[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "\"$tag\" is not a version tag such as v0.8.0"
version="$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$dir/Cargo.toml" | head -n 1)"
pair="$(sed -n 's/^tag=//p' "$dir/rush.pair")"
[[ "$tag" == "v$version" ]] || fail "the tag is $tag, but the version in Cargo.toml is $version"
[[ "$tag" == "$pair" ]] || fail "the tag is $tag, but rush.pair names $pair"
echo "$tag names the version in Cargo.toml and the tag in rush.pair"
