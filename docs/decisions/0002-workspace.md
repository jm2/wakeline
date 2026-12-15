# 0002: A workspace with the rules apart from the engine

Status: accepted, 2026-12-15

## Context

The same rules have to run in the game, in a headless server, in bots, in
tests and in balance tools. They also have to run identically everywhere
(ADR 0003). Bevy's ECS is a fine way to draw a match, but a poor place to
keep its rules: system order, floats and frame timing would all leak in.

## Decision

The code is a Cargo workspace of six crates:

- `sim`: the rules. No Bevy, no I/O, no threads.
- `ai`: bots that read a `sim::World` and return `sim::Input`s.
- `proto`: messages, the rollback timeline, the client's clock and
  follower.
- `net`: the server, links, TLS and discovery.
- `client`: the Bevy game. It is the only crate that depends on Bevy.
- `tools`: developer tools such as `simrun`.

## Consequences

- The server, tests and tools build and run without a graphics stack. CI
  doesn't need a GPU.
- The client copies world state into entities each frame rather than
  storing it in them. This is cheap: a round has a few hundred walls.
- A new rule is written once in `sim`, and every part of the game gets it.
