// SPDX-License-Identifier: GPL-3.0-or-later
//! Bot riders. A bot looks at the world the host has, decides like a
//! person would (at a person-like pace), and sends the same inputs a person
//! sends, so it can't do anything a player can't.
//!
//! Each think: how far is it to a wall ahead, and is that closer than the
//! bot can react to at this speed? If so, turn towards the side with more
//! room, judged two moves deep with rays. Bots also take a wall alongside
//! when they can, for the grinding speed, and wander a little when the floor
//! is open, so no two rounds play the same.
//!
//! Hard bots also keep a coarse map of the floor ([`floor`]) and flood-fill
//! it, so they don't turn into a pocket that's closing, however long the
//! straight into it.
//!
//! Normal and Hard bots attack: riding alongside someone and ahead of
//! them, they turn across their line when their wall gets there first.
//! Once a round has started to speed up and three or fewer are left, they
//! go looking for the others rather than ride the rim waiting for a
//! mistake.

pub mod floor;

use sim::{Dir, Input, Phase, Pos, Tick, Turn, UNIT, World};

use floor::Floor;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Easy,
    Normal,
    Hard,
}

impl Level {
    pub const ALL: [Level; 3] = [Level::Easy, Level::Normal, Level::Hard];

    pub fn name(self) -> &'static str {
        match self {
            Level::Easy => "Easy",
            Level::Normal => "Normal",
            Level::Hard => "Hard",
        }
    }

    /// Milliseconds between looks at the world.
    fn think_ms(self) -> u32 {
        match self {
            Level::Easy => 70,
            Level::Normal => 35,
            Level::Hard => 14,
        }
    }

    /// Spare room, in cells, kept beyond what reacting needs. Quicker bots
    /// need less: they see the wall coming sooner.
    fn margin(self) -> i64 {
        match self {
            Level::Easy => 3,
            Level::Normal => 2,
            Level::Hard => 1,
        }
    }

    /// Chance in 1000, per think on an open floor late in a round, of a
    /// turn towards the nearest rider (about once a second either way).
    /// Hunting from the start makes a duel a coin flip; late, it ends one.
    fn hunt(self) -> u32 {
        match self {
            Level::Easy => 0,
            Level::Normal => 35,
            Level::Hard => 14,
        }
    }

    /// Chance in 1000, per think on an open floor, of a turn for variety.
    fn wander(self) -> u32 {
        match self {
            Level::Easy => 30,
            Level::Normal => 14,
            Level::Hard => 6,
        }
    }
}

pub struct Bot {
    pub player: u16,
    pub level: Level,
    next: Tick,
    rng: u64,
    floor: Floor,
}

/// How far ahead rays look, in cells.
const SIGHT: i64 = 48;

impl Bot {
    pub fn new(player: u16, level: Level, seed: u64) -> Bot {
        Bot {
            player,
            level,
            next: 0,
            rng: seed ^ (u64::from(player) + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15),
            floor: Floor::new(),
        }
    }

