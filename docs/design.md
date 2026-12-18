# How Wakeline works

This is the map of the code. The [decision records](decisions) explain why
it's built this way, and the module docs give the detail.

## The rules (`sim`)

A match is a `World` stepped one tick at a time, 1000 ticks a second by
default. Everything is an integer:

- Positions are in sub-units, 65 536 to a floor cell.
- Speeds are per second, divided by the tick rate with the remainder
  carried, so motion is exact at any rate.
- Times are whole ticks.

The world's only inputs are turns and the brake, applied between ticks.
The same inputs at the same ticks give the same match on every machine.
The determinism tests check this, along with snapshot/restore and the
world's FNV hash.

The rules a round runs on:

- **Riders** move along one axis at a time. A turn is a right angle. It
  lands on the tick it's applied, unless the last turn was under
  `turn_delay_ms` ago; then it queues, up to `turn_queue` deep.
- **Walls** are axis-aligned segments, one per straight run of a rider's
  path. The newest segment of each rider grows with it. A coarse grid
  index keeps collision and grinding checks local.
- **Grinding**: a wall alongside, within `grind_range`, accelerates the
  rider, more the closer it is. Walls on both sides add up. Your own walls
  and the arena rim count for less. Speed settles back to cruising when
  clear.
- **Rubber**: a rider that reaches a wall is held just short of it and
  burns rubber with every bit of travel into it. Turn away before it runs
  out and you live. It recharges when clear.
- **Brake**: slows the rider while held, from a charge that recharges.
- **Rounds**: a countdown, racing until at most one rider is left, then a
  pause. A crash records whose wall was hit (the rider's own included),
  and a kill is credited when it was someone else's.
- **Modes** (ADR 0009) decide how a match is won:
  - *Last one standing*: the first to `rounds_to_win` round wins.
  - *Points*: rounds, with `points_outlive` for every rider you outlive
    and `points_kill` for every kill. Most points after `rounds` rounds
    wins; a shared lead plays another.
  - *Deathmatch*: one long round. A crashed rider rides again after
    `respawn_ms`, at the open spot found by a search of a coarse lattice.
    Kills score. It ends at `kills_to_win` or after `time_limit_ms`.
- **Trail length**: with `trail` set, only the last stretch of each trail
  stands. Each rider keeps an odometer per life. Each wall records where
  on it the wall starts, so its standing part is worked out when needed
  (`World::standing`, `World::laying`) and walls never change once laid.
- **Speed-up**: once a round has raced for `ramp_after_ms` (30 s),
  cruising speed rises by `speed_ramp` (0.6 cells/s) every second, and the
  top speed rises with it, so grinding still pays. Without it, the last
  two riders could ride the rim at top speed indefinitely.
- A fallen rider's walls stay up for `walls_linger_ms`, then go. Walls
  of an earlier life go when the rider rides again.
- **Sweeps**: once fallen walls outnumber standing ones, the standing
  ones are copied past the end and the round's walls start there, so the
  index only holds walls that can be hit. Rollback undoes a sweep the
  same way it undoes a new round.

`Ruleset` holds every number in real units (milli-cells, milliseconds).
The host's ruleset goes to every client when the match starts, so the
numbers can change without a protocol change. Adding a rule is a protocol
change, and bumps `PROTOCOL_MAJOR`.

## Bots (`ai`)

A bot reads the same `World` a player sees and returns the same `Input` a
player would. It thinks at a person-like interval: every 70, 35 or 14 ms
for Easy, Normal and Hard. It keeps a margin beyond what reacting needs:
3, 2 or 1 cells, since a bot that looks more often can cut it finer.

- **Turning.** It turns when the wall ahead is closer than it can react
  to, choosing the side with more room by casting rays two moves deep.
- **Grinding.** When it's safe, it takes a wall alongside for the speed.
- **Pockets (Hard).** It keeps a coarse map of the floor
  (`ai::floor`) and flood-fills it. Between two safe turns it takes the
  one that leads to more floor, and it turns off a straight that leads
  into a pocket.
- **Cut-offs (Normal, Hard).** Riding alongside someone and ahead of
  them, it turns across their line when its wall will get there first.
- **Hunting (Normal, Hard).** Once the round speeds up and three or fewer
  are left, it turns towards the nearest rider now and then. Hunting from
  the start made duels a coin flip. In a deathmatch, where kills are the
  score, it hunts throughout, three times as often, and looks further
  for cut-offs.

`simrun` plays bot matches headless to check balance and timing.
`--mode` picks the mode, `--levels normal,hard` deals the levels round
the seats, and `--rule NAME=VALUE` overrides a rule. It reports wins,
kills and deaths per seat by level, and the spread of round lengths.

## Following a match (`proto`)

During a match, only inputs travel.

- **`Timeline`** is a world plus a window of history: snapshots, and the
  inputs since the oldest one. Inserting an input at a past tick restores
  the latest snapshot before it and replays to the present. An input older
  than the history is refused (`TooOld`) without changing anything.
- **`Clock`** estimates the host's clock from ping round trips. It trusts
  the fastest recent round trip, and slews rather than jumps once settled.
- **`Follower`** is a client's whole view of a match:
  - It runs its timeline at the host's present, by the clock.
  - It applies the player's own input immediately, at the current tick, and
    returns it numbered to send.
  - When the host relays an input, the follower puts it in place, replacing
    its own guess if the host moved it.
  - It checks the host's world hashes once a tick has settled.

## The host (`net::server`)

The host runs on its own thread, embedded in the hosting client or in
`wakeline-server`. For each input it receives, it first advances the world
to the present. Then it rules on which tick the input counts at:

- An input stamped within the lag window (150 ms by default) counts where
  the player made it.
- An input stamped later than that is pulled forward to now, as is any
  input stamped before the round started.

The host then relays the input, with its ruling, to everyone. Every 256
ticks, once a tick is older than the window, it sends the world's hash. A
client that falls behind or fails a hash check asks for a keyframe: the
host's oldest snapshot and the inputs after it.

The server sleeps until the next tick or the next message, so an input is
relayed the moment it arrives, not at the next tick. The host's own player
uses `LocalLink`, which goes through the same input path as everyone else.

Ticks come from the host's game clock, which stands still while the host
has paused the game (a phone hosting it put it in the background, ADR
0011); clients hold their world still meanwhile. A player whose
connection drops keeps their rider until the match ends, with a bot riding
it, and gets it back by showing the token from the host's welcome (ADR
0012).

