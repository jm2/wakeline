#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Build plain archives into dist/, for trying a build on another machine
# (docs/building.md; releases are built by .github/workflows/release.yml):
#   wakeline-VERSION-linux-x86_64.tar.gz
#   wakeline-VERSION-windows-x86_64.zip   (cross-built with MinGW-w64)
#   wakeline-VERSION-source.tar.gz        (the source of exactly this build)
# Usage: scripts/package.sh [linux] [windows]   (default: both)
# Needs cargo-about for the licence notices (scripts/notices.sh), and a tree
# with no changes (the source archive is of HEAD; WAKELINE_DIRTY_OK=1 builds
# anyway). macOS: scripts/bundle-macos.sh. Android: scripts/build-android.sh.
set -euo pipefail
cd "$(dirname "$0")/.."
platforms=("$@")
[ ${#platforms[@]} -eq 0 ] && platforms=(linux windows)

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
scripts/dist.sh >/dev/null # refuses a tree with changes
notices=dist/THIRD-PARTY-LICENSES.txt
scripts/notices.sh "$notices"

stage() { # DIR: the files every platform ships
    mkdir -p "$1"
    cp README.md LICENSE "$notices" "$1/"
}

for p in "${platforms[@]}"; do
    case $p in
    linux)
        target=x86_64-unknown-linux-gnu
        cargo build --profile dist --locked --target $target --bin wakeline --bin wakeline-server
        name=wakeline-$version-linux-x86_64
        rm -rf "dist/$name"; stage "dist/$name"
        cp target/$target/dist/{wakeline,wakeline-server} "dist/$name/"
        cp packaging/linux/io.github.jm2.Wakeline.desktop assets/icon/wakeline.png assets/icon/wakeline.svg "dist/$name/"
        tar -C dist -czf "dist/$name.tar.gz" "$name"
        ;;
    windows)
        target=x86_64-pc-windows-gnu
        cargo build --profile dist --locked --target $target --bin wakeline --bin wakeline-server
        name=wakeline-$version-windows-x86_64
        rm -rf "dist/$name"; stage "dist/$name"
        cp target/$target/dist/{wakeline,wakeline-server}.exe "dist/$name/"
        (cd dist && rm -f "$name.zip" && zip -qr "$name.zip" "$name")
        ;;
    *) echo "unknown platform: $p (linux, windows)" >&2; exit 1 ;;
    esac
    rm -rf "dist/$name"
done
ls -l dist/
