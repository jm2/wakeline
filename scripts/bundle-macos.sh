#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Build Wakeline.app (one binary for Apple silicon and Intel Macs, with the
# headless server beside the game in Contents/MacOS) and package it:
#   scripts/bundle-macos.sh         dist/wakeline-VERSION-macos.zip
#   scripts/bundle-macos.sh --dmg   dist/wakeline-macos-universal.dmg (release.yml)
# Runs on a Mac with Xcode's command line tools and rustup; macOS can't be
# built from Linux (docs/building.md). The licence notices come from
# dist/THIRD-PARTY-LICENSES.txt if it's there (release.yml puts it there),
# else from scripts/notices.sh (which needs cargo-about).
set -euo pipefail
cd "$(dirname "$0")/.."
dmg=false
case ${1:-} in
"") ;;
--dmg) dmg=true ;;
*) echo "usage: scripts/bundle-macos.sh [--dmg]" >&2; exit 1 ;;
esac
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
export MACOSX_DEPLOYMENT_TARGET=11.0
targets=(aarch64-apple-darwin x86_64-apple-darwin)
rustup target add "${targets[@]}"
for t in "${targets[@]}"; do
    cargo build --profile dist --locked --target "$t" --bin wakeline --bin wakeline-server
done

notices=dist/THIRD-PARTY-LICENSES.txt
[[ -s $notices ]] || scripts/notices.sh "$notices"

app=dist/Wakeline.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
for bin in wakeline wakeline-server; do
    lipo -create -output "$app/Contents/MacOS/$bin" target/{aarch64,x86_64}-apple-darwin/dist/$bin
done
sed "s/@VERSION@/$version/g" packaging/macos/Info.plist > "$app/Contents/Info.plist"
cp assets/icon/wakeline.icns "$app/Contents/Resources/"
cp LICENSE README.md "$notices" "$app/Contents/Resources/"

# Ad-hoc signature: enough to run on Apple silicon. Gatekeeper still warns
# on other Macs until it's signed with a Developer ID and notarized.
codesign --force --sign - "$app/Contents/MacOS/wakeline-server"
codesign --force --sign - "$app"
codesign --verify --strict "$app"

if $dmg; then
    out=dist/wakeline-macos-universal.dmg
    stage=$(mktemp -d -p "${TMPDIR:-/tmp}" wl-dmg.XXXX)
    trap 'rm -rf "$stage"' EXIT
    cp -R "$app" "$stage/"
    ln -s /Applications "$stage/Applications"
    rm -f "$out"
    hdiutil create -volname Wakeline -srcfolder "$stage" -fs HFS+ -format UDZO -ov "$out"
    hdiutil verify "$out"
else
    out=dist/wakeline-$version-macos.zip
    rm -f "$out"
    ditto -c -k --keepParent "$app" "$out"
fi
ls -l "$out"
