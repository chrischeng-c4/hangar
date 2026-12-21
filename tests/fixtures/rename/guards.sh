# What scripts/try-rename.sh may remove and use. Sourced by bash.

CLEANUP_PATHS=()
CLEANUP_FOLDERS=()
SWEEP=$(dirname "${BASH_SOURCE[0]}")/sweep.py

# Remember a file or folder that this script made.
cleanup_add() {
    CLEANUP_PATHS+=("$1")
}

# Remember a trial folder: what still works in it at the end is ended.
cleanup_sweep() {
    CLEANUP_FOLDERS+=("$1")
}

# A file or folder that this script is about to make: refused when it is there
# already, and removed at the end.
claim_new() {
    if [ -e "$1" ] || [ -L "$1" ]; then
        echo "guard: $1 is already there" >&2
        return 1
    fi
    cleanup_add "$1"
}

# The children of a process, and theirs.
descendants() {
    local child
    for child in $(ps -axo pid=,ppid= | awk -v parent="$1" '$2 == parent { print $1 }'); do
        descendants "$child"
        echo "$child"
    done
}

cleanup() {
    local status=$? pid path
    trap - EXIT INT TERM HUP
    for pid in $(descendants $$); do
        kill -TERM "$pid" 2>/dev/null || true
    done
    wait 2>/dev/null || true
    for path in ${CLEANUP_FOLDERS[@]+"${CLEANUP_FOLDERS[@]}"}; do
        /usr/bin/python3 -I -B "$SWEEP" "$path" || true
    done
    for path in ${CLEANUP_PATHS[@]+"${CLEANUP_PATHS[@]}"}; do
        rm -rf -- "$path"
    done
    exit "$status"
}

# Run cleanup at the end, also after an error, Ctrl-C or SIGTERM. A long
# command is started with & and waited for, so that a signal is seen at once.
cleanup_on_exit() {
    trap cleanup EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM
    trap 'exit 129' HUP
}

common_dir() {
    (cd "$1" && cd "$(git rev-parse --git-common-dir)" && pwd -P)
}

same_repository() {
    if [ -d "$1" ]; then
        [ -d "$2" ] && [ "$(common_dir "$2")" = "$(common_dir "$1")" ]
    else
        [ "$2" = "$1" ]
    fi
}

# Fails when <folder> is there and is no clone of <repo>: a folder with a
# repository, or the address of one.
require_clone_of() {
    local repo=$1 folder=$2 top origin
    [ -e "$folder" ] || return 0
    top=$(git -C "$folder" rev-parse --show-toplevel 2>/dev/null) &&
        [ "$top" = "$(cd "$folder" && pwd -P)" ] &&
        origin=$(git -C "$folder" config remote.origin.url) &&
        same_repository "$repo" "$origin" && return 0
    echo "guard: $folder is not a clone of $repo" >&2
    return 1
}

# clone_at <repo> <folder> <ref>: <folder> is a clone of <repo> at <ref>. A
# folder with changes is left as it is.
clone_at() {
    local repo=$1 folder=$2 ref=$3
    require_clone_of "$repo" "$folder" || return 1
    [ -d "$folder" ] || git clone -q "$repo" "$folder" || return 1
    if [ -n "$(git --no-optional-locks -C "$folder" status --porcelain --untracked-files=no)" ]; then
        echo "guard: $folder has changes" >&2
        return 1
    fi
    # A checkout writes the index also when nothing changes, and rush is then
    # built again.
    [ "$(git -C "$folder" rev-parse HEAD)" = "$(git -C "$folder" rev-parse -q --verify "$ref^{commit}")" ] &&
        ! git -C "$folder" symbolic-ref -q HEAD >/dev/null && return
    git -C "$folder" checkout -q --detach "$ref"
}
