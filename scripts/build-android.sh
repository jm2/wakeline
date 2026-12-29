#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Build the Android app: dist/wakeline-VERSION-android.apk, or with
# --bundle the Android App Bundle for Google Play, dist/wakeline-VERSION-android.aab
# Usage: scripts/build-android.sh [--abi arm64-v8a|x86_64]... [--profile dist|release]
#                                [--bundle] [--debug-key]
#   Default: both ABIs in one "fat" APK (arm64 phones and tablets, x86_64
#   emulators and Chromebooks), the dist profile. No 32-bit builds.
# Needs the Android SDK (build-tools, a platform) and NDK, and cargo-about
# for the licence notices (unless dist/THIRD-PARTY-LICENSES.txt is there);
# --bundle needs bundletool too ($BUNDLETOOL, the path to its jar, or a
# bundletool command). See docs/building.md.
# Signing: with WAKELINE_KEYSTORE, WAKELINE_KEYSTORE_PASS and
# WAKELINE_KEY_ALIAS, that key (the password is passed to the signing tools
# through the environment, never on a command line). Otherwise a debug key in
# target/android/, which a dist or --bundle build uses only when asked with
# --debug-key: an app signed with it can't be updated by one signed with the
# release key, so it's for trying out, not for handing out.
set -euo pipefail
cd "$(dirname "$0")/.."

abis=(); profile=dist; bundle=; debug_key=
while [ $# -gt 0 ]; do
    case $1 in
    --abi) abis+=("$2"); shift 2 ;;
    --profile) profile=$2; shift 2 ;;
    --bundle) bundle=1; shift ;;
    --debug-key) debug_key=1; shift ;;
    *) echo "unknown option $1" >&2; exit 2 ;;
    esac
