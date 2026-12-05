#!/bin/sh
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
cd "$root"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
out=${1:-dist}
app="$out/Obs Lite.app"

rm -rf "$out"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/obs-lite "$app/Contents/MacOS/obs-lite"
sed "s/@VERSION@/$version/g" packaging/macos/Info.plist > "$app/Contents/Info.plist"
cp LICENSE "$app/Contents/Resources/LICENSE"

# Ad-hoc signing lets macOS launch the local build. Release signing and notarisation are handled
# by the distributor, because they require an Apple Developer identity.
codesign --force --deep --sign - "$app" >/dev/null 2>&1 || true
ditto -c -k --sequesterRsrc --keepParent "$app" "$out/obs-lite-$version-macos.zip"
shasum -a 256 "$out/obs-lite-$version-macos.zip"
