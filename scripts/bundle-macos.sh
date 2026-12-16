#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Build Wakeline.app (one binary for Apple silicon and Intel Macs) and
# zip it into dist/. Runs on a Mac with Xcode's command line tools and
# rustup; macOS can't be built from Linux (docs/building.md).
# Untested so far: no Mac to hand when it was written.
set -euo pipefail
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
export MACOSX_DEPLOYMENT_TARGET=11.0
targets=(aarch64-apple-darwin x86_64-apple-darwin)
rustup target add "${targets[@]}"
for t in "${targets[@]}"; do
    cargo build --profile dist --target "$t" --bin wakeline --bin wakeline-server
done

app=dist/Wakeline.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
lipo -create -output "$app/Contents/MacOS/wakeline" target/{aarch64,x86_64}-apple-darwin/dist/wakeline
lipo -create -output dist/wakeline-server target/{aarch64,x86_64}-apple-darwin/dist/wakeline-server
sed "s/@VERSION@/$version/g" packaging/macos/Info.plist > "$app/Contents/Info.plist"
cp assets/icon/wakeline.icns "$app/Contents/Resources/"

scripts/notices.sh "$app/Contents/Resources/THIRD-PARTY-LICENSES.txt"
cp LICENSE README.md "$app/Contents/Resources/"

# Ad-hoc signature: enough to run on Apple silicon. Gatekeeper still warns
# on other Macs until it's signed with a Developer ID and notarized.
codesign --force --sign - "$app/Contents/MacOS/wakeline" "$app"
codesign --force --sign - dist/wakeline-server

name=wakeline-$version-macos
rm -f "dist/$name.zip"
ditto -c -k --keepParent "$app" "dist/$name.zip"
ls -l dist/
