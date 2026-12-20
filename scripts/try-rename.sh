#!/bin/bash
# Trial of the rename, first part (docs/rename.md, section 8): records what
# Hangar 0.6.2 and the background program 0.3.0 really do.
#
#   scripts/try-rename.sh <work folder> <record folder>
#
# <work folder> gets clean clones of v0.6.2 and of commit 147a9cc. Build output
# goes below /tmp/cargo-target. The old programs run in a new folder below
# /private/tmp, with their own HOME and sockets, under the sandbox of
# tests/fixtures/rename/sandbox.sb. No window is opened.
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd -P)
fixtures=$repo/tests/fixtures/rename
python=/Library/Developer/CommandLineTools/usr/bin/python3
[ $# -eq 2 ] || { echo "usage: $0 <work folder> <record folder>" >&2; exit 2; }
mkdir -p "$1" "$2"
work=$(cd "$1" && pwd -P)
out=$(cd "$2" && pwd -P)

root=$(mktemp -d /private/tmp/rt.XXXXXX)

# The guard: ends the trial when a path is not below the temporary folder.
below_root() {
    case $1 in
        *..*) ;;
        "$root"/*) return 0 ;;
    esac
    echo "guard: $1 is not below $root" >&2
    exit 1
}

cargo_in() {
    local clone=$1 name=$2
    shift 2
    (cd "$clone" && CARGO_TARGET_DIR=/tmp/cargo-target/hangar-trial-$name CARGO_BUILD_JOBS=4 \
        /usr/bin/lockf -k /tmp/hangar-cargo.lock "$HOME/.cargo/bin/cargo" "$@")
}

clone() {
    [ -d "$work/$1" ] || git clone -q "$repo" "$work/$1"
    git -C "$work/$1" checkout -q "$2"
}

# The processes of a real installation, by ps only. Nothing connects to them.
real_daemons() {
    ps -axo pid=,lstart=,args= | grep -E '/(hangar|hangar-preview) daemon serve' |
        grep -v -e grep -e /private/tmp/ -e /tmp/cargo-target/ || true
}

# Run "$@" under the sandbox, from an empty environment.
boxed() {
    below_root "$root/box"
    env -i PATH=/usr/bin:/bin HOME="$root/box" TMPDIR="$root/box" \
        /usr/bin/sandbox-exec -D ROOT="$root" -D HOME="$HOME" -f "$fixtures/sandbox.sb" "$@"
}

probe() {
    local id=rt$$ fake=$work/probe-home outside=$work/probe-outside listener victim failed=0
    mkdir -p "$fake" "$outside"
    "$python" -I -B "$fixtures/probe.py" prepare "$fake" "$outside" "$id"
    "$python" -I -B "$fixtures/probe-outside.py" "$id" >"$work/listen.log" 2>&1 &
    listener=$!
    /bin/sleep 120 &
    victim=$!
    for _ in $(seq 200); do
        grep -q ready "$work/listen.log" && break
        /bin/sleep 0.05
    done
    grep -q ready "$work/listen.log"
    # The rules for the home folder are tried on a made-up one.
    env -i PATH=/usr/bin:/bin HOME="$fake" TMPDIR="$root/box" \
        /usr/bin/sandbox-exec -D ROOT="$root" -D HOME="$fake" -f "$fixtures/sandbox.sb" \
        "$python" -I -B "$fixtures/probe.py" check "$fake" "$outside" "$id" "$victim" "$root" ||
        failed=1
    kill "$listener" "$victim"
    wait "$listener" "$victim" 2>/dev/null || true
    rm -f "/tmp/hangar-probe-$id.sock" "/tmp/rt-probe-$id.sock" "/tmp/hangar-probe-$id/file"
    rmdir "/tmp/hangar-probe-$id"
    [ "$failed" -eq 0 ] || { echo "the sandbox does not hold: nothing is started" >&2; exit 1; }
}

mkdir "$root/box"
clone h062 v0.6.2
clone h030 147a9cc
mkdir -p "$work/h062/tests"
cp "$fixtures/record_window.rs" "$work/h062/tests/record_window.rs"
cargo_in "$work/h062" 062 build --release --locked --bin hangar
cargo_in "$work/h030" 030 build --release --locked --bin hangar
cargo_in "$work/h062" 062 test --release --locked --test record_window --no-run \
    --message-format=json >"$work/window.json"
window=$("$python" -I -B -c 'import json,sys
for line in open(sys.argv[1]):
    m = json.loads(line)
    if m.get("executable") and m.get("target", {}).get("name") == "record_window":
        print(m["executable"])' "$work/window.json")
[ -x "$window" ]

probe
real_daemons >"$work/real-before"

# Copies in the trial folder, so that the sandbox needs nothing from elsewhere.
cp "$window" "$root/window-062"
cp /tmp/cargo-target/hangar-trial-062/release/hangar "$root/hangar-062"
cp /tmp/cargo-target/hangar-trial-030/release/hangar "$root/hangar-030"

status=0
for pair in 0.3.0:030 0.6.2:062; do
    version=${pair%:*}
    mkdir -p "$root/$version/out"
    cp "$fixtures/trial.py" "$fixtures/claude" "$fixtures/workspaces-v1.json" "$root/$version/"
    boxed "$python" -I -B "$root/$version/trial.py" "$root" "$version" \
        "$root/hangar-${pair#*:}" "$root/window-062" "$root/$version/out" || status=1
    mkdir -p "$out/$version"
    find "$root/$version/out" -name '*.json' -exec cp {} "$out/$version/" \;
done

real_daemons >"$work/real-after"
if cmp -s "$work/real-before" "$work/real-after"; then
    echo "the real background program is unchanged: $(awk '{print $1}' "$work/real-after" | tr '\n' ' ')"
else
    echo "THE REAL BACKGROUND PROGRAM CHANGED" >&2
    status=1
fi
echo "trial folder: $root"
exit "$status"
