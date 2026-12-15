// SPDX-License-Identifier: GPL-3.0-or-later
//! The numbers of a match, in real units (milli-cells, milliseconds), and
//! their conversion to per-tick integers at a given tick rate (ADR 0003).
//! The host's ruleset travels to every client when a match starts.

use serde::{Deserialize, Serialize};

use crate::geom::UNIT;

/// Every tunable number. Lengths and speeds are in milli-cells (1/1000 of
/// a floor cell), times in milliseconds, factors in permille.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Ruleset {
    /// Simulation steps per second. Turns land on a tick, so this is the
    /// game's timing resolution: 1000 Hz is 1 ms, below anything a player
    /// or a display can resolve.
    pub tick_hz: u32,
    /// The arena's side, in cells.
    pub arena: u32,
    /// Cruising speed, and the limits, in milli-cells per second.
    pub speed: u32,
    pub speed_min: u32,
    pub speed_max: u32,
    /// The speed-up that ends long rounds: once a round has raced for
    /// `ramp_after_ms`, cruising speed rises by `speed_ramp` every second
    /// (milli-cells per second per second; 0 for never).
    pub ramp_after_ms: u32,
    pub speed_ramp: u32,
    /// How fast speed settles back to cruising, from above and from below
    /// (milli-cells per second per second).
    pub settle_down: u32,
    pub settle_up: u32,
    /// Grinding: within `grind_range` of a wall alongside, a rider speeds
    /// up, by up to `grind_accel` at no distance, fading linearly to 0 at
    /// the edge of the range. Walls on both sides add up.
    pub grind_range: u32,
    pub grind_accel: u32,
    /// Grinding factors for the rider's own walls and for the arena's rim.
    pub grind_own: u32,
    pub grind_rim: u32,
    /// Rubber: how far a rider can push against a wall before it's out
    /// (milli-cells of travel absorbed), how fast that comes back when
    /// clear, and how close to the wall the rider is held.
    pub rubber: u32,
    pub rubber_regen: u32,
    pub rubber_gap: u32,
    /// Braking: deceleration, how long the brake lasts, and how fast it
    /// recharges (permille of real time).
    pub brake_decel: u32,
    pub brake_ms: u32,
    pub brake_regen: u32,
    /// Shortest time between two turns. Faster presses queue up.
    pub turn_delay_ms: u32,
    pub turn_queue: u8,
    /// How long a fallen rider's walls stay up.
    pub walls_linger_ms: u32,
    /// Round flow.
    pub countdown_ms: u32,
    pub round_end_ms: u32,
    /// Round wins needed to take the match (0: play forever).
    pub rounds_to_win: u16,
}

impl Default for Ruleset {
    fn default() -> Ruleset {
        Ruleset {
            tick_hz: 1000,
            arena: 160,
            speed: 24_000,
            speed_min: 8_000,
            speed_max: 90_000,
            ramp_after_ms: 30_000,
            speed_ramp: 600,
            settle_down: 5_000,
            settle_up: 14_000,
            grind_range: 5_000,
            grind_accel: 40_000,
            grind_own: 700,
            grind_rim: 250,
            rubber: 2_500,
            rubber_regen: 1_500,
            rubber_gap: 30,
            brake_decel: 30_000,
            brake_ms: 1_600,
            brake_regen: 400,
            turn_delay_ms: 40,
            turn_queue: 4,
            walls_linger_ms: 6_000,
            countdown_ms: 3_000,
            round_end_ms: 3_000,
            rounds_to_win: 5,
        }
    }
}

impl Ruleset {
    /// A bigger arena for more riders: the default side for 2 to 4, growing
    /// with the square root of the count so each rider keeps about the same
    /// floor.
    pub fn arena_for(players: usize, base: u32) -> u32 {
        let n = players.max(4) as u64;
        // isqrt(n * base² / 4), rounded to a multiple of 8.
        let side = isqrt(n * u64::from(base) * u64::from(base) / 4) as u32;
        side.div_ceil(8) * 8
    }

    /// The per-tick numbers for this ruleset.
    pub fn tuned(&self) -> Tuned {
        let hz = i64::from(self.tick_hz.max(1));
        let len = |mc: u32| i64::from(mc) * UNIT / 1000;
        let ticks = |ms: u32| (u64::from(ms) * hz as u64).div_ceil(1000) as u32;
        Tuned {
            hz,
            arena: i64::from(self.arena) * UNIT,
            speed: len(self.speed),
            speed_min: len(self.speed_min),
            speed_max: len(self.speed_max),
            ramp_after: ticks(self.ramp_after_ms),
            speed_ramp: len(self.speed_ramp),
            settle_down: len(self.settle_down),
            settle_up: len(self.settle_up),
            grind_range: len(self.grind_range).max(1),
            grind_accel: len(self.grind_accel),
            grind_own: i64::from(self.grind_own),
            grind_rim: i64::from(self.grind_rim),
            rubber: len(self.rubber),
            rubber_regen: len(self.rubber_regen),
            rubber_gap: len(self.rubber_gap),
            brake_decel: len(self.brake_decel),
            brake_ticks: i64::from(ticks(self.brake_ms)),
            brake_regen: i64::from(self.brake_regen),
            turn_delay: ticks(self.turn_delay_ms),
            turn_queue: self.turn_queue.clamp(1, 8),
            walls_linger: ticks(self.walls_linger_ms),
            countdown: ticks(self.countdown_ms),
            round_end: ticks(self.round_end_ms),
        }
    }
}

/// A ruleset in sub-units and ticks. Speeds and accelerations stay per
/// second; the world divides by `hz` with carried remainders, so motion is
/// exact at any tick rate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tuned {
    pub hz: i64,
    pub arena: i64,
    pub speed: i64,
    pub speed_min: i64,
    pub speed_max: i64,
    pub ramp_after: u32,
    pub speed_ramp: i64,
    pub settle_down: i64,
    pub settle_up: i64,
    pub grind_range: i64,
    pub grind_accel: i64,
    pub grind_own: i64,
    pub grind_rim: i64,
    pub rubber: i64,
    pub rubber_regen: i64,
    pub rubber_gap: i64,
    pub brake_decel: i64,
    pub brake_ticks: i64,
    pub brake_regen: i64,
    pub turn_delay: u32,
    pub turn_queue: u8,
    pub walls_linger: u32,
    pub countdown: u32,
    pub round_end: u32,
}

pub fn isqrt(n: u64) -> u64 {
    if n < 2 {
        return n;
    }
    let mut x = n;
    let mut y = x.div_ceil(2);
    while y < x {
        x = y;
        y = (x + n / x) / 2;
    }
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_round_up_to_whole_ticks() {
        let mut r = Ruleset {
            tick_hz: 60,
            ..Ruleset::default()
        };
        assert_eq!(r.tuned().turn_delay, 3); // 40 ms is 2.4 ticks at 60 Hz
        r.tick_hz = 1000;
        assert_eq!(r.tuned().turn_delay, 40);
    }

    #[test]
    fn arenas_grow_with_the_field() {
        assert_eq!(Ruleset::arena_for(2, 160), 160);
        assert_eq!(Ruleset::arena_for(4, 160), 160);
        assert_eq!(Ruleset::arena_for(16, 160), 320);
        assert_eq!(isqrt(99), 9);
        assert_eq!(isqrt(100), 10);
    }
}
