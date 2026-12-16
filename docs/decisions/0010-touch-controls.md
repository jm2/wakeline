# 0010: Touch controls

Status: accepted, 2026-12-16

## Context

The Android build (docs/building.md) needs a way to ride without keys. A
twitch game can't afford touch controls that add latency: a turn that
waits for the finger to lift, or for a swipe to be recognised, comes a
tenth of a second or more after the player meant it. Phones are held in
landscape with a thumb at each side, and the screen has no room for a
crowded button layout over the arena.

## Decision

- **Halves turn.** A finger landing on the left half of the screen turns
  left; on the right half, right. The turn counts on the touch-down, read
  from the `TouchInput` messages like key presses (ADR 0006), so each
  finger is a turn even when two land in one frame.
- **The gauges brake.** Holding a finger on the speed gauges (bottom
  centre, with a margin round them) brakes until it lifts. A finger that
  lands there doesn't turn. The gauges already show the brake meter, so
  the brake needs no button of its own, and a caption says what they do.
- **Pause.** A pause button at the top right, or Android's Back, opens the
  match menu, which now also changes the camera (desktops have C for it).
- **Anywhere there's touch.** The controls are on from the start on
  Android, and on a desktop once its touch screen is used.

## Consequences

- Turning is as quick by touch as by key: one touch-down, applied in the
  frame that reads it.
- Braking means moving a thumb to the centre. Braking is rarer than
  turning, so turning got the easy reach.
- A tap meant for the gauges that lands just outside them turns instead.
  The margin round them makes that less likely.
- Untested on a real phone so far: the zones may want tuning by feel.
