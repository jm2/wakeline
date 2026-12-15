// SPDX-License-Identifier: GPL-3.0-or-later
//! A coarse map of the floor, for judging how much room a turn leads to.
//!
//! Rays see a straight line; a flood fill sees a pocket. Riders' walls
//! split the floor into regions as a round goes on, and turning into the
//! smaller one is how most riders die. The map is rebuilt each time a bot
//! needs it (only at decisions), so it can't go stale when the host's world
//! is rolled back and replayed.

use sim::{Dir, Pos, UNIT, World};

/// The most blocks along a side: bigger arenas get coarser blocks, so a
/// fill costs about the same everywhere.
const MAX_SIDE: i64 = 160;

pub struct Floor {
    /// Block size, in sub-units.
    block: i64,
    side: usize,
    blocked: Vec<bool>,
    /// Fill bookkeeping: a block is visited when its stamp is `fill`.
    stamp: Vec<u32>,
    fill: u32,
    queue: Vec<u32>,
}

impl Floor {
    pub fn new() -> Floor {
        Floor {
            block: UNIT,
            side: 0,
            blocked: Vec::new(),
            stamp: Vec::new(),
            fill: 0,
            queue: Vec::new(),
        }
    }

    /// Bring the map up to date with `w`.
    pub fn update(&mut self, w: &World) {
        let arena = w.tuned().arena;
        let cells = ceil_div(arena, UNIT);
        self.block = ceil_div(cells, MAX_SIDE).max(1) * UNIT;
        self.side = ceil_div(arena, self.block) as usize;
        let n = self.side * self.side;
        self.blocked.clear();
        self.blocked.resize(n, false);
        if self.stamp.len() != n {
            self.stamp = vec![0; n];
            self.fill = 0;
        }
        for wall in w.round_walls() {
            if w.walls_up(wall.owner) {
                let s = wall.seg;
                self.mark(Pos::new(s.x0, s.y0), Pos::new(s.x1, s.y1));
            }
        }
        for c in w.cycles.iter().filter(|c| c.alive) {
            self.mark(c.tail, c.pos);
        }
    }

    fn at(&self, p: Pos) -> Option<(usize, usize)> {
        let (x, y) = (p.x.div_euclid(self.block), p.y.div_euclid(self.block));
        let side = self.side as i64;
        ((0..side).contains(&x) && (0..side).contains(&y)).then_some((x as usize, y as usize))
    }

    /// Block every block an axis-aligned segment passes through.
    fn mark(&mut self, a: Pos, b: Pos) {
        let clamp = |v: i64| v.div_euclid(self.block).clamp(0, self.side as i64 - 1) as usize;
        let (x0, x1) = (clamp(a.x.min(b.x)), clamp(a.x.max(b.x)));
        let (y0, y1) = (clamp(a.y.min(b.y)), clamp(a.y.max(b.y)));
        for y in y0..=y1 {
            for x in x0..=x1 {
                self.blocked[y * self.side + x] = true;
            }
        }
    }

    /// The open floor, in blocks, reachable by heading off along `dir` from
    /// `from`, counting no further than `cap`. 0 when the first block that
    /// way is taken.
    pub fn room(&mut self, from: Pos, dir: Dir, cap: u32) -> u32 {
        let Some((x, y)) = self.at(from.ahead(dir, self.block)) else {
            return 0;
        };
        let start = y * self.side + x;
        if self.blocked[start] {
            return 0;
        }
        self.fill = self.fill.wrapping_add(1);
        if self.fill == 0 {
            self.stamp.fill(0);
            self.fill = 1;
        }
        let side = self.side;
        self.queue.clear();
        self.queue.push(start as u32);
        self.stamp[start] = self.fill;
        let mut head = 0;
        while head < self.queue.len() && (head as u32) < cap {
            let i = self.queue[head] as usize;
            head += 1;
            let (x, y) = (i % side, i / side);
            let mut visit = |j: usize| {
                if self.stamp[j] != self.fill && !self.blocked[j] {
                    self.stamp[j] = self.fill;
                    self.queue.push(j as u32);
                }
            };
            if x > 0 {
                visit(i - 1);
            }
            if x + 1 < side {
                visit(i + 1);
            }
            if y > 0 {
                visit(i - side);
            }
            if y + 1 < side {
                visit(i + side);
            }
        }
        (self.queue.len() as u32).min(cap)
    }

    /// Blocks on the whole floor.
    pub fn area(&self) -> u32 {
        (self.side * self.side) as u32
    }
}

/// a / b rounded up, for positive b (signed div_ceil isn't stable).
fn ceil_div(a: i64, b: i64) -> i64 {
    (a + b - 1).div_euclid(b)
}

impl Default for Floor {
    fn default() -> Floor {
        Floor::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim::{Event, Phase, Ruleset};

    /// An empty floor `side` cells across, one block a cell.
    fn blank(side: usize) -> Floor {
        let mut f = Floor::new();
        f.side = side;
        f.blocked = vec![false; side * side];
        f.stamp = vec![0; side * side];
        f
    }

    fn at(x: i64, y: i64) -> Pos {
        Pos::new(x * UNIT, y * UNIT)
    }

    #[test]
    fn walls_split_the_floor_into_pockets() {
        let mut f = blank(20);
        // A wall down the middle, then a shelf across the left half.
        f.mark(at(10, 0), at(10, 19));
        f.mark(at(0, 10), at(9, 10));
        let from = at(10, 15);
        assert_eq!(f.room(from, Dir::East, u32::MAX), 9 * 20);
        assert_eq!(
            f.room(from, Dir::West, u32::MAX),
            10 * 9,
            "the lower left pocket"
        );
        assert_eq!(f.room(at(10, 5), Dir::West, u32::MAX), 10 * 10);
        assert_eq!(f.room(from, Dir::East, 50), 50, "the cap holds");
        assert_eq!(
            f.room(at(9, 15), Dir::East, u32::MAX),
            0,
            "straight into a wall"
        );
        assert_eq!(f.room(at(0, 15), Dir::West, u32::MAX), 0, "off the floor");
    }

    #[test]
    fn a_fresh_round_is_one_open_floor() {
        let mut w = World::new(Ruleset::default(), 4, 0);
        let mut ev: Vec<Event> = Vec::new();
        while w.phase != Phase::Race {
            w.step(&mut ev);
        }
        let mut f = Floor::new();
        f.update(&w);
        for c in &w.cycles {
            let l = f.room(c.pos, c.dir.left(), u32::MAX);
            let r = f.room(c.pos, c.dir.right(), u32::MAX);
            assert!(l == r && l > f.area() * 9 / 10, "{l} {r} of {}", f.area());
        }
    }
}
