# 0004: Host-ruled input relay with client rollback

Status: accepted, 2026-12-15

## Context

On a LAN, round trips are under a few milliseconds, but Wi-Fi and busy
machines add spikes. A rider must respond the same frame its key goes
down, and other riders must be exact: a wall drawn a cell off decides
rounds.

Two common designs fall short:

- **Lockstep** waits for everyone's inputs, so one slow machine stalls the
  whole game.
- **Snapshot interpolation** shows other riders in the past and needs
  server-side rewinding to settle hits.

## Decision

- **The host rules on order.** Clients stamp each input with the tick
  they applied it at. The host accepts the stamp if it is within a lag
  window of its present (150 ms by default) and after the round's start.
  Otherwise it moves the input to now. The host relays the input, with its
  ruled tick, to everyone, including the sender.
- **Clients predict and roll back.** Each client runs the world at the
  host's present (by its clock, ADR 0005) and applies its own inputs at
  once. When a relayed input lands in the past, the client restores the
  latest snapshot before it and replays to the present (`proto::Timeline`).
  When the host moved one of the client's own inputs, the ruling replaces
  the client's guess.
- **Hashes catch divergence.** The host sends a world hash every 256 ticks
  once a tick is older than the window. A client checks it only once the
  host has ruled on all of its own inputs up to that tick. A client that
  fails a check, or falls too far behind, asks for a keyframe.
- **The host is a player too.** Its own rider goes through the same input
  path (`LocalLink`), so hosting gives no advantage beyond zero latency.

## Consequences

- Your own rider never waits on the network.
- Others' turns appear one round trip late and are corrected exactly. On a
  LAN that's one or two milliseconds of travel, invisible at riding
  speeds.
- An input later than the window counts late rather than rewriting
  history that others have already seen. The window trades fairness to
  laggy players against surprise for everyone else.
- Bugs here show as desyncs, so the tests stress this hardest: bot
  matches with inputs up to 300 ms late, and real QUIC with a client that
  draws a frame every 150–250 ms. Four ordering bugs found this way are
  fixed and covered by tests:
  - The server ruled inputs against a stale tick when its thread was
    starved.
  - A refused insert half-applied.
  - Input numbering reset on a keyframe.
  - Hashes were checked against unconfirmed guesses.