    fn roll(&mut self, n: u32) -> u32 {
        self.rng = self
            .rng
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.rng >> 33) as u32) % n.max(1)
    }

    /// The bot's input for this tick, if any. Call every tick; it only
    /// looks at the world as often as its level allows.
    pub fn think(&mut self, w: &World) -> Option<Input> {
        if w.tick < self.next {
            return None;
        }
        let t = w.tuned();
        let think = t.hz as u32 * self.level.think_ms() / 1000;
        self.next = w.tick + think.max(1) + self.roll(think.max(1) / 2 + 1);
        let c = w.cycles.get(usize::from(self.player))?;
        if w.phase != Phase::Race || !c.alive {
            return None;
        }
        // Brake only to get out of a squeeze: released otherwise.
        let braking = w.players[usize::from(self.player)].braking;
        if c.queue[0].is_some() {
            return None;
        }

        let sight = SIGHT * UNIT;
        let ahead = free(w, c.pos, c.dir, sight);
        // Distance covered before a turn could take effect, plus margin.
        let react = i64::from(think + t.turn_delay) * c.speed / t.hz;
        let need = react + self.level.margin() * UNIT + t.rubber_gap;
        let pinned = c.pinned;

        if ahead <= need || pinned {
            let l = self.room(w, c.pos, c.dir.left());
            let r = self.room(w, c.pos, c.dir.right());
            // A clearly smaller pocket loses, whatever the rays say.
            if let Some(turn) = self.pocket_choice(w, c.pos, c.dir, need) {
                return Some(Input::Turn(turn));
            }
            let best = if l == r {
                if self.roll(2) == 0 {
                    Turn::Left
                } else {
                    Turn::Right
                }
            } else if l > r {
                Turn::Left
            } else {
                Turn::Right
            };
            // Boxed in both ways: brake for time, unless already braking.
            if l.max(r) < need && !braking {
                return Some(Input::Brake(true));
            }
            return Some(Input::Turn(best));
        }
        if braking {
            return Some(Input::Brake(false));
        }

        // A better line than straight on: much more room to one side while
        // the way ahead is closing in (the stronger bots look for these).
        if self.level != Level::Easy && ahead < 20 * UNIT {
            let here = self.room(w, c.pos, c.dir);
            for turn in [Turn::Left, Turn::Right] {
                let side = self.room(w, c.pos, c.dir.turned(turn));
                if side > here * 2 && free(w, c.pos, c.dir.turned(turn), sight) > need * 2 {
                    return Some(Input::Turn(turn));
                }
            }
        }

        // Straight on leads into a pocket, and there's a way out: take it.
        if self.level == Level::Hard && ahead < 20 * UNIT {
            self.floor.update(w);
            let cap = self.floor.area() / 8;
            let here = self.floor.room(c.pos, c.dir, cap);
            if here < cap {
                for turn in [Turn::Left, Turn::Right] {
                    let d = c.dir.turned(turn);
                    if self.floor.room(c.pos, d, cap) > here * 2
                        && free(w, c.pos, d, sight) > need * 2
                    {
                        return Some(Input::Turn(turn));
                    }
                }
            }
        }

        if let Some(turn) = self.cut_off(w, need) {
            return Some(Input::Turn(turn));
        }

        // Once the round speeds up, with few left, head for the nearest
        // rider now and then, even off a wall being ground (riding the rim
        // is safe for as long as the ramp allows). In a deathmatch kills
        // are the score, so always.
        let late = !w.rules.mode.rounds() || (w.alive() <= 3 && w.cruise() > t.speed);
        let keen = if w.rules.mode.rounds() { 1 } else { 3 };
        if late
            && ahead > need * 3
            && self.roll(1000) < self.level.hunt() * keen
            && let Some(turn) = towards_nearest(w, self.player)
            && free(w, c.pos, c.dir.turned(turn), sight) > need * 3
            && self
                .pocket_choice(w, c.pos, c.dir, need)
                .is_none_or(|t| t == turn)
        {
            return Some(Input::Turn(turn));
        }

        // Wander now and then on open floor, but not off a grinding wall.
        if c.grind == 0 && ahead > need * 3 && self.roll(1000) < self.level.wander() {
            let turn = if self.roll(2) == 0 {
                Turn::Left
            } else {
                Turn::Right
            };
            if free(w, c.pos, c.dir.turned(turn), sight) > need * 3 {
                return Some(Input::Turn(turn));
            }
        }
        None
    }

    /// A turn that cuts off a rider running alongside, if there's one to
    /// make: it's behind us, close, heading the same way, and our wall can
    /// cross its line before it gets there, with room for us beyond.
    fn cut_off(&mut self, w: &World, need: i64) -> Option<Turn> {
        let lead = match self.level {
            Level::Easy => return None,
            // How much sooner than them we must get there, in permille of
            // their time.
            Level::Normal => 600,
            Level::Hard => 800,
        };
        let me = usize::from(self.player);
        let c = &w.cycles[me];
        let (fx, fy) = c.dir.delta();
        let sight = SIGHT * UNIT;
        for (o, other) in w.cycles.iter().enumerate() {
            if o == me || !other.alive || other.dir != c.dir {
                continue;
            }
            let (dx, dy) = (c.pos.x - other.pos.x, c.pos.y - other.pos.y);
            // How far ahead of them we are, and how far to the side.
            let ahead = dx * fx + dy * fy;
            let (sx, sy) = (dx - ahead * fx, dy - ahead * fy);
            let side = sx.abs() + sy.abs();
            // Kills are the score in a deathmatch: look wider.
            let (far, wide) = if w.rules.mode.rounds() {
                (30, 12)
            } else {
                (40, 16)
            };
            if !(2 * UNIT + 1..=far * UNIT).contains(&ahead)
                || !(UNIT..=wide * UNIT).contains(&side)
            {
                continue;
            }
            // Towards their line.
            let turn = if c.dir.left().delta() == (-sx.signum(), -sy.signum()) {
                Turn::Left
            } else {
                Turn::Right
            };
            // Our wall crosses their line in side/our-speed; they reach
            // our turning point in ahead/their-speed.
            if side * other.speed * 1000 > ahead * c.speed * lead {
                continue;
            }
            let to = c.dir.turned(turn);
            if free(w, c.pos, to, sight) < side + 2 * need {
                continue;
            }
            if let Some(safe) = self.pocket_choice(w, c.pos, c.dir, need)
                && safe != turn
            {
                continue;
            }
            return Some(turn);
        }
        None
    }

    /// For a bot that maps the floor: when both turns are safe to make
    /// (`need` clear that way) but lead to clearly different amounts of
    /// floor, the turn to the bigger. The map can't tell a gap too tight to
    /// ride through, so it only chooses between turns the rays allow.
    fn pocket_choice(&mut self, w: &World, from: Pos, dir: Dir, need: i64) -> Option<Turn> {
        if self.level != Level::Hard {
            return None;
        }
        let sight = SIGHT * UNIT;
        if free(w, from, dir.left(), sight) <= need || free(w, from, dir.right(), sight) <= need {
            return None;
        }
        self.floor.update(w);
        let cap = self.floor.area() / 4;
        let l = self.floor.room(from, dir.left(), cap);
        let r = self.floor.room(from, dir.right(), cap);
        if l * 4 < r * 3 {
            Some(Turn::Right)
        } else if r * 4 < l * 3 {
            Some(Turn::Left)
        } else {
            None
        }
    }

    /// How promising a heading is: the room straight along it, plus the best
    /// room to either side from a few points along the way (somewhere to go
    /// next), so a long dead-end corridor scores below an open floor.
    fn room(&self, w: &World, from: Pos, dir: Dir) -> i64 {
        let sight = SIGHT * UNIT;
        let run = free(w, from, dir, sight);
        let mut best_side = 0;
        let probes: &[i64] = match self.level {
            Level::Easy => &[2],
            Level::Normal => &[2, 5],
            Level::Hard => &[1, 3, 6],
        };
        for &k in probes {
            let d = run * k / 8;
            if d <= 0 {
                continue;
            }
            let at = from.ahead(dir, d);
            for side in [dir.left(), dir.right()] {
                best_side = best_side.max(free(w, at, side, sight));
            }
        }
        run + best_side * 3 / 4
    }
}

