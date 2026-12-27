# Security policy

## Reporting a vulnerability

Please report security problems privately, through GitHub's private vulnerability
reporting: the repository's **Security** tab, **Report a vulnerability**
(<https://github.com/jm2/wakeline/security/advisories/new>). If that isn't available,
open an issue that asks for a private contact, without details of the problem.

Include:
- the Wakeline version and package (Flatpak, AppImage, .deb, .apk, …);
- what an attacker needs: a game you join, a player in your game, or a position on the
  LAN;
- how to reproduce it.

## Supported versions

The latest release. Fixes ship as a new release.

## What Wakeline trusts

Wakeline is a LAN game. Anyone on the network can see an advertised game and join it,
and anyone can advertise one. [ADR 0013](docs/decisions/0013-hostile-peers.md) describes
the limits that keep a hostile player or host from taking down the game:
- capped connections, messages and rates on the host;
- checks on every match a client is sent;
- names cleaned before they're shown.

These don't make a public network safe to play on. A game has no password, so someone
on the LAN can fill its places. Joining by typed address trusts the host's certificate
the first time it's seen ([ADR 0005](docs/decisions/0005-transport.md)). A problem
that goes beyond those limits is worth reporting.

## How releases are built

- The Rust crates are checked against the RustSec advisory database. CI checks on every
  push to `main` and on pull requests. The [Rust advisories](.github/workflows/advisories.yml)
  workflow checks both main's and the latest release's `Cargo.lock` daily.
- Every build uses `--locked`.
- The release workflow pins its actions by commit and its containers by digest. Each
  package's provenance is attested and verified before publishing.
- The Android package is signed in a job that checks out no code.

## Verifying a download

Each release has a `SHA256SUMS.txt` over its packages:

```bash
sha256sum --check --ignore-missing SHA256SUMS.txt
```

Each package also has a build provenance attestation from GitHub, which shows it was
built from the tagged commit by the release workflow:

```bash
gh attestation verify wakeline-linux-x86_64.AppImage --repo jm2/wakeline
```

Android installs an update only if it carries the same signature as the installed copy.
From 0.1.3 onward, the Android package is signed with the project's own signing key, and
each release's notes give that certificate's SHA-256 fingerprint to compare with
`apksigner verify --print-certs`. Releases 0.1.0 through 0.1.2 shipped with one-off keys
before the project's key existed; uninstall any of them before installing 0.1.3 or later.

The macOS app is signed ad hoc, not by an Apple developer ID, so macOS asks before it
opens the first time. The Windows packages are not code-signed.
