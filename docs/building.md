# Building and releases

Wakeline builds with stable Rust (via rustup) on Linux, Windows and macOS.
The release archives are made on Linux: Linux natively, and Windows and
Android by cross-compiling. macOS has to be built on a Mac. The scripts
here follow nodewright's, so the two projects release the same way.

## On your own machine

```sh
cargo build --release          # target/release/wakeline and wakeline-server
```

Every platform needs a C compiler, and may need cmake, for the TLS library
under the networking (aws-lc-rs).

- **Linux** also needs the headers for sound, gamepads and Wayland. On
  Debian or Ubuntu: `apt install pkg-config libasound2-dev libudev-dev
  libwayland-dev libxkbcommon-dev`. On Fedora: `dnf install alsa-lib-devel
  systemd-devel wayland-devel libxkbcommon-devel`. At run time the game
  needs those libraries and a Vulkan driver.
- **Windows** works with rustup's default MSVC toolchain (Visual Studio
  Build Tools); if the aws-lc-rs build asks for NASM, its own build notes
  cover that. The build script puts the icon and version details in
  `wakeline.exe` with whichever resource compiler the toolchain has.
- **macOS** needs Xcode's command line tools, and cmake (for example from
  Homebrew).

Settings are saved to `~/.config/wakeline/settings.txt` on Linux,
`%APPDATA%\Wakeline` on Windows, `~/Library/Application Support/Wakeline`
on macOS, and the app's private storage on Android. `WAKELINE_CONFIG`
names a different folder.

## Releases

A release is built by `.github/workflows/release.yml`. A maintainer runs
it by hand on an annotated tag, as the sibling projects do (transom,
balun):

```sh
gh workflow run release.yml --ref vX.Y.Z -f tag=vX.Y.Z
```

Run it with no tag for a dry run of a branch, which publishes nothing.

Before tagging:
- give `[workspace.package]` in `Cargo.toml` the new version, and run
  `cargo update --workspace` so `Cargo.lock` agrees;
- set `pkgver` in `packaging/arch/PKGBUILD` (a prerelease has its own
  spelling: `scripts/release_check.py` says what it should be; the RPM's
  version is worked out from the tag, with `--rpm-version`);
- add a `<release>` to `packaging/linux/io.github.jm2.Wakeline.metainfo.xml`;
- move `CHANGELOG.md`'s Unreleased notes under `## [X.Y.Z]`, with its
  compare link at the end.

`scripts/release_check.py --tag vX.Y.Z` checks all of these at once.

The workflow:
1. Refuses a run that isn't on the tag, a lightweight tag, or a tag whose
   commit isn't on main.
2. Checks the versions.
3. Writes the licence notices once (cargo-about 0.9.3) and builds every
   package from the tagged commit with `--locked` and no cache. Every
   action is pinned by commit, and every build container by digest.
4. Checksums exactly the assets below into `SHA256SUMS.txt`.
5. Attests their build provenance and verifies it as a player would.
6. Creates a draft release, with the tag's `CHANGELOG.md` section as its
   notes. Nothing is public until the draft is published by hand.

| Asset | What it is | Built on |
|---|---|---|
| `wakeline-amd64.deb`, `wakeline-arm64.deb` | Debian and Ubuntu package | Ubuntu 22.04 |
| `wakeline-x86_64.rpm`, `wakeline-aarch64.rpm` | Fedora package (cargo-generate-rpm) | Fedora 45 |
| `wakeline-x86_64.pkg.tar.zst` | Arch package (`packaging/arch/PKGBUILD`) | Arch |
| `wakeline-linux-x86_64.flatpak`, `wakeline-linux-aarch64.flatpak` | Flatpak bundle (`packaging/flatpak/`) | Freedesktop 26.08 |
| `wakeline-linux-x86_64.AppImage`, `wakeline-linux-aarch64.AppImage` | AppImage (`scripts/build-appimage.sh`) | Ubuntu 22.04 |
| `wakeline-macos-universal.dmg` | the app for Apple silicon and Intel | macOS 15 |
| `wakeline-windows-x86_64.zip`, `wakeline-windows-aarch64.zip` | portable folder | Windows (MSVC) |
| `wakeline-windows-x86_64-setup.exe`, `wakeline-windows-aarch64-setup.exe` | installer (Inno Setup) | Windows (MSVC) |
| `wakeline-android.apk` | arm64 and x86_64 in one | Ubuntu 24.04 |

Each package installs both `wakeline` and `wakeline-server`, with LICENSE
and THIRD-PARTY-LICENSES.txt.
- The Linux packages install the desktop file, the AppStream metainfo
  and the icons under the app ID `io.github.jm2.Wakeline`.
