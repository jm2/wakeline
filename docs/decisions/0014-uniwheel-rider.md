# 0014: The rider is a uniwheel as tall as its wall

Status: accepted, 2026-12-20. Supersedes the rider's design in
[0007](0007-identity-and-art.md).

## Context

ADR 0007 made the rider a faceted dart that hovers, in steel with thin
lit trims, and a tail fin its wall streams from. In play it looked poor
beside everything else:

- It was just over half the wall's height (0.54 of 0.9 cells), so its own
  wall towered over it.
- It was grey on a navy floor, with the rider's colour only in hairline
  trims.
- From the chase cameras it sat behind its own wall, so you mostly saw the
  wall. A rival crossing ahead was a grey sliver.

Three replacements were rendered in the game's own scene, close up and
from the play cameras: a uniwheel, a two-wheeled bike and a twin-hulled
sled.

## Decision

- **The rider is one wheel exactly as tall as the wall** (0.9 cells
  across), with a pod riding level inside it. It is built in code
  (`rider.rs`) from rings and lofted cross-sections, flat-shaded, with no
  model files, as before.
- **The wall starts at the wheel's centre**, where the wheel meets the
  floor, so the wheel looks as if it rolls the wall out. The front of the
  tyre is the point the sim moves.
- **The rider wears its colour**: 20 lit blocks round the tread, a lit
  ring on each sidewall, a pod painted in the rider's colour with lit
  chines, and a soft pool of the colour on the floor beneath. The pool is
  one additively blended shape, not a light. The tyre and the pod's
  underside are dark, the rim steel, the canopy smoked glass.
- **The tread turns with speed, but never faster than under half a block
  a frame.** Rolling for real would turn it over eight times a second at
  cruising speed, so the blocks would strobe or seem to run backwards.
- It still leans into turns, about the line where it meets the floor.

## Consequences

- From the side a rider reads as a ring at any distance, and from behind
  its lit tread shows along the top of the tyre.
- At 0.13 cells either side of its line it is narrower than the dart
  (0.24), so grinding beside a wall looks cleaner.
- The tread's turn rate depends on frame time, so it turns a little faster
  at high frame rates than at 60 fps. Only its look changes, not the sim.
- As before, a modelled rider (glTF, CC-BY-SA or GPL) could replace
  `rider::Meshes` without touching anything else.
