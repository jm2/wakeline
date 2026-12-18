# 0012: Getting back in after a dropped connection

Status: accepted, 2026-12-18

## Context

Before this, a rider whose connection dropped was retired for the rest of
the match, the same as one whose player chose to leave. Connections drop
for reasons the player didn't choose: Android freezes an app some time
after it goes to the background (ADR 0011), and phones change networks.
QUIC notices a silent peer after 10 s (ADR 0005), by which time the
rider, unsteered, has usually crashed. The match goes on; the player
should be able to come back to it.

nodewright (the sister project this one follows) keeps a dropped
player's seat for them and lets an AI play it after a minute. Wakeline
needs different timing: a cycle nobody steers crashes within seconds,
and its rules can already take a rider out (`Input::Retire`), which
nodewright's can't.

## Decision

- The host's welcome carries a random 128-bit seat token. `Hello` can
  show it again (`resume`) to come back after a dropped connection.
- Dropped is not left. A player who leaves (`Leave`) is retired for the
  rest of the match, as before. A player whose connection drops keeps
  their rider, score and all, until the match ends.
- A bot rides for a dropped player until they're back
  (`ServerConfig::grace_ms`, 0 by default: a drop is only noticed once the
  connection has been silent for a while, and an unsteered cycle would be
  lost by then; `stand_in`, on by default). `wakeline-server` takes
  `--grace SECS` and `--no-stand-in`.
- A token gets its rider back with a fresh keyframe, even over a new
  connection while the host still holds the old one (a phone that changed
  networks: the old connection is refused). The keyframe says where the
  player's input numbers carry on from, past every number the rider has
  used, the bot's included, so no input is taken for a copy and dropped.
- A token the host never gave out is refused ("That game has ended."), so
  a host that started a new game on the same address doesn't swallow a
  returning player. One it gave out, whose rider is gone (the match ended,
  or they left on purpose), gets its holder in to watch, as anyone joining
  mid-match does. Without a token, an away rider can be rejoined under the
  same name (an app that restarted), from the address it left from
  (ADR 0013).
- The lobby message's seats say which rider each player rides, and
  whether they're away and a bot is riding for them; the standings show
  "away" or "bot riding".
- The link tells a lost connection (the host stopped answering, or forgot
  the connection: `LinkEvent::Lost`) from one that was ended or refused
  (`Closed`). Lost mid-match, the client holds its world still, says
  "Reconnecting", and tries again with the token every 2 s for up to
  2 minutes. Lost before a match, it just closes. The host's own player
  never loses its connection.
- A deliberate leave waits (up to a second, off the game's thread) for
  the host to read it before closing, or it could read as a drop.

## Consequences

- Protocol 3 also carries the token, `resume`, the seats' rider, `away`
  and `stand_in` flags, and the keyframe's `next_seq`.
- A bot can win rounds for a player who's away. That keeps their place in
  the standings worth coming back to, and it's what `--no-stand-in` is
  for if a host would rather not.
- A short network blip (under 10 s) isn't a drop at all: the connection
  survives, and the rider is unsteered for that long.
