# Changelog

All notable changes to Wakeline are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Fixed

- Windows ARM64: prevent DXGI from hijacking `Alt+Enter` into exclusive
  fullscreen and deadlocking on minimize or focus loss (including with
  `--pipelined`) when running on Qualcomm's proprietary Adreno Vulkan driver
  (which creates its DXGI swapchain without
  `MakeWindowAssociation(DXGI_MWA_NO_ALT_ENTER)`), by guarding `Alt+Enter`
  ahead of DXGI's `WH_GETMESSAGE` hook and keeping rendering on the window
  thread.
- Windows ARM64 and Android: disable GPU mesh preprocessing, indirect drawing,
  and GPU light clustering on Qualcomm's proprietary Adreno drivers (including
  Snapdragon X1-45/X1-85 on Windows 11 ARM64 and Adreno 7xx/8xx on Android),
  fixing missing alpha-blended grid/wall draws, flickering meshes, and GPU
  freezes under Bevy 0.20 / wgpu 30 (`bevyengine/bevy#24777`, `#26405`,
  `#26691`, `#26928`, `gfx-rs/wgpu#11387`, `#11388`).
- Android: disable Bevy's GPU mesh preprocessing on Arm Mali/Immortalis and
  Imagination PowerVR GPUs, avoiding startup shader-compiler crashes in Bevy
  0.20 / wgpu 30 on Pixel 8/9/9a (Mali-G715, `gfx-rs/wgpu#10290`) and Pixel
  10/11 (PowerVR DXT/CXTP, `bevyengine/bevy#25788`).

## [0.1.3] - 2026-12-27

This is the first release whose Android package is signed with Wakeline's
permanent project signing key. Android won't install it over 0.1.0, 0.1.1
or 0.1.2 (which were signed with one-off keys): uninstall the previous
version first, and future releases will update in place.

### Fixed

- Starting a new race or restarting the menu backdrop after riders had crashed
  no longer leaves those riders' wake colors invisible until their next round.

### Changed

- Updated dependencies, including `mdns-sd` 0.23.1 (mDNS discovery and
  conflict-handling fixes) and `jni` 0.22.5 (Android JNI string-decoding and
  binding fixes).

## [0.1.2] - 2026-12-23

### Added

- Anti-aliasing (4× MSAA) toggle in Settings and `--no-msaa` on the command
  line, taking effect live so high-resolution and integrated GPUs can trade
  edge smoothing for frame rate.

### Fixed

- Fullscreen on Android now hides the system bars and desktop dock/taskbar and
  extends to the edges of the display.
- Quitting or closing the window on Android now removes the task from desktop
  taskbars and exits the process cleanly so subsequent launches start a fresh
  process instead of failing in a cached process.
- Reduced shadow-pass overhead on Android (two shadow cascades and skipping
  shadow casting on the floor and void planes).

## [0.1.1] - 2026-12-22

### Added

- Alt+Enter on Android 14 and later: a game running in a window, as on a
  laptop, goes full screen, and back to the window.

### Fixed

- The walls, the floor's grid lines and the glow under each rider were missing
  on phones with an Adreno 8xx GPU, such as those with a Snapdragon 8 Elite.
- Wakes and 3D meshes flickered on Intel GPUs using Mesa's Vulkan driver.

## [0.1.0] - 2026-12-19

### Added

- A light-cycle game for the LAN: a deterministic simulation at 1 kHz, the host
  ruling on every input, and clients that apply their own at once and roll back
  for everyone else's (ADRs 0003 and 0004).
- Three ways to win: standing (round wins), points, and a deathmatch with
  respawns (ADR 0009).
- Bots at three levels, and solo races against them.
- Hosting and joining over QUIC: games found on the LAN by mDNS, or joined by
  address, each pinned to the host's certificate (ADRs 0005 and 0008).
- Getting back to your rider after a dropped connection, with a bot riding for
  you meanwhile (ADR 0012).
- Touch controls, and a phone that hosts pausing the game while it's in the
  background (ADRs 0010 and 0011).
- Packages for Linux (.deb, .rpm, Arch, Flatpak, AppImage), macOS, Windows and
  Android, with the licences of every crate they contain.
- Limits for hostile peers on the LAN (ADR 0013). A host caps connections,
  stream data, message sizes and how fast each player can send. A client
  checks every match it is sent before following it. Names and other text
  from the network are cleaned before they are shown.

[Unreleased]: https://github.com/jm2/wakeline/compare/v0.1.3...HEAD
[0.1.3]: https://github.com/jm2/wakeline/compare/v0.1.2...v0.1.3
[0.1.2]: https://github.com/jm2/wakeline/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/jm2/wakeline/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/jm2/wakeline/releases/tag/v0.1.0
