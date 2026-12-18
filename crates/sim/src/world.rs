// SPDX-License-Identifier: GPL-3.0-or-later
//! The world: riders, their walls, rounds and scores, stepped one tick at a
//! time. Inputs are applied between ticks; everything else follows from
//! them, so a saved [`Snapshot`] plus the inputs after it reproduces the
//! match exactly (rollback, ADR 0004).

use serde::{Deserialize, Serialize};

use crate::Tick;
use crate::geom::{Dir, Pos, Seg, Turn, UNIT};
use crate::hash::Fnv;
use crate::rules::{Mode, Ruleset, Tuned};

/// What a player can do. Turns are the game; the brake is held; retiring
/// leaves the match (a disconnect, or quitting).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Input {
    Turn(Turn),
    Brake(bool),
    Retire,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Phase {
    /// Riders wait on the grid until `until`.
    Countdown {
        until: Tick,
    },
    Race,
    /// The round is decided; the next starts at `until`.
    Over {
        until: Tick,
        winner: Option<u16>,
    },
    /// The match is decided.
    Done {
        winner: Option<u16>,
    },
}

/// Things worth a sound or an effect. The world reports them as it steps;
/// after a rollback the same ones come again, so presenters key them by
/// tick and player (proto's timeline does).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Event {
    Go,
    Turned {
        player: u16,
    },
    /// `killer` owns the wall hit (the rider's own included); None for
    /// the rim.
    Crashed {
        player: u16,
        killer: Option<u16>,
        at: Pos,
    },
    /// A rider rides again (deathmatch).
    Respawned {
        player: u16,
    },
    /// The round has gone on long enough that cruising speed starts to
    /// rise (see [`World::cruise`]).
    SpeedUp,
    RoundOver {
        winner: Option<u16>,
    },
    NewRound {
        round: u16,
    },
    MatchOver {
        winner: Option<u16>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub struct PlayerState {
    /// Round wins, points or kills, as the mode counts them.
    pub score: u16,
    pub kills: u16,
    /// Times out, for whatever reason.
    pub deaths: u16,
    /// Still in the match (retired players sit out the rounds left).
    pub active: bool,
    /// The brake is held.
    pub braking: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub struct Cycle {
    pub alive: bool,
    /// The front of the rider, where its wall is being laid.
    pub pos: Pos,
    pub dir: Dir,
    /// Where the wall being laid starts (the last turn, or the start).
    pub tail: Pos,
    /// Sub-units per second, and the remainder carried between ticks.
    pub speed: i64,
    pub carry: i64,
    /// Rubber used so far (sub-units of travel absorbed).
    pub rubber: i64,
    /// Brake used so far, in thousandths of a tick.
    pub brake: i64,
    /// Grinding acceleration this tick (sub-units/s²), for the HUD.
    pub grind: i64,
    /// Held off a wall by rubber this tick.
    pub pinned: bool,
    /// The earliest tick the next turn may happen.
    pub next_turn: Tick,
    /// Queued turns, oldest first.
    pub queue: [Option<Turn>; 8],
    pub died: Tick,
    /// Whose wall the rider hit (its own included); None for the rim.
    pub killer: Option<u16>,
    /// Times the rider has ridden again this round; its walls carry this,
    /// so the walls of an earlier life can fall.
    pub life: u16,
    /// Distance ridden this life, in sub-units, which measures how much of
    /// the trail stands.
    pub odo: i64,
}

impl Cycle {
    fn queued(&self) -> usize {
        self.queue.iter().take_while(|t| t.is_some()).count()
    }
}

/// A finished stretch of wall.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Wall {
    pub seg: Seg,
    pub owner: u16,
    /// The owner's life when it laid this wall.
    pub life: u16,
    /// The heading it was laid in, and the owner's odometer at the end it
    /// laid first, for trimming the trail.
    pub dir: Dir,
    pub odo: i64,
}

/// What a ray hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Rim,
    Wall(u16),
}

/// Everything that changes, except the walls themselves, which only grow
/// within a round: a snapshot keeps how many there were.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub tick: Tick,
    phase: Phase,
    round: u16,
    round_start: Tick,
    racers: u16,
    players: Vec<PlayerState>,
    cycles: Vec<Cycle>,
    walls_len: u32,
    walls_floor: u32,
}

