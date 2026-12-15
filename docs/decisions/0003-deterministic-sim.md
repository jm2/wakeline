# 0003: An integer, deterministic simulation at 1 kHz

Status: accepted, 2026-12-15

## Context

The netcode (ADR 0004) sends only inputs, so every machine must compute
exactly the same match from them. Floating-point results can differ
between CPUs, compilers and optimisation levels.

The game is decided by millimetres and milliseconds, so the timing of a
turn must not depend on a frame rate.

## Decision

- **Integers only in `sim`.** Positions are in sub-units, 2^16 to a cell.
  Speeds are per second, divided by the tick rate with the remainder
  carried. The workspace denies `clippy::float_arithmetic`; only the client
  opts out.
- **A fixed 1000 Hz tick.** A turn lands on the millisecond it's applied.
  The rate is in the ruleset, so it can change, but 1 kHz is below what a
  player or a display can resolve.
- **Explicit order everywhere**: players by index, walls by creation, no
  hash-map iteration.
- `World::hash` (FNV-1a over everything that matters) lets machines
  compare states cheaply.

## Consequences

- Replays and desync checks come for free: same seed and inputs, same
  hash. `simrun` replays every match to check.
- A tick costs under 0.7 µs with six riders, bots' thinking included
  (replays don't run the bots), so even replaying 300 ms of history on a
  late input takes about 0.2 ms.
- Rules code reads slightly unusually: `speed * dt / hz` with carries
  instead of `speed * dt`.
