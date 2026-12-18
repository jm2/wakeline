# 0011: Pausing a game a phone hosts

Status: accepted, 2026-12-18

## Context

A phone suspends an app it sends to the background: Bevy stops updating
it, and Android may freeze the whole process soon after. A game the
phone hosts (solo, or on the LAN) runs on a server thread in that app.
Left alone, the match would play on without its host's player, whose
rider rides straight into a wall; once the process froze, everyone
else's connection would time out.

nodewright (the sister project this one follows) pauses a match its
host's app puts in the background. Its server counts ticks in a loop, so
skipping ticks is enough. Wakeline's server works out the tick from a
clock instead (ADR 0004), and clients set their own clocks by the host's
(clock pings), so the clock itself has to stand still.

## Decision

- The server's ticks, countdowns and clock pings all read one game clock:
  time since the server started, less the time spent paused
  (`ServerHandle::set_paused`). While paused, it stands still. On resume
  it carries on from where it stopped; the pause isn't caught up.
- The lobby message carries `paused`, so every player can see why play
  stopped ("Paused: the host's app is in the background").
- Clients hold their world still while paused and don't send inputs.
  When play resumes they set their clock again from fresh pings, ignoring
  any pong to a ping sent before they heard of the resume.
- Inputs that were on their way when the pause began still count, at the
  tick it stopped at. Ones that arrive later than the lag-compensation
  window (`window_ms`) after it began are refused, so nobody can line up
  turns while the world stands still. A client that sends one anyway has
  its world put right by the usual keyframe after a desync.
- The client pauses a game it hosts on Bevy's `WillSuspend` (which leaves
  it a frame to tell the server's thread) and resumes on `WillResume`.
  Desktops don't send these, so they never pause this way.

## Consequences

- Protocol 3: the lobby message gained `paused`.
- A pause on a joined player's phone does nothing for the match: their
  rider is out of their hands until they're back.
- If Android freezes the host's process, the server thread stops too,
  and remote players' connections time out after 10 s (ADR 0005).
