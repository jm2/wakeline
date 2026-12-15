// SPDX-License-Identifier: GPL-3.0-or-later
//! Positions and headings. Every wall and every move is axis-aligned, so all
//! geometry is comparisons and subtractions of integers.
//!
//! Coordinates: x grows east, y grows south, in sub-units of 1/65536 cell.
//! The client draws (x, y) at world (x, 0, y), so north is towards -z.

use serde::{Deserialize, Serialize};

/// Sub-units per cell.
pub const UNIT: i64 = 1 << 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub struct Pos {
    pub x: i64,
    pub y: i64,
}

impl Pos {
    pub const fn new(x: i64, y: i64) -> Pos {
        Pos { x, y }
    }

    /// The point `d` sub-units ahead in `dir`.
    pub fn ahead(self, dir: Dir, d: i64) -> Pos {
        let (dx, dy) = dir.delta();
        Pos::new(self.x + dx * d, self.y + dy * d)
    }

    /// Cells, rounded down (for display and tools).
    pub fn cell(self) -> (i64, i64) {
        (self.x.div_euclid(UNIT), self.y.div_euclid(UNIT))
    }
}

/// A heading, clockwise from north as seen from above.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum Dir {
    #[default]
    North,
    East,
    South,
    West,
}

impl Dir {
    pub const ALL: [Dir; 4] = [Dir::North, Dir::East, Dir::South, Dir::West];

    pub fn delta(self) -> (i64, i64) {
        match self {
            Dir::North => (0, -1),
            Dir::East => (1, 0),
            Dir::South => (0, 1),
            Dir::West => (-1, 0),
        }
    }

    pub fn index(self) -> u8 {
        self as u8
    }

    pub fn from_index(i: u8) -> Dir {
        Dir::ALL[usize::from(i % 4)]
    }

    pub fn turned(self, t: Turn) -> Dir {
        match t {
            Turn::Right => Dir::from_index(self.index() + 1),
            Turn::Left => Dir::from_index(self.index() + 3),
        }
    }

    pub fn left(self) -> Dir {
        self.turned(Turn::Left)
    }

    pub fn right(self) -> Dir {
        self.turned(Turn::Right)
    }

    /// Moves along x (east or west).
    pub fn horizontal(self) -> bool {
        matches!(self, Dir::East | Dir::West)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Turn {
    Left,
    Right,
}

/// An axis-aligned segment or point, stored as its bounding box (so
/// `x0 <= x1` and `y0 <= y1`, and at least one of the pairs is equal).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Seg {
    pub x0: i64,
    pub y0: i64,
    pub x1: i64,
    pub y1: i64,
}

impl Seg {
    pub fn new(a: Pos, b: Pos) -> Seg {
        Seg {
            x0: a.x.min(b.x),
            y0: a.y.min(b.y),
            x1: a.x.max(b.x),
            y1: a.y.max(b.y),
        }
    }

    pub fn is_point(&self) -> bool {
        self.x0 == self.x1 && self.y0 == self.y1
    }

    #[allow(clippy::len_without_is_empty)] // a length, not a collection
    pub fn len(&self) -> i64 {
        (self.x1 - self.x0) + (self.y1 - self.y0)
    }

    /// The segment's extent along `dir`'s axis, measured in `dir`'s sense
    /// (so the near end comes first), and its extent across that axis.
    fn frame(&self, dir: Dir) -> ((i64, i64), (i64, i64)) {
        match dir {
            Dir::East => ((self.x0, self.x1), (self.y0, self.y1)),
            Dir::West => ((-self.x1, -self.x0), (self.y0, self.y1)),
            Dir::South => ((self.y0, self.y1), (self.x0, self.x1)),
            Dir::North => ((-self.y1, -self.y0), (self.x0, self.x1)),
        }
    }

    /// How far ahead of `p`, looking along `dir`, this wall is: the
    /// distance to its first point strictly ahead on that line (0 if the
    /// line runs along the wall and `p` is on it with wall still ahead).
    /// `None` if the ray misses it or it lies wholly behind.
    pub fn ahead_of(&self, p: Pos, dir: Dir) -> Option<i64> {
        let ((a0, a1), (c0, c1)) = self.frame(dir);
        let (pa, pc) = frame_point(p, dir);
        if pc < c0 || pc > c1 || a1 <= pa {
            return None;
        }
        Some((a0 - pa).max(0))
    }

    /// Like [`Seg::ahead_of`], but only for walls that cross the ray
    /// squarely (no extent along it): the walls a rider grinds against
    /// when the ray points sideways.
    pub fn across(&self, p: Pos, dir: Dir) -> Option<i64> {
        let ((a0, a1), _) = self.frame(dir);
        if a0 != a1 {
            return None;
        }
        self.ahead_of(p, dir)
    }
}

fn frame_point(p: Pos, dir: Dir) -> (i64, i64) {
    match dir {
        Dir::East => (p.x, p.y),
        Dir::West => (-p.x, p.y),
        Dir::South => (p.y, p.x),
        Dir::North => (-p.y, p.x),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turning_four_times_comes_back() {
        for d in Dir::ALL {
            assert_eq!(d.right().right().right().right(), d);
            assert_eq!(d.left().right(), d);
            assert_eq!(d.right().right(), d.left().left());
        }
        assert_eq!(Dir::North.right(), Dir::East);
        assert_eq!(Dir::North.left(), Dir::West);
    }

    #[test]
    fn rays_find_walls_ahead_only() {
        let wall = Seg::new(Pos::new(10, -5), Pos::new(10, 5));
        assert_eq!(wall.ahead_of(Pos::new(0, 0), Dir::East), Some(10));
        assert_eq!(wall.ahead_of(Pos::new(0, 6), Dir::East), None);
        assert_eq!(wall.ahead_of(Pos::new(0, 5), Dir::East), Some(10));
        assert_eq!(wall.ahead_of(Pos::new(20, 0), Dir::East), None);
        assert_eq!(wall.ahead_of(Pos::new(20, 0), Dir::West), Some(10));
        assert_eq!(wall.ahead_of(Pos::new(10, 0), Dir::East), None);
        // Running along a wall's line towards it.
        let run = Seg::new(Pos::new(5, 0), Pos::new(9, 0));
        assert_eq!(run.ahead_of(Pos::new(0, 0), Dir::East), Some(5));
        assert_eq!(run.ahead_of(Pos::new(7, 0), Dir::East), Some(0));
        assert_eq!(run.ahead_of(Pos::new(9, 0), Dir::East), None);
        assert_eq!(run.across(Pos::new(0, 0), Dir::East), None);
        assert_eq!(wall.across(Pos::new(0, 0), Dir::East), Some(10));
    }
}
