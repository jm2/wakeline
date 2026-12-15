# 0006: Latency choices in the Bevy client

Status: accepted, 2026-12-15

## Context

The question was whether Bevy can carry a twitch game whose feel should
scale with the display: 60 Hz to 500 Hz, with no frame cap. Rust has no
garbage-collection pauses, and Bevy's renderer can present without vsync.
But some of Bevy's defaults trade latency for throughput.

## Decision

- **Present mode.** The default is Uncapped (`AutoNoVsync`). Smooth uses
  Mailbox, which Bevy falls back from to Immediate, then Fifo. VSync is
  offered for saving power.
- **No pipelined rendering** by default. Bevy's `PipelinedRenderingPlugin`
  renders frame N while simulating N+1, which adds a frame of lag. It's a
  setting for machines that need the throughput.
- **Every press counts.** Turns come from `KeyboardInput` and
  `MouseButtonInput` messages, not `just_pressed`. Two taps inside one
  frame are two turns, and key repeat is ignored.
- **Inputs before the world advances.** A press is applied at the tick the
  world is at, then the world advances to the present. The frame that read
  the key draws its effect.
- **Interpolation, not extrapolation.** The world runs one tick past the
  present, and riders are drawn between the last two ticks by the clock's
  fraction. Motion is smooth at any frame rate, and nothing is drawn that
  the simulation hasn't decided.

## Consequences

- From a key press to pixels takes one frame of the display's own
  rate, plus scan-out.
- Tearing is possible in Uncapped. Players who mind can pick Smooth.
- The HUD shows frame rate, ping and rollback depth, so these costs
  stay visible.