impl Snapshot {
    pub fn cycle(&self, player: u16) -> Option<&Cycle> {
        self.cycles.get(usize::from(player))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct World {
    pub rules: Ruleset,
    pub tick: Tick,
    pub phase: Phase,
    /// Rounds started so far, counting from 0.
    pub round: u16,
    /// The tick the current round's countdown began.
    pub round_start: Tick,
    /// Riders who started the current round.
    pub racers: u16,
    pub players: Vec<PlayerState>,
    /// One per player, in player order.
    pub cycles: Vec<Cycle>,
    /// Every wall of the match; the current round's start at `walls_floor`.
    pub walls: Vec<Wall>,
    pub walls_floor: u32,
    #[serde(skip)]
    t: Option<Tuned>,
    #[serde(skip)]
    grid: Grid,
}

/// The most riders, the fastest tick rate and the largest arena (in
/// cells) a world from the network may have ([`World::check`]): well past
/// anything a host offers, and small enough to make room for.
pub const MAX_PLAYERS: usize = 256;
pub const MAX_TICK_HZ: u32 = 10_000;
pub const MAX_ARENA: u32 = 8192;

/// Side of a spatial-index bucket.
const BUCKET: i64 = 8 * UNIT;

/// How often fallen walls may be swept from the index (ticks), and how many
/// must have fallen first.
const SWEEP_EVERY: u32 = 1024;
const SWEEP_MIN: usize = 256;

/// The room, in cells, a respawn looks for around itself.
const SPAWN_ROOM: i64 = 24;

/// `seg`, laid heading `dir`, less `by` from the end laid first; None if
/// that's all of it.
fn trimmed(seg: Seg, dir: Dir, by: i64) -> Option<Seg> {
    if by <= 0 {
        return Some(seg);
    }
    if by >= seg.len() {
        return None;
    }
    Some(match dir {
        Dir::East => Seg {
            x0: seg.x0 + by,
            ..seg
        },
        Dir::West => Seg {
            x1: seg.x1 - by,
            ..seg
        },
        Dir::South => Seg {
            y0: seg.y0 + by,
            ..seg
        },
        Dir::North => Seg {
            y1: seg.y1 - by,
            ..seg
        },
    })
}

/// A uniform grid over the arena listing the walls in each bucket, oldest
/// first (so undoing a wall pops it off every bucket it's in).
#[derive(Clone, Debug, Default)]
struct Grid {
    side: usize,
    cells: Vec<Vec<u32>>,
}

impl Grid {
    fn new(arena: i64) -> Grid {
        let side = (arena / BUCKET + 1).max(1) as usize;
        Grid {
            side,
            cells: vec![Vec::new(); side * side],
        }
    }

    fn range(&self, s: &Seg) -> (usize, usize, usize, usize) {
        let b = |v: i64| (v.div_euclid(BUCKET)).clamp(0, self.side as i64 - 1) as usize;
        (b(s.x0), b(s.y0), b(s.x1), b(s.y1))
    }

    fn add(&mut self, id: u32, s: &Seg) {
        let (x0, y0, x1, y1) = self.range(s);
        for y in y0..=y1 {
            for x in x0..=x1 {
                self.cells[y * self.side + x].push(id);
            }
        }
    }

    fn pop(&mut self, id: u32, s: &Seg) {
        let (x0, y0, x1, y1) = self.range(s);
        for y in y0..=y1 {
            for x in x0..=x1 {
                let c = &mut self.cells[y * self.side + x];
                debug_assert_eq!(c.last(), Some(&id));
                c.pop();
            }
        }
    }

    fn clear(&mut self) {
        for c in &mut self.cells {
            c.clear();
        }
    }

    /// Calls `f` with every wall id in the buckets the segment touches
    /// (an id may come more than once).
    fn each(&self, s: &Seg, mut f: impl FnMut(u32)) {
        let (x0, y0, x1, y1) = self.range(s);
        for y in y0..=y1 {
            for x in x0..=x1 {
                for &id in &self.cells[y * self.side + x] {
                    f(id);
                }
            }
        }
    }
}

impl World {
    /// A new match for `players` riders, its first countdown starting at
    /// `start`.
    pub fn new(rules: Ruleset, players: usize, start: Tick) -> World {
        let mut w = World {
            tick: start,
            phase: Phase::Countdown { until: start },
            round: 0,
            round_start: start,
            racers: 0,
            players: vec![
                PlayerState {
                    active: true,
                    ..PlayerState::default()
                };
                players
            ],
            cycles: vec![Cycle::default(); players],
            walls: Vec::new(),
            walls_floor: 0,
            t: None,
            grid: Grid::default(),
            rules,
        };
        w.after_load();
        w.start_round();
        w
    }

    /// Whether a world that came over the network hangs together, before
    /// [`World::after_load`]: everything the sim looks riders up by is in
    /// range, and the ruleset is one it can make room for. A host's world is
    /// otherwise taken as it is; this only keeps a hostile one from
    /// crashing the game.
    pub fn check(&self) -> Result<(), String> {
        let n = self.players.len();
        if n > MAX_PLAYERS {
            return Err(format!("{n} riders"));
        }
        if self.cycles.len() != n {
            return Err("riders and cycles differ".into());
        }
        if !(1..=MAX_TICK_HZ).contains(&self.rules.tick_hz) {
            return Err(format!("{} ticks a second", self.rules.tick_hz));
        }
        if !(8..=MAX_ARENA).contains(&self.rules.arena) {
            return Err(format!("an arena of {} cells", self.rules.arena));
        }
        if self.walls_floor as usize > self.walls.len() {
            return Err("walls missing".into());
        }
        let rider = |p: u16| usize::from(p) < n;
        let winner = match self.phase {
            Phase::Over { winner, .. } | Phase::Done { winner } => winner,
            Phase::Countdown { .. } | Phase::Race => None,
        };
        let ok = winner.is_none_or(rider)
            && self.cycles.iter().all(|c| c.killer.is_none_or(rider))
            && self.walls.iter().all(|w| rider(w.owner));
        if !ok {
            return Err("a rider that isn't there".into());
        }
        Ok(())
    }

    /// Rebuilds what isn't saved (the per-tick numbers and the index), after
    /// a world arrives as a keyframe.
    pub fn after_load(&mut self) {
        let t = self.rules.tuned();
        self.grid = Grid::new(t.arena);
        self.t = Some(t);
        self.rebuild_grid();
    }

    fn rebuild_grid(&mut self) {
        self.grid.clear();
        for i in self.walls_floor as usize..self.walls.len() {
            let s = self.walls[i].seg;
            self.grid.add(i as u32, &s);
        }
    }

    pub fn tuned(&self) -> &Tuned {
        self.t.as_ref().expect("after_load sets the tuning")
    }

    /// The walls of the current round.
    pub fn round_walls(&self) -> &[Wall] {
        &self.walls[self.walls_floor as usize..]
    }

    /// Whether the walls of a rider's current life still stand (they fall
    /// a while after it's out).
    pub fn walls_up(&self, owner: u16) -> bool {
        let c = &self.cycles[usize::from(owner)];
        c.alive || self.tick < c.died.saturating_add(self.tuned().walls_linger)
    }

    /// The odometer reading behind which a rider's trail has fallen away,
    /// if only the last stretch stands.
    fn cut(&self, c: &Cycle) -> Option<i64> {
        let trail = self.tuned().trail;
        (trail > 0).then(|| c.odo - trail)
    }

    /// The part of a finished wall that stands, if any. Walls fall a while
    /// after their rider is out, and at once when it rides again; with a
    /// trail length set, only the last stretch of a trail stands. Once a
    /// wall is down it stays down: nothing raises it again.
    pub fn standing(&self, w: &Wall) -> Option<Seg> {
        let c = &self.cycles[usize::from(w.owner)];
        if w.life != c.life || !self.walls_up(w.owner) {
            return None;
        }
        match self.cut(c) {
            Some(cut) => trimmed(w.seg, w.dir, cut - w.odo),
            None => Some(w.seg),
        }
    }

    /// The wall a rider is laying, from its last turn to its nose, as far
    /// as it stands (None once the rider is out).
    pub fn laying(&self, player: u16) -> Option<Seg> {
        let c = &self.cycles[usize::from(player)];
        if !c.alive {
            return None;
        }
        let seg = Seg::new(c.tail, c.pos);
        match self.cut(c) {
            Some(cut) => trimmed(seg, c.dir, cut - (c.odo - seg.len())),
            None => Some(seg),
        }
    }

    /// Calls `f` with every standing wall of the round, finished or being
    /// laid, and its owner.
    pub fn each_standing(&self, mut f: impl FnMut(Seg, u16)) {
        for w in self.round_walls() {
            if let Some(s) = self.standing(w) {
                f(s, w.owner);
            }
        }
        for p in 0..self.cycles.len() as u16 {
            if let Some(s) = self.laying(p) {
                f(s, p);
            }
        }
    }

    /// The tick racing began this round.
    pub fn race_start(&self) -> Tick {
        self.round_start + self.tuned().countdown
    }

    /// Deathmatch: ticks left before the time limit (0 in overtime).
    pub fn time_left(&self) -> Option<u32> {
        let limit = self.tuned().time_limit;
        (self.rules.mode == Mode::Deathmatch && limit > 0).then(|| {
            let end = self.race_start() + limit;
            match self.phase {
                Phase::Countdown { .. } => limit,
                _ => end.saturating_sub(self.tick),
            }
        })
    }

    /// The player ahead, by the mode's measure: score, then fewer deaths
    /// in a deathmatch. None if the lead is shared.
    pub fn leader(&self) -> Option<u16> {
        let key = |p: &PlayerState| {
            let deaths = if self.rules.mode == Mode::Deathmatch {
                p.deaths
            } else {
                0
            };
            (p.score, u16::MAX - deaths)
        };
        let best = self.players.iter().map(key).max()?;
        let mut top = (0..self.players.len()).filter(|&p| key(&self.players[p]) == best);
        let first = top.next()?;
        top.next().is_none().then_some(first as u16)
    }

    pub fn alive(&self) -> usize {
        self.cycles.iter().filter(|c| c.alive).count()
    }

    /// Spawn slots: evenly round a square ring about the centre, each rider
    /// facing clockwise along it, so the field starts as a pinwheel. Slots
    /// rotate each round.
    fn start_round(&mut self) {
        let t = self.tuned().clone();
        let active: Vec<usize> = (0..self.players.len())
            .filter(|&p| self.players[p].active)
            .collect();
        let n = active.len() as i64;
        let centre = t.arena / 2;
        // Ring half-size, in whole cells: 30% of the arena.
        let r = (t.arena * 3 / 10 / UNIT).max(2) * UNIT;
        let perim = 8 * r;
        for c in &mut self.cycles {
            *c = Cycle {
                died: self.tick,
                ..Cycle::default()
            };
        }
        for (k, &p) in active.iter().enumerate() {
            let slot = (k as i64 + i64::from(self.round)) % n.max(1);
            // Start mid-way along the north side and go clockwise.
            let s = (r + slot * perim / n.max(1)) % perim;
            let (side, along) = (s / (2 * r), s % (2 * r));
            let snap = |v: i64| v.div_euclid(UNIT) * UNIT;
            let (pos, dir) = match side {
                0 => (Pos::new(centre - r + along, centre - r), Dir::East),
                1 => (Pos::new(centre + r, centre - r + along), Dir::South),
                2 => (Pos::new(centre + r - along, centre + r), Dir::West),
                _ => (Pos::new(centre - r, centre + r - along), Dir::North),
            };
            let pos = Pos::new(snap(pos.x), snap(pos.y));
            self.cycles[p] = Cycle {
                alive: true,
                pos,
                dir,
                tail: pos,
                speed: t.speed,
                next_turn: self.tick,
                ..Cycle::default()
            };
        }
        self.walls_floor = self.walls.len() as u32;
        self.grid.clear();
        self.round_start = self.tick;
        self.racers = active.len() as u16;
        self.phase = Phase::Countdown {
            until: self.tick + t.countdown,
        };
    }

    /// Apply a player's input at the current tick, before [`World::step`].
    pub fn apply(&mut self, player: u16, input: Input) {
        let p = usize::from(player);
        if p >= self.players.len() {
            return;
        }
        match input {
            Input::Brake(b) => self.players[p].braking = b,
            Input::Retire => {
                self.players[p].active = false;
                self.players[p].braking = false;
                if self.cycles[p].alive {
                    self.crash(player, None);
                }
            }
            Input::Turn(t) => {
                if self.phase != Phase::Race {
                    return;
                }
                let max = usize::from(self.tuned().turn_queue);
                let c = &mut self.cycles[p];
                let n = c.queued();
                if c.alive && n < max {
                    c.queue[n] = Some(t);
                }
            }
        }
    }

    /// Advance one tick, reporting what happened in `events`.
    pub fn step(&mut self, events: &mut Vec<Event>) {
        self.tick += 1;
        match self.phase {
            Phase::Countdown { until } => {
                if self.tick >= until {
                    self.phase = Phase::Race;
                    events.push(Event::Go);
                }
            }
            Phase::Race => self.race(events),
            Phase::Over { until, winner } => {
                if self.tick >= until {
                    // Some(winner) once the match is decided.
                    let decided = match self.rules.mode {
                        Mode::Standing => {
                            let target = self.rules.rounds_to_win;
                            winner
                                .filter(|&w| {
                                    target > 0 && self.players[usize::from(w)].score >= target
                                })
                                .map(Some)
                        }
                        Mode::Points => {
                            let rounds = self.rules.rounds;
                            let leader = self.leader();
                            (rounds > 0 && self.round + 1 >= rounds && leader.is_some())
                                .then_some(leader)
                        }
                        Mode::Deathmatch => None,
                    };
                    if let Some(winner) = decided {
                        self.finish(winner, events);
                    } else if self.deserted() {
                        self.finish(self.last_one(), events);
                    } else {
                        self.round += 1;
                        self.start_round();
                        events.push(Event::NewRound { round: self.round });
                    }
                }
            }
            Phase::Done { .. } => {}
        }
    }

    /// The speed riders settle back to: the ruleset's cruising speed, rising
    /// steadily once a round has raced for a while, so it can't go on
    /// forever.
    pub fn cruise(&self) -> i64 {
        let t = self.tuned();
        let raced = self.tick.saturating_sub(self.round_start + t.countdown);
        let over = i64::from(raced.saturating_sub(t.ramp_after));
        t.speed + t.speed_ramp * over / t.hz
    }

    /// The top speed now: the ruleset's, raised as much as cruising speed
    /// has been, so grinding still pays and riding flat out along the rim
    /// can't outlast the ramp.
    pub fn top_speed(&self) -> i64 {
        self.tuned().speed_max + (self.cruise() - self.tuned().speed)
    }

    /// A match for several ends when fewer than two are left in it.
    fn deserted(&self) -> bool {
        let left = self.players.iter().filter(|p| p.active).count();
        left == 0 || (self.players.len() >= 2 && left < 2)
    }

    fn last_one(&self) -> Option<u16> {
        self.players.iter().position(|p| p.active).map(|p| p as u16)
    }

    fn finish(&mut self, winner: Option<u16>, events: &mut Vec<Event>) {
        self.phase = Phase::Done { winner };
        events.push(Event::MatchOver { winner });
    }

    fn race(&mut self, events: &mut Vec<Event>) {
        let t = self.tuned();
        // Racing starts the tick after the countdown ends.
        if t.speed_ramp > 0 && self.tick == self.round_start + t.countdown + t.ramp_after.max(1) {
            events.push(Event::SpeedUp);
        }
        let n = self.cycles.len();
        let before = self.alive();
        // Riders move one after another, in an order that rotates every
        // tick so no one wins every same-tick race to a point.
        let first = self.tick as usize % n.max(1);
        for k in 0..n {
            let p = (first + k) % n;
            if self.cycles[p].alive {
                self.ride(p as u16, events);
            }
        }
        let alive = self.alive();
        // Riders who fall on the same tick don't outlive each other.
        if self.rules.mode == Mode::Points && alive < before {
            let points = ((before - alive) as u16).saturating_mul(self.rules.points_outlive);
            for p in 0..n {
                if self.cycles[p].alive {
                    let s = &mut self.players[p].score;
                    *s = s.saturating_add(points);
                }
            }
        }
        if self.rules.mode.rounds() {
            let over = if self.racers >= 2 {
                alive <= 1
            } else {
                alive == 0
            };
            if over {
                let winner = if alive == 1 {
                    self.cycles.iter().position(|c| c.alive).map(|p| p as u16)
                } else {
                    None
                };
                if let Some(w) = winner
                    && self.rules.mode == Mode::Standing
                {
                    self.players[usize::from(w)].score += 1;
                }
                self.phase = Phase::Over {
                    until: self.tick + self.tuned().round_end,
                    winner,
                };
                events.push(Event::RoundOver { winner });
            }
        } else {
            self.deathmatch(events);
        }
        if self.phase == Phase::Race {
            self.sweep();
        }
    }

    /// Respawns, and the ends of a deathmatch: the kill target, the time
    /// limit with a clear leader, or fewer than two left.
    fn deathmatch(&mut self, events: &mut Vec<Event>) {
        let respawn = self.tuned().respawn;
        for p in 0..self.cycles.len() {
            let c = &self.cycles[p];
            if !c.alive && self.players[p].active && self.tick >= c.died.saturating_add(respawn) {
                self.respawn(p as u16);
                events.push(Event::Respawned { player: p as u16 });
            }
        }
        let target = self.rules.kills_to_win;
        let reached = target > 0 && self.players.iter().any(|p| p.score >= target);
        let timeup = self.time_left() == Some(0);
        let leader = self.leader();
        if reached || (timeup && leader.is_some()) {
            self.finish(leader, events);
        } else if self.deserted() {
            self.finish(self.last_one(), events);
        }
    }

    fn respawn(&mut self, player: u16) {
        let (pos, dir) = self.spawn_point(player);
        let (tick, speed) = (self.tick, self.cruise());
        let c = &mut self.cycles[usize::from(player)];
        *c = Cycle {
            alive: true,
            pos,
            dir,
            tail: pos,
            speed,
            next_turn: tick,
            died: c.died,
            life: c.life.wrapping_add(1),
            ..Cycle::default()
        };
    }

    /// Where a rider rides again: the point of a coarse lattice over the
    /// floor with the most room around it and furthest from other riders,
    /// heading the way with the most room ahead. Ties go to the first
    /// found, so every machine picks the same.
    fn spawn_point(&self, player: u16) -> (Pos, Dir) {
        let a = self.tuned().arena;
        let cells = a / UNIT;
        let step = (cells / 16).max(4);
        let reach = SPAWN_ROOM * UNIT;
        let mut best = (i64::MIN, Pos::new(a / 2, a / 2), Dir::North);
        let mut y = step;
        while y <= cells - step {
            let mut x = step;
            while x <= cells - step {
                let p = Pos::new(x * UNIT, y * UNIT);
                let room = Dir::ALL.map(|d| self.ray(p, d, 2 * reach).map_or(2 * reach, |h| h.0));
                let clear = room.iter().copied().min().unwrap_or(0).min(reach);
                let near = self
                    .cycles
                    .iter()
                    .enumerate()
                    .filter(|&(o, c)| c.alive && o != usize::from(player))
                    .map(|(_, c)| (c.pos.x - p.x).abs() + (c.pos.y - p.y).abs())
                    .min()
                    .unwrap_or(i64::MAX)
                    .min(2 * reach);
                let mut way = 0;
                for k in 1..4 {
                    if room[k] > room[way] {
                        way = k;
                    }
                }
                let score = clear.min(near / 2) * 4 + room[way];
                if score > best.0 {
                    best = (score, p, Dir::ALL[way]);
                }
                x += step;
            }
            y += step;
        }
        (best.1, best.2)
    }

    /// Once fallen walls outnumber standing ones, copies the standing ones
    /// past the end and starts the round's walls there, so the index only
    /// holds walls that can still be hit. Like a new round, [`World::restore`]
    /// undoes it.
    fn sweep(&mut self) {
        if !self.tick.is_multiple_of(SWEEP_EVERY) {
            return;
        }
        let total = self.round_walls().len();
        let up = self
            .round_walls()
            .iter()
            .filter(|w| self.standing(w).is_some())
            .count();
        if total - up < up.max(SWEEP_MIN) {
            return;
        }
        let floor = self.walls.len();
        for i in self.walls_floor as usize..floor {
            if self.standing(&self.walls[i]).is_some() {
                self.walls.push(self.walls[i]);
            }
        }
        self.walls_floor = floor as u32;
        self.rebuild_grid();
    }

    fn ride(&mut self, player: u16, events: &mut Vec<Event>) {
        let t = self.tuned().clone();
        let p = usize::from(player);

        // Turn, if one is queued and due.
        let c = &self.cycles[p];
        if let Some(turn) = c.queue[0]
            && self.tick >= c.next_turn
        {
            self.close_wall(player);
            let c = &mut self.cycles[p];
            c.queue.rotate_left(1);
            c.queue[7] = None;
            c.dir = c.dir.turned(turn);
            c.tail = c.pos;
            c.next_turn = self.tick + t.turn_delay;
            events.push(Event::Turned { player });
        }

        // Speed: grinding, braking, settling back to cruise.
        let (cruise, top) = (self.cruise(), self.top_speed());
        let grind = self.grind(player);
        let braking = self.players[p].braking;
        let c = &mut self.cycles[p];
        c.grind = grind;
        let brake_full = t.brake_ticks * 1000;
        let brakes = braking && c.brake < brake_full;
        if brakes {
            c.brake += 1000;
        } else if !braking {
            c.brake = (c.brake - t.brake_regen).max(0);
        }
        let mut a = grind;
        if brakes {
            a -= t.brake_decel;
        } else if c.speed > cruise {
            a -= t.settle_down;
        } else if c.speed < cruise {
            a += t.settle_up;
        }
        let before = c.speed;
        c.speed += a / t.hz;
        if !brakes && grind == 0 && (before - cruise).signum() != (c.speed - cruise).signum() {
            c.speed = cruise;
        }
        c.speed = c.speed.clamp(t.speed_min, top);

        // Move, exactly: carry the remainder of speed / hz.
        let total = c.speed + c.carry;
        let d = total / t.hz;
        c.carry = total % t.hz;
        let (pos, dir) = (c.pos, c.dir);
        let reach = d + t.rubber_gap;
        let hit = self.ray(pos, dir, reach);
        let c = &mut self.cycles[p];
        c.pinned = false;
        let mut crashed = None;
        match hit {
            Some((h, what)) if h - t.rubber_gap < d => {
                let allowed = (h - t.rubber_gap).max(0);
                c.pos = pos.ahead(dir, allowed);
                c.odo += allowed;
                c.rubber += d - allowed;
                c.pinned = true;
                if c.rubber > t.rubber {
                    crashed = Some(what);
                }
            }
            _ => {
                c.pos = pos.ahead(dir, d);
                c.odo += d;
                c.rubber = (c.rubber - t.rubber_regen / t.hz).max(0);
            }
        }
        if let Some(what) = crashed {
            let killer = match what {
                Hit::Wall(o) => Some(o),
                Hit::Rim => None,
            };
            self.crash(player, killer);
            events.push(Event::Crashed {
                player,
                killer,
                at: self.cycles[p].pos,
            });
        }
    }

    /// Turns the wall being laid into a finished wall.
    fn close_wall(&mut self, player: u16) {
        let c = &self.cycles[usize::from(player)];
        let seg = Seg::new(c.tail, c.pos);
        if !seg.is_point() {
            let id = self.walls.len() as u32;
            self.walls.push(Wall {
                seg,
                owner: player,
                life: c.life,
                dir: c.dir,
                odo: c.odo - seg.len(),
            });
            self.grid.add(id, &seg);
        }
    }

    fn crash(&mut self, player: u16, killer: Option<u16>) {
        self.close_wall(player);
        let tick = self.tick;
        let c = &mut self.cycles[usize::from(player)];
        c.alive = false;
        c.died = tick;
        c.killer = killer;
        c.tail = c.pos;
        c.queue = [None; 8];
        let me = &mut self.players[usize::from(player)];
        me.deaths = me.deaths.saturating_add(1);
        // A kill is someone else's wall.
        if let Some(k) = killer.filter(|&k| k != player) {
            let points = match self.rules.mode {
                Mode::Standing => 0,
                Mode::Points => self.rules.points_kill,
                Mode::Deathmatch => 1,
            };
            let k = &mut self.players[usize::from(k)];
            k.kills = k.kills.saturating_add(1);
            k.score = k.score.saturating_add(points);
        }
    }

    /// The nearest standing wall (or the rim) ahead of `from` along `dir`
    /// within `reach`, and its distance. Riders' own walls count, including
    /// the one being laid (which never lies ahead of its own rider).
    pub fn ray(&self, from: Pos, dir: Dir, reach: i64) -> Option<(i64, Hit)> {
        self.nearest(from, dir, reach, |s| s.ahead_of(from, dir))
    }

    fn nearest(
        &self,
        from: Pos,
        dir: Dir,
        reach: i64,
        test: impl Fn(&Seg) -> Option<i64>,
    ) -> Option<(i64, Hit)> {
        let a = self.tuned().arena;
        let rim = match dir {
            Dir::East => a - from.x,
            Dir::West => from.x,
            Dir::South => a - from.y,
            Dir::North => from.y,
        };
        let mut best = (rim <= reach).then_some((rim.max(0), Hit::Rim));
        let mut offer = |d: i64, h: Hit| {
            if d <= reach && best.is_none_or(|(b, _)| d < b) {
                best = Some((d, h));
            }
        };
        let probe = Seg::new(from, from.ahead(dir, reach));
        self.grid.each(&probe, |id| {
            let w = &self.walls[id as usize];
            if test(&w.seg).is_some()
                && let Some(seg) = self.standing(w)
                && let Some(d) = test(&seg)
            {
                offer(d, Hit::Wall(w.owner));
            }
        });
        for o in 0..self.cycles.len() as u16 {
            if let Some(seg) = self.laying(o)
                && let Some(d) = test(&seg)
            {
                offer(d, Hit::Wall(o));
            }
        }
        best
    }

    /// Grinding acceleration for a rider: the nearest wall alongside on
    /// each side within range speeds it up, more the closer it is.
    fn grind(&self, player: u16) -> i64 {
        let t = self.tuned();
        let c = &self.cycles[usize::from(player)];
        let mut a = 0;
        for side in [c.dir.left(), c.dir.right()] {
            let near = self.nearest(c.pos, side, t.grind_range, |s| s.across(c.pos, side));
            if let Some((d, hit)) = near {
                let factor = match hit {
                    Hit::Rim => t.grind_rim,
                    Hit::Wall(o) if o == player => t.grind_own,
                    Hit::Wall(_) => 1000,
                };
                a += t.grind_accel * factor / 1000 * (t.grind_range - d) / t.grind_range;
            }
        }
        a
    }

    /// Everything [`World::restore`] needs to come back to this tick.
    pub fn save(&self) -> Snapshot {
        Snapshot {
            tick: self.tick,
            phase: self.phase,
            round: self.round,
            round_start: self.round_start,
            racers: self.racers,
            players: self.players.clone(),
            cycles: self.cycles.clone(),
            walls_len: self.walls.len() as u32,
            walls_floor: self.walls_floor,
        }
    }

    /// Like [`World::save`], reusing `into`'s allocations.
    pub fn save_into(&self, into: &mut Snapshot) {
        into.tick = self.tick;
        into.phase = self.phase;
        into.round = self.round;
        into.round_start = self.round_start;
        into.racers = self.racers;
        into.players.clone_from(&self.players);
        into.cycles.clone_from(&self.cycles);
        into.walls_len = self.walls.len() as u32;
        into.walls_floor = self.walls_floor;
    }

    /// Go back to a snapshot taken earlier in this match.
    pub fn restore(&mut self, s: &Snapshot) {
        assert!(
            s.walls_len as usize <= self.walls.len(),
            "snapshots only go back"
        );
        if s.walls_floor == self.walls_floor {
            while self.walls.len() > s.walls_len as usize {
                let id = self.walls.len() as u32 - 1;
                let w = self.walls.pop().expect("a wall to undo");
                self.grid.pop(id, &w.seg);
            }
        } else {
            self.walls.truncate(s.walls_len as usize);
            self.walls_floor = s.walls_floor;
            self.rebuild_grid();
        }
        self.tick = s.tick;
        self.phase = s.phase;
        self.round = s.round;
        self.round_start = s.round_start;
        self.racers = s.racers;
        self.players.clone_from(&s.players);
        self.cycles.clone_from(&s.cycles);
    }

    /// A stable hash of the whole state, for desync checks.
    pub fn hash(&self) -> u64 {
        let mut h = Fnv::default();
        h.u64(u64::from(self.tick));
        h.u64(u64::from(self.round));
        h.u64(u64::from(self.round_start) | u64::from(self.racers) << 32);
        match self.phase {
            Phase::Countdown { until } => h.u64(1 << 40 | u64::from(until)),
            Phase::Race => h.u64(2 << 40),
            Phase::Over { until, winner } => {
                h.u64(3 << 40 | u64::from(until));
                h.u64(winner.map_or(u64::MAX, u64::from));
            }
            Phase::Done { winner } => h.u64(4 << 40 | winner.map_or(0xffff, u64::from)),
        }
        for p in &self.players {
            h.u64(u64::from(p.score) << 32 | u64::from(p.kills) << 16 | u64::from(p.deaths));
            h.u64(u64::from(p.active) | u64::from(p.braking) << 1);
        }
        for c in &self.cycles {
            for v in [
                c.pos.x, c.pos.y, c.tail.x, c.tail.y, c.speed, c.carry, c.rubber, c.brake,
            ] {
                h.i64(v);
            }
            h.u64(u64::from(c.alive) | u64::from(c.dir.index()) << 1 | u64::from(c.life) << 8);
            h.i64(c.odo);
            h.u64(u64::from(c.next_turn) | u64::from(c.died) << 32);
            for q in c.queue {
                h.u64(q.map_or(0, |t| 1 + t as u64));
            }
        }
        // Only this round's walls: a keyframe drops earlier rounds'.
        h.u64(self.round_walls().len() as u64);
        for w in self.round_walls().iter().rev().take(4) {
            h.i64(w.seg.x0 ^ w.seg.y1 << 7);
            h.i64(w.seg.y0 ^ w.seg.x1 << 7);
        }
        h.finish()
    }

    /// A copy without earlier rounds' walls, to send as a keyframe.
    pub fn compacted(&self) -> World {
        World {
            rules: self.rules.clone(),
            tick: self.tick,
            phase: self.phase,
            round: self.round,
            round_start: self.round_start,
            racers: self.racers,
            players: self.players.clone(),
            cycles: self.cycles.clone(),
            walls: self.round_walls().to_vec(),
            walls_floor: 0,
            t: None,
            grid: Grid::default(),
        }
    }
}
