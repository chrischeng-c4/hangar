#!/bin/bash
# Put the DMG of a version and its checksum on a draft release. A published release is never changed.
# Usage: draft-release.sh <tag> <folder with the .dmg and the .dmg.sha256>
# gh takes the repository from GH_REPO and the token from GH_TOKEN. See docs/release-dmg.md.
set -euo pipefail
source "$(dirname "$0")/names.sh"

fail() {
    echo "error: $*" >&2
    exit 1
}

tag="${1:?usage: draft-release.sh <tag> <folder>}"
folder="${2:?usage: draft-release.sh <tag> <folder>}"
[[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "\"$tag\" is not a version tag such as v0.8.0"
dmg="$NAMES_MAIN_APP-${tag#v}-arm64.dmg"
cd "$folder"
for file in "$dmg" "$dmg.sha256"; do
    [[ -f "$file" && ! -L "$file" ]] || fail "no file $file in $folder"
done
[[ "$(awk '{ print $2 }' "$dmg.sha256")" == "$dmg" ]] || fail "$dmg.sha256 is not the checksum of $dmg"
shasum -a 256 -c "$dmg.sha256"

# All releases, with the drafts, as "tag<TAB>is a draft". An error is never taken for "no release".
releases="$(gh api --paginate "repos/{owner}/{repo}/releases?per_page=100" \
    --jq '.[] | [.tag_name, .draft] | @tsv')" || fail "cannot list the releases"
drafts=0
while IFS=$'\t' read -r name draft; do
    [[ "$name" == "$tag" ]] || continue
    [[ "$draft" == true ]] || fail "$tag is already published; a published release is not changed"
    drafts=$((drafts + 1))
done <<<"$releases"
[[ "$drafts" -le 1 ]] || fail "there is more than one draft for $tag; remove the ones that are not needed"

if [[ "$drafts" -eq 1 ]]; then
    gh release upload "$tag" "$dmg" "$dmg.sha256" --clobber
    echo "Replaced the files of the draft for $tag. Its text is as it was."
    exit 0
fi

notes="## Install from the DMG

- \`$dmg\` is for Macs with Apple silicon and macOS 14 or later. Open it and drag $NAMES_MAIN_APP to Applications.
- The app is signed ad hoc and **not notarized by Apple**, so macOS blocks its first start. Try to open it once, then choose Open Anyway in System Settings → Privacy & Security.
- After an update, macOS may ask again for permissions such as access to folders and notifications.
- The matching rush is inside the app.
- \`$dmg.sha256\` has the SHA-256 of the DMG."
gh release create "$tag" "$dmg" "$dmg.sha256" --draft --verify-tag \
    --title "$NAMES_MAIN_APP ${tag#v}" --notes "$notes"
echo "Made a draft release for $tag. It is not published."
