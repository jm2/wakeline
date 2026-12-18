// SPDX-License-Identifier: GPL-3.0-or-later
//! The world and its recent past. Each tick keeps a snapshot of the state
//! before it, so an input stamped with an earlier tick can still count at
//! that tick: go back to its snapshot, put it in, and replay to now. At
//! 1 kHz and LAN latencies that's a few ticks of replay, a few microseconds.

use std::collections::{BTreeMap, VecDeque};

use sim::{Cycle, Event, Snapshot, Tick, World};

use crate::{HASH_EVERY, Stamped};

/// The input is older than the history kept, so it can't count where it
/// should: the follower needs a keyframe.
#[derive(Debug, PartialEq, Eq)]
pub struct TooOld;

/// Rollback counters, for the HUD and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub rollbacks: u64,
    pub replayed: u64,
    /// The deepest rollback so far, in ticks.
    pub deepest: u32,
    /// The depth of the latest one.
    pub last: u32,
}

pub struct Timeline {
    world: World,
    /// One per tick, oldest first; the newest is the state at
    /// `world.tick - 1`, before that tick's inputs.
    snaps: VecDeque<Snapshot>,
    spare: Vec<Snapshot>,
    keep: usize,
    inputs: BTreeMap<Tick, Vec<Stamped>>,
    /// Events not yet taken, and those taken (to not give them twice when a
    /// replay brings them again).
    fresh: Vec<(Tick, Event)>,
    taken: VecDeque<(Tick, Event)>,
    hashes: VecDeque<(Tick, u64)>,
    scratch: Vec<Event>,
    pub stats: Stats,
}

impl Timeline {
    /// Starts from `world`, keeping `keep` ticks of history.
    pub fn new(world: World, keep: u32) -> Timeline {
        Timeline {
            world,
            snaps: VecDeque::new(),
            spare: Vec::new(),
            keep: keep.max(1) as usize,
            inputs: BTreeMap::new(),
            fresh: Vec::new(),
            taken: VecDeque::new(),
            hashes: VecDeque::new(),
            scratch: Vec::new(),
            stats: Stats::default(),
        }
    }

    pub fn world(&self) -> &World {
        &self.world
    }

    pub fn tick(&self) -> Tick {
        self.world.tick
    }

    /// The oldest tick an input can still count at.
    pub fn horizon(&self) -> Tick {
        self.snaps.front().map_or(self.world.tick, |s| s.tick)
    }

    /// A rider as it was a tick ago (to draw between then and now).
    pub fn before(&self, player: u16) -> Option<&Cycle> {
        let s = self.snaps.back()?;
        (s.tick + 1 == self.world.tick).then(|| s.cycle(player))?
    }

    /// The world hash after the step to `tick`, if it's still remembered.
    pub fn hash_at(&self, tick: Tick) -> Option<u64> {
        self.hashes
            .iter()
            .find(|(t, _)| *t == tick)
            .map(|(_, h)| *h)
    }

    /// Every input from `from` on, in order.
    pub fn inputs_from(&self, from: Tick) -> Vec<Stamped> {
        self.inputs
            .range(from..)
            .flat_map(|(_, v)| v.iter().copied())
            .collect()
    }

    /// Inputs held, from the oldest tick kept on.
    pub fn input_count(&self) -> usize {
        self.inputs.values().map(Vec::len).sum()
    }

    /// Where a player's latest input numbering is up to.
    pub fn last_seq(&self, player: u16) -> Option<u32> {
        self.inputs
            .values()
            .flat_map(|v| v.iter())
            .filter(|s| s.player == player)
            .map(|s| s.seq)
            .max()
    }

    /// The tick the host counts a client's input at: the tick it was made
    /// (the client's guess of the host's present), unless that's more than
    /// `window` ticks ago, from before this round, or implausibly far ahead.
    pub fn accept(&self, stamp: Tick, window: Tick) -> Tick {
        let now = self.world.tick;
        let earliest = now
            .saturating_sub(window)
            .max(self.world.round_start)
            .max(self.horizon());
        let latest = now + window;
        if stamp > latest {
            now
        } else {
            stamp.max(earliest)
        }
    }

