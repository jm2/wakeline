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
use proto::{ClientMsg, Clock, Follower, Lobby, SeatToken, ServerMsg};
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

/// After a dropped connection: how long to keep trying to get back into
/// the match, and how long to wait between tries (µs). The host keeps the
/// rider until the match ends, but one that hasn't answered for this long
/// has likely gone.
const RETRY_FOR_US: u64 = 120_000_000;
const RETRY_EVERY_US: u64 = 2_000_000;
/// Places shown in a lobby, at most.
const LOBBY_MOST: usize = 128;
/// A keyframe further than this (in seconds) from where the clock puts the
/// host means the clock is wrong: it's set again.
const RESET_AFTER_S: u32 = 60;

/// Trying to get back into the match after the connection dropped: since
/// when (local µs), when to try next, and why it dropped.
#[derive(Clone, Debug)]
pub struct Retry {
    pub since: u64,
    next: u64,
    pub why: String,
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
    /// The host across the network, to connect to again if it's lost.
    remote: Option<SocketAddr>,
    /// The host's word for this player, from its welcome: shown again, it
    /// gets the player's rider back after a dropped connection.
    token: Option<SeatToken>,
    /// The connection dropped mid-match; trying to get back in.
    pub retry: Option<Retry>,
    /// On Android 17+, `ACCESS_LOCAL_NETWORK` has not yet been granted for this
    /// LAN session.
    pub local_net_denied: bool,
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
            remote: None,
            token: None,
            retry: None,
            local_net_denied: false,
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
                humans: u16::try_from(*humans).unwrap_or(u16::MAX),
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
                    if let Some(w) = &h.discovery_warning {
                        warn!("{w}");
                    }
                    s.link = Some(Conn::new(h.join_local(&opts.name)));
                    s.fingerprint = h.fingerprint;
                    s.reach = h.lan_addrs();
                    s.hosting = Some(h);
                }
                Err(e) => s.status = Status::Closed(format!("can't host: {e}")),
            },
            (None, Mode::Join { addr, pin }) => {
                s.link = Some(Conn::new(net::connect(*addr, *pin, &opts.name)));
                s.remote = Some(*addr);
                s.fingerprint = *pin;
            }
            (None, _) => match net::discovery::Browser::new() {
                Ok(b) => {
                    if let Some(w) = b.warning() {
                        warn!("{w}");
                    }
                    s.browser = Some(b);
                }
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

    /// This session uses the local network (hosting, browsing, or joining).
    #[cfg(target_os = "android")]
    pub fn uses_local_network(&self) -> bool {
        self.on_lan() || self.remote.is_some()
    }

    /// Re-announce a hosted LAN advert or re-probe a `--find` browser (for
    /// example after Android acquires its Wi-Fi multicast lock or receives
    /// local-network permission), and retry a pending remote join if it was
    /// blocked before permission was granted.
    pub fn refresh_lan(&mut self) {
        if let Some(h) = &self.hosting
            && matches!(self.opts.mode, Mode::Host { .. })
        {
            h.refresh_discovery();
        }
        if let Some(b) = &mut self.browser {
            b.refresh();
        }
        if matches!(self.status, Status::Connecting | Status::Closed(_))
            && let Some(addr) = self.remote
        {
            let pin = match self.opts.mode {
                Mode::Join { pin, .. } => pin,
                _ => self.fingerprint,
            };
            self.link = Some(Conn::new(net::connect(addr, pin, &self.opts.name)));
            self.status = Status::Connecting;
        }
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

    /// The world is held still: the host has paused the game, or the
    /// connection dropped and we're trying to get back in.
    pub fn held(&self) -> bool {
        self.paused() || self.retry.is_some()
    }

    /// How the player riding `p` is doing, for the standings: away after a
    /// dropped connection, or away with a bot riding for them.
    pub fn rider_note(&self, p: u16) -> Option<&'static str> {
        let seat = self
            .lobby
            .as_ref()?
            .seats
            .iter()
            .find(|s| s.rider == Some(p))?;
        match (seat.away, seat.stand_in) {
            (true, true) => Some("bot riding"),
            (true, false) => Some("away"),
            _ => None,
        }
    }

    /// The player's own input: applied now, and sent. Not while the world
    /// is held: the host would refuse it, or can't hear it.
    pub fn input(&mut self, input: Input) {
        if self.held() {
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
    s.poll(net::clock_us());
}

impl Session {
    /// Messages in, clock pings out, and the next try to get back in after
    /// a dropped connection; at `now` (local µs).
    pub fn poll(&mut self, now: u64) {
        if let Some(b) = self.browser.as_mut() {
            let found = b.poll().into_iter().find(|g| {
                g.info.major == proto::PROTOCOL_MAJOR && g.info.free > 0 && !g.addrs.is_empty()
            });
            if let Some(g) = found {
                // The first game found: mDNS isn't authenticated, so say
                // which one, to check against what its host shows.
                info!(
                    "joining {} at {} (certificate {})",
                    g.info.name,
                    g.addrs[0],
                    g.info.fingerprint.map_or("unknown".into(), |f| f.short())
                );
                self.link = Some(Conn::new(net::connect(
                    g.addrs[0],
                    g.info.fingerprint,
                    &self.opts.name,
                )));
                self.remote = Some(g.addrs[0]);
                self.fingerprint = g.info.fingerprint;
                self.browser = None;
            }
        }
        self.retry_now(now);
        let Some(link) = self.link.as_mut().map(Conn::get) else {
            return;
        };
        // Quick pings until the clock settles, then ten a second.
        let every = if self.pings < 12 { 15_000 } else { 100_000 };
        if now.saturating_sub(self.last_ping) >= every {
            link.send(ClientMsg::Ping { sent_us: now });
            self.last_ping = now;
            self.pings += 1;
        }
        let events: Vec<LinkEvent> = std::iter::from_fn(|| link.try_recv()).collect();
        for ev in events {
            self.handle(ev, now);
            if self.link.is_none() {
                break;
            }
        }
    }

    /// While trying to get back in: start the next try when it's due, or
    /// give up.
    fn retry_now(&mut self, now: u64) {
        if self.link.is_some() {
            return;
        }
        let (Some(r), Some(addr), Some(fp), Some(token)) = (
            self.retry.as_mut(),
            self.remote,
            self.fingerprint,
            self.token,
        ) else {
            return;
        };
        if now.saturating_sub(r.since) > RETRY_FOR_US {
            let why = format!("Lost the connection to the host ({}).", r.why);
            self.retry = None;
            self.status = Status::Closed(why);
        } else if now >= r.next {
            r.next = u64::MAX;
            self.link = Some(Conn::new(net::reconnect(addr, fp, &self.opts.name, token)));
        }
    }

    fn handle(&mut self, ev: LinkEvent, now: u64) {
        match ev {
            LinkEvent::Connected { fingerprint } => {
                if fingerprint.is_some() {
                    self.fingerprint = fingerprint;
                }
            }
            LinkEvent::Pong {
                sent_us,
                host_us,
                recv_us,
            } => {
                if sent_us >= self.pings_from {
                    self.clock.sample(sent_us, host_us, recv_us);
                }
            }
            LinkEvent::Msg(m) => match m {
                ServerMsg::Welcome {
                    host,
                    tick_hz,
                    token,
                } => {
                    self.token = Some(token);
                    if self.retry.take().is_some() {
                        info!("back in the match");
                    }
                    self.host_name = proto::clean_text(&host, 40);
                    self.clock = Clock::new(tick_hz);
                    self.pings = 0;
                    self.last_ping = 0;
                    if self.status == Status::Connecting {
                        self.status = Status::Lobby;
                    }
                }
                ServerMsg::Refused { reason } => {
                    self.retry = None;
                    self.status = Status::Closed(proto::clean_text(&reason, 160));
                }
                ServerMsg::Lobby(mut l) => {
                    // Names are shown as they read, and a lobby is only so
                    // long (a host offers 64 places at most).
                    l.seats.truncate(LOBBY_MOST);
                    for seat in &mut l.seats {
                        seat.name = proto::clean_text(&seat.name, proto::NAME_MOST + 4);
                    }
                    let resumed = self.lobby.as_ref().is_some_and(|o| o.paused) && !l.paused;
                    self.lobby = Some(l);
                    if resumed {
                        // The host's clock stood still while ours didn't:
                        // set ours again from fresh pings.
                        self.clock.reset();
                        self.pings = 0;
                        self.last_ping = 0;
                        self.pings_from = now + 1;
                    }
                }
                ServerMsg::Sync(mut sync) => {
                    // The host's clock started again from 0 between matches
                    // (it does after weeks: its tick count would wrap), or
                    // ours is far out some other way: set it again from
                    // fresh pings.
                    let hz = sync.world.rules.tick_hz.max(1);
                    let far = self.clock.host_tick(now).is_some_and(|(t, _)| {
                        t.abs_diff(sync.world.tick) > hz.saturating_mul(RESET_AFTER_S)
                    });
                    if far {
                        self.clock.reset();
                        self.pings = 0;
                        self.last_ping = 0;
                        self.pings_from = now + 1;
                    }
                    for n in &mut sync.names {
                        *n = proto::clean_text(n, proto::NAME_MOST + 4);
                    }
                    // A keyframe or a new match: either way, keep numbering
                    // inputs past every one already sent, so none is taken
                    // for a copy of an earlier one and dropped by the host.
                    let followed = match self.follower.as_mut() {
                        Some(f) => f.resync(*sync),
                        None => Follower::new(*sync).map(|f| self.follower = Some(f)),
                    };
                    if let Err(e) = followed {
                        warn!("the host sent a match that doesn't hang together: {e}");
                        self.retry = None;
                        self.link = None;
                        self.status =
                            Status::Closed("The host sent a match this game can't follow.".into());
                        return;
                    }
                    let f = self.follower.as_ref().expect("just set");
                    info!(
                        "following the match from tick {} ({} riders)",
                        f.timeline.tick(),
                        f.names.len()
                    );
                    self.braking = f
                        .you
                        .and_then(|y| f.timeline.world().players.get(usize::from(y)))
                        .is_some_and(|p| p.braking);
                    self.autopilot = match (self.opts.autoplay, f.you) {
                        (true, Some(y)) => Some(ai::Bot::new(y, ai::Level::Hard, self.opts.seed)),
                        _ => None,
                    };
                    self.status = Status::Racing;
                }
                ServerMsg::Input(i) => {
                    if let Some(f) = self.follower.as_mut() {
                        f.relayed(i);
                    }
                }
                ServerMsg::Hash { tick, hash } => {
                    if let Some(f) = self.follower.as_mut() {
                        f.host_hash(tick, hash);
                    }
                }
                ServerMsg::Pong { .. } => {}
            },
            LinkEvent::Closed(why) => {
                self.retry = None;
                self.link = None;
                // A refusal already said why.
                if !matches!(self.status, Status::Closed(_)) {
                    self.status = Status::Closed(proto::clean_text(&why, 160));
                }
            }
            // The network lost the host mid-match: try to get back in
            // (ADR 0011). Before a match there's nothing to get back to.
            LinkEvent::Lost(why) => {
                let why = proto::clean_text(&why, 160);
                self.link = None;
                let rejoin = self.status == Status::Racing
                    && self.token.is_some()
                    && self.remote.is_some()
                    && self.fingerprint.is_some();
                if !rejoin {
                    self.retry = None;
                    if !matches!(self.status, Status::Closed(_)) {
                        self.status = Status::Closed(why);
                    }
                    return;
                }
                if self.retry.is_none() {
                    warn!("lost the connection to the host ({why}): reconnecting");
                }
                let since = self.retry.as_ref().map_or(now, |r| r.since);
                self.retry = Some(Retry {
                    since,
                    next: now + RETRY_EVERY_US,
                    why,
                });
            }
        }
    }
}

/// Run the match to the host's present; collect what happened. While the
/// world is held (the host paused, or the connection dropped), it stands
/// still where it is.
pub fn advance(mut s: ResMut<Session>) {
    let s = &mut *s;
    if s.held() {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::UdpSocket;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    /// A UDP relay to a host, as a network that can drop out: while `cut`,
    /// nothing gets through either way.
    struct Relay {
        addr: SocketAddr,
        cut: Arc<AtomicBool>,
        stop: Arc<AtomicBool>,
    }

    impl Relay {
        fn new(host: SocketAddr) -> Relay {
            let front = UdpSocket::bind("127.0.0.1:0").unwrap();
            let back = UdpSocket::bind("127.0.0.1:0").unwrap();
            for s in [&front, &back] {
                s.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
            }
            let addr = front.local_addr().unwrap();
            let cut = Arc::new(AtomicBool::new(false));
            let stop = Arc::new(AtomicBool::new(false));
            let player = Arc::new(Mutex::new(None::<SocketAddr>));
            let pass = |from: UdpSocket, to: UdpSocket, outbound: bool| {
                let (cut, stop, player) = (cut.clone(), stop.clone(), player.clone());
                std::thread::spawn(move || {
                    let mut buf = [0u8; 65536];
                    while !stop.load(Relaxed) {
                        let Ok((n, sender)) = from.recv_from(&mut buf) else {
                            continue;
                        };
                        let dest = if outbound {
                            *player.lock().unwrap() = Some(sender);
                            Some(host)
                        } else {
                            *player.lock().unwrap()
                        };
                        if let Some(d) = dest
                            && !cut.load(Relaxed)
                        {
                            let _ = to.send_to(&buf[..n], d);
                        }
                    }
                });
            };
            pass(front.try_clone().unwrap(), back.try_clone().unwrap(), true);
            pass(back, front, false);
            Relay { addr, cut, stop }
        }
    }

    impl Drop for Relay {
        fn drop(&mut self) {
            self.stop.store(true, Relaxed);
        }
    }

    fn host() -> net::ServerHandle {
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
            ..net::ServerConfig::default()
        })
        .unwrap()
    }

    fn joining(addr: SocketAddr, pin: Option<Fingerprint>) -> Session {
        Session::start(Options {
            mode: Mode::Join { addr, pin },
            name: "Guest".into(),
            ..Options::backdrop(1)
        })
    }

    /// Polls with the real clock until `done`, or `secs` seconds.
    fn run(s: &mut Session, secs: u64, done: impl Fn(&Session) -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            s.poll(net::clock_us());
            if done(s) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    /// The network drops out mid-match for longer than QUIC waits: the
    /// link reports the host lost, the world holds still, and once the
    /// network is back the token gets the same rider back.
    #[test]
    fn a_dropped_connection_comes_back_to_the_same_rider() {
        let server = host();
        let _host = server.join_local("Host");
        let relay = Relay::new(server.addr.unwrap());
        let mut s = joining(relay.addr, server.fingerprint);
        assert!(run(&mut s, 10, |s| s.status == Status::Racing
            && s.you().is_some()));
        let rider = s.you();

        relay.cut.store(true, Relaxed);
        assert!(
            run(&mut s, 20, |s| s.retry.is_some()),
            "lost: {:?}",
            s.status
        );
        assert!(s.held());
        assert_eq!(s.status, Status::Racing);
        relay.cut.store(false, Relaxed);
        assert!(
            run(&mut s, 15, |s| s.retry.is_none()),
            "back in: {:?}",
            s.status
        );
        assert!(run(&mut s, 5, |s| s.you() == rider && !s.held()));
        assert_eq!(s.status, Status::Racing);
    }

    #[test]
    fn reconnecting_gives_up_once_the_host_is_long_gone() {
        let server = host();
        let host = server.join_local("Host");
        let mut s = joining(server.addr.unwrap(), server.fingerprint);
        assert!(run(&mut s, 10, |s| s.status == Status::Racing));
        drop(host);
        drop(server);
        let now = net::clock_us();
        s.handle(LinkEvent::Lost("timed out".into()), now);
        assert!(s.retry.is_some());
        // Two minutes on, with no way back in meanwhile: it stops trying.
        s.poll(now + RETRY_FOR_US + 1);
        assert!(s.retry.is_none());
        assert_eq!(
            s.status,
            Status::Closed("Lost the connection to the host (timed out).".into())
        );
    }

    #[test]
    fn a_lost_connection_before_a_match_just_closes() {
        let mut s = Session::empty(Options::backdrop(1));
        s.handle(LinkEvent::Lost("no answer".into()), 0);
        assert_eq!(s.status, Status::Closed("no answer".into()));
        assert!(s.retry.is_none());
    }
}
