// SPDX-License-Identifier: GPL-3.0-or-later
//! A session: the connection to a host (in this process or on the LAN),
//! the clock estimate, and the match as this client follows it.
//!
//! Each frame: messages in ([`receive`]), then the player's own inputs
//! (input.rs), then the world runs to the host's present ([`advance`]).
//! Inputs made this frame count at the tick the last frame showed, so what
//! the player saw is what they turned at, at any frame rate.

use std::net::SocketAddr;

use bevy::prelude::*;
use net::{Fingerprint, Link, LinkEvent};
use proto::{ClientMsg, Clock, Follower, Lobby, ServerMsg};
use sim::{Event, Input, Ruleset, Tick, World};

#[derive(Clone, Debug, PartialEq)]
pub enum Mode {
    /// Against bots, in this process.
    Solo { bots: usize },
    /// Host on the LAN, playing too.
    Host {
        humans: usize,
        bots: usize,
        port: u16,
    },
    Join {
        addr: SocketAddr,
        pin: Option<Fingerprint>,
    },
    /// Join the first open game found on the LAN.
    Discover,
    /// Bots only, watched: the menu's backdrop.
    Backdrop,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub mode: Mode,
    pub name: String,
    pub seed: u64,
    pub level: ai::Level,
    pub arena: u32,
    /// The match's rules: its mode and targets (the host's own rules; a
    /// joiner gets the host's).
    pub rules: Ruleset,
    /// A bot rides for the player (screenshots, demos).
    pub autoplay: bool,
}

impl Options {
    pub fn backdrop(seed: u64) -> Options {
        Options {
            mode: Mode::Backdrop,
            name: "Watcher".into(),
            seed,
            level: ai::Level::Normal,
            arena: 128,
            rules: Ruleset::default(),
            autoplay: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Connecting,
    /// Connected, waiting for a match.
    Lobby,
    Racing,
    Closed(String),
}

#[derive(Resource)]
pub struct Session {
    pub opts: Options,
    pub hosting: Option<net::ServerHandle>,
    link: Option<Conn>,
    browser: Option<net::discovery::Browser>,
    pub status: Status,
    pub host_name: String,
    pub fingerprint: Option<Fingerprint>,
    /// While hosting: where others on the LAN can join, best first.
    pub reach: Vec<SocketAddr>,
    pub clock: Clock,
    pub follower: Option<Follower>,
    pub lobby: Option<Lobby>,
    /// New events this frame, for sound and effects.
    pub events: Vec<(Tick, Event)>,
    /// The host's present as drawn: its tick and how far into it.
    pub present: Option<(Tick, f32)>,
    autopilot: Option<ai::Bot>,
    last_ping: u64,
    pings: u32,
    /// Pongs to pings sent before this (local µs) are ignored: the host's
    /// clock has jumped since (it resumed after a pause).
    pings_from: u64,
    last_ask: u64,
    braking: bool,
}

/// The link to the host. (A mutex only to make the session shareable
/// between Bevy's threads; it's only ever used through `&mut`.)
struct Conn(std::sync::Mutex<Box<dyn Link>>);

impl Conn {
    fn new(l: impl Link + 'static) -> Conn {
        Conn(std::sync::Mutex::new(Box::new(l)))
    }

    fn get(&mut self) -> &mut Box<dyn Link> {
        self.0.get_mut().unwrap_or_else(|e| e.into_inner())
    }
}

pub fn time_seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |d| d.as_nanos() as u64)
}

impl Session {
    /// A session with nothing running (while the next one starts).
    pub fn empty(opts: Options) -> Session {
        Session {
            opts,
            hosting: None,
            link: None,
            browser: None,
            status: Status::Connecting,
            host_name: String::new(),
            fingerprint: None,
            reach: Vec::new(),
            clock: Clock::new(Ruleset::default().tick_hz),
            follower: None,
            lobby: None,
            events: Vec::new(),
            present: None,
            autopilot: None,
            last_ping: 0,
            pings: 0,
            pings_from: 0,
            last_ask: 0,
            braking: false,
        }
    }

