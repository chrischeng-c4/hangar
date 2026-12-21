#!/bin/bash
# Trial of the rename (docs/rename.md, section 8). First it records what Hangar
# 0.6.2 and the background program 0.3.0 really do. Then it moves such an
# installation to the app of this checkout, ends the move at each step, opens
# the old app in between, and goes the way back.
#
#   scripts/try-rename.sh <work folder> <record folder> [old|move]
#
# "old" is the first part alone, "move" the second. TRIAL_ONLY=whole,back names
# single cases of the second part (tests/fixtures/rename/move_trial.py).
# <work folder> gets clean clones of v0.6.2 and of commit 147a9cc. Build output
# goes below /tmp/cargo-target. The old programs run in a new folder below
# /private/tmp, with their own HOME and sockets, under the sandbox of
# tests/fixtures/rename/sandbox.sb. No window is opened.
# The new folder is removed at the end; KEEP_TRIAL=1 keeps it, with its logs.
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd -P)
fixtures=$repo/tests/fixtures/rename
python=/Library/Developer/CommandLineTools/usr/bin/python3
part=${3:-all}
case $#:$part in
    2:all | 3:old | 3:move) ;;
    *) echo "usage: $0 <work folder> <record folder> [old|move]" >&2; exit 2 ;;
esac
mkdir -p "$1" "$2"
work=$(cd "$1" && pwd -P)
out=$(cd "$2" && pwd -P)
# The rules of the sandbox need the real path, without links.
home=$(cd "$HOME" && pwd -P)

. "$fixtures/guards.sh"
cleanup_on_exit
root=$(mktemp -d /private/tmp/rt.XXXXXX)
cleanup_sweep "$root"
[ -n "${KEEP_TRIAL:-}" ] || cleanup_add "$root"

# A long command, waited for, so that Ctrl-C and SIGTERM are seen at once.
waited() {
    "$@" &
    wait $!
}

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
    (cd "$clone" && CARGO_TARGET_DIR=/tmp/cargo-target/hangar-trial-$name CARGO_BUILD_JOBS=2 \
        /usr/bin/lockf -k /tmp/hangar-cargo.lock nice -n 10 "$HOME/.cargo/bin/cargo" "$@")
}

# clone <folder name> <ref> [<repository>], this one unless one is given.
clone() {
    clone_at "${3:-$repo}" "$work/$1" "$2"
}

# The processes of a real installation, by ps only. Nothing connects to them.
real_daemons() {
    ps -axo pid=,lstart=,args= | grep -E '/(hangar|hangar-preview) daemon serve' |
        grep -v -e grep -e /private/tmp/ -e /tmp/cargo-target/ || true
}

# Run "$@" under the sandbox whose home folder is <home>, from an empty
# environment and from inside the trial folder.
boxed_for() {
    local protected=$1
    shift
    below_root "$root/box"
    # A new session has no controlling terminal: /dev/tty in the sandbox can
    # only be a terminal that the trial makes.
    (cd "$root/box" && exec "$python" -I -B -c \
        'import os, sys; os.setsid(); os.execv(sys.argv[1], sys.argv[1:])' \
        /usr/bin/env -i PATH=/usr/bin:/bin HOME="$root/box" TMPDIR="$root/box" \
        TRIAL_ONLY="${TRIAL_ONLY:-}" \
        /usr/bin/sandbox-exec -D ROOT="$root" -D HOME="$protected" -f "$fixtures/sandbox.sb" "$@")
}

probe() {
    local id=rt$$ fake=$work/probe-home outside=$work/probe-outside listener victim
    local user_tmp
    user_tmp=$(cd "$(getconf DARWIN_USER_TEMP_DIR)" && pwd -P)
    claim_new "$fake"
    claim_new "$outside"
    claim_new "/tmp/hangar-probe-$id"
    claim_new "/tmp/hangar-probe-$id.sock"
    claim_new "/tmp/rt-probe-$id.sock"
    claim_new "$user_tmp/hangar-probe-$id"
    claim_new "$user_tmp/hangar-probe-$id.sock"
    mkdir "$fake" "$outside"
    cp "$fixtures/probe.py" "$root/box/probe.py"
    "$python" -I -B "$fixtures/probe.py" prepare "$fake" "$outside" "$id" "$user_tmp"
    "$python" -I -B "$fixtures/probe-outside.py" "$id" >"$work/listen.log" 2>&1 &
    listener=$!
    /bin/sleep 120 &
    victim=$!
    for _ in $(seq 200); do
        grep -q ready "$work/listen.log" && break
        /bin/sleep 0.05
    done
    grep -q ready "$work/listen.log"
    local tty
    tty=$(awk '/^ready/ { print $2 }' "$work/listen.log")
    # The rules for the home folder are tried on a made-up one first, then,
    # without reading or writing it, on the real one.
    boxed_for "$fake" "$python" -I -B "$root/box/probe.py" \
        check "$fake" "$outside" "$id" "$victim" "$root" "$user_tmp" "$tty" &&
        boxed_for "$home" "$python" -I -B "$root/box/probe.py" real "$home" "$id" || {
        echo "the sandbox does not hold: nothing is started" >&2
        exit 1
    }
    kill "$listener" "$victim"
    wait "$listener" "$victim" 2>/dev/null || true
}

# built <test> <messages of cargo>: the program of that test.
built() {
    "$python" -I -B -c 'import json,sys
for line in open(sys.argv[2]):
    m = json.loads(line)
    if m.get("executable") and m.get("target", {}).get("name") == sys.argv[1]:
        print(m["executable"])' "$1" "$2"
}