done
[ ${#abis[@]} -eq 0 ] && abis=(arm64-v8a x86_64)
if [ -n "${WAKELINE_KEYSTORE:-}" ]; then
    [ -f "$WAKELINE_KEYSTORE" ] || { echo "WAKELINE_KEYSTORE: no file $WAKELINE_KEYSTORE" >&2; exit 1; }
    [ -n "${WAKELINE_KEYSTORE_PASS:-}" ] || { echo "WAKELINE_KEYSTORE needs WAKELINE_KEYSTORE_PASS" >&2; exit 1; }
    [ -n "${WAKELINE_KEY_ALIAS:-}" ] || { echo "WAKELINE_KEYSTORE needs WAKELINE_KEY_ALIAS" >&2; exit 1; }
elif [ -z "$debug_key" ] && { [ "$profile" = dist ] || [ -n "$bundle" ]; }; then
    echo "no release key (WAKELINE_KEYSTORE): add --debug-key to sign this build with a throwaway key for testing" >&2
    exit 1
fi

# The SDK: $ANDROID_HOME if it exists, else Android Studio's default place.
sdk=${ANDROID_HOME:-}
[ -d "$sdk" ] || sdk=$HOME/Android/Sdk
[ -d "$sdk" ] || { echo "no Android SDK: set ANDROID_HOME" >&2; exit 1; }
ndk=${ANDROID_NDK_ROOT:-${ANDROID_NDK_HOME:-}}
[ -d "$ndk" ] || ndk=$(ls -d "$sdk"/ndk/* 2>/dev/null | sort -V | tail -1)
[ -d "$ndk" ] || { echo "no Android NDK: install one with the SDK manager" >&2; exit 1; }
tools=$(ls -d "$sdk"/build-tools/* | sort -V | tail -1)
# Platforms are android-36, android-36-ext19, android-37.0 and the like;
# previews (android-38.0-beta1, android-canary-...) are left alone.
platform=$(printf '%s\n' "$sdk"/platforms/android-* | grep -E '/android-[0-9]+(\.[0-9]+)?(-ext[0-9]+)?$' | sort -V | tail -1)
[ -n "$platform" ] || { echo "no Android platform: install one with the SDK manager" >&2; exit 1; }
api_target=${platform##*android-}
api_target=${api_target%%[.-]*} # the target SDK is the major API level
api_min=26 # AAudio, which the sound output needs
host=$(uname -s | tr '[:upper:]' '[:lower:]')-x86_64
llvm=$ndk/toolchains/llvm/prebuilt/$host/bin
export ANDROID_HOME=$sdk ANDROID_SDK_ROOT=$sdk ANDROID_NDK_ROOT=$ndk ANDROID_NDK_HOME=$ndk

# bundletool puts the bundle together; look for it before the long build.
if [ -n "$bundle" ]; then
    if [ -n "${BUNDLETOOL:-}" ]; then
        [ -f "$BUNDLETOOL" ] || { echo "BUNDLETOOL is set but $BUNDLETOOL isn't there" >&2; exit 1; }
        bundletool=(java -jar "$BUNDLETOOL")
    elif command -v bundletool >/dev/null; then
        bundletool=(bundletool)
    else
        echo "--bundle needs bundletool: set BUNDLETOOL to its jar (bundletool-all-VERSION.jar from github.com/google/bundletool/releases)" >&2
        exit 1
    fi
fi

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
IFS=.- read -r major minor patch _ <<<"$version"
code=$((major * 10000 + minor * 100 + patch))

work=target/android
rm -rf "$work/apk"; mkdir -p "$work/apk" dist

for abi in "${abis[@]}"; do
    case $abi in
    arm64-v8a) triple=aarch64-linux-android ;;
    x86_64) triple=x86_64-linux-android ;;
    *) echo "unknown ABI $abi (arm64-v8a, x86_64; no 32-bit builds)" >&2; exit 2 ;;
    esac
    rustup target list --installed | grep -qx "$triple" || rustup target add "$triple"
    env=${triple//-/_}
    clang=$llvm/$triple$api_min-clang
    export "CARGO_TARGET_${env^^}_LINKER=$clang" "CC_$env=$clang" "CXX_$env=$clang++" "AR_$env=$llvm/llvm-ar"
    cargo build --profile "$profile" --locked --target "$triple" -p wakeline-android
    mkdir -p "$work/apk/lib/$abi"
    cp "target/$triple/$profile/libwakeline.so" "$work/apk/lib/$abi/"
    # Phones with 16 KB pages need each segment aligned to 16 KB, as NDK r28
    # and later link by default (docs/building.md).
    for align in $("$llvm/llvm-readelf" -lW "$work/apk/lib/$abi/libwakeline.so" | awk '$1 == "LOAD" { print $NF }'); do
        if ((align < 16384)); then
            echo "warning: the $abi library isn't aligned for 16 KB pages, which Google Play requires: use NDK r28 or later" >&2
            break
        fi
    done
done

# Android's Local Network Permission docs specify omitting ACCESS_LOCAL_NETWORK
# when targeting SDK 36 or lower (where INTERNET grants implicit LAN access).
if ((api_target < 37)); then
    sed -e "s/@VERSION@/$version/g" -e '/ACCESS_LOCAL_NETWORK/d' packaging/android/AndroidManifest.xml > "$work/AndroidManifest.xml"
else
    sed "s/@VERSION@/$version/g" packaging/android/AndroidManifest.xml > "$work/AndroidManifest.xml"
fi
"$tools/aapt2" compile --dir packaging/android/res -o "$work/res.zip"
# An APK holds the manifest and resource table in Android's binary XML; a
# bundle holds them as protocol buffers, which bundletool turns into
# binary XML for each device's APKs.
link=("$tools/aapt2" link -I "$platform/android.jar"
    --manifest "$work/AndroidManifest.xml" "$work/res.zip"
    --min-sdk-version "$api_min" --target-sdk-version "$api_target"
    --version-code "$code" --version-name "$version")
mkdir -p "$work/apk/assets"
cp LICENSE "$work/apk/assets/"
# The licence of every crate in the app, as the desktop archives carry
# (scripts/notices.sh; release.yml writes them to dist/ for every package).
# A release must have them; a quick test build may skip them.
if [ -s dist/THIRD-PARTY-LICENSES.txt ]; then
    cp dist/THIRD-PARTY-LICENSES.txt "$work/apk/assets/"
elif command -v cargo-about >/dev/null; then
    scripts/notices.sh "$work/apk/assets/THIRD-PARTY-LICENSES.txt"
elif [ "$profile" = dist ]; then
    echo "needs cargo-about for the licence notices: cargo install cargo-about --features cli" >&2
    exit 1
else
    echo "warning: no cargo-about, so this build has no third-party licence notices" >&2
fi

if [ -n "${WAKELINE_KEYSTORE:-}" ]; then
    ks=$WAKELINE_KEYSTORE alias=$WAKELINE_KEY_ALIAS
    export SIGN_PASS=$WAKELINE_KEYSTORE_PASS
else
    ks=$work/debug.keystore alias=androiddebugkey
    export SIGN_PASS=android
    if [ ! -f "$ks" ]; then
        keytool -genkeypair -keystore "$ks" -storepass:env SIGN_PASS -keypass:env SIGN_PASS \
            -alias androiddebugkey -keyalg RSA -keysize 2048 -validity 10000 \
            -dname "CN=Wakeline debug" >/dev/null
    fi
fi

if [ -n "$bundle" ]; then
    # One module, base, laid out as bundletool wants it: manifest/, the
    # resource table and res/ from aapt2, then lib/ and assets/.
    "${link[@]}" --proto-format -o "$work/base.apk"
    rm -rf "$work/base" "$work/base.zip"; mkdir -p "$work/base/manifest"
    (cd "$work/base" && unzip -q ../base.apk && mv AndroidManifest.xml manifest/)
    cp -r "$work/apk/lib" "$work/apk/assets" "$work/base/"
    (cd "$work/base" && zip -qr ../base.zip .)
    out=dist/wakeline-$version-android.aab
    "${bundletool[@]}" build-bundle --modules="$work/base.zip" --output="$out" --overwrite
    # Google Play takes a bundle signed with the upload key; it signs the
    # APKs it makes from it with the app signing key.
    jarsigner -keystore "$ks" -storepass:env SIGN_PASS "$out" "$alias" >/dev/null
    if [ -z "${WAKELINE_KEYSTORE:-}" ]; then
        echo "note: signed with the debug key; Google Play wants the upload key (WAKELINE_KEYSTORE)" >&2
    fi
    ls -l "$out"
    exit 0
fi

"${link[@]}" -o "$work/unsigned.apk"
(cd "$work/apk" && zip -qr ../unsigned.apk lib assets)
"$tools/zipalign" -f -P 16 4 "$work/unsigned.apk" "$work/aligned.apk"
out=dist/wakeline-$version-android.apk
"$tools/apksigner" sign --ks "$ks" --ks-pass env:SIGN_PASS --ks-key-alias "$alias" --out "$out" "$work/aligned.apk"
if [ -z "${WAKELINE_KEYSTORE:-}" ]; then
    echo "note: signed with the throwaway debug key ($ks): for testing only" >&2
fi
ls -l "$out"
