// SPDX-License-Identifier: GPL-3.0-or-later
//! A real host on loopback, with QUIC, two remote players and a bot: each
//! player follows the match with the client's own machinery (clock,
//! rollback), turns at random, and must agree with every hash the host
//! sends. Also reports how long an input takes to come back relayed.

use std::time::{Duration, Instant};

use net::{Link, LinkEvent};
use proto::{ClientMsg, Clock, Follower, Lobby, SeatToken, ServerMsg, Stamped};
use sim::{Input, Phase, Ruleset, Turn};

struct Player {
    link: Box<dyn Link>,
    /// A bot rides for this player (else random turns).
    autopilot: Option<ai::Bot>,
    clock: Clock,
    follower: Option<Follower>,
    lobby: Option<Lobby>,
    last_ping: u64,
    /// Pongs to pings sent before this are stale (the host resumed since).
    pings_from: u64,
    /// The host's clock in the latest pong.
    host_us: u64,
    /// Our inputs in flight: number, and when sent (µs).
    sent: Vec<(u32, u64)>,
    /// Numbers of our inputs the host relayed.
    relayed: Vec<u32>,
    /// Riders whose inputs the host relayed.
    riders_heard: Vec<u16>,
    token: Option<SeatToken>,
    /// Why the host closed the connection, if it did.
    closed: Option<String>,
    round_trips: Vec<u64>,
    rng: u64,
}

impl Player {
    fn new(link: Box<dyn Link>, rng: u64) -> Player {
        Player {
            link,
            autopilot: None,
            clock: Clock::new(1000),
            follower: None,
            lobby: None,
            last_ping: 0,
            pings_from: 0,
            host_us: 0,
            sent: Vec::new(),
            relayed: Vec::new(),
            riders_heard: Vec::new(),
            token: None,
            closed: None,
            round_trips: Vec::new(),
            rng,
        }
    }

    fn you(&self) -> Option<u16> {
        self.follower.as_ref()?.you
    }

    /// The lobby's view of the player riding `p`: (away, a bot riding).
    fn seat(&self, p: u16) -> Option<(bool, bool)> {
        let l = self.lobby.as_ref()?;
        let s = l.seats.iter().find(|s| s.rider == Some(p))?;
        Some((s.away, s.stand_in))
    }

    fn paused(&self) -> bool {
        self.lobby.as_ref().is_some_and(|l| l.paused)
    }

