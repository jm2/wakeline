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

## Later: menus for fingers

Status: accepted, 2026-12-18

The menus were the desktop's, shrunk to fit: on a landscape phone (about
900×410 dp) the 1280×720 layout came out under 0.6 scale, so rows were
21–24 dp tall and the < > arrows 27 dp wide, about half Android's 48 dp
minimum for a touch target.

- **A touch layout.** Touch screens get their own layout, made for a
  phone of about 760×360 dp. Rows are 48 tall and arrows 48 wide, and
  nothing shrinks on a typical phone.
- **Width, not height.** A landscape phone has width to spare: pages with
  more than five rows put them in two columns, a sub-page's Back sits
  beside its heading, and the focused row's help sits to the right when
  there's one column. The title shows, smaller, on the main page only.
- **The HUD clears itself.** The centre banner keeps between the standings
  and the pause button, and the frame rate and controls wrap short of the
  gauges.
- **Seen without a phone.** The layout is a run-time switch, on for
  Android and `--touch` elsewhere, and `--density` sizes a screenshot as
  a phone of that density would, so each page can be checked in a render.
- **A warning for big matches.** A phone that hosts runs every bot and the
  whole world. Past 8 riders, the Quick race and Host pages say a phone may
  run slowly. A player can still choose more.
