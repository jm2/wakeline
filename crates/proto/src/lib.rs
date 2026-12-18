// SPDX-License-Identifier: GPL-3.0-or-later
//! The Wakeline protocol (ADRs 0004 and 0005): messages, their encoding,
//! and the pieces both ends run.
//!
//! - [`Timeline`]: the world plus a few hundred milliseconds of history,
//!   so an input that arrives late is applied at the tick it was made, by
//!   going back and replaying (rollback).
//! - [`Clock`]: a client's estimate of the host's clock.
//! - [`Follower`]: a client's view of a match: the timeline, the clock,
//!   its own inputs, and desync checks.
//!
//! Inputs are the only thing that travel during a match. The host decides
//! the tick each one counts at and relays it to everyone; every machine
//! then runs the same deterministic simulation.

mod clock;
mod follow;
mod timeline;

use serde::{Deserialize, Serialize};
use sim::{Input, Tick, World};

pub use clock::{Clock, us_to_tick};
pub use follow::{CLIENT_KEEP, Follower};
pub use timeline::{Stats, Timeline, TooOld};

/// Bumped when old and new builds can't understand each other: 1 added the
/// speed ramp to the ruleset that's sent when a match starts, 2 the match
/// modes and trail length, 3 the host's pause and seat tokens.
pub const PROTOCOL_MAJOR: u16 = 3;
pub const PROTOCOL_MINOR: u16 = 0;
/// ALPN token for QUIC connections. It names the transport, not the protocol
/// version, so a peer on another major still gets through to the handshake
/// and hears why it can't join.
pub const ALPN: &[u8] = b"wakeline/0";
/// World hashes are taken at ticks that are multiples of this.
pub const HASH_EVERY: Tick = 256;

/// Proof of a place in the game: the welcome gives one, and showing it
/// again gets the rider back after a dropped connection (ADR 0011).
/// Random, so it can't be guessed from the rider or the name.
pub type SeatToken = [u8; 16];

/// An input and the tick it counts at. `seq` numbers each player's inputs,
/// so a copy that arrives twice (datagram and stream) counts once, and the
/// host's ruling on a client's input replaces the client's guess.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Stamped {
    pub tick: Tick,
    pub player: u16,
    pub seq: u32,
    pub input: Input,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ClientMsg {
    Hello {
        major: u16,
        minor: u16,
        build: String,
        name: String,
        /// Coming back after a dropped connection, to the rider this token
        /// holds. A token the host doesn't know is refused.
        resume: Option<SeatToken>,
    },
    /// The client's own input; the host fills in the player.
    Input(Stamped),
    /// Clock sync: the client's send time, in its own microseconds.
    Ping {
        sent_us: u64,
    },
    /// The client lost track (a desync, or too far behind): send a keyframe.
    WantKeyframe,
    Leave,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ServerMsg {
    Welcome {
        host: String,
        tick_hz: u32,
        /// Shown again in [`ClientMsg::Hello`] to come back after a dropped
        /// connection.
        token: SeatToken,
    },
    Refused {
        reason: String,
    },
    Lobby(Lobby),
    /// A match: from its start, or a keyframe of one in progress.
    Sync(Box<Sync>),
    Input(Stamped),
    Pong {
        sent_us: u64,
        /// The host's clock when it answered, in microseconds.
        host_us: u64,
    },
    /// The host's world hash at a tick no input can change any more.
    Hash {
        tick: Tick,
        hash: u64,
    },
}

/// Who's in the game, between matches (and for anyone waiting to ride).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lobby {
    pub seats: Vec<SeatView>,
    /// Milliseconds until the next match starts, once it's decided.
    pub starts_in_ms: Option<u32>,
    /// A match is on; new arrivals ride from the next one.
    pub racing: bool,
    /// The host has paused the game (its app is in a phone's background):
    /// its clock stands still, so no ticks pass, and inputs are refused
    /// until it resumes.
    pub paused: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeatView {
    pub name: String,
    pub bot: bool,
    pub taken: bool,
    /// The rider this person rides in the match on, if any.
    pub rider: Option<u16>,
    /// Their connection dropped mid-match; the rider is kept for them to
    /// come back to.
    pub away: bool,
    /// A bot rides for them while they're away.
    pub stand_in: bool,
}

/// Enough to follow a match: the world at some tick, every input from then
/// on that the host knows of, and who is who.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Sync {
    pub world: World,
    pub inputs: Vec<Stamped>,
    pub names: Vec<String>,
    pub bots: Vec<bool>,
    /// The receiver's rider, if it has one (it may be watching).
    pub you: Option<u16>,
    /// Where the receiver's input numbers carry on from: past every number
    /// its rider has used (before a dropped connection, or by a bot riding
    /// for it meanwhile), so none is taken for a copy and dropped.
    pub next_seq: u32,
}

