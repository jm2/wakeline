// SPDX-License-Identifier: GPL-3.0-or-later
//! A real host on loopback, with QUIC, two remote players and a bot: each
//! player follows the match with the client's own machinery (clock,
//! rollback), turns at random, and must agree with every hash the host
//! sends. Also reports how long an input takes to come back relayed.

use std::time::{Duration, Instant};

use net::{Link, LinkEvent};
use proto::{ClientMsg, Clock, Follower, ServerMsg};
use sim::{Input, Phase, Ruleset, Turn};

struct Player {
    link: Box<dyn Link>,
    /// A bot rides for this player (else random turns).
    autopilot: Option<ai::Bot>,
    clock: Clock,
    follower: Option<Follower>,
    last_ping: u64,
    /// Our inputs in flight: number, and when sent (µs).
    sent: Vec<(u32, u64)>,
    round_trips: Vec<u64>,
    rng: u64,
}

impl Player {
    fn pump(&mut self) {
        let now = net::clock_us();
        if now - self.last_ping > 50_000 || !self.clock.ready() {
            self.link.send(ClientMsg::Ping { sent_us: now });
            self.last_ping = now;
        }
        while let Some(ev) = self.link.try_recv() {
            match ev {
                LinkEvent::Pong {
                    sent_us,
                    host_us,
                    recv_us,
                } => self.clock.sample(sent_us, host_us, recv_us),
                LinkEvent::Msg(ServerMsg::Sync(s)) => match self.follower.as_mut() {
                    Some(f) => f.resync(*s),
                    None => self.follower = Some(Follower::new(*s)),
                },
                LinkEvent::Msg(ServerMsg::Input(s)) => {
                    if let Some(f) = self.follower.as_mut() {
                        if Some(s.player) == f.you
                            && let Some(i) = self.sent.iter().position(|x| x.0 == s.seq)
                        {
                            self.round_trips.push(net::clock_us() - self.sent[i].1);
                            self.sent.remove(i);
                        }
                        f.relayed(s);
                    }
                }
                LinkEvent::Msg(ServerMsg::Hash { tick, hash }) => {
                    if let Some(f) = self.follower.as_mut() {
                        f.host_hash(tick, hash);
                    }
                }
                LinkEvent::Closed(why) => panic!("closed: {why}"),
                _ => {}
            }
        }
        let Some(f) = self.follower.as_mut() else {
            return;
        };
        // As the game does: inputs count at the tick last shown, then the
        // world runs on to the present.
        if let Some(bot) = self.autopilot.as_mut()
            && let Some(i) = bot.think(f.timeline.world())
            && let Some(s) = f.local(i)
        {
            self.sent.push((s.seq, net::clock_us()));
            self.link.send(ClientMsg::Input(s));
        }
        f.advance(&self.clock, net::clock_us());
        if f.lost {
            f.lost = false;
            self.link.send(ClientMsg::WantKeyframe);
        }
        if self.autopilot.is_some() {
            return;
        }
        self.rng = self
            .rng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        if f.timeline.world().phase == Phase::Race && (self.rng >> 40).is_multiple_of(40) {
            let t = if (self.rng >> 20).is_multiple_of(2) {
                Turn::Left
            } else {
                Turn::Right
            };
            if let Some(s) = f.local(Input::Turn(t)) {
                self.sent.push((s.seq, net::clock_us()));
                self.link.send(ClientMsg::Input(s));
            }
        }
    }
}

#[test]
fn two_players_and_a_bot_stay_in_step_over_quic() {
    let rules = Ruleset {
        countdown_ms: 300,
        round_end_ms: 300,
        rounds_to_win: 0,
        ..Ruleset::default()
    };
    let host = net::start(net::ServerConfig {
        rules,
        humans: 2,
        bots: vec![ai::Level::Hard],
        bind: Some("127.0.0.1:0".parse().unwrap()),
        start_delay_ms: 0,
        ..net::ServerConfig::default()
    })
    .expect("host starts");
    let addr = host.addr.unwrap();
    let mut players: Vec<Player> = (0..2)
        .map(|i| Player {
            link: Box::new(net::connect(addr, host.fingerprint, &format!("P{i}"))),
            autopilot: None,
            clock: Clock::new(1000),
            follower: None,
            last_ping: 0,
            sent: Vec::new(),
            round_trips: Vec::new(),
            rng: 17 + i,
        })
        .collect();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(6) {
        for p in &mut players {
            p.pump();
        }
        std::thread::sleep(Duration::from_micros(300));
    }
    for p in &players {
        let f = p.follower.as_ref().expect("got the match");
        assert!(f.you.is_some());
        assert_eq!(f.names.len(), 3);
        assert!(f.checked >= 5, "only {} hash checks", f.checked);
        assert_eq!(f.desyncs, 0);
        let mut rt = p.round_trips.clone();
        rt.sort();
        assert!(rt.len() > 20, "{} inputs relayed", rt.len());
        eprintln!(
            "input round trip over loopback QUIC: median {} µs, 95th {} µs; rollbacks {} (deepest {} ticks); clock rtt {:?} µs",
            rt[rt.len() / 2],
            rt[rt.len() * 95 / 100],
            f.timeline.stats.rollbacks,
            f.timeline.stats.deepest,
            p.clock.rtt_us(),
        );
    }
}

/// The game on a slow machine: frames of 150 to 250 ms, so every input the
/// player makes is older than the host's window when it arrives and gets
/// pulled forward, and the player's world rolls back hundreds of ticks.
/// It must still agree with the host.
#[test]
fn a_slow_client_stays_in_step() {
    let host = net::start(net::ServerConfig {
        rules: Ruleset {
            countdown_ms: 500,
            round_end_ms: 500,
            rounds_to_win: 2,
            ..Ruleset::default()
        },
        humans: 1,
        bots: vec![ai::Level::Hard; 5],
        start_delay_ms: 0,
        rematch_ms: 500,
        ..net::ServerConfig::default()
    })
    .expect("host starts");
    let mut p = Player {
        link: Box::new(host.join_local("Slow")),
        autopilot: None,
        clock: Clock::new(1000),
        follower: None,
        last_ping: 0,
        sent: Vec::new(),
        round_trips: Vec::new(),
        rng: 99,
    };
    let start = Instant::now();
    let mut matches = 0;
    let mut frame = 0u64;
    while start.elapsed() < Duration::from_secs(25) {
        let before = p.follower.as_ref().map(|f| f.timeline.world().round_start);
        p.pump();
        if let Some(f) = p.follower.as_ref()
            && (p.autopilot.is_none() || before.is_some_and(|b| b > f.timeline.world().round_start))
        {
            matches += 1;
            p.autopilot = f.you.map(|y| ai::Bot::new(y, ai::Level::Hard, 3));
        }
        frame += 1;
        std::thread::sleep(Duration::from_millis(150 + (frame * 37) % 100));
    }
    let f = p.follower.as_ref().expect("got the match");
    eprintln!(
        "slow client: {} hash checks, {} desyncs, rollbacks {} (deepest {} ticks), {matches} matches",
        f.checked, f.desyncs, f.timeline.stats.rollbacks, f.timeline.stats.deepest
    );
    assert!(f.checked >= 10, "only {} hash checks", f.checked);
    assert_eq!(f.desyncs, 0);
}
