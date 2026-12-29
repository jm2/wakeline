# Wakeline

Open-source arena racing. Every rider leaves a wall of light behind it,
turns at right angles, speeds up by riding close to walls, and is out when
it hits one. Last rider standing takes the round.

Wakeline is written from scratch in Rust with [Bevy](https://bevyengine.org),
plays over the LAN with no setup, and is free software under the GNU GPL,
version 3 or later.

<!-- Rendered with Mesa's software Vulkan (lavapipe), so the race ran at a
     few frames a second, and runs differ: a rerun shows another moment.
       wakeline --menu --screenshot menu.png --after 8 --res 1920x1080
       wakeline --bots 7 --seed 7 --arena 96 --trail 0 --camera high
                --screenshot race.png --after 5 --res 1920x1080
     then each: magick X.png -quality 92 -define webp:method=6 X.webp -->
<p align="center">
  <img src="docs/images/main-menu.webp" width="49%" alt="The main menu: the Wakeline title and the menu, Quick race, Host LAN game, Join LAN game, Settings and Quit, on the left, over a slowly turning arena where bots' walls of light cross the grid.">
  <img src="docs/images/eight-rider-race.webp" width="49%" alt="An eight-rider race from the high camera, behind the player's orange uniwheel, seen edge-on as it grinds along a cyan wall at speed 42.4. Ahead, the cyan rider's wheel shows side-on at the head of its wall, and pink, green and purple walls fold across the arena; the standings are at the top left and the speed, rubber and brake gauges at the bottom.">
</p>

> **Status: early development (0.1.7).** The rules, bots, LAN play and the
> menus work. The numbers in the ruleset have been tuned against bots but
> not yet against real players.

## What's here

- **A 1 kHz deterministic simulation.** It uses integers only, so every
  machine computes the same match. Turns land on the millisecond they were
  pressed, whatever the frame rate.
- **Uncapped frame rate.** Rendering is separate from the simulation. The
  rider is drawn between simulation steps, so 60 Hz, 144 Hz and 500 Hz
  displays all show smooth motion, and an input counts on the frame it
  arrives.
- **LAN-native multiplayer.** A host machine rules on the order of inputs
  and relays them, and each client predicts its own moves and rolls back
  when the host's ruling differs. Games are found over mDNS, with no
  addresses to type. Connections use QUIC, encrypted with a per-session
  certificate whose fingerprint clients pin.
- **Bots** at three skill levels, which can also play for you
  (`--autoplay`). Hard bots map the floor to stay out of closing pockets,
  and stronger bots cut riders off and hunt them late in a round.
- **Rules familiar from the genre**: grinding along walls to gain speed,
  rubber to survive a near-miss, a rechargeable brake, queued turns,
  walls that linger after a crash, and rounds and matches. Rounds that go
  on past 30 seconds speed up steadily until someone makes a mistake.
- **Three ways to win**, picked when you set up a match:
  - **Last one standing**: round wins.
  - **Points**: rounds scored for every rider you outlive and every
    kill. This suits big fields.
  - **Deathmatch**: no rounds. You ride again two seconds after a crash,
    and kills score.

  Trails can be cut short, so only the last stretch of each one stands.
  Deathmatch does this by default, so its floor never fills up.
- **Menus and art in the style of
  [nodewright](https://github.com/jm2/nodewright)**: a dark floor with a
  steel lattice, glowing translucent walls, a monospace UI, and synthesised
  sounds. Each rider is a uniwheel as tall as its wall, with a pod riding
  inside, and lays its wall from the wheel's centre. A live bot match plays
  behind the main menu.

## Building

You need Rust 1.97.1 or newer (Bevy 0.20's minimum). On Linux, Bevy also
needs a few system libraries:

```bash
sudo apt install pkg-config libasound2-dev libudev-dev libwayland-dev libxkbcommon-dev
```

Then:

```bash
cargo run --release
```

A release build is worth the wait: an unoptimised Bevy build runs slowly.
Debug builds already optimise dependencies (see `Cargo.toml`).

[docs/building.md](docs/building.md) covers Windows and macOS, the release
archives (`scripts/package.sh`), the Android app
(`scripts/build-android.sh`) and the icons.

## Playing

| Action | Keys | Mouse / gamepad |
|---|---|---|
| Turn left / right | Left / Right, A / D, J / L | Left / right button; D-pad or bumpers |
| Brake (hold) | Down, S, K, Space, Shift | Triggers, South, D-pad down |
| Camera (chase, high, overhead) | C | North |
| Menu | Esc | Start |
| Fullscreen on / off | Alt+Enter (Command+Enter on macOS) | |
| Paste in menu text fields | Ctrl+V (Command+V on macOS) | |

Every press counts: two quick taps make two turns, even within one frame.

On a touch screen (Android, or a desktop touch screen), tap the left or
right half of the screen to turn, hold the speed gauges to brake, and use
the pause button or Back for the menu. Phones get menus laid out for
fingers, with rows and arrows at least 48 dp; `--touch` shows that layout
on a desktop.

**Quick race** puts you against bots on this computer. **Host LAN game**
opens a game other people on the network can join. **Join LAN game** lists
the games it finds, or takes an address. If a network blocks discovery,
type the address the host's lobby shows.

Settings are saved to `~/.config/wakeline/settings.txt` (on Linux; see
[docs/building.md](docs/building.md) for the others). Set `WAKELINE_CONFIG`
to use a different folder.

### Frame pacing

| Setting | Behaviour | Use it for |
|---|---|---|
| Uncapped (default) | No vsync; draws as fast as it can | The least input lag; tearing is possible |
| Smooth | Mailbox: newest frame at each refresh, no tearing | A good default where supported (falls back to Uncapped) |
| VSync | Classic vsync | Saving power; adds up to a frame of lag |

**Render pipelining** is off by default. Bevy normally renders one frame
while simulating the next, which adds a frame of lag. Turn pipelining on in
Settings if your machine can't keep up without it.

### Command line

```text
wakeline [--bots N] [--level easy|normal|hard] [--arena N]
         [--mode standing|points|deathmatch] [--rounds N] [--minutes N]
         [--kills N] [--trail CELLS] [--name NAME] [--seed N]
         [--host [--humans N] [--port P]] [--join ADDR [--fp HEX]] [--find]
         [--pacing uncapped|smooth|vsync] [--pipelined] [--no-shadows] [--no-bloom] [--no-msaa]
         [--camera chase|high|overhead] [--autoplay]
         [--screenshot PATH --after SECS [--res WxH] [--menu [--page NAME]]
          [--density D]] [--touch]
wakeline --write-sounds DIR
```

With no match options it opens the main menu. `--screenshot` renders
off-screen, saves one image and exits, so it works on machines without a
display. Its HUD leaves out the frame rate, ping and rollback figures,
which would describe the machine taking the picture. With `--density D`
its interface is sized as a phone of that pixel density would size it,
and `--touch` gives it the touch layout: `--touch --res 2400x1080
--density 2.625` is a typical landscape phone.

To run a game with no window, such as on a spare machine:

```bash
cargo run --release -p net --bin wakeline-server -- --humans 2 --bots 3
cargo run --release -p net --bin wakeline-server -- --humans 4 --mode deathmatch --minutes 10
```

Games listen on UDP port 47430 by default. A rider whose connection drops
keeps their place until the match ends, with a bot riding for them, and
the game reconnects them on its own (`--grace SECS` makes the bot wait,
`--no-stand-in` leaves the rider unsteered).

## Layout

| Crate | What it is |
|---|---|
| `sim` | The rules. Integer-only and deterministic; no engine, I/O or threads. |
| `ai` | Bots. They see only the world, like a player. |
| `proto` | Messages, the rollback timeline, the client's clock and match follower. |
| `net` | The authoritative server (embeddable), QUIC links, TLS pinning, mDNS discovery. |
| `client` | The Bevy game: scene, camera, HUD, menus, sound, input. |
| `tools` | `simrun`: headless bot matches for balance checks and timing. |
| `android` | The client as an Android library (not built by default). |

Only `client` (and `android`, which wraps it) depends on Bevy. Everything
the game decides lives in `sim`, so the server and tools build without a
graphics stack.

[docs/design.md](docs/design.md) explains how the pieces fit together, and
[docs/decisions](docs/decisions) records the choices behind them.

## Checks

```bash
cargo test --workspace --release
cargo clippy --workspace --all-targets --release
cargo run --release -p tools --bin simrun -- --players 6 --matches 4
cargo run --release -p tools --bin simrun -- --mode deathmatch --players 6
```

The tests include:

- Determinism: the same inputs give identical matches, including after
  save and restore.
- Rule tests: turns, grinding, rubber, brakes, collisions, scoring, each
  mode, trail length and respawns.
- Netcode tests: bot matches in every mode, with inputs arriving up to
  300 ms late, stay in step.
- Real QUIC tests over loopback, including a client that only gets a frame
  every 150–250 ms.

Measured on a cloud container (one core, release build):

- Six riders with bots cost about **0.7 ms of CPU per second of play**
  (0.7 µs per 1 ms tick).
- Sixteen riders cost about 2.5 µs per tick, or 4.8 µs in a deathmatch.
- Hard bots beat Normal ones in about 70–80% of matches.
- An input sent over loopback QUIC is relayed back by the host in a median
  of **0.4 ms** (95th percentile 0.8 ms).

## License

Copyright © 2026 the Wakeline authors.

Wakeline is free software: you can redistribute it and/or modify it under
the terms of the GNU General Public License as published by the Free
Software Foundation, either version 3 of the License, or (at your option)
any later version. See [LICENSE](LICENSE).
