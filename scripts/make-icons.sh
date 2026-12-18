#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Render the app icons from the SVG sources in assets/icon/:
#   wakeline.ico   Windows (16-256 px), embedded in the .exe
#   wakeline.icns  macOS (16-1024 px), for Wakeline.app
#   wakeline.png   1024 px
#   packaging/linux/icons/hicolor/*/apps/io.github.jm2.Wakeline.*
#                  Linux desktops' icon theme sizes (16-512 px and the SVG),
#                  for the deb, rpm, Arch, Flatpak and AppImage packages
#   packaging/android/res/mipmap-*   Android launcher icons (the adaptive
#                  icon's foreground comes from wakeline-foreground.svg)
# The 16-32 px sizes come from wakeline-small.svg, which drops the lattice
# and the glow that turn to mush at that size.
# Needs rsvg-convert (librsvg) or ImageMagick 7 with SVG support for the
# rasterising, ImageMagick (6 or 7) for the .ico, and python3.
set -euo pipefail
cd "$(dirname "$0")/../assets/icon"
work=$(mktemp -d -p "${TMPDIR:-/var/tmp}" wl-icons.XXXX)
trap 'rm -rf "$work"' EXIT

if command -v magick >/dev/null; then im=magick; else im=convert; fi
# No metadata, so re-rendering unchanged sources gives the same bytes.
# shellcheck disable=SC2054 # the comma is ImageMagick's, inside one argument
png=(-strip -define png:exclude-chunks=date,time)

svg() { # SRC SIZE OUT
    if command -v rsvg-convert >/dev/null; then
        rsvg-convert -w "$2" -h "$2" "$1" -o "$work/raw.png"
        $im "$work/raw.png" "${png[@]}" "PNG32:$3"
    else
        magick -background none -density 384 "$1" -resize "$2x$2" "${png[@]}" "PNG32:$3"
    fi
}
for s in 16 24 32 48 64 128 256 512 1024; do
    src=wakeline.svg
    [ "$s" -le 32 ] && src=wakeline-small.svg
    svg "$src" "$s" "$work/$s.png"
done

$im "$work"/{16,24,32,48,64,128,256}.png wakeline.ico
cp "$work/1024.png" wakeline.png

# An .icns file is a list of (type, length, PNG data) entries.
python3 -I - "$work" wakeline.icns <<'PY'
import struct, sys
work, out = sys.argv[1], sys.argv[2]
entries = [("icp4", 16), ("icp5", 32), ("icp6", 64), ("ic07", 128), ("ic08", 256),
           ("ic09", 512), ("ic10", 1024), ("ic11", 32), ("ic12", 64), ("ic13", 256), ("ic14", 512)]
body = b""
for kind, size in entries:
    png = open(f"{work}/{size}.png", "rb").read()
    body += kind.encode() + struct.pack(">I", len(png) + 8) + png
open(out, "wb").write(b"icns" + struct.pack(">I", len(body) + 8) + body)
PY

hicolor=../../packaging/linux/icons/hicolor
for s in 16 24 32 48 64 128 256 512; do
    mkdir -p "$hicolor/${s}x$s/apps"
    cp "$work/$s.png" "$hicolor/${s}x$s/apps/io.github.jm2.Wakeline.png"
done
mkdir -p "$hicolor/scalable/apps"
cp wakeline.svg "$hicolor/scalable/apps/io.github.jm2.Wakeline.svg"

res=../../packaging/android/res
for d in mdpi:48 hdpi:72 xhdpi:96 xxhdpi:144 xxxhdpi:192; do
    mkdir -p "$res/mipmap-${d%%:*}"
    svg wakeline.svg "${d#*:}" "$res/mipmap-${d%%:*}/ic_launcher.png"
done
# Adaptive icons are 108 dp; xxxhdpi is 4 px per dp, and Android scales down.
svg wakeline-foreground.svg 432 "$res/mipmap-xxxhdpi/ic_launcher_foreground.png"

ls -l wakeline.ico wakeline.icns wakeline.png
