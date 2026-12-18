// SPDX-License-Identifier: GPL-3.0-or-later
//! A client's estimate of the host's clock, from ping round trips (in the
//! manner of NTP): the host's time at the middle of the round trip with the
//! least delay is the best evidence, since queueing only ever adds delay.
//! The estimate slews towards new evidence rather than jumping, so the
//! world never visibly lurches, unless it's far out (the first sample, or
//! after a stall).

use std::collections::VecDeque;

use sim::Tick;

#[derive(Clone, Debug)]
pub struct Clock {
    hz: u64,
    /// Recent (round trip, offset) samples, in microseconds.
    samples: VecDeque<(u64, i64)>,
    offset: Option<i64>,
}

/// Samples kept: about two seconds' worth at the usual ping rate.
const KEEP: usize = 24;
/// Largest correction per sample once settled (microseconds).
const SLEW: i64 = 250;
/// Further out than this, jump rather than slew.
const JUMP: i64 = 50_000;

impl Clock {
    pub fn new(tick_hz: u32) -> Clock {
        Clock {
            hz: u64::from(tick_hz.max(1)),
            samples: VecDeque::new(),
            offset: None,
        }
    }

    /// A ping went out at `sent_us` and came back at `recv_us` (both local
    /// microseconds); the host stamped it `host_us`.
    pub fn sample(&mut self, sent_us: u64, host_us: u64, recv_us: u64) {
        if recv_us < sent_us {
            return;
        }
        // Wide enough for any u64, so a nonsense time can't overflow.
        let rtt = recv_us - sent_us;
        let mid = i128::from(sent_us) + i128::from(rtt / 2);
        let off =
            (i128::from(host_us) - mid).clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64;
        self.samples.push_back((rtt, off));
        if self.samples.len() > KEEP {
            self.samples.pop_front();
        }
        let best = self
            .samples
            .iter()
            .min_by_key(|s| s.0)
            .map(|s| s.1)
            .unwrap_or(off);
        self.offset = Some(match self.offset {
            Some(cur) if best.abs_diff(cur) <= JUMP as u64 => cur + (best - cur).clamp(-SLEW, SLEW),
            _ => best,
        });
    }

    /// Forget every sample: the host's clock has jumped (it resumed after
    /// a pause), so start again from the next round trip.
    pub fn reset(&mut self) {
        self.samples.clear();
        self.offset = None;
    }

    pub fn ready(&self) -> bool {
        self.offset.is_some()
    }

    /// The best round trip seen lately, in microseconds.
    pub fn rtt_us(&self) -> Option<u64> {
        self.samples.iter().map(|s| s.0).min()
    }

    /// The host's time now, in microseconds.
    pub fn host_us(&self, local_us: u64) -> Option<u64> {
        let us = i128::from(local_us) + i128::from(self.offset?);
        Some(us.clamp(0, i128::from(u64::MAX)) as u64)
    }

    /// The host's tick now, and how far into it (in millionths of a tick).
    pub fn host_tick(&self, local_us: u64) -> Option<(Tick, u32)> {
        let us = self.host_us(local_us)?;
        let micro_ticks = u128::from(us) * u128::from(self.hz);
        let tick = (micro_ticks / 1_000_000) as Tick;
        let part = (micro_ticks % 1_000_000) as u32;
        Some((tick, part))
    }
}

/// Microseconds to ticks at `hz`, rounding down (the host's own clock).
pub fn us_to_tick(us: u64, hz: u32) -> Tick {
    (u128::from(us) * u128::from(hz) / 1_000_000) as Tick
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nonsense_from_a_host_cant_overflow() {
        let mut c = Clock::new(1000);
        c.sample(u64::MAX - 10, u64::MAX, u64::MAX);
        c.sample(0, 0, 10);
        c.sample(5, u64::MAX, 6);
        assert!(c.host_tick(u64::MAX).is_some());
        assert!(c.host_tick(0).is_some());
    }

    #[test]
    fn the_quickest_round_trip_wins() {
        let mut c = Clock::new(1000);
        // Host is 5 s ahead. One slow sample, then quick ones.
        c.sample(1_000, 5_000_000 + 1_000 + 3_000, 21_000); // rtt 20 ms, skewed
        assert!(c.ready());
        for k in 0..30u64 {
            let s = 100_000 + k * 50_000;
            c.sample(s, 5_000_000 + s + 200, s + 400);
        }
        let host = c.host_us(1_000_000).unwrap() as i64;
        assert!((host - 6_000_000).abs() < 300, "{host}");
        assert_eq!(c.host_tick(1_000_000).unwrap().0 / 10, 600);
        assert_eq!(us_to_tick(1_999_999, 1000), 1999);
    }
}
