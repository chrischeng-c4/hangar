#!/bin/bash
# Check a finished DMG: mount it read-only, then check its app twice with check-app.sh, once as a copy
# taken out of the image and once in the image itself. See docs/release-dmg.md.
# Usage: check-dmg.sh <path to the .dmg>
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
source "$root/scripts/names.sh"

fail() {
    echo "error: $*" >&2
    exit 1
}

dmg="${1:?usage: check-dmg.sh <path to the .dmg>}"
[[ -f "$dmg" ]] || fail "no file at $dmg"
work="$(cd "$(mktemp -d "$NAMES_CHECK_TMP")" && pwd -P)"
image="$work/image"
mounted=0

# Something such as Spotlight can hold a new image for a moment.
detach() {
    local attempt
    for attempt in 1 2 3 4 5; do
        if /usr/bin/hdiutil detach "$image"; then
            mounted=0
            return 0
        fi
        sleep 2
    done
    return 1
}
cleanup() {
    if [[ "$mounted" -eq 1 ]]; then
        /usr/bin/hdiutil detach -force "$image" >&2 || true
    fi
    # Never into an image that is still mounted.
    rm -rf "$work/copy"
    rmdir "$image" "$work" 2>/dev/null || true
}
trap cleanup EXIT

mkdir "$image" "$work/copy"
/usr/bin/hdiutil verify "$dmg"
/usr/bin/hdiutil attach -readonly -nobrowse -noautoopen -mountpoint "$image" "$dmg"
mounted=1

found="$(cd "$image" && find . -mindepth 1 -maxdepth 1 ! -name '.*' | LC_ALL=C sort)"
[[ "$found" == "./Applications"$'\n'"./$NAMES_MAIN_APP.app" ]] || fail "the image contains: $found"
[[ "$(readlink "$image/Applications")" == /Applications ]] || fail "Applications in the image is not the link"

/usr/bin/ditto "$image/$NAMES_MAIN_APP.app" "$work/copy/$NAMES_MAIN_APP.app"
"$root/scripts/check-app.sh" "$work/copy/$NAMES_MAIN_APP.app"
"$root/scripts/check-app.sh" "$image/$NAMES_MAIN_APP.app"
detach || fail "the image is still in use after the checks"
echo "Checked $dmg"
