# 0008: LAN discovery over mDNS

Status: accepted, 2026-12-15

## Context

"LAN-native" means joining should take no typing. Broadcast-based
discovery doesn't cross Wi-Fi isolation well, and a custom protocol
would need its own firewall rules. mDNS/DNS-SD is how printers,
AirPlay and Chromecast are found, and most networks let it through.

## Decision

- Hosts advertise `_wakeline._udp.local.` with mdns-sd. TXT records
  carry:
  - the game's name
  - the protocol major version
  - the ruleset
  - free and total seats
  - the certificate fingerprint (ADR 0005)
- The Join page browses continuously and lists games as they appear.
  Picking one connects to it and pins its fingerprint.
- `--find` joins the first game found. Joining by address remains
  possible, for networks that block multicast.
- The advert is withdrawn while no seat is open (full, or the match has
  started) and announced again under a fresh name when one opens. Updating
  it in place makes some daemons list the game twice. It is also withdrawn
  when the host stops.

## Implementation notes (2026-12-18)

- Android: the client takes the Wi-Fi multicast lock through JNI
  (`WifiManager.createMulticastLock`, crates/client/src/android.rs, as in
  nodewright), not `NsdManager`, so desktop and Android share the
  `mdns-sd` code. It's held only while the Join page (or `--find`) is
  browsing or a game hosted on the LAN is open, as Android advises, since
  it keeps the Wi-Fi radio from filtering multicast.

## Consequences

- No addresses or ports to type on a normal home or office LAN.
- Networks that block multicast need the host's address typed (port
  47430 is assumed). The host sees the address to give out on the Host
  page and in its lobby, and `wakeline-server` prints it on start: the
  machine's LAN addresses, private IPv4 first, with container and VM
  bridges last.
