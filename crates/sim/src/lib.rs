// SPDX-License-Identifier: GPL-3.0-or-later
//! The rules of Wakeline: riders on an arena floor, each leaving a wall of
//! light behind it, turning at right angles, speeding up when they ride
//! close to a wall, and out when they hit one.
//!
//! Engine-agnostic and deterministic (ADR 0003): integers only, a fixed
//! tick (1 kHz by default), no I/O, no threads, explicit iteration orders.
//! The same inputs at the same ticks give the same match on every machine,
//! which is what lets clients predict and roll back (ADR 0004).

pub mod geom;
pub mod hash;
pub mod rules;
pub mod world;

pub use geom::{Dir, Pos, Turn, UNIT};
pub use rules::{Mode, Ruleset, Tuned};
pub use world::{Cycle, Event, Input, Phase, PlayerState, Snapshot, Wall, World};

/// A simulation step number. At 1 kHz this lasts 49 days.
pub type Tick = u32;
