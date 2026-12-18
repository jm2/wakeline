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
/// The longest player name, in characters.
pub const NAME_MOST: usize = 20;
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

/// Most inputs a keyframe may carry: a few hundred milliseconds' worth
/// from the host's history (it carries none at a match's start).
pub const MAX_SYNC_INPUTS: usize = 4096;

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

impl Sync {
    /// Whether a keyframe from the host hangs together: its world
    /// ([`World::check`]), and who is who for every rider in it. A follower
    /// takes nothing else on trust from a host it can't check.
    pub fn check(&self) -> Result<(), String> {
        self.world.check()?;
        let n = self.world.players.len();
        if self.names.len() != n || self.bots.len() != n {
            return Err("riders without names".into());
        }
        if self.you.is_some_and(|y| usize::from(y) >= n) {
            return Err("a rider that isn't there".into());
        }
        if self.inputs.len() > MAX_SYNC_INPUTS {
            return Err(format!("{} inputs", self.inputs.len()));
        }
        if self.inputs.iter().any(|s| usize::from(s.player) >= n) {
            return Err("an input for a rider that isn't there".into());
        }
        Ok(())
    }
}

/// Text from the network (names, reasons, adverts) as it's safe to show:
/// no control characters, nor the invisible ones that reorder or hide text
/// (bidirectional overrides, zero-width spaces), at most `max` characters,
/// trimmed.
pub fn clean_text(s: &str, max: usize) -> String {
    s.chars()
        .filter(|&c| !c.is_control() && !invisible(c))
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

/// Format characters that change how the text around them shows, or show
/// as nothing.
fn invisible(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{061C}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{E0000}'..='\u{E007F}'
    )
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

/// The largest frame a client accepts (keyframes of long rounds are the
/// biggest).
pub const MAX_FRAME: usize = 16 << 20;
/// The largest frame a host accepts: a client's messages are all small.
pub const MAX_CLIENT_FRAME: usize = 1024;

/// Splits a byte stream back into frames.
pub struct Deframer {
    buf: Vec<u8>,
    limit: usize,
}

impl Default for Deframer {
    fn default() -> Deframer {
        Deframer::with_limit(MAX_FRAME)
    }
}

impl Deframer {
    /// Refusing frames over `limit` bytes.
    pub fn with_limit(limit: usize) -> Deframer {
        Deframer {
            buf: Vec::new(),
            limit,
        }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The next whole frame, if one has arrived.
    pub fn next_frame(&mut self) -> Result<Option<Vec<u8>>, DecodeError> {
        if self.buf.len() < 4 {
            return Ok(None);
        }
        let len = u32::from_le_bytes([self.buf[0], self.buf[1], self.buf[2], self.buf[3]]) as usize;
        if len > self.limit {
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
    fn hosts_take_only_small_frames() {
        let mut d = Deframer::with_limit(MAX_CLIENT_FRAME);
        d.push(&frame(&ClientMsg::Leave));
        assert!(d.next_frame().unwrap().is_some());
        d.push(&(MAX_CLIENT_FRAME as u32 + 1).to_le_bytes());
        assert!(d.next_frame().is_err());
        // A hello with the longest name and build anyone sends fits.
        let hello = ClientMsg::Hello {
            major: PROTOCOL_MAJOR,
            minor: PROTOCOL_MINOR,
            build: "0.0.1-something".into(),
            name: "\u{1F600}".repeat(20),
            resume: Some([0xff; 16]),
        };
        assert!(frame(&hello).len() < MAX_CLIENT_FRAME / 4);
    }

    #[test]
    fn text_from_the_network_shows_as_it_reads() {
        assert_eq!(clean_text("  Ada\u{202E}evil\u{200B} ", 20), "Adaevil");
        assert_eq!(clean_text("a\nb\tc\u{7}", 20), "abc");
        assert_eq!(clean_text("Zoë 🚀", 20), "Zoë 🚀");
        assert_eq!(clean_text(&"x".repeat(50), 20).len(), 20);
    }

    #[test]
    fn keyframes_that_dont_hang_together_are_refused() {
        let world = World::new(sim::Ruleset::default(), 2, 0);
        let good = Sync {
            world: world.compacted(),
            inputs: vec![],
            names: vec!["a".into(), "b".into()],
            bots: vec![false; 2],
            you: Some(1),
            next_seq: 0,
        };
        assert!(good.check().is_ok());
        let bad = |f: &dyn Fn(&mut Sync)| {
            let mut s = good.clone();
            f(&mut s);
            s.check().is_err()
        };
        assert!(bad(&|s| s.world.rules.arena = u32::MAX));
        assert!(bad(&|s| s.world.rules.tick_hz = 0));
        assert!(bad(&|s| {
            s.world.cycles.pop();
        }));
        assert!(bad(&|s| s.world.walls_floor = 1));
        assert!(bad(
            &|s| s.world.phase = sim::Phase::Done { winner: Some(9) }
        ));
        assert!(bad(&|s| s.you = Some(2)));
        assert!(bad(&|s| {
            s.names.pop();
        }));
        assert!(bad(&|s| {
            s.inputs = vec![
                Stamped {
                    tick: 0,
                    player: 5,
                    seq: 0,
                    input: Input::Brake(true),
                };
                1
            ]
        }));
    }

    #[test]
    fn a_world_travels_whole() {
        let w = World::new(sim::Ruleset::default(), 4, 77);
        let mut back: World = decode(&encode(&w)).unwrap();
        back.after_load();
        assert_eq!(back.hash(), w.hash());
    }
}
