// SPDX-License-Identifier: GPL-3.0-or-later
//! A client following a match: it runs the world itself at the host's
//! present (by its [`Clock`]), applies its own inputs at once, and slots
//! everyone's inputs in as the host relays them, replaying when one lands
//! in the past. So the rider responds the same frame a key goes down, and
//! other riders are exact except for the round trip it takes to hear about
//! their turns (on a LAN, a millisecond or two).

use sim::{Event, Input, Tick};

use crate::{Clock, HASH_EVERY, Stamped, Sync, Timeline};

/// Ticks of history a client keeps: inputs relayed later than this need a
/// keyframe.
pub const CLIENT_KEEP: u32 = 2000;

/// The most ticks one [`Follower::advance`] steps, so a frame never stalls
/// for long, and how far behind the host's present (in seconds) a follower
/// may fall before it asks for a keyframe instead of catching up.
const STEP_MOST: Tick = 2000;
const BEHIND_MOST_S: u32 = 30;
/// How far ahead of the follower (in seconds) a relayed input or a hash
/// may be, and how many inputs and hashes it holds: a host sends nothing
/// near these, so past them it isn't one to follow.
const AHEAD_MOST_S: u32 = 30;
const INPUTS_MOST: usize = 65_536;
const HASHES_MOST: usize = 64;

pub struct Follower {
    pub timeline: Timeline,
    pub names: Vec<String>,
    pub bots: Vec<bool>,
    pub you: Option<u16>,
    next_seq: u32,
    /// Hashes from the host this client can't check yet: ticks it hasn't
    /// reached, or that its own unconfirmed inputs may be wrong about.
    pending_hashes: Vec<(Tick, u64)>,
    /// Our inputs the host hasn't relayed back yet: (number, tick). The
    /// host may move one to a later tick, so until it rules, our world
    /// from that tick on is a guess and its hashes aren't checked.
    unconfirmed: Vec<(u32, Tick)>,
    pub checked: u32,
    pub desyncs: u32,
    /// The follower can't trust its world: ask for a keyframe.
    pub lost: bool,
}

impl Follower {
    /// Following the match a keyframe starts, if it hangs together
    /// ([`Sync::check`]).
    pub fn new(sync: Sync) -> Result<Follower, String> {
        sync.check()?;
        let Sync {
            mut world,
            inputs,
            names,
            bots,
            you,
            next_seq,
        } = sync;
        world.after_load();
        // Keep numbering past anything already sent (a keyframe after a
        // desync carries our earlier inputs).
        let next_seq = you.map_or(0, |y| {
            inputs
                .iter()
                .filter(|s| s.player == y)
                .map(|s| s.seq.saturating_add(1))
                .max()
                .unwrap_or(0)
                .max(next_seq)
        });
        let mut f = Follower {
            timeline: Timeline::new(world, CLIENT_KEEP),
            names,
            bots,
            you,
            next_seq,
            pending_hashes: Vec::new(),
            unconfirmed: Vec::new(),
            checked: 0,
            desyncs: 0,
            lost: false,
        };
        for s in inputs {
            let _ = f.timeline.insert(s);
        }
        Ok(f)
    }

    /// A keyframe for the match already being followed. One that doesn't
    /// hang together leaves the follower as it was.
    pub fn resync(&mut self, sync: Sync) -> Result<(), String> {
        let mut next = Follower::new(sync)?;
        next.next_seq = next.next_seq.max(self.next_seq);
        next.checked = self.checked;
        next.desyncs = self.desyncs;
        // Ours still in flight will be relayed after the keyframe.
        next.unconfirmed = std::mem::take(&mut self.unconfirmed);
        *self = next;
        Ok(())
    }

    /// `secs` seconds of ticks.
    fn ticks(&self, secs: u32) -> Tick {
        self.timeline.world().rules.tick_hz.saturating_mul(secs)
    }

    /// The player's own input, now: applied at once, and returned to send.
    pub fn local(&mut self, input: Input) -> Option<Stamped> {
        let player = self.you?;
        let s = Stamped {
            tick: self.timeline.tick(),
            player,
            seq: self.next_seq,
            input,
        };
        self.next_seq = self.next_seq.wrapping_add(1);
        let _ = self.timeline.insert(s);
        self.unconfirmed.push((s.seq, s.tick));
        Some(s)
    }

    /// An input the host relayed.
    pub fn relayed(&mut self, s: Stamped) {
        let ahead = self
            .timeline
            .tick()
            .saturating_add(self.ticks(AHEAD_MOST_S));
        if usize::from(s.player) >= self.names.len() || s.tick > ahead {
            return;
        }
        if self.timeline.input_count() >= INPUTS_MOST {
            self.lost = true;
            return;
        }
        if Some(s.player) == self.you {
            self.unconfirmed.retain(|&(seq, _)| seq != s.seq);
        }
        if self.timeline.insert(s).is_err() {
            self.lost = true;
        }
    }

    /// The host's hash for a settled tick.
    pub fn host_hash(&mut self, tick: Tick, hash: u64) {
        if tick
            > self
                .timeline
                .tick()
                .saturating_add(self.ticks(AHEAD_MOST_S))
        {
            return;
        }
        if self.pending_hashes.len() >= HASHES_MOST {
            self.pending_hashes.remove(0);
        }
        self.pending_hashes.push((tick, hash));
        self.check_hashes();
    }

