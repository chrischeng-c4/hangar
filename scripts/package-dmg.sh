#!/bin/bash
# Package one signed channel. Never install, register or launch another copy.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
name="Hangar"
identifier="com.faberline.hangar"
binary="hangar"
if [[ "${1:-}" == "--preview" ]]; then
    name="Hangar Preview"
    identifier="com.faberline.hangar.preview"
    binary="hangar-preview"
    shift
fi
app="${1:-$HOME/Applications/$name.app}"
exe="$app/Contents/MacOS/$binary"
plist="$app/Contents/Info.plist"
[[ -x "$exe" && "$(/usr/bin/plutil -extract CFBundleIdentifier raw "$plist")" == "$identifier" \
    && "$(/usr/bin/plutil -extract CFBundleName raw "$plist")" == "$name" \
    && "$(/usr/bin/plutil -extract CFBundleExecutable raw "$plist")" == "$binary" ]] || {
    echo "Expected $name.app ($identifier)" >&2
    exit 1
}
/usr/bin/codesign --verify --deep --strict "$app"
version="$(/usr/bin/plutil -extract CFBundleShortVersionString raw "$plist")"
arch="$(/usr/bin/lipo -archs "$exe" | tr ' ' '-')"
output="$root/target/release/${name// /-}-$version-$arch.dmg"
mkdir -p "$(dirname "$output")"
work="$(mktemp -d "$root/target/release/.hangar-image.XXXXXXXX")"
trap 'rm -rf "$work"' EXIT
mkdir "$work/image"
/usr/bin/ditto "$app" "$work/image/$name.app"
ln -s /Applications "$work/image/Applications"
/usr/bin/hdiutil create -fs HFS+ -format UDZO -volname "$name" \
    -srcfolder "$work/image" "$work/Hangar.dmg"
/usr/bin/hdiutil verify "$work/Hangar.dmg"
mv -f "$work/Hangar.dmg" "$output"
/usr/bin/shasum -a 256 "$output"
