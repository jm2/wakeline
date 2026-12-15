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

use sim::{Dir, Input, Phase, Pos, Tick, Turn, UNIT, World};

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

    /// Spare room, in cells, kept beyond what reacting needs.
    fn margin(self) -> i64 {
        match self {
            Level::Easy => 1,
            Level::Normal => 2,
            Level::Hard => 3,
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