    pub fn start(opts: Options) -> Session {
        let mut s = Session::empty(opts.clone());
        let rules = opts.rules.clone();
        let mixed = [ai::Level::Hard, ai::Level::Normal, ai::Level::Easy];
        let cfg = match &opts.mode {
            Mode::Solo { bots } => Some(net::ServerConfig {
                name: format!("{}'s race", opts.name),
                rules,
                arena: opts.arena,
                humans: 1,
                bots: vec![opts.level; *bots],
                seed: opts.seed,
                start_delay_ms: 600,
                rematch_ms: 6000,
                ..net::ServerConfig::default()
            }),
            Mode::Host { humans, bots, port } => Some(net::ServerConfig {
                name: format!("{}'s game", opts.name),
                rules,
                arena: opts.arena,
                humans: *humans as u16,
                bots: vec![opts.level; *bots],
                seed: opts.seed,
                bind: Some(SocketAddr::from(([0, 0, 0, 0], *port))),
                advertise: true,
                reserved_seats: 1,
                ..net::ServerConfig::default()
            }),
            Mode::Backdrop => Some(net::ServerConfig {
                name: "Backdrop".into(),
                rules: Ruleset {
                    rounds_to_win: 0,
                    countdown_ms: 1500,
                    round_end_ms: 2500,
                    ..Ruleset::default()
                },
                arena: opts.arena,
                humans: 0,
                seat_people: false,
                bots: (0..6).map(|i| mixed[i % 3]).collect(),
                seed: opts.seed,
                ..net::ServerConfig::default()
            }),
            Mode::Join { .. } | Mode::Discover => None,
        };
        match (cfg, &opts.mode) {
            (Some(cfg), _) => match net::start(cfg) {
                Ok(h) => {
                    s.link = Some(Conn::new(h.join_local(&opts.name)));
                    s.fingerprint = h.fingerprint;
                    s.reach = h.lan_addrs();
                    s.hosting = Some(h);
                }
                Err(e) => s.status = Status::Closed(format!("can't host: {e}")),
            },
            (None, Mode::Join { addr, pin }) => {
                s.link = Some(Conn::new(net::connect(*addr, *pin, &opts.name)));
            }
            (None, _) => match net::discovery::Browser::new() {
                Ok(b) => s.browser = Some(b),
                Err(e) => s.status = Status::Closed(format!("LAN discovery failed: {e}")),
            },
        }
        s
    }

    /// This session uses LAN discovery: it's looking for a game (`--find`)
    /// or hosting one others can find. (Solo races and the menu's backdrop
    /// run a server too, but not on the LAN.)
    pub fn on_lan(&self) -> bool {
        self.browser.is_some()
            || (self.hosting.is_some() && matches!(self.opts.mode, Mode::Host { .. }))
    }

    /// The host has paused the game (its app is in a phone's background).
    pub fn paused(&self) -> bool {
        self.lobby.as_ref().is_some_and(|l| l.paused)
    }

    /// Pause or resume a game this app hosts (solo, LAN or the menu's
    /// backdrop); a joined one is its host's to pause.
    pub fn set_paused(&self, paused: bool) {
        if let Some(h) = &self.hosting {
            h.set_paused(paused);
        }
    }

    pub fn you(&self) -> Option<u16> {
        self.follower.as_ref()?.you
    }

    pub fn world(&self) -> Option<&World> {
        Some(self.follower.as_ref()?.timeline.world())
    }

    /// How far between the last two ticks to draw (1: at the newest).
    pub fn alpha(&self) -> f32 {
        match (self.present, self.world()) {
            (Some((t, f)), Some(w)) if w.tick == t + 1 => f,
            _ => 1.0,
        }
    }

    /// Where a rider is drawn: between its last two ticks, in cells.
    pub fn rider_at(&self, p: u16) -> Option<(Vec2, sim::Dir)> {
        let f = self.follower.as_ref()?;
        let now = f.timeline.world().cycles.get(usize::from(p))?;
        let at = |c: &sim::Cycle| {
            Vec2::new(
                c.pos.x as f32 / sim::UNIT as f32,
                c.pos.y as f32 / sim::UNIT as f32,
            )
        };
        let b = at(now);
        let a = f.timeline.before(p).map_or(b, at);
        // A respawn jumps: no streak across the arena.
        let pos = if a.distance(b) > 2.0 {
            b
        } else {
            a.lerp(b, self.alpha())
        };
        Some((pos, now.dir))
    }

    pub fn name(&self, p: u16) -> &str {
        self.follower
            .as_ref()
            .and_then(|f| f.names.get(usize::from(p)))
            .map_or("?", String::as_str)
    }

    /// The player's own input: applied now, and sent. Not while the game is
    /// paused: the host would refuse it.
    pub fn input(&mut self, input: Input) {
        if self.paused() {
            return;
        }
        if let Input::Brake(b) = input {
            if b == self.braking {
                return;
            }
            self.braking = b;
        }
        let Some(f) = self.follower.as_mut() else {
            return;
        };
        if let (Some(s), Some(link)) = (f.local(input), self.link.as_mut().map(Conn::get)) {
            link.send(ClientMsg::Input(s));
        }
    }

    /// Leave politely (the host hears at once, not at a timeout).
    pub fn leave(&mut self) {
        if let Some(l) = self.link.as_mut().map(Conn::get) {
            l.send(ClientMsg::Leave);
        }
    }
}