#[derive(Debug)]
pub struct DecodeError(pub String);

pub fn encode<T: Serialize>(msg: &T) -> Vec<u8> {
    postcard::to_stdvec(msg).expect("protocol types always serialize")
}

pub fn decode<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> Result<T, DecodeError> {
    postcard::from_bytes(bytes).map_err(|e| DecodeError(e.to_string()))
}

/// A message with its length in front, for streams.
pub fn frame<T: Serialize>(msg: &T) -> Vec<u8> {
    let body = encode(msg);
    let mut out = Vec::with_capacity(body.len() + 4);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

/// The largest frame accepted (keyframes of long rounds are the biggest).
pub const MAX_FRAME: usize = 16 << 20;

/// Splits a byte stream back into frames.
#[derive(Default)]
pub struct Deframer {
    buf: Vec<u8>,
}

impl Deframer {
    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The next whole frame, if one has arrived.
    pub fn next_frame(&mut self) -> Result<Option<Vec<u8>>, DecodeError> {
        if self.buf.len() < 4 {
            return Ok(None);
        }
        let len = u32::from_le_bytes([self.buf[0], self.buf[1], self.buf[2], self.buf[3]]) as usize;
        if len > MAX_FRAME {
            return Err(DecodeError(format!("frame of {len} bytes is too large")));
        }
        if self.buf.len() < 4 + len {
            return Ok(None);
        }
        let f = self.buf[4..4 + len].to_vec();
        self.buf.drain(..4 + len);
        Ok(Some(f))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_survive_being_split_anywhere() {
        let msgs = vec![
            ClientMsg::Ping { sent_us: 5 },
            ClientMsg::Input(Stamped {
                tick: 1234,
                player: 3,
                seq: 9,
                input: Input::Turn(sim::Turn::Left),
            }),
            ClientMsg::Leave,
        ];
        let bytes: Vec<u8> = msgs.iter().flat_map(frame).collect();
        for cut in 0..bytes.len() {
            let mut d = Deframer::default();
            d.push(&bytes[..cut]);
            let mut got = Vec::new();
            while let Some(f) = d.next_frame().unwrap() {
                got.push(decode::<ClientMsg>(&f).unwrap());
            }
            d.push(&bytes[cut..]);
            while let Some(f) = d.next_frame().unwrap() {
                got.push(decode::<ClientMsg>(&f).unwrap());
            }
            assert_eq!(got, msgs);
        }
    }

    #[test]
    fn an_input_fits_in_a_few_bytes() {
        let m = ServerMsg::Input(Stamped {
            tick: 3_600_000,
            player: 15,
            seq: 70_000,
            input: Input::Turn(sim::Turn::Right),
        });
        assert!(encode(&m).len() <= 12, "{}", encode(&m).len());
    }

    #[test]
    fn a_world_travels_whole() {
        let w = World::new(sim::Ruleset::default(), 4, 77);
        let mut back: World = decode(&encode(&w)).unwrap();
        back.after_load();
        assert_eq!(back.hash(), w.hash());
    }
}