- The AppImage runs the game. Run `--server` (or symlink it as
  `wakeline-server`) for the server.
- The deb and AppImage are built on Ubuntu 22.04 (glibc 2.35), so they
  run there, on Debian 12 and on anything newer.
- GitHub's own source archives of the tag are the release's source.

To check a download, see [SECURITY.md](../SECURITY.md).

Only some of this has run so far:
- `scripts/release_check.py`, its tests and the workflow rules
  (`scripts/test_workflows.py`) pass;
- the workflows pass actionlint (with shellcheck) and zizmor;
- the AppImage builds in an Ubuntu 22.04 container, with both binaries,
  the desktop file, the metainfo and the notices, needing glibc 2.35;
- cargo-generate-rpm 0.21.0 packages the binaries, with a prerelease's
  version spelled as RPM sorts it (`0.1.0~alpha.1`, before `0.1.0`), though
  not yet on Fedora itself;
- the Android APK builds.

The Flatpak, Arch, deb, macOS and Windows jobs first run with the
workflow.

### Android signing

Android installs an update only if it's signed with the installed app's
key, so every release needs the same one. Losing it means every player
must uninstall Wakeline to get the next release. Make it once, and keep it
and its password somewhere safe outside GitHub too:

```sh
keytool -genkeypair -keystore wakeline-android.p12 -storetype PKCS12 -alias wakeline \
    -keyalg RSA -keysize 4096 -validity 36500 -dname "CN=Wakeline"   # asks for a password
base64 -w0 wakeline-android.p12 |
    gh secret set ANDROID_KEYSTORE --env android-release --repo jm2/wakeline
gh secret set ANDROID_KEYSTORE_PASSWORD --env android-release --repo jm2/wakeline  # asks for it
keytool -exportcert -keystore wakeline-android.p12 -alias wakeline | sha256sum | cut -d' ' -f1 |
    gh variable set ANDROID_CERTIFICATE_SHA256 --repo jm2/wakeline
```

The secrets belong to the `android-release` environment, which only `v*`
tags may deploy to. Set that up in Settings → Environments, with a
deployment rule for tags matching `v*`. Repository secrets would be
readable by a workflow run from any branch: `gh secret list --repo
jm2/wakeline` should show no Android ones.

The release workflow's `android` job builds the package with a throwaway
key. `android-sign` then signs it again with this one. It checks out and
runs nothing of the project's, and stops the release unless the secrets
are set and the certificate matches `ANDROID_CERTIFICATE_SHA256`. Only a
tagged release uses the environment and gets the key: a dry run's
package, and CI's, keep the throwaway one (while still checking that
`apksigner`'s output parses).

Releases `0.1.0` through `0.1.2` shipped with one-off keys before the
project key existed; players uninstall those before installing a release
signed with the project's key.

## Plain archives

To try a build on another machine without the release workflow:

```sh
scripts/package.sh            # Linux and Windows archives into dist/
scripts/package.sh windows    # just one
```

This builds the `dist` profile (release, stripped, thin LTO) and writes:

| Archive | Contents |
|---|---|
| `wakeline-VERSION-linux-x86_64.tar.gz` | both binaries, `io.github.jm2.Wakeline.desktop`, the icon |
| `wakeline-VERSION-windows-x86_64.zip` | `wakeline.exe` (no console window), `wakeline-server.exe` |
| `wakeline-VERSION-source.tar.gz` | `git archive` of HEAD |

Each binary archive also holds README.md, LICENSE and
THIRD-PARTY-LICENSES.txt. The Windows executables don't need any DLLs
besides Windows' own: the C runtime is linked statically. A full build of
both took about 13 minutes each on a 4-core cloud machine.

**What any build handed out must include (GPL-3.0).** The source of
exactly what was built: the script makes it from a clean, committed tree,
and refuses a tree with changes. THIRD-PARTY-LICENSES.txt
(`scripts/notices.sh`) holds the licence of every crate in the binaries,
generated by [cargo-about](https://github.com/EmbarkStudios/cargo-about)
from `packaging/about.toml`, and the OFL for the interface font (Fira
Mono, which Bevy builds in). All of these licences are compatible with
GPL-3.0; adding a dependency under a licence not in `packaging/about.toml`'s
list stops the script until someone checks it and adds it. Install
cargo-about with `cargo install cargo-about --features cli`.

The game binary is large (about 118 MB on Linux and 102 MB on Windows, 37
to 39 MB compressed); the server is about 6 MB. Most of the game is Bevy's
code: turning off the default features it doesn't use (glTF loading,
animation, scenes) would shrink it. Not done yet.