/// Messages in, clock pings out.
pub fn receive(mut s: ResMut<Session>) {
    let s = &mut *s;
    if let Some(b) = s.browser.as_mut() {
        let found = b
            .poll()
            .into_iter()
            .find(|g| g.info.major == proto::PROTOCOL_MAJOR && !g.addrs.is_empty());
        if let Some(g) = found {
            s.link = Some(Conn::new(net::connect(
                g.addrs[0],
                g.info.fingerprint,
                &s.opts.name,
            )));
            s.browser = None;
        }
    }
    let Some(link) = s.link.as_mut().map(Conn::get) else {
        return;
    };
    let now = net::clock_us();
    // Quick pings until the clock settles, then ten a second.
    let every = if s.pings < 12 { 15_000 } else { 100_000 };
    if now.saturating_sub(s.last_ping) >= every {
        link.send(ClientMsg::Ping { sent_us: now });
        s.last_ping = now;
        s.pings += 1;
    }
    while let Some(ev) = link.try_recv() {
        match ev {
            LinkEvent::Connected { fingerprint } => {
                if fingerprint.is_some() {
                    s.fingerprint = fingerprint;
                }
            }
            LinkEvent::Pong {
                sent_us,
                host_us,
                recv_us,
            } => {
                if sent_us >= s.pings_from {
                    s.clock.sample(sent_us, host_us, recv_us);
                }
            }
            LinkEvent::Msg(m) => match m {
                ServerMsg::Welcome { host, tick_hz } => {
                    s.host_name = host;
                    s.clock = Clock::new(tick_hz);
                    s.pings = 0;
                    s.last_ping = 0;
                    if s.status == Status::Connecting {
                        s.status = Status::Lobby;
                    }
                }
                ServerMsg::Refused { reason } => s.status = Status::Closed(reason),
                ServerMsg::Lobby(l) => {
                    let resumed = s.lobby.as_ref().is_some_and(|o| o.paused) && !l.paused;
                    s.lobby = Some(l);
                    if resumed {
                        // The host's clock stood still while ours didn't:
                        // set ours again from fresh pings.
                        s.clock.reset();
                        s.pings = 0;
                        s.last_ping = 0;
                        s.pings_from = now + 1;
                    }
                }
                ServerMsg::Sync(sync) => {
                    // A keyframe or a new match: either way, keep numbering
                    // inputs past every one already sent, so none is taken
                    // for a copy of an earlier one and dropped by the host.
                    match s.follower.as_mut() {
                        Some(f) => f.resync(*sync),
                        None => s.follower = Some(Follower::new(*sync)),
                    }
                    let f = s.follower.as_ref().expect("just set");
                    info!(
                        "following the match from tick {} ({} riders)",
                        f.timeline.tick(),
                        f.names.len()
                    );
                    s.braking = f
                        .you
                        .and_then(|y| f.timeline.world().players.get(usize::from(y)))
                        .is_some_and(|p| p.braking);
                    s.autopilot = match (s.opts.autoplay, f.you) {
                        (true, Some(y)) => Some(ai::Bot::new(y, ai::Level::Hard, s.opts.seed)),
                        _ => None,
                    };
                    s.status = Status::Racing;
                }
                ServerMsg::Input(i) => {
                    if let Some(f) = s.follower.as_mut() {
                        f.relayed(i);
                    }
                }
                ServerMsg::Hash { tick, hash } => {
                    if let Some(f) = s.follower.as_mut() {
                        f.host_hash(tick, hash);
                    }
                }
                ServerMsg::Pong { .. } => {}
            },
            LinkEvent::Closed(why) => {
                s.status = Status::Closed(why);
                s.link = None;
                return;
            }
        }
    }
}

/// Run the match to the host's present; collect what happened. While the
/// host has paused the game, the world stands still where it is.
pub fn advance(mut s: ResMut<Session>) {
    let s = &mut *s;
    if s.paused() {
        s.events.clear();
        return;
    }
    let now = net::clock_us();
    if let Some(bot) = s.autopilot.as_mut()
        && let Some(f) = s.follower.as_mut()
        && let Some(i) = bot.think(f.timeline.world())
        && let Some(st) = f.local(i)
        && let Some(l) = s.link.as_mut().map(Conn::get)
    {
        l.send(ClientMsg::Input(st));
    }
    let Some(f) = s.follower.as_mut() else {
        return;
    };
    let desyncs = f.desyncs;
    f.advance(&s.clock, now);
    if f.desyncs > desyncs {
        warn!(
            "out of step with the host at tick {}: asking for a keyframe",
            f.timeline.tick()
        );
    }
    s.present = s
        .clock
        .host_tick(now)
        .map(|(t, part)| (t, part as f32 / 1_000_000.0));
    s.events = f.take_events();
    if f.lost && now.saturating_sub(s.last_ask) > 500_000 {
        s.last_ask = now;
        f.lost = false;
        info!(
            "lost the thread of the match at tick {}: asking for a keyframe",
            f.timeline.tick()
        );
        if let Some(l) = s.link.as_mut().map(Conn::get) {
            l.send(ClientMsg::WantKeyframe);
        }
    }
}