    fn tick(&self) -> sim::Tick {
        self.follower.as_ref().map_or(0, |f| f.timeline.tick())
    }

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
                } => {
                    self.host_us = host_us;
                    if sent_us >= self.pings_from {
                        self.clock.sample(sent_us, host_us, recv_us);
                    }
                }
                // As the game does: hold still while paused, and set the
                // clock afresh when the host resumes.
                LinkEvent::Msg(ServerMsg::Lobby(l)) => {
                    let resumed = self.paused() && !l.paused;
                    self.lobby = Some(l);
                    if resumed {
                        self.clock.reset();
                        self.pings_from = now + 1;
                    }
                }
                LinkEvent::Msg(ServerMsg::Sync(s)) => match self.follower.as_mut() {
                    Some(f) => f.resync(*s).expect("a keyframe that hangs together"),
                    None => {
                        self.follower =
                            Some(Follower::new(*s).expect("a keyframe that hangs together"))
                    }
                },
                LinkEvent::Msg(ServerMsg::Welcome { token, .. }) => self.token = Some(token),
                LinkEvent::Msg(ServerMsg::Input(s)) => {
                    self.riders_heard.push(s.player);
                    if let Some(f) = self.follower.as_mut() {
                        if Some(s.player) == f.you {
                            self.relayed.push(s.seq);
                        }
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
                LinkEvent::Closed(why)
                | LinkEvent::Lost(why)
                | LinkEvent::Msg(ServerMsg::Refused { reason: why }) => {
                    self.closed.get_or_insert(why);
                }
                _ => {}
            }
        }
        if self.paused() || self.closed.is_some() {
            return;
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
        .map(|i| {
            Player::new(
                Box::new(net::connect(addr, host.fingerprint, &format!("P{i}"))),
                17 + i,
            )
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
        assert_eq!(p.closed, None);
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
    let mut p = Player::new(Box::new(host.join_local("Slow")), 99);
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
    assert_eq!(p.closed, None);
    let f = p.follower.as_ref().expect("got the match");
    eprintln!(
        "slow client: {} hash checks, {} desyncs, rollbacks {} (deepest {} ticks), {matches} matches",
        f.checked, f.desyncs, f.timeline.stats.rollbacks, f.timeline.stats.deepest
    );
    assert!(f.checked >= 10, "only {} hash checks", f.checked);
    assert_eq!(f.desyncs, 0);
}

/// Pump every player until `done`, or `secs` seconds pass.
fn pump_until(players: &mut [Player], secs: u64, done: impl Fn(&[Player]) -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        for p in players.iter_mut() {
            p.pump();
        }
        if done(players) {
            return true;
        }
        std::thread::sleep(Duration::from_micros(500));
    }
    false
}

fn pump_for(players: &mut [Player], d: Duration) {
    let end = Instant::now() + d;
    pump_until(players, d.as_secs() + 1, |_| Instant::now() >= end);
}

/// The host pauses (its app went to a phone's background): the game's
/// clock stands still for everyone, an input sent during the pause is
/// refused, and play resumes where it stopped rather than catching up.
#[test]
fn a_paused_game_stands_still_and_refuses_inputs() {
    let host = net::start(net::ServerConfig {
        rules: Ruleset {
            countdown_ms: 300,
            round_end_ms: 300,
            rounds_to_win: 0,
            ..Ruleset::default()
        },
        humans: 2,
        bots: vec![ai::Level::Hard],
        bind: Some("127.0.0.1:0".parse().unwrap()),
        start_delay_ms: 0,
        ..net::ServerConfig::default()
    })
    .expect("host starts");
    let mut players = vec![
        Player::new(Box::new(host.join_local("Host")), 5),
        Player::new(
            Box::new(net::connect(host.addr.unwrap(), host.fingerprint, "Guest")),
            6,
        ),
    ];
    assert!(pump_until(&mut players, 10, |ps| ps
        .iter()
        .all(|p| p.tick() > 500 && p.clock.ready())));

    host.set_paused(true);
    assert!(pump_until(&mut players, 5, |ps| ps
        .iter()
        .all(Player::paused)));
    // Let anything already on its way arrive; then nothing moves.
    pump_for(&mut players, Duration::from_millis(300));
    let (at, host_at) = (players[1].tick(), players[1].host_us);
    // A client that ignores the pause and turns anyway.
    let you = players[1].follower.as_ref().unwrap().you.unwrap();
    players[1].link.send(ClientMsg::Input(Stamped {
        tick: at,
        player: you,
        seq: 1_000_000,
        input: Input::Turn(Turn::Left),
    }));
    pump_for(&mut players, Duration::from_millis(300));
    assert_eq!(players[1].tick(), at);
    assert_eq!(players[1].host_us, host_at, "the host's clock stood still");
    assert!(
        !players[1].relayed.contains(&1_000_000),
        "an input during the pause is refused"
    );

    host.set_paused(false);
    let resumed = Instant::now();
    assert!(pump_until(&mut players, 5, |ps| ps
        .iter()
        .all(|p| !p.paused() && p.clock.ready() && p.tick() > at + 200)));
    pump_for(&mut players, Duration::from_secs(1));
    let played = players[1].host_us - host_at;
    let real = resumed.elapsed().as_micros() as u64;
    assert!(
        played <= real + 20_000,
        "the pause was caught up: {played} µs played in {real} µs"
    );
    for p in &players {
        let f = p.follower.as_ref().unwrap();
        assert!(f.checked > 0);
        assert_eq!(f.desyncs, 0, "out of step after the pause");
    }
}

/// A host on loopback for two people, with quick rounds that go on.
fn host_for_two(grace_ms: u32) -> net::ServerHandle {
    net::start(net::ServerConfig {
        rules: Ruleset {
            countdown_ms: 300,
            round_end_ms: 300,
            rounds_to_win: 0,
            ..Ruleset::default()
        },
        humans: 2,
        bots: Vec::new(),
        bind: Some("127.0.0.1:0".parse().unwrap()),
        start_delay_ms: 0,
        grace_ms,
        ..net::ServerConfig::default()
    })
    .expect("host starts")
}

/// A player's connection drops mid-match (a local link going is a drop,
/// not a leave): a bot rides for them at once, and their token brings them
/// back to the same rider, mid-match. Their turns then still count: they
/// carry on numbering past the bot's.
#[test]
fn a_dropped_player_comes_back_to_their_rider() {
    let host = host_for_two(0);
    let (addr, fp) = (host.addr.unwrap(), host.fingerprint.unwrap());
    let mut me = vec![
        Player::new(Box::new(host.join_local("Host")), 1),
        Player::new(Box::new(host.join_local("Guest")), 2),
    ];
    assert!(
        pump_until(&mut me, 10, |ps| ps[1].relayed.len() > 3),
        "the guest has turned"
    );
    let (rider, token) = (me[1].you().unwrap(), me[1].token.unwrap());

    me.pop();
    assert!(
        pump_until(&mut me, 5, |ps| ps[0].seat(rider) == Some((true, true))),
        "the rider is kept, with a bot riding it"
    );
    me[0].riders_heard.clear();
    assert!(
        pump_until(&mut me, 10, |ps| ps[0].riders_heard.contains(&rider)),
        "the bot steers"
    );

    me.push(Player::new(
        Box::new(net::reconnect(addr, fp, "Guest", token)),
        3,
    ));
    assert!(pump_until(&mut me, 10, |ps| ps[1].you() == Some(rider)
        && ps[1].tick() > 0
        && ps[0].seat(rider) == Some((false, false))));
    assert_eq!(me[1].token, Some(token), "the same token");
    pump_for(&mut me, Duration::from_secs(2));
    assert!(me[1].relayed.len() > 5, "the player's turns count again");
    for p in &me {
        assert_eq!(p.closed, None);
        let f = p.follower.as_ref().unwrap();
        assert!(f.checked > 0);
        assert_eq!(f.desyncs, 0);
    }
}

#[test]
fn a_bot_rides_for_a_dropped_player_after_the_grace_period() {
    let host = host_for_two(600);
    let mut me = vec![
        Player::new(Box::new(host.join_local("Host")), 1),
        Player::new(Box::new(host.join_local("Guest")), 2),
    ];
    assert!(pump_until(&mut me, 10, |ps| ps
        .iter()
        .all(|p| p.tick() > 0)));
    let rider = me[1].you().unwrap();
    let gone = Instant::now();
    me.pop();
    assert!(pump_until(&mut me, 5, |ps| ps[0].seat(rider) == Some((true, false))));
    assert!(pump_until(&mut me, 5, |ps| ps[0].seat(rider) == Some((true, true))));
    assert!(gone.elapsed() >= Duration::from_millis(600));
}

/// A phone that changed networks: its token takes the rider over from the
/// connection the host still holds, which is closed. A token from some
/// other game gets nothing.
#[test]
fn a_token_takes_over_from_a_stale_connection_and_strangers_are_refused() {
    let host = host_for_two(0);
    let (addr, fp) = (host.addr.unwrap(), host.fingerprint.unwrap());
    let mut ps = vec![
        Player::new(Box::new(host.join_local("Host")), 1),
        Player::new(Box::new(net::connect(addr, Some(fp), "Guest")), 2),
    ];
    assert!(pump_until(&mut ps, 10, |ps| ps
        .iter()
        .all(|p| p.tick() > 0)));
    let (rider, token) = (ps[1].you().unwrap(), ps[1].token.unwrap());

    ps.push(Player::new(
        Box::new(net::reconnect(addr, fp, "Guest", token)),
        3,
    ));
    assert!(pump_until(&mut ps, 10, |ps| ps[2].you() == Some(rider)
        && ps[1].closed.is_some()));
    assert_eq!(
        ps[1].closed.as_deref(),
        Some("You joined this game again from elsewhere.")
    );
    assert_eq!(ps[0].seat(rider), Some((false, false)));

    ps.push(Player::new(
        Box::new(net::reconnect(addr, fp, "Eve", [7; 16])),
        4,
    ));
    assert!(pump_until(&mut ps, 10, |ps| ps[3].closed.is_some()));
    assert_eq!(ps[3].closed.as_deref(), Some("That game has ended."));
}

/// Leaving on purpose isn't a drop: the rider is out for the rest of the
/// match, and the token only gets its holder in to watch.
#[test]
fn a_rider_who_leaves_on_purpose_is_out_for_the_match() {
    let host = host_for_two(0);
    let (addr, fp) = (host.addr.unwrap(), host.fingerprint.unwrap());
    let mut ps = vec![
        Player::new(Box::new(host.join_local("Host")), 1),
        Player::new(Box::new(net::connect(addr, Some(fp), "Guest")), 2),
    ];
    assert!(pump_until(&mut ps, 10, |ps| ps
        .iter()
        .all(|p| p.tick() > 0)));
    let (rider, token) = (ps[1].you().unwrap(), ps[1].token.unwrap());
    ps[1].link.send(ClientMsg::Leave);
    let out = |p: &Player| {
        p.follower
            .as_ref()
            .is_some_and(|f| !f.timeline.world().players[usize::from(rider)].active)
    };
    assert!(pump_until(&mut ps, 5, |ps| out(&ps[0])));
    assert_eq!(ps[0].seat(rider), None, "not kept for them");

    ps.push(Player::new(
        Box::new(net::reconnect(addr, fp, "Guest", token)),
        3,
    ));
    assert!(pump_until(&mut ps, 10, |ps| ps[2].follower.is_some()));
    assert_eq!(ps[2].you(), None, "back to watch");
    assert_eq!(ps[2].closed, None);
}
