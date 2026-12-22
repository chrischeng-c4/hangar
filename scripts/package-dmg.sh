#!/bin/bash
# Package one signed channel. Never install, register or launch another copy.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
source "$root/scripts/names.sh"
name="$NAMES_MAIN_APP"
identifier="$NAMES_MAIN_APP_ID"
binary="$NAMES_MAIN_PROGRAM"
if [[ "${1:-}" == "--preview" ]]; then
    name="$NAMES_PREVIEW_APP"
    identifier="$NAMES_PREVIEW_APP_ID"
    binary="$NAMES_PREVIEW_PROGRAM"
    shift
fi
app="${1:-$NAMES_APPS_DIR/$name.app}"
exe="$app/Contents/MacOS/$binary"
plist="$app/Contents/Info.plist"
[[ -x "$exe" && "$(/usr/bin/plutil -extract CFBundleIdentifier raw "$plist")" == "$identifier" \
    && "$(/usr/bin/plutil -extract CFBundleName raw "$plist")" == "$name" \
    && "$(/usr/bin/plutil -extract CFBundleExecutable raw "$plist")" == "$binary" ]] || {
    echo "Expected $name.app ($identifier)" >&2
    exit 1
}
# An app from an older build has no rush, no licence texts, or a path of the builder in a program.
source "$root/scripts/home-paths.sh"
[[ -x "$app/Contents/Helpers/rush" ]] || {
    echo "error: $name.app has no rush in Contents/Helpers: build it again with scripts/bundle-app.sh" >&2
    exit 1
}
[[ -s "$app/Contents/Resources/$NAMES_RUSH_SHA_FILE" ]] || {
    echo "error: $name.app does not name the commit of its rush in Contents/Resources/$NAMES_RUSH_SHA_FILE: build it again with scripts/bundle-app.sh" >&2
    exit 1
}
[[ -s "$app/Contents/Resources/Licenses/THIRD-PARTY.txt" ]] || {
    echo "error: $name.app has no licence texts in Contents/Resources/Licenses: build it again with scripts/bundle-app.sh" >&2
    exit 1
}
builder_paths=("$root" "${RUSTERM_DIR:-}" "${RUSH_DIR:-}" "${CARGO_HOME:-}")
assert_no_builder_path "$binary" "$exe" "${builder_paths[@]}" || exit 1
assert_no_builder_path rush "$app/Contents/Helpers/rush" "${builder_paths[@]}" || exit 1
/usr/bin/codesign --verify --deep --strict "$app"
version="$(/usr/bin/plutil -extract CFBundleShortVersionString raw "$plist")"
arch="$(/usr/bin/lipo -archs "$exe" | tr ' ' '-')"
output="$root/target/release/${name// /-}-$version-$arch.dmg"
mkdir -p "$(dirname "$output")"
work="$(mktemp -d "$root/target/release/$NAMES_IMAGE_TMP")"
trap 'rm -rf "$work"' EXIT
mkdir "$work/image"
/usr/bin/ditto "$app" "$work/image/$name.app"
ln -s /Applications "$work/image/Applications"
/usr/bin/hdiutil create -fs HFS+ -format UDZO -volname "$name" \
    -srcfolder "$work/image" "$work/$NAMES_DMG_WORK"
/usr/bin/hdiutil verify "$work/$NAMES_DMG_WORK"
mv -f "$work/$NAMES_DMG_WORK" "$output"
/usr/bin/shasum -a 256 "$output"