## Windows, from Linux

```sh
rustup target add x86_64-pc-windows-gnu
apt install gcc-mingw-w64-x86-64 g++-mingw-w64-x86-64   # Fedora: mingw64-gcc mingw64-gcc-c++ mingw64-winpthreads-static
cargo build --release --target x86_64-pc-windows-gnu
```

`.cargo/config.toml` points the target at the MinGW-w64 linker and links the
C runtime statically. This is for checking and trying a Windows build from
Linux. Releases are built on Windows itself, with the MSVC target, by
`scripts/package-windows.ps1` in `release.yml` (x86_64 on Windows Server
2025, aarch64 on Windows 11 on Arm). The sibling projects build theirs with
the `gnullvm` target under MSYS2, for the GTK and GStreamer libraries they
link; Wakeline links none, so it uses rustup's default Windows toolchain.

**Testing under Wine.** nodewright found that rendering and its balance
runner work under Wine, but networking doesn't: the QUIC library sets UDP
socket options (ECN, don't-fragment, packet info) that Wine rejects. Wakeline
uses the same QUIC library, so test LAN play on Windows itself. Give Wine a
throwaway prefix and stop it from offering to install Mono and Gecko, or the
first run waits on a dialog:

```sh
export WINEPREFIX=$(mktemp -d -p "${TMPDIR:-/var/tmp}") WINEDLLOVERRIDES="mscoree,mshtml=" WINEDEBUG=-all
wineboot -i
wine target/x86_64-pc-windows-gnu/release/wakeline.exe --menu --screenshot 'Z:\var\tmp\menu.png' --after 8
```

Without a display, run it under `Xvfb`.

## macOS

```sh
scripts/bundle-macos.sh         # on a Mac: dist/Wakeline.app and wakeline-VERSION-macos.zip
scripts/bundle-macos.sh --dmg   # or a disk image: dist/wakeline-macos-universal.dmg (as release.yml does)
```

The script builds for Apple silicon and Intel, joins the two into one
binary, and makes the app bundle with the icon and
`packaging/macos/Info.plist`. **It hasn't been run yet**, for want of a Mac
(nodewright's copy of it hasn't either).

Why not from Linux: several dependencies compile C code (the TLS library,
BLAKE3, the audio bindings), and that needs Apple's SDK headers. The SDK
comes with Xcode, whose licence allows it only on Apple computers. So macOS
builds need a Mac or a hosted macOS build machine.

Still open for the owner:

- **Signing.** The app is signed ad hoc, which is enough to run it on the
  Mac that built it. On other Macs, Gatekeeper blocks a downloaded copy
  ("can't be verified") until the user right-clicks it and picks Open.
  Signing with a Developer ID and notarizing it needs a paid Apple Developer
  account.
- **Bundle identifier.** `io.github.jm2.Wakeline`, as the Flatpak's app
  ID and the sibling projects' (Transom, Balun). macOS keys an app's
  permissions (such as local network access) to it, so it stays.

## Android

```sh
scripts/build-android.sh      # dist/wakeline-VERSION-android.apk, for every Android device
scripts/build-android.sh --abi x86_64 --profile release   # quicker, for an emulator
adb install -r dist/wakeline-VERSION-android.apk
BUNDLETOOL=~/bundletool-all-1.18.3.jar scripts/build-android.sh --bundle   # dist/wakeline-VERSION-android.aab, for Google Play
```

It needs the Android SDK with build-tools and a platform, the NDK r28 or
newer (both from Android Studio's SDK Manager or `sdkmanager`), and a JDK.
The script uses `$ANDROID_HOME` if that folder exists, otherwise
`~/Android/Sdk`, and the newest NDK, build-tools and platform in it
(skipping previews such as `android-38.0-beta1`); the app targets that
platform's API level. Like the desktop archives, the app carries LICENSE
and THIRD-PARTY-LICENSES.txt (in its assets), so it needs cargo-about too;
without it, only a `--profile release` test build goes ahead, with a
warning.

The game is the native library `libwakeline.so` (`crates/android`), run
by Android's NativeActivity. With no Java code in the app, the script puts
the APK together with the SDK's own tools (aapt2, zipalign, apksigner), and
no Gradle. The app needs Android 8 (API 26, for the AAudio sound output) and
targets the newest platform installed. `crates/android` is left out of the
workspace's default members, so `cargo build` and `cargo test` on a desktop
skip it. The APK holds LICENSE and THIRD-PARTY-LICENSES.txt in its assets.

The APK is "fat": one file carries the game for both 64-bit Android ABIs,
arm64-v8a (phones and tablets) and x86_64 (emulators and Chromebooks).
`--abi` picks one, for a smaller, quicker build. There are no 32-bit
builds (armeabi-v7a, x86).

On Android:

- **Riding by touch.** Tap the left half of the screen to turn left and the
  right half to turn right. A turn counts the moment the finger lands, and
  each finger counts, so quick taps make quick turns. Hold the speed gauges
  (bottom centre, with a margin around them) to brake. The pause button at
  the top right, or Back, opens the match menu, which also changes the
  camera. Desktops with touch screens get the same controls once the screen
  is touched.
- **A layout for fingers.** Touch screens get their own layout, made for
  a landscape phone of about 760×360 dp, so on most phones (about
  900×410 dp) nothing shrinks and a logical pixel is a dp. Menu rows are
  48 dp tall and the < > arrows 48 dp wide, Android's minimum touch
  target. A sub-page's Back sits beside its heading, pages with more than
  five rows (Quick race, Host, Settings) put them in two columns, and the
  help for the focused row sits beside or under them. The pause and
  result panels centre. In a match, the centre banner keeps between the
  standings and the pause button, and the frame rate and controls stack
  up short of the gauges. Smaller screens shrink it all, and it keeps
  clear of the system bars (the safe area Android reports). Desktops keep
  their layout.
- To see the touch layout without a phone, render it on a desktop:

  ```bash
  wakeline --touch --menu --page host --screenshot host.png --after 3 --res 2400x1080 --density 2.625
  ```

  `--density` sizes the interface as a phone with that many pixels per dp
  would (2.625 and 3.0 are common); leave out `--menu` for a match.
- **Big matches warn.** A phone hosting a game (or racing alone) runs the
  whole world and every bot. Past 8 riders the Quick race and Host pages
  say a phone may run slowly. It's a warning, not a limit.
- Back works as Esc. Text fields bring up the on-screen keyboard; tapping
  the field again finishes it.
- Phones are always full screen, so Settings has no Fullscreen row. Where
  Android runs the game in a window (a laptop, or a tablet's desktop mode),
  Alt+Enter asks the system for fullscreen, and again for the window back.
  That needs Android 14 or later, and Android only goes back to a window
  that Alt+Enter left.
- A game the app hosts (solo or LAN) pauses while the app is in the
  background, for everyone in it (ADR 0011): no time passes, the other
  riders see why, and their turns are refused until it's back.
- A rider in someone else's game whose app Android freezes in the
  background (or whose host's app it freezes) gets back to their rider once
  both are running again, within two minutes; a bot rides it meanwhile
  (ADR 0012).
- No gamepads yet.
- LAN discovery: Android only passes mDNS traffic to an app holding a
  Wi-Fi multicast lock (ADR 0008). The app takes one through JNI while the
  Join page looks for games or a game it hosts on the LAN is open, and
  lets it go after, since it costs battery. This is untested: the lock
  code builds for Android (and passes clippy there) but hasn't run on a
  device. Joining and hosting by address should work, as they do in
  nodewright; neither has been tried with Wakeline yet.

**Built, not yet run.** The APK builds on Linux (NDK 30, build-tools 37,
the API 36 platform) in about 13 minutes per ABI on a 4-core machine, and
comes to about 70 MB with both ABIs. It passes apksigner's and zipalign's
checks, and its libraries export NativeActivity's entry points and need
only Android's own system libraries. The machine it was built on couldn't
run an emulator, so nothing has run on Android yet: the touch controls,
the safe area, Back, the keyboard, sound, and speed on phone GPUs all want
a first try on a phone or emulator.

Signing:
- With `WAKELINE_KEYSTORE`, `WAKELINE_KEYSTORE_PASS` and
  `WAKELINE_KEY_ALIAS`, the script signs with that key. The password goes
  to the signing tools through the environment, never on a command line.
- Without them, it signs with a debug key it makes in
  `target/android/debug.keystore`. A `dist` or `--bundle` build does that
  only with `--debug-key`, since an app signed with that key can't be
  updated by one signed with the release key. Releases are signed in the
  release workflow ([Android signing](#android-signing)).
- **The package name.** `io.github.jm2.wakeline`, as the sibling
  projects' (`io.github.jm2.transom`, `io.github.jm2.balun`). It can't
  change once the app is published: Android treats a new name as another
  app.

### Google Play

Not planned yet, but ready: Google Play takes an Android App Bundle
(`.aab`) rather than an APK, and makes the APKs for each device from it.
`--bundle` builds one in place of the APK. It needs
[bundletool](https://github.com/google/bundletool/releases): set
`BUNDLETOOL` to the path of its `bundletool-all-VERSION.jar`, or have a
`bundletool` command on the path (Homebrew has one). The script links the
manifest and resources with aapt2's `--proto-format`, lays them out as the
bundle's one module (`base`) with the native libraries and assets, and signs
the bundle with jarsigner from the JDK, with the same key as the APK.

Play wants the bundle signed with an *upload key*, and signs the APKs it
serves with an app signing key that it holds (Play App Signing), so a lost
upload key can be replaced. Keep the debug key for local tests only; the
script signs a bundle with it only when asked (`--debug-key`).

Phones with 16 KB memory pages (Android 15 and later) can only load native
code linked for them, and Play requires that of apps targeting Android 15
or later. NDK r28 and later link that way by default, and the script warns
if a library isn't (`llvm-readelf -lW libwakeline.so` shows `0x4000`
alignment on each LOAD segment). The APK stores `libwakeline.so`
compressed, and Android unpacks it on install (`extractNativeLibs`); in the
APKs that Play makes from a bundle, bundletool stores it uncompressed and
aligned to 16 KB, so it loads straight from the APK.

To try a bundle on a device or emulator, have bundletool make the APKs and
install the ones the device needs:

```sh
java -jar $BUNDLETOOL build-apks --bundle dist/wakeline-VERSION-android.aab --output target/android/wakeline.apks \
    --ks target/android/debug.keystore --ks-pass pass:android --ks-key-alias androiddebugkey
java -jar $BUNDLETOOL install-apks --apks target/android/wakeline.apks
```

**Tested** (bundletool 1.18.3, build-tools 37.0.0, NDK 30, platform
android-36): the bundle builds and passes `bundletool validate`; `jarsigner
-verify` accepts it; bundletool makes split APKs for arm64 and x86_64 and a
universal APK from it, and estimates a download of about 34 MB on an arm64
phone (36 MB on x86_64) for a `dist` build. **Not tested yet:** installing
those APKs on a device, and an upload to the Play Console.

## Icons

`assets/icon/wakeline.svg` is the source: two riders on the lattice, one
cutting across the other's path. `wakeline-small.svg` is a simpler drawing
for 16–32 px, without the lattice and glow. `wakeline-foreground.svg` is the
Android adaptive icon's foreground: the drawing without its background,
shrunk to fit the launcher's circle. `scripts/make-icons.sh` renders the
`.ico`, `.icns`, `.png` and Android launcher icons from them (needs
rsvg-convert or ImageMagick 7 with SVG support, and ImageMagick for the
`.ico`). The rendered files are committed so builds don't need those tools,
and re-rendering unchanged sources gives the same bytes.

## Continuous builds

GitHub Actions workflows, as in the sibling projects. Workflow files are
added to the repository separately.

`.github/workflows/ci.yml` runs on every push and pull request:
- **Linux:** `cargo fmt --check`, clippy with warnings as errors, and
  `cargo test`.
- **Scripts:** the release check's tests, the workflow rules
  (`scripts/test_workflows.py`: actions pinned by commit, containers by
  digest, no checkout keeps its token, every job has a timeout), and
  `bash -n` over the shell scripts.
- **Licences and advisories:** cargo-deny (`deny.toml`) checks that every
  dependency's licence is on the same list as `packaging/about.toml`, that
  every crate comes from crates.io, and that none has a RustSec advisory or
  has been yanked.
- **Windows:** a `cargo check` of both binaries against the MinGW target.
- **Android:** `scripts/build-android.sh --profile release --debug-key`
  with the runner's newest NDK: the fat APK for phones (arm64) and x86_64
  emulators.
  - On pushes to main, it's kept as the run's `wakeline-android`
    download for two weeks.
  - It's signed with a throwaway debug key, and each run's key differs, so
    uninstall the previous one before installing the next.

`.github/workflows/advisories.yml` checks main's `Cargo.lock` and the
latest release's against the RustSec advisory database every day.
`.github/workflows/container-pins.yml` checks the digest-pinned build
containers every day (`scripts/container-pins.py --check`; `--update`
re-pins) and keeps an issue open while a tag has moved.
`.github/dependabot.yml` proposes updates to the pinned actions and the
crates, a week after each is released; `.github/workflows/dependabot-automerge.yml`
enables auto-merge for clean Cargo semver-patch PRs once the required CI
checks pass (GitHub Actions updates always wait for review).

`.github/workflows/release.yml` builds releases ([Releases](#releases)).

Run locally with the same commands (and cargo-deny 0.22.3): every CI job but
Android's. The workflows themselves first run once they're added.
