#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Build the Android app: dist/wakeline-VERSION-android.apk
# Usage: scripts/build-android.sh [--abi ABI]... [--profile dist|release]
#   ABIs: arm64-v8a and armeabi-v7a (phones, 64- and 32-bit), x86_64 and x86
#   (emulators, Chromebooks). Default: all four in one "fat" APK, which
#   installs anywhere, and the dist profile.
# Needs the Android SDK (build-tools, a platform) and NDK, and cargo-about
# for the licence notices; see docs/building.md. Signs with a debug key
# unless WAKELINE_KEYSTORE is set (with WAKELINE_KEYSTORE_PASS and
# WAKELINE_KEY_ALIAS).
set -euo pipefail
cd "$(dirname "$0")/.."

abis=(); profile=dist
while [ $# -gt 0 ]; do
    case $1 in
    --abi) abis+=("$2"); shift 2 ;;
    --profile) profile=$2; shift 2 ;;
    *) echo "unknown option $1" >&2; exit 2 ;;
    esac
done
[ ${#abis[@]} -eq 0 ] && abis=(arm64-v8a armeabi-v7a x86_64 x86)

# The SDK: $ANDROID_HOME if it exists, else Android Studio's default place.
sdk=${ANDROID_HOME:-}
[ -d "$sdk" ] || sdk=$HOME/Android/Sdk
[ -d "$sdk" ] || { echo "no Android SDK: set ANDROID_HOME" >&2; exit 1; }
ndk=${ANDROID_NDK_ROOT:-${ANDROID_NDK_HOME:-}}
[ -d "$ndk" ] || ndk=$(ls -d "$sdk"/ndk/* 2>/dev/null | sort -V | tail -1)
[ -d "$ndk" ] || { echo "no Android NDK: install one with the SDK manager" >&2; exit 1; }
tools=$(ls -d "$sdk"/build-tools/* | sort -V | tail -1)
platform=$(ls -d "$sdk"/platforms/android-* | sort -V | tail -1)
api_target=${platform##*android-}
api_target=${api_target%%[.-]*} # android-37.2 is API 37
api_min=26 # AAudio, which the sound output needs
host=$(uname -s | tr '[:upper:]' '[:lower:]')-x86_64
llvm=$ndk/toolchains/llvm/prebuilt/$host/bin
export ANDROID_HOME=$sdk ANDROID_SDK_ROOT=$sdk ANDROID_NDK_ROOT=$ndk ANDROID_NDK_HOME=$ndk

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
IFS=.- read -r major minor patch _ <<<"$version"
code=$((major * 10000 + minor * 100 + patch))

work=target/android
rm -rf "$work/apk"; mkdir -p "$work/apk" dist

for abi in "${abis[@]}"; do
    # Rust's target, and the NDK's name for the same (they differ for ARMv7).
    case $abi in
    arm64-v8a) triple=aarch64-linux-android; cc=$triple ;;
    armeabi-v7a) triple=armv7-linux-androideabi; cc=armv7a-linux-androideabi ;;
    x86_64) triple=x86_64-linux-android; cc=$triple ;;
    x86) triple=i686-linux-android; cc=$triple ;;
    *) echo "unknown ABI $abi (arm64-v8a, armeabi-v7a, x86_64, x86)" >&2; exit 2 ;;
    esac
    rustup target list --installed | grep -qx "$triple" || rustup target add "$triple"
    env=${triple//-/_}
    clang=$llvm/$cc$api_min-clang
    export "CARGO_TARGET_${env^^}_LINKER=$clang" "CC_$env=$clang" "CXX_$env=$clang++" "AR_$env=$llvm/llvm-ar"
    cargo build --profile "$profile" --target "$triple" -p wakeline-android
    mkdir -p "$work/apk/lib/$abi"
    cp "target/$triple/$profile/libwakeline.so" "$work/apk/lib/$abi/"
done

sed "s/@VERSION@/$version/g" packaging/android/AndroidManifest.xml > "$work/AndroidManifest.xml"
"$tools/aapt2" compile --dir packaging/android/res -o "$work/res.zip"
"$tools/aapt2" link -o "$work/unsigned.apk" -I "$platform/android.jar" \
    --manifest "$work/AndroidManifest.xml" "$work/res.zip" \
    --min-sdk-version "$api_min" --target-sdk-version "$api_target" \
    --version-code "$code" --version-name "$version"
mkdir -p "$work/apk/assets"
cp LICENSE "$work/apk/assets/"
scripts/notices.sh "$work/apk/assets/THIRD-PARTY-LICENSES.txt"
(cd "$work/apk" && zip -qr ../unsigned.apk lib assets)
"$tools/zipalign" -f -P 16 4 "$work/unsigned.apk" "$work/aligned.apk"

ks=${WAKELINE_KEYSTORE:-$work/debug.keystore}
pass=${WAKELINE_KEYSTORE_PASS:-android}
alias=${WAKELINE_KEY_ALIAS:-androiddebugkey}
if [ ! -f "$ks" ] && [ -z "${WAKELINE_KEYSTORE:-}" ]; then
    keytool -genkeypair -keystore "$ks" -storepass android -keypass android \
        -alias androiddebugkey -keyalg RSA -keysize 2048 -validity 10000 \
        -dname "CN=Wakeline debug" >/dev/null
fi
out=dist/wakeline-$version-android.apk
"$tools/apksigner" sign --ks "$ks" --ks-pass "pass:$pass" --ks-key-alias "$alias" --out "$out" "$work/aligned.apk"
ls -l "$out"
