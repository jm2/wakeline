#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Build dist/wakeline-linux-ARCH.AppImage from this checkout (release.yml runs
# it on Ubuntu 22.04, so the AppImage runs on glibc 2.35 and later):
#   scripts/build-appimage.sh
# Needs the game's build dependencies (pkg-config, ALSA, udev, Wayland and
# xkbcommon headers), mksquashfs (squashfs-tools 4.5+) and curl, and the
# licence notices in dist/THIRD-PARTY-LICENSES.txt (scripts/notices.sh writes
# them; it needs cargo-about).
#
# An AppImage is the AppImage type2 runtime followed by a squashfs image of an
# AppDir. The runtime is the release pinned below, downloaded once into
# ~/.cache/wakeline and checked against its SHA-256 (APPIMAGE_RUNTIME names a
# local copy instead).
#
# The image bundles no libraries. The game links only the C library, ALSA,
# udev and Wayland, and loads Vulkan, xkbcommon and the X11 libraries at run
# time, all of which every Linux desktop has; the server links only the C
# library. The build fails if either links anything else, rather than ship
# an AppImage that needs a library its users may not have.
set -euo pipefail
cd "$(dirname "$0")/.."

ARCH=$(uname -m)
# https://github.com/AppImage/type2-runtime/releases (the same pins as the
# sibling projects'; checked against the downloads 2026-12-18).
RUNTIME_RELEASE=20251108
case $ARCH in
    x86_64) RUNTIME_SHA256=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d ;;
    aarch64) RUNTIME_SHA256=00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444 ;;
    *) echo "build-appimage: no AppImage runtime is pinned for $ARCH" >&2; exit 1 ;;
esac
# What the binaries may link (DT_NEEDED): the C library and, for the game,
# the three libraries every desktop has.
ALLOWED='^(libc\.so\.6|libm\.so\.6|libgcc_s\.so\.1|libpthread\.so\.0|libdl\.so\.2|librt\.so\.1|ld-linux-(x86-64|aarch64)\.so\.[12]|libasound\.so\.2|libudev\.so\.1|libwayland-client\.so\.0)$'

fail() { echo "build-appimage: $*" >&2; exit 1; }
for tool in cargo mksquashfs curl readelf sha256sum; do
    command -v "$tool" >/dev/null || fail "needs $tool"
done
notices=dist/THIRD-PARTY-LICENSES.txt
[[ -s $notices ]] || fail "no $notices: run scripts/notices.sh $notices first"
out=dist/wakeline-linux-$ARCH.AppImage

cargo build --release --locked --bin wakeline --bin wakeline-server
for bin in wakeline wakeline-server; do
    bad=$(readelf -d "target/release/$bin" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p' | grep -Ev "$ALLOWED" || true)
    [[ -z $bad ]] || fail "$bin links libraries the AppImage would need to bundle: $bad"
done

work=$(mktemp -d -p "${TMPDIR:-/var/tmp}" wl-appimage.XXXX)
trap 'rm -rf "$work"' EXIT
app=$work/AppDir
id=io.github.jm2.Wakeline
install -Dm755 packaging/appimage/AppRun "$app/AppRun"
install -Dm755 target/release/wakeline "$app/usr/bin/wakeline"
install -Dm755 target/release/wakeline-server "$app/usr/bin/wakeline-server"
install -Dm644 packaging/linux/$id.desktop "$app/usr/share/applications/$id.desktop"
install -Dm644 packaging/linux/$id.metainfo.xml "$app/usr/share/metainfo/$id.appdata.xml"
for icon in packaging/linux/icons/hicolor/*/apps/$id.*; do
    install -Dm644 "$icon" "$app/usr/share/${icon#packaging/linux/}"
done
install -Dm644 LICENSE "$app/usr/share/doc/wakeline/LICENSE"
install -Dm644 README.md "$app/usr/share/doc/wakeline/README.md"
install -Dm644 "$notices" "$app/usr/share/doc/wakeline/THIRD-PARTY-LICENSES.txt"
# The AppImage's own desktop entry and icon, at the top of the AppDir.
cp packaging/linux/$id.desktop "$app/"
cp packaging/linux/icons/hicolor/256x256/apps/$id.png "$app/$id.png"
ln -s "$id.png" "$app/.DirIcon"

runtime=${APPIMAGE_RUNTIME:-}
if [[ -z $runtime ]]; then
    runtime=${XDG_CACHE_HOME:-$HOME/.cache}/wakeline/appimage-runtime-$RUNTIME_RELEASE-$ARCH
    if [[ ! -f $runtime ]]; then
        echo "downloading the AppImage runtime $RUNTIME_RELEASE ($ARCH)"
        mkdir -p "${runtime%/*}"
        curl -fsSL --proto '=https' -o "$runtime.part" \
            "https://github.com/AppImage/type2-runtime/releases/download/$RUNTIME_RELEASE/runtime-$ARCH"
        mv "$runtime.part" "$runtime"
    fi
fi
echo "$RUNTIME_SHA256  $runtime" | sha256sum -c --quiet - >/dev/null 2>&1 \
    || fail "$runtime isn't the pinned AppImage runtime $RUNTIME_RELEASE (SHA-256 $RUNTIME_SHA256)"

# Fixed owners and times, so the same build gives the same image.
mksquashfs "$app" "$work/image.squashfs" -comp zstd -Xcompression-level 19 \
    -root-owned -noappend -no-xattrs -mkfs-time 0 -all-time 0 -quiet
mkdir -p dist
cat "$runtime" "$work/image.squashfs" > "$out.part"
chmod 755 "$out.part"
mv "$out.part" "$out"
ls -l "$out"
