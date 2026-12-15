# 0005: QUIC with pinned self-signed certificates

Status: accepted, 2026-12-15

## Context

Inputs are tiny and frequent. Each must arrive as fast as possible and
must never be lost (ADR 0004). Over TCP, one lost packet delays every
input behind it. Over raw UDP, we'd have to write reliability, congestion
control and encryption ourselves.

A LAN game has no certificate authority, and nobody should have to manage
one.

## Decision

- **QUIC (quinn) on UDP port 47430**, with ALPN `wakeline/0`:
  - One bidirectional stream carries control messages.
  - One unidirectional stream carries the match.
  - Inputs also go as datagrams. Whichever copy arrives first counts; the
    other is recognised by its number and dropped.
- **Clock sync.** Clients ping by datagram. The host's network task stamps
  each ping on arrival. The client estimates the host's clock from the
  fastest recent round trip (as NTP does), and slews rather than jumps once
  settled.
- **Self-signed per session.** Each hosting session makes a new
  certificate. Discovery adverts carry its SHA-256 fingerprint, which
  joiners pin. Joining by address trusts on first use and shows the
  fingerprint, or takes one with `--fp`.
- **Versioning.** `Hello` carries the protocol major and minor version.
  Majors must match; a mismatch is refused with a reason, not a timeout.

## Consequences

- No lost packet can hold up an input, and none is ever lost.
- Traffic is encrypted, and a joiner who picked a game from discovery
  connects only to the host that advertised it. mDNS itself isn't
  authenticated, so a fake advert on the same LAN could still be listed.
- A host's fingerprint changes every session. Remembering hosts would need
  a persistent key, to be added later if wanted.
