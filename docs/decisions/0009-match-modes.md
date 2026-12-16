# 0009: Match modes, trail length and respawns

Status: accepted, 2026-12-16

## Context

"First to 5 round wins" works for a few riders. With 16, round wins are
spread so thin that bot matches ran past 20 minutes without a winner.
A mode where a crash isn't the end of your match was also wanted. That
only works if the floor doesn't fill up with walls.

## Decision

- **Three modes**, chosen when the match is set up (`Ruleset::mode`):
  - **Last one standing**: as before. The last rider in a round wins it;
    `rounds_to_win` round wins take the match.
  - **Points**: rounds, scored. Every rider you outlive is
    `points_outlive` (1), every kill `points_kill` (2). Riders who fall
    on the same tick don't outlive each other. After `rounds` rounds (8)
    the most points wins; a shared lead plays another round.
  - **Deathmatch**: one long round. A crashed rider rides again after
    `respawn_ms` (2 s). A kill scores a point. The match ends at
    `kills_to_win` (20), or after `time_limit_ms` (5 minutes) with the
    most kills, fewest deaths breaking a tie. A lead still shared plays
    on until it isn't. There is no speed-up.
- **Trail length** (`trail`, any mode): only the last stretch of a
  rider's trail stands, measured along the path by an odometer per life.
  A wall records the odometer where it starts and the heading it was
  laid in. Its standing part is worked out when it's needed, so walls are
  never changed after they're laid, and snapshots and rollback work as
  before. Deathmatch uses 240 cells by default; the other modes keep the
  whole trail.
- **Lives**: each rider counts its lives, and each wall records the life
  that laid it. A rider's earlier walls fall when it rides again. In a
  deathmatch they linger for 1.5 s, which is less than the respawn time,
  so they fade before the rider is back.
- **Where a rider rides again**: the point of a coarse lattice over the
  floor with the most room round it and furthest from other riders,
  heading the way with the most room. Integer-only and deterministic: the
  first best point wins ties.
- **Sweeps**: a long deathmatch would fill the wall index with fallen
  walls. Every 1024 ticks, once fallen walls outnumber standing ones (and
  there are at least 256), the standing walls are copied past the end and
  the round's walls start from there. To `World::restore` this looks like
  a new round, so rollback undoes it with no new code.
- Hosts advertise the mode, and the Join page shows it. The ruleset
  changed shape, so `PROTOCOL_MAJOR` is now 2.

## Consequences

- Points mode ends 16-rider matches: bots finish 8 rounds in about 7½
  minutes, where "first to 5" ran past 20.
- Deathmatch costs more per tick than rounds do (about 1.1 µs mean for 6
  riders and 4.8 µs for 16, bots included). That is well inside the
  budget.
- Bots hunt all through a deathmatch and look wider for cut-offs. Even
  so, most bot deaths are their own mistakes; Hard bots score about 4–5
  kills in 5 minutes. Kill targets suit people better than bots.
- Old walls stay in the `walls` list below `walls_floor` until a keyframe
  compacts them, as they already did between rounds. A 5-minute
  deathmatch keeps a few tens of thousands of segments, under a megabyte.