    fn check_hashes(&mut self) {
        let now = self.timeline.tick();
        // One the host never rules on (it dropped it) stops mattering once
        // it's older than anything a hash could be checked against.
        let oldest = self.timeline.horizon();
        self.unconfirmed.retain(|&(_, t)| t >= oldest);
        let guess = self.unconfirmed.iter().map(|&(_, t)| t).min();
        let mut keep = Vec::new();
        for (t, h) in std::mem::take(&mut self.pending_hashes) {
            if t > now || guess.is_some_and(|g| g <= t) {
                keep.push((t, h));
                continue;
            }
            if let Some(mine) = self.timeline.hash_at(t) {
                self.checked += 1;
                if mine != h {
                    self.desyncs += 1;
                    self.lost = true;
                }
            }
        }
        self.pending_hashes = keep;
    }

    /// Run the world up to one tick past the host's present (so what's drawn
    /// between the last two ticks is the present), by `clock` at `local_us`.
    ///
    /// At most [`STEP_MOST`] ticks at a time; a follower that has fallen
    /// further behind than a keyframe would put it asks for one.
    pub fn advance(&mut self, clock: &Clock, local_us: u64) {
        if let Some((tick, _)) = clock.host_tick(local_us) {
            let now = self.timeline.tick();
            let target = tick.saturating_add(1);
            if target.saturating_sub(now) > self.ticks(BEHIND_MOST_S) {
                self.lost = true;
                return;
            }
            self.timeline
                .advance_to(target.min(now.saturating_add(STEP_MOST)));
            if self.timeline.tick().is_multiple_of(HASH_EVERY) || !self.pending_hashes.is_empty() {
                self.check_hashes();
            }
        }
    }

    pub fn take_events(&mut self) -> Vec<(Tick, Event)> {
        self.timeline.take_events()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim::{Ruleset, Turn, World};

    fn sync(world: &World) -> Sync {
        Sync {
            world: world.compacted(),
            inputs: vec![],
            names: vec!["a".into(), "b".into()],
            bots: vec![false; 2],
            you: Some(1),
            next_seq: 0,
        }
    }

    #[test]
    fn hashes_wait_for_the_host_to_rule_on_our_inputs() {
        let world = World::new(Ruleset::default(), 2, 0);
        let mut host = crate::Timeline::new(world.clone(), 300);
        let mut f = Follower::new(sync(&world)).unwrap();
        f.timeline.advance_to(5000);
        // Our turn, at the tick we last showed...
        let guess = f.local(Input::Turn(Turn::Left)).unwrap();
        f.timeline.advance_to(5300);
        // ...but the host had already settled tick 5120 without it, and
        // rules it later.
        host.advance_to(5300);
        f.host_hash(5120, host.hash_at(5120).unwrap());
        assert_eq!((f.checked, f.desyncs), (0, 0), "checked before the ruling");
        let ruled = Stamped {
            tick: host.accept(guess.tick, 150),
            ..guess
        };
        host.insert(ruled).unwrap();
        f.relayed(ruled);
        f.check_hashes();
        assert_eq!((f.checked, f.desyncs), (1, 0));
    }

    #[test]
    fn numbering_carries_on_through_a_keyframe() {
        let world = World::new(Ruleset::default(), 2, 0);
        let mut f = Follower::new(sync(&world)).unwrap();
        let a = f.local(Input::Turn(Turn::Left)).unwrap();
        let b = f.local(Input::Turn(Turn::Right)).unwrap();
        // A keyframe that predates both (they're still in flight).
        f.resync(sync(&world)).unwrap();
        let c = f.local(Input::Brake(true)).unwrap();
        assert!(c.seq > a.seq && c.seq > b.seq);
    }

    #[test]
    fn a_host_far_from_the_truth_is_not_followed_off_a_cliff() {
        let world = World::new(Ruleset::default(), 2, 0);
        let mut f = Follower::new(sync(&world)).unwrap();
        // A clock that says the host is days ahead: no catching up to it.
        let mut clock = Clock::new(1000);
        clock.sample(0, 4_000_000_000_000, 100);
        f.advance(&clock, 100);
        assert!(f.lost);
        assert_eq!(f.timeline.tick(), 0);
        // A few seconds behind: caught up a step at a time.
        f.lost = false;
        let mut clock = Clock::new(1000);
        clock.sample(0, 5_000_000, 100);
        f.advance(&clock, 100);
        assert_eq!(f.timeline.tick(), STEP_MOST);
        assert!(!f.lost);
        // Inputs and hashes for far-off ticks or riders who aren't there
        // are let go.
        let far = Stamped {
            tick: 1_000_000_000,
            player: 0,
            seq: 0,
            input: Input::Brake(true),
        };
        f.relayed(far);
        f.relayed(Stamped {
            tick: f.timeline.tick(),
            player: 9,
            ..far
        });
        f.host_hash(1_000_000_000, 7);
        assert_eq!(f.timeline.input_count(), 0);
        assert!(f.pending_hashes.is_empty());
        for t in 0..100 {
            f.host_hash(f.timeline.tick() + 1 + t, 7);
        }
        assert!(f.pending_hashes.len() <= HASHES_MOST);
    }

    #[test]
    fn a_keyframe_that_doesnt_hang_together_changes_nothing() {
        let world = World::new(Ruleset::default(), 2, 0);
        let mut f = Follower::new(sync(&world)).unwrap();
        f.local(Input::Turn(Turn::Left)).unwrap();
        let mut bad = sync(&world);
        bad.world.rules.arena = u32::MAX;
        assert!(Follower::new(bad.clone()).is_err());
        assert!(f.resync(bad).is_err());
        assert_eq!(f.unconfirmed.len(), 1);
    }
}