mkdir "$root/box"
clone h062 v0.6.2
clone h030 147a9cc
mkdir -p "$work/h062/tests"
cp "$fixtures/record_window.rs" "$work/h062/tests/record_window.rs"
waited cargo_in "$work/h062" 062 build --release --locked --bin hangar
waited cargo_in "$work/h030" 030 build --release --locked --bin hangar
waited cargo_in "$work/h062" 062 test --release --locked --test record_window --no-run \
    --message-format=json >"$work/window.json"
window=$(built record_window "$work/window.json")
[ -x "$window" ]

# The old rush daemons and, as the new one, 0.7.1. "protocol-1" is the last
# commit before `status` got `build` and the protocol.
rush_address=https://github.com/chrischeng-c4/rush.git
for pair in protocol-1:69cce19 0.3.2:v0.3.2 0.3.3:v0.3.3 0.7.0:v0.7.0 0.7.1:v0.7.1; do
    version=${pair%:*}
    clone "rush-$version" "${pair#*:}" "$rush_address"
    waited cargo_in "$work/rush-$version" "rush-$version" build --release --locked --bin rush
done

# The new app: a build with the stop points, which no release has.
if [ "$part" != old ]; then
    waited cargo_in "$repo" new build --locked --features trial-stops --bin rusterm
    waited cargo_in "$repo" new test --locked --features trial-stops --test trial_move \
        --no-run --message-format=json >"$work/move.json"
    move=$(built trial_move "$work/move.json")
    [ -x "$move" ]
    # And as a release is built: without them.
    waited cargo_in "$repo" new test --release --locked --test trial_move \
        --no-run --message-format=json >"$work/release.json"
    release=$(built trial_move "$work/release.json")
    [ -x "$release" ]
    if LC_ALL=C grep -q RUSTERM_TRIAL_STOP "$release"; then
        echo "a release build has the stop points" >&2
        exit 1
    fi
    LC_ALL=C grep -q RUSTERM_TRIAL_STOP "$move"
fi

probe
real_daemons >"$work/real-before"

# Copies in the trial folder, so that the sandbox needs nothing from elsewhere.
cp "$window" "$root/window-062"
cp /tmp/cargo-target/hangar-trial-062/release/hangar "$root/hangar-062"
cp /tmp/cargo-target/hangar-trial-030/release/hangar "$root/hangar-030"

status=0
if [ "$part" != move ]; then
    for pair in 0.3.0:030 0.6.2:062; do
        version=${pair%:*}
        mkdir -p "$root/$version/out"
        cp "$fixtures/trial.py" "$fixtures/sweep.py" "$fixtures/claude" "$fixtures/workspaces-v1.json" "$root/$version/"
        waited boxed_for "$home" "$python" -I -B "$root/$version/trial.py" "$root" "$version" \
            "$root/hangar-${pair#*:}" "$root/window-062" "$root/$version/out" || status=1
        mkdir -p "$out/$version"
        find "$root/$version/out" -name '*.json' -exec cp {} "$out/$version/" \;
    done

    mkdir -p "$root/r/out" "$out/rush"
    cp "$fixtures/rush_trial.py" "$root/r/"
    for version in protocol-1 0.3.2 0.3.3 0.7.0 0.7.1; do
        cp "/tmp/cargo-target/hangar-trial-rush-$version/release/rush" "$root/r/rush-$version"
    done
    for version in protocol-1 0.3.2 0.3.3 0.7.0; do
        waited boxed_for "$home" "$python" -I -B "$root/r/rush_trial.py" "$root" "$version" \
            "$root/r/rush-$version" "$root/r/rush-0.7.1" "$root/r/out" || status=1
    done
    find "$root/r/out" -name '*.json' -exec cp {} "$out/rush/" \;
fi

# The old programs run under the name that the move looks for.
if [ "$part" != old ]; then
    mkdir "$root/new"
    cp /tmp/cargo-target/hangar-trial-new/debug/rusterm "$root/new/rusterm"
    cp "$move" "$root/new/move"
    cp "$release" "$root/new/move-release"
    for version in protocol-1 0.3.2 0.3.3 0.7.0 0.7.1; do
        cp "/tmp/cargo-target/hangar-trial-rush-$version/release/rush" "$root/new/rush-$version"
    done
    for pair in 0.6.2:062 0.3.0:030; do
        version=${pair%:*}
        mkdir -p "$root/m$version/out" "$root/m$version/old" "$out/move"
        cp "$root/hangar-${pair#*:}" "$root/m$version/old/hangar"
        cp "$fixtures/trial.py" "$fixtures/move_trial.py" "$fixtures/compare.py" \
            "$fixtures/sweep.py" "$fixtures/claude" "$fixtures/workspaces-v1.json" \
            "$root/m$version/"
        waited boxed_for "$home" "$python" -I -B "$root/m$version/move_trial.py" "$root" "$version" \
            "$root/m$version/old/hangar" "$root/window-062" "$root/m$version/out" \
            "$root/new/rusterm" "$root/new/move" "$root/new/move-release" || status=1
        cp "$root/m$version/out/move.json" "$out/move/$version.json" || status=1
    done
fi

real_daemons >"$work/real-after"
if cmp -s "$work/real-before" "$work/real-after"; then
    echo "the real background program is unchanged: $(awk '{print $1}' "$work/real-after" | tr '\n' ' ')"
else
    echo "THE REAL BACKGROUND PROGRAM CHANGED" >&2
    status=1
fi
[ -z "${KEEP_TRIAL:-}" ] || echo "trial folder: $root"
exit "$status"