    /// Adds an input. A copy already here is ignored; an input with the
    /// same player and number at another tick replaces it (the host's
    /// ruling on a guess). Inputs in the past are applied by replaying.
    pub fn insert(&mut self, s: Stamped) -> Result<(), TooOld> {
        let mut old = None;
        for (t, v) in &self.inputs {
            if let Some(i) = v
                .iter()
                .position(|x| x.player == s.player && x.seq == s.seq)
            {
                if v[i] == s {
                    return Ok(());
                }
                old = Some((*t, i));
                break;
            }
        }
        // Where the world has to go back to, if anywhere. Checked before
        // anything changes: an input that can't be applied leaves the
        // timeline as it was (and the caller asks for a keyframe).
        let now = self.world.tick;
        let redo = [old.map(|(t, _)| t), Some(s.tick)]
            .into_iter()
            .flatten()
            .filter(|&t| t < now)
            .min();
        if redo.is_some_and(|r| r < self.horizon()) {
            return Err(TooOld);
        }
        if let Some((t, i)) = old {
            let v = self.inputs.get_mut(&t).expect("found above");
            v.remove(i);
            if v.is_empty() {
                self.inputs.remove(&t);
            }
        }
        let v = self.inputs.entry(s.tick).or_default();
        let at = v.partition_point(|x| (x.player, x.seq) < (s.player, s.seq));
        v.insert(at, s);
        if let Some(r) = redo {
            self.replay_from(r);
        }
        Ok(())
    }

    /// Steps the world forward to `target` (never back).
    pub fn advance_to(&mut self, target: Tick) {
        while self.world.tick < target {
            self.step();
        }
    }

    fn step(&mut self) {
        let t = self.world.tick;
        let mut snap = self.spare.pop().unwrap_or_else(|| self.world.save());
        self.world.save_into(&mut snap);
        self.snaps.push_back(snap);
        if let Some(v) = self.inputs.get(&t) {
            for s in v {
                self.world.apply(s.player, s.input);
            }
        }
        self.scratch.clear();
        self.world.step(&mut self.scratch);
        let now = self.world.tick;
        self.fresh.extend(self.scratch.drain(..).map(|e| (now, e)));
        if now.is_multiple_of(HASH_EVERY) {
            self.hashes.push_back((now, self.world.hash()));
            if self.hashes.len() > 64 {
                self.hashes.pop_front();
            }
        }
        while self.snaps.len() > self.keep {
            let s = self.snaps.pop_front().expect("over keep");
            self.spare.push(s);
        }
        let horizon = self.horizon();
        while let Some((&t, _)) = self.inputs.first_key_value() {
            if t >= horizon {
                break;
            }
            self.inputs.pop_first();
        }
        while self.taken.front().is_some_and(|(t, _)| *t < horizon) {
            self.taken.pop_front();
        }
    }

    /// Go back to the snapshot of tick `from` and replay to where we were.
    fn replay_from(&mut self, from: Tick) {
        let now = self.world.tick;
        let idx = (from - self.horizon()) as usize;
        let snap = self.snaps[idx].clone();
        self.world.restore(&snap);
        while self.snaps.len() > idx {
            let s = self.snaps.pop_back().expect("len > idx");
            self.spare.push(s);
        }
        self.fresh.retain(|(t, _)| *t <= from);
        self.hashes.retain(|(t, _)| *t <= from);
        let depth = now - from;
        self.stats.rollbacks += 1;
        self.stats.replayed += u64::from(depth);
        self.stats.deepest = self.stats.deepest.max(depth);
        self.stats.last = depth;
        self.advance_to(now);
    }

    /// Events since the last call, each once even if a replay brought it
    /// again. (A replay can also take back an event already given; that
    /// one stays given.)
    pub fn take_events(&mut self) -> Vec<(Tick, Event)> {
        let mut out = Vec::new();
        for e in self.fresh.drain(..) {
            if !self.taken.contains(&e) {
                self.taken.push_back(e);
                out.push(e);
            }
        }
        out
    }

    /// The oldest state kept and every input from there on: what a
    /// newcomer needs to catch up, from a tick late inputs can't change.
    pub fn keyframe(&self) -> (World, Vec<Stamped>) {
        let mut w = self.world.clone();
        if let Some(s) = self.snaps.front() {
            w.restore(s);
        }
        let from = w.tick;
        (w.compacted(), self.inputs_from(from))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim::{Input, Ruleset, Turn};

    #[test]
    fn a_ruling_too_old_to_apply_changes_nothing() {
        let world = World::new(Ruleset::default(), 2, 0);
        let mut t = Timeline::new(world, 100);
        t.advance_to(3500);
        let guess = Stamped {
            tick: 3500,
            player: 0,
            seq: 0,
            input: Input::Turn(Turn::Left),
        };
        t.insert(guess).unwrap();
        // Keeps 100 ticks: back to 3480.
        t.advance_to(3580);
        let before = (t.world().hash(), t.inputs_from(0));
        // The host moved the input back past what this timeline keeps.
        let ruling = Stamped {
            tick: 3550,
            ..guess
        };
        assert_eq!(
            t.insert(Stamped {
                tick: 3450,
                ..guess
            }),
            Err(TooOld)
        );
        assert_eq!((t.world().hash(), t.inputs_from(0)), before);
        // One it can reach replaces the guess.
        t.insert(ruling).unwrap();
        assert_eq!(t.inputs_from(0), vec![ruling]);
    }
}