/// The turn towards the nearest other rider, when they're more to one side
/// than ahead (or behind); None when they're ahead already, or alone.
fn towards_nearest(w: &World, player: u16) -> Option<Turn> {
    let me = &w.cycles[usize::from(player)];
    let (x, y) = (me.pos.x, me.pos.y);
    let nearest = w
        .cycles
        .iter()
        .enumerate()
        .filter(|&(o, c)| o != usize::from(player) && c.alive)
        .min_by_key(|(_, c)| (c.pos.x - x).abs() + (c.pos.y - y).abs())?
        .1;
    let (vx, vy) = (nearest.pos.x - x, nearest.pos.y - y);
    let (fx, fy) = me.dir.delta();
    let (lx, ly) = me.dir.left().delta();
    let ahead = vx * fx + vy * fy;
    let left = vx * lx + vy * ly;
    if ahead > left.abs() {
        return None;
    }
    Some(if left > 0 { Turn::Left } else { Turn::Right })
}

/// Free distance from `from` along `dir`, up to `sight`.
fn free(w: &World, from: Pos, dir: Dir, sight: i64) -> i64 {
    w.ray(from, dir, sight).map_or(sight, |(d, _)| d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim::Ruleset;

    /// Bots against each other, `ticks` long; returns the world.
    fn bout(level: Level, players: usize, seed: u64, ticks: u32) -> World {
        let mut w = World::new(Ruleset::default(), players, 0);
        let mut bots: Vec<Bot> = (0..players as u16)
            .map(|p| Bot::new(p, level, seed))
            .collect();
        let mut ev = Vec::new();
        for _ in 0..ticks {
            for b in &mut bots {
                if let Some(i) = b.think(&w) {
                    w.apply(b.player, i);
                }
            }
            w.step(&mut ev);
        }
        w
    }

    #[test]
    fn bots_survive_a_good_while_on_an_open_floor() {
        // Alone, a bot should ride for many seconds without crashing.
        for level in Level::ALL {
            let w = bout(level, 1, 5, 3_000 + 20_000);
            assert!(w.cycles[0].alive, "{level:?} crashed on an empty floor");
        }
    }

    #[test]
    fn harder_bots_win_more_rounds() {
        let mut wins = [0u32; 2];
        for seed in 0..6 {
            let mut w = World::new(Ruleset::default(), 2, 0);
            let mut bots = [
                Bot::new(0, Level::Easy, seed),
                Bot::new(1, Level::Hard, seed),
            ];
            let mut ev = Vec::new();
            while !matches!(w.phase, Phase::Done { .. }) && w.tick < 600_000 {
                for b in &mut bots {
                    if let Some(i) = b.think(&w) {
                        w.apply(b.player, i);
                    }
                }
                w.step(&mut ev);
            }
            wins[0] += u32::from(w.players[0].score);
            wins[1] += u32::from(w.players[1].score);
        }
        assert!(wins[1] > wins[0], "hard {} vs easy {}", wins[1], wins[0]);
    }
}
