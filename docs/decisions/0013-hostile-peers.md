# 0013: Limits for hostile peers on the LAN

Status: accepted, 2026-12-18

## Context

Anyone on the LAN can find a game (ADR 0008), connect to it and join;
a game asks for no password. Anyone can also advertise a game, so a
player may join a host that isn't what it says (ADR 0005). Such a peer
gets no more say in the match than any player, because the host rules on
every input (ADR 0004). But a review of the code as it stood found ways
to take the game down or freeze the players:

- One joined client could make the host run out of memory:
  - by asking for keyframes without reading them; or
  - by opening streams that the host never read, whose data QUIC
    buffered.
- Connections were not capped, and nothing timed out a connection that
  never said hello.
- A flood of inputs stamped in the past made the host replay the match
  once per input, so the host fell further and further behind.
- A stranger could take an away player's rider by using their name.
  Joining and leaving 4096 times made the host forget a player's seat
  token.
- A hostile host could crash a client or freeze it for minutes:
  - with a keyframe that didn't hang together (an arena too big to
    allocate, a rider without a cycle); or
  - with a clock ping claiming the host was weeks ahead.
- A dedicated server froze after 49.7 days, when its tick count (32 bits
  at 1 kHz) wrapped.

## Decision

Every place a peer could make the other side hold or do more has a
limit, set well past anything an honest peer does.

**The host's network task:**
- QUIC allows each client:
  - one bidirectional stream and no unidirectional ones;
  - a 64 KiB stream window, a 128 KiB connection window and a 64 KiB
    datagram buffer;
  - a 4 MiB send window toward it.
- The host takes at most 1 KiB per client message (`MAX_CLIENT_FRAME`).
  Clients still take keyframes of up to 16 MiB.
- Connections are capped at 128 in all and 8 from one address. A sender
  must first prove its address (QUIC retry).
- A connection has 5 s to open its stream and say hello.
- Each connection may send the game 120 messages a second, from a bucket
  of 120. Each input arrives twice, so that is about 60 inputs a second.
  - Past that, its input datagrams are dropped (the stream's copy still
    comes), and its stream waits.
  - The same happens to everyone while 8192 messages wait for the game's
    thread.
- Messages to a client queue up to 4096. A client that falls that far
  behind is disconnected (close code 2, "too far behind"), as if its
  connection had dropped.

**The game:**
- It sends a client a keyframe it asks for once the last one is out,
  and no more often than every 250 ms.
- It refuses input numbers of 2³¹ and above.
- An away rider can be rejoined by name (an app that restarted) only
  from the address it left from. A token held by a player or a rider in
  the current match is always known, however many others have come and
  gone.
- If the host can't get randomness for a seat token, it refuses the
  join instead of making a weaker token.
- Between matches, once its clock has run for 2³¹ ticks (24.8 days at
  1 kHz), the game starts its clock again from 0.

**Clients:**
- A client checks every keyframe before following it (`Sync::check`,
  `World::check`):
  - every rider an index points at is there;
  - names and cycles match riders, one each;
  - the arena is at most 8192 cells, the tick rate at most 10 kHz, and
    there are at most 256 riders and 4096 inputs.
- A keyframe that fails the check ends the connection with "The host
  sent a match this game can't follow."
- A follower steps at most 2000 ticks per frame. If it falls more than
  30 s behind the host's present, it asks for a keyframe instead of
  catching up.
- Relayed inputs and hashes are ignored when they are more than 30 s
  ahead or name a rider that isn't there. A client holds at most 65,536
  inputs and 64 hashes.
- A keyframe more than 60 s from where the client's clock puts the host
  makes the client set its clock again (after the host rebases its
  clock, for one).
- The clock's arithmetic can't overflow.
- Text from the network passes through `proto::clean_text` before it is
  shown. That covers names, the host's name, refusals, close reasons and
  adverts. It drops control characters and the invisible characters
  that reorder or hide text (bidirectional overrides, zero-width
  spaces), and caps the length. The host cleans names the same way.
- The join list holds at most 64 games, and drops adverts with
  addresses no game could be at.
- `--find` logs which game it joined, with that game's certificate
  fingerprint.
- The default player name is "Rider", not the account's name, because
  the name goes out to the LAN.

## Consequences

- These limits don't change the protocol. Clients without the keyframe
  check talk to new hosts, and the other way round. The one exception:
  an old client won't set its clock again when a host rebases, which
  happens after 24.8 days of uptime.
- Someone on the LAN can still:
  - fill the game's 64 places and its connection cap, using several
    addresses;
  - make players replay up to 60 inputs a second each;
  - advertise a fake game under any name.

  The fixes for those would be a game password, and remembering hosts by
  a persistent key (ADR 0005). Neither is done yet.
- Joining by typed address still trusts the host on first use, so
  someone on the network path can intercept that join (ADR 0005).
- A client that stops reading for long enough is disconnected. A phone
  frozen in the background hits QUIC's 10 s idle timeout first.