## The wire (`net::link`, `net::tls`, `net::discovery`)

Connections use QUIC (quinn):

- A reliable stream carries control messages and the match.
- Inputs go both as datagrams, which a lost packet can't delay, and on the
  stream, which can't lose them. Whichever copy arrives first counts; the
  other is recognised by its number and dropped.
- Clock pings go as datagrams and are answered by the network task, not
  the game thread.

Each hosting session makes a self-signed certificate. Discovery adverts
carry its SHA-256 fingerprint, and joiners pin it. Joining by address
trusts on first use and shows the fingerprint (or takes `--fp`).

Hosts advertise `_wakeline._udp` over mDNS with:

- the game's name
- the protocol major version
- free seats
- the fingerprint

## The game (`client`)

One Bevy app. In each frame's `Update`:

1. **Input.** Key, mouse and pad presses are read as events, not polled
   state, so two presses in one frame are two turns. Each goes to the
   follower at once, which stamps it and sends it, before the world
   advances.
2. **Network.** The client takes in host messages and sends clock pings
   (fast while the clock settles, then every 100 ms).
3. **Simulation.** The follower advances to the host's present.
4. **Scene.** Walls are synced to the world by index, so a rollback that
   changes a wall just changes its entity. Riders are drawn between the
   last two ticks, by how far the clock is through the current tick. A
   rider is never drawn ahead of the simulation.
5. **Camera, HUD, menus, sound.**

The renderer isn't pipelined by default, and the present mode is uncapped
by default (ADR 0006). With both, the time from a key press to its pixels
is one frame of whatever the display can do.

Menus mirror nodewright:

- a left-hand column with the title, tagline and rows
- a help line and footer
- the same keys

Touch screens get a layout of their own (ADR 0010), switched on at run
time (Android, or `--touch`): every target is at least 48 dp, long pages
go in two columns, and Back moves up beside the heading. The interface
shrinks to fit a screen smaller than 1280×720 logical pixels on a desktop,
or 760×360 dp on a phone, and never grows past its own size.

Behind the menu, a backdrop session runs a local bot match on a slowly
orbiting camera. Sounds are synthesised at startup into WAV buffers, so
the game ships no audio files.

## Numbers to keep an eye on

| Measure | Result | Where to measure |
|---|---|---|
| Tick cost, 6 riders with bots | ~0.7 µs mean (~0.7 ms per second of play) | `simrun` |
| Tick cost, 16 riders with bots | ~2.5 µs mean, 99th percentile 30 µs | `simrun` |
| Hard against Normal, 6 riders | wins 70–83% of matches | `simrun --levels normal,hard` |
| Hard against Normal, one on one | wins about 69% of matches | `simrun --players 2 --levels normal,hard` |
| Racing time per round, 6 riders | median 35 s, 90th percentile 46 s, longest 59 s | `simrun` |
| Racing time per round, 16 riders | median 46 s, 90th percentile 65 s, longest 95 s | `simrun --players 16` |
| Points match (8 rounds) | 6 riders about 5¾ minutes; 16 riders about 7½ | `simrun --mode points` |
| Tick cost, deathmatch | ~1.1 µs mean for 6 riders, ~4.8 µs for 16 | `simrun --mode deathmatch` |
| Bot kills in a 5-minute deathmatch, 6 riders | Hard ~4.5, Normal ~3, Easy ~1 per rider | `simrun --mode deathmatch` |
| Loopback input relay | median 0.4 ms, 95th percentile 0.8 ms | `net/tests/lan.rs` |
| Netcode with late inputs | bot matches with inputs up to 300 ms late stay in step, in every mode | `proto/tests/netcode.rs` |
| Slow client (a frame every 150–250 ms) | no desyncs | `lan.rs` |

"First to 5" is slow with 16 riders: round wins are spread so thin that
bot matches ran past 20 minutes. Points mode suits big fields better.
Deathmatch's numbers (trail length, kill target) are tuned against bots,
who mostly crash on their own; people will want them looked at again.

The Hard bot's flood fill costs most of the tick time at 16 riders. It
runs only when a bot must decide, which keeps the cost bounded.
