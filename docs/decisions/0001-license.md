# 0001: GPL-3.0-or-later

Status: accepted, 2026-12-15

## Context

Wakeline is a community game in a genre that has lived for decades on free
software. Its sister project, nodewright, is GPL-licensed, and the two may
share code.

## Decision

All of Wakeline is licensed GPL-3.0-or-later. Every source file carries an
`SPDX-License-Identifier: GPL-3.0-or-later` line, and the workspace sets
`license = "GPL-3.0-or-later"` for every crate.

## Consequences

- Anyone who distributes a modified Wakeline must share their source too.
- Dependencies must be GPLv3-compatible. Bevy, quinn, rustls and mdns-sd are
  MIT/Apache-2.0, which is compatible.
- Art, sounds and models added later need a compatible license too.
  CC-BY-SA 4.0 is one; CC-BY-NC is not.
