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
    pub fn new(sync: Sync) -> Follower {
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
                .map(|s| s.seq + 1)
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
        f
    }

    /// A keyframe for the match already being followed.
    pub fn resync(&mut self, sync: Sync) {
        let (seq, checked, desyncs) = (self.next_seq, self.checked, self.desyncs);
        let unconfirmed = std::mem::take(&mut self.unconfirmed);
        *self = Follower::new(sync);
        self.next_seq = self.next_seq.max(seq);
        self.checked = checked;
        self.desyncs = desyncs;
        // Ours still in flight will be relayed after the keyframe.
        self.unconfirmed = unconfirmed;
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
        self.next_seq += 1;
        let _ = self.timeline.insert(s);
        self.unconfirmed.push((s.seq, s.tick));
        Some(s)
    }

    /// An input the host relayed.
    pub fn relayed(&mut self, s: Stamped) {
        if Some(s.player) == self.you {
            self.unconfirmed.retain(|&(seq, _)| seq != s.seq);
        }
        if self.timeline.insert(s).is_err() {
            self.lost = true;
        }
    }

    /// The host's hash for a settled tick.
    pub fn host_hash(&mut self, tick: Tick, hash: u64) {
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
    pub fn advance(&mut self, clock: &Clock, local_us: u64) {
        if let Some((tick, _)) = clock.host_tick(local_us) {
            self.timeline.advance_to(tick + 1);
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
        let mut f = Follower::new(sync(&world));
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
        let mut f = Follower::new(sync(&world));
        let a = f.local(Input::Turn(Turn::Left)).unwrap();
        let b = f.local(Input::Turn(Turn::Right)).unwrap();
        // A keyframe that predates both (they're still in flight).
        f.resync(sync(&world));
        let c = f.local(Input::Brake(true)).unwrap();
        assert!(c.seq > a.seq && c.seq > b.seq);
    }
}
