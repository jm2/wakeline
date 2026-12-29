# Changelog

All notable changes to Wakeline are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.7] - 2026-12-29

### Added

- Clipboard paste (`Command+V` on macOS, `Ctrl+V` on Windows and Linux) in the
  Name and Join Address text fields.
- Standard macOS window shortcuts: `Command+W` to close and `Command+M` to
  minimize.
- Optional macOS lint and test job in CI.

### Fixed

- macOS LAN discovery: advertise and browse through native Bonjour (`dns_sd.h`
  in `libSystem.dylib`) instead of raw UDP 5353 `mdns-sd` so macOS Local
  Network Privacy honors `Info.plist`'s `NSBonjourServices`, triggers the
  authorization prompt cleanly, updates open seats in place, and surfaces
  `kDNSServiceErr_PolicyDenied` (and blocked UDP probe sends on any platform)
  in both the host lobby and Join LAN game menu.
- macOS keybindings: use `Command+Enter` (instead of `Option+Enter`) to toggle
  fullscreen on macOS while keeping `Alt+Enter` on Windows, Linux, and Android;
  suppress `Command`/`Control` chords from inserting characters into text
  fields or triggering menu navigation and riding hotkeys.

## [0.1.6] - 2026-12-29

### Fixed

- Android 17 (API 37): declare `android.permission.ACCESS_LOCAL_NETWORK` and
  request it at runtime when hosting, browsing, or joining LAN games (and
  re-probe / re-announce automatically once granted), plus acquire the Wi-Fi
  multicast lock before hosting starts.
- Windows Defender Firewall: keep an explicit non-zero wildcard TCP listener
  open while hosting or browsing LAN games so Windows shows its "Allow access"
  prompt instead of ignoring ephemeral port `0` / immediately-closed probes.
- QUIC LAN hosting reliability (Android and Windows): disable UDP segmentation
  offload (`GSO`/`USO`) and backport upstream `quinn-udp` fixes for Android
  `sendmsg` `EIO` cmsg fallback (`quinn#2719`), Windows wildcard IPv4
  `WSAEINVAL` `IP_PKTINFO` retry (`quinn#2957`), Windows USO probe cleanup
  (`quinn#2824`), per-socket `WSARecvMsg` resolution (`quinn#2825`), and
  IPv6-only `IPV6_V6ONLY` querying (`quinn#2922`).

## [0.1.5] - 2026-12-27

### Fixed

- Android / Mali Vulkan: backport upstream `wgpu-hal` descriptor pool
  fragmentation recovery (`gfx-rs/wgpu#10264` / `#11397`), fixing the crash
  2–3 seconds after launch (`VK_ERROR_FRAGMENTED_POOL` hitting `unreachable!()`
  at `wgpu-hal-30.0.2/src/vulkan/descriptor.rs:208`) on Mali GPUs (such as
  Pixel 6a Mali-G78) and Adreno, along with `poolSizeCount == 0` hardening
  (`gfx-rs/wgpu#10985`) and `VK_EXT_image_robustness` fallback
  (`gfx-rs/wgpu#10291`).

## [0.1.4] - 2026-12-27

### Added

- LAN server browser improvements on the Join LAN game page: explicit
  **Local network** (with live scanning status, open-seat count and host IP,
  and a **Refresh** action) and **Direct connect** sections (side-by-side on
  touch screens), backed by dual mDNS + UDP broadcast discovery (UDP port
  47431) deduplicated by certificate fingerprint.

### Changed

- Default frame pacing changed from Smooth (mailbox) to VSync (`AutoVsync`:
  adaptive `FifoRelaxed` where supported, otherwise `Fifo`) to avoid
  unnecessary GPU work and heating when maintaining display refresh rate while
  still presenting late frames without stalling where supported.

### Fixed

- LAN discovery: rank discovered host addresses by matching local subnet
  instead of lexicographical order (avoiding Docker/WSL/Hyper-V/APIPA virtual
  NICs beating LAN IPs), log discovery degradation warnings instead of
  dropping them, and re-probe on Android right after acquiring the Wi-Fi
  multicast lock.
- Windows & macOS firewall/local-network prompts: nudge Windows Defender
  Firewall proactively when hosting or browsing on the LAN (UDP-only binds
  otherwise stay silent), add Private/Domain inbound UDP rules during
  all-users Inno Setup installs (cleaned up on uninstall), and declare
  `NSBonjourServices` (`_wakeline._udp`) in `Info.plist` for macOS Sequoia
  Local Network Privacy.
- Windows ARM64: prevent DXGI from hijacking `Alt+Enter` into exclusive
  fullscreen and deadlocking on minimize or focus loss (including with
  `--pipelined`) when running on Qualcomm's proprietary Adreno Vulkan driver
  (which creates its DXGI swapchain without
  `MakeWindowAssociation(DXGI_MWA_NO_ALT_ENTER)`), by guarding `Alt+Enter`
  ahead of DXGI's `WH_GETMESSAGE` hook (including after swapchain
  reconfiguration or focus regain) and keeping rendering on the window thread.
- Disable GPU light clustering unconditionally (Wakeline uses only directional
  and ambient lighting), avoiding unused per-frame compute/indirect passes,
  `wgpu` 30.0.2's dropped `map_async` readback callbacks on surface
  reconfigure (`gfx-rs/wgpu#11111`), and Bevy 0.20's crash in
  `prepare_clusters_for_gpu_clustering` on `DeviceLost`
  (`bevyengine/bevy#25609`).
- Disable Bevy's GPU mesh preprocessing and indirect drawing on all Android
  GPUs and on Qualcomm's proprietary Windows ARM64 Adreno drivers (Snapdragon
  X1-45/X1-85), avoiding startup shader-compiler crashes on Mali-G715
  (`gfx-rs/wgpu#10290`) and PowerVR C-Series (`bevyengine/bevy#25788`), as
  well as dropped alpha-blended draws, flickering meshes, and GPU freezes on
  Qualcomm Adreno (`bevyengine/bevy#24777`, `#26405`, `#26691`, `#26928`,
  `gfx-rs/wgpu#11387`, `#11388`).
- Strip `InstanceFlags::VALIDATION_INDIRECT_CALL` in non-Windows release
  builds (`bevyengine/bevy#26405`), where DX12 cannot be selected.
- Silence the looping engine hum when a match is paused or reconnecting, and
  mute audio while the app is suspended in the background on Android.
- Android: record fatal panics and `wgpu` `RenderError`s in Android's crash
  buffer and native tombstones instead of silently exiting via `EXIT_SELF`.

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

[Unreleased]: https://github.com/jm2/wakeline/compare/v0.1.7...HEAD
[0.1.7]: https://github.com/jm2/wakeline/compare/v0.1.6...v0.1.7
[0.1.6]: https://github.com/jm2/wakeline/compare/v0.1.5...v0.1.6
[0.1.5]: https://github.com/jm2/wakeline/compare/v0.1.4...v0.1.5
[0.1.4]: https://github.com/jm2/wakeline/compare/v0.1.3...v0.1.4
[0.1.3]: https://github.com/jm2/wakeline/compare/v0.1.2...v0.1.3
[0.1.2]: https://github.com/jm2/wakeline/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/jm2/wakeline/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/jm2/wakeline/releases/tag/v0.1.0
