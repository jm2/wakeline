// SPDX-License-Identifier: GPL-3.0-or-later
//! The world: riders, their walls, rounds and scores, stepped one tick at a
//! time. Inputs are applied between ticks; everything else follows from
//! them, so a saved [`Snapshot`] plus the inputs after it reproduces the
//! match exactly (rollback, ADR 0004).

use serde::{Deserialize, Serialize};

use crate::Tick;
use crate::geom::{Dir, Pos, Seg, Turn, UNIT};
use crate::hash::Fnv;
use crate::rules::{Ruleset, Tuned};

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
    pub score: u16,
    pub kills: u16,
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

/// Side of a spatial-index bucket.
const BUCKET: i64 = 8 * UNIT;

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

    /// Whether a rider's walls still stand (they fall a while after it's out).
    pub fn walls_up(&self, owner: u16) -> bool {
        let c = &self.cycles[usize::from(owner)];
        c.alive || self.tick < c.died.saturating_add(self.tuned().walls_linger)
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
                    let target = self.rules.rounds_to_win;
                    let decided = winner.is_some_and(|w| {
                        target > 0 && self.players[usize::from(w)].score >= target
                    });
                    // A match for several ends when fewer than two are left.
                    let left = self.players.iter().filter(|p| p.active).count();
                    let deserted = left == 0 || (self.players.len() >= 2 && left < 2);
                    if decided || deserted {
                        let winner = if deserted && !decided {
                            self.players.iter().position(|p| p.active).map(|p| p as u16)
                        } else {
                            winner
                        };
                        self.phase = Phase::Done { winner };
                        events.push(Event::MatchOver { winner });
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

    fn race(&mut self, events: &mut Vec<Event>) {
        let t = self.tuned();
        // Racing starts the tick after the countdown ends.
        if t.speed_ramp > 0 && self.tick == self.round_start + t.countdown + t.ramp_after.max(1) {
            events.push(Event::SpeedUp);
        }
        let n = self.cycles.len();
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
            if let Some(w) = winner {
                self.players[usize::from(w)].score += 1;
            }
            self.phase = Phase::Over {
                until: self.tick + self.tuned().round_end,
                winner,
            };
            events.push(Event::RoundOver { winner });
        }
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
                c.rubber += d - allowed;
                c.pinned = true;
                if c.rubber > t.rubber {
                    crashed = Some(what);
                }
            }
            _ => {
                c.pos = pos.ahead(dir, d);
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
            self.walls.push(Wall { seg, owner: player });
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
        // A kill is someone else's wall.
        if let Some(k) = killer.filter(|&k| k != player) {
            self.players[usize::from(k)].kills += 1;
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
            if let Some(d) = test(&w.seg)
                && self.walls_up(w.owner)
            {
                offer(d, Hit::Wall(w.owner));
            }
        });
        for (o, c) in self.cycles.iter().enumerate() {
            if c.alive
                && let Some(d) = test(&Seg::new(c.tail, c.pos))
            {
                offer(d, Hit::Wall(o as u16));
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
            h.u64(u64::from(p.score) << 32 | u64::from(p.kills) << 16);
            h.u64(u64::from(p.active) | u64::from(p.braking) << 1);
        }
        for c in &self.cycles {
            for v in [
                c.pos.x, c.pos.y, c.tail.x, c.tail.y, c.speed, c.carry, c.rubber, c.brake,
            ] {
                h.i64(v);
            }
            h.u64(u64::from(c.alive) | u64::from(c.dir.index()) << 1);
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
