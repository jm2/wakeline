// SPDX-License-Identifier: GPL-3.0-or-later
//! The authoritative server, as a library (ADR 0004).
//!
//! A hosting client starts it with [`start`] and joins its own game with
//! [`ServerHandle::join_local`], through the same input path as remote
//! players. The headless `wakeline-server` binary runs the same code.
//!
//! The game loop has its own thread. It sleeps until the next tick or the
//! next message, whichever comes first, so an input is ruled on and relayed
//! the moment it arrives, not at the next tick. QUIC connections run on a
//! small tokio runtime, which also answers clock pings directly.
//!
//! Ticks follow the [`GameClock`], which stands still while the host has
//! paused the game ([`ServerHandle::set_paused`]).

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use proto::{
    ClientMsg, HASH_EVERY, Lobby, SeatToken, SeatView, ServerMsg, Stamped, Sync, Timeline,
};
use sim::{Input, Phase, Ruleset, Tick, World};

use crate::discovery::{self, GameInfo};
use crate::link::{Link, LinkEvent};
use crate::tls::{self, Fingerprint};

/// Everything a client is sent.
#[derive(Clone, Debug)]
pub enum Downlink {
    /// Reliable and ordered.
    Msg(ServerMsg),
    /// Reliable and ordered, and also sent ahead as a datagram (inputs).
    Fast(ServerMsg),
}

// ---------- limits (ADR 0013) ----------

/// Messages waiting to go to one client. A client that falls this far
/// behind is reading slower than the game goes, or not at all: its
/// connection is closed rather than its backlog kept.
const DOWNLINK_MOST: usize = 4096;
/// Messages from the network waiting for the game's thread. Past this,
/// input datagrams are dropped (their stream copies still come) and the
/// streams wait.
const INBOUND_MOST: usize = 8192;
/// What one connection may send the game: a bucket of this many messages
/// that refills at this many a second. Each input comes twice (datagram
/// and stream), so this is some 60 inputs a second, past what fingers or
/// bots press.
const SEND_BURST: u32 = 120;
const SEND_RATE: u32 = 120;
/// The soonest one connection gets another keyframe.
const KEYFRAME_EVERY: Duration = Duration::from_millis(250);
/// Connections at once, all told and from one address (joined or not:
/// the game takes 64 players).
const CONNS_MOST: usize = 128;
const CONNS_PER_ADDR: usize = 8;
/// From a connection opening to its hello.
const HELLO_WITHIN: Duration = Duration::from_secs(5);
/// Input numbers above this are refused: a client counts up from 0 and
/// never gets near, and the top ones are the host's own.
const SEQ_MOST: u32 = 1 << 31;
/// Past this many ticks of the game's clock, it starts again from 0 at the
/// next chance (between matches), long before the tick count would wrap.
const REBASE_TICKS: u128 = 1 << 31;

pub(crate) enum Outbox {
    Local(mpsc::Sender<LinkEvent>),
    Remote {
        tx: tokio::sync::mpsc::Sender<Downlink>,
        conn: quinn::Connection,
        /// A keyframe for this client is queued and not yet sent.
        keyframe: Arc<AtomicBool>,
    },
}

impl Outbox {
    fn send(&self, d: Downlink) {
        // A closed outbox just means the client has gone; the loop hears
        // about that separately.
        match self {
            Outbox::Local(tx) => {
                let (Downlink::Msg(m) | Downlink::Fast(m)) = d;
                let _ = tx.send(LinkEvent::Msg(m));
            }
            Outbox::Remote { tx, conn, keyframe } => {
                if matches!(d, Downlink::Msg(ServerMsg::Sync(_))) {
                    keyframe.store(true, Ordering::Relaxed);
                }
                if let Err(tokio::sync::mpsc::error::TrySendError::Full(_)) = tx.try_send(d) {
                    // Hears about it as a dropped connection.
                    conn.close(CLOSE_BEHIND, b"too far behind");
                }
            }
        }
    }

    /// A keyframe is on its way already.
    fn keyframe_queued(&self) -> bool {
        match self {
            Outbox::Local(_) => false,
            Outbox::Remote { keyframe, .. } => keyframe.load(Ordering::Relaxed),
        }
    }
}

/// QUIC close codes.
const CLOSE_BEHIND: quinn::VarInt = quinn::VarInt::from_u32(2);

/// The way into the game's thread, counting what waits there.
#[derive(Clone)]
pub(crate) struct ToGame {
    tx: mpsc::Sender<Inbound>,
    waiting: Arc<AtomicUsize>,
}

impl ToGame {
    fn new() -> (ToGame, mpsc::Receiver<Inbound>, Arc<AtomicUsize>) {
        let (tx, rx) = mpsc::channel();
        let waiting = Arc::new(AtomicUsize::new(0));
        (
            ToGame {
                tx,
                waiting: waiting.clone(),
            },
            rx,
            waiting,
        )
    }

    /// False once the game has ended.
    fn send(&self, m: Inbound) -> bool {
        self.waiting.fetch_add(1, Ordering::Relaxed);
        let ok = self.tx.send(m).is_ok();
        if !ok {
            self.waiting.fetch_sub(1, Ordering::Relaxed);
        }
        ok
    }

    /// The game's thread has this much to get through.
    fn behind(&self) -> bool {
        self.waiting.load(Ordering::Relaxed) >= INBOUND_MOST
    }
}

pub(crate) enum Inbound {
    Join {
        conn: u64,
        major: u16,
        name: String,
        resume: Option<SeatToken>,
        /// Where a remote player connects from; None in the host's process.
        ip: Option<IpAddr>,
        out: Outbox,
    },
    Msg {
        conn: u64,
        msg: ClientMsg,
    },
    Gone {
        conn: u64,
    },
    /// The host pauses or resumes the game.
    Pause(bool),
    /// Re-announce the LAN advert (e.g. after Android acquires the multicast
    /// lock or receives local-network permission).
    RefreshAdvert,
}

/// The game's clock: time since the server started, less the time it has
/// spent paused. Ticks, countdowns and the clock pings that clients set
/// theirs by all read it, so a pause stops all of them at once, and play
/// resumes where it stopped rather than catching up.
pub(crate) struct GameClock {
    epoch: Instant,
    /// Microseconds spent paused so far, and when the current pause began
    /// (in microseconds since `epoch`).
    state: Mutex<(u64, Option<u64>)>,
}

impl GameClock {
    fn new() -> GameClock {
        GameClock {
            epoch: Instant::now(),
            state: Mutex::new((0, None)),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, (u64, Option<u64>)> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The game's time, in microseconds.
    pub(crate) fn now_us(&self) -> u64 {
        let real = self.epoch.elapsed().as_micros() as u64;
        let (lost, since) = *self.state();
        since.unwrap_or(real) - lost
    }

    /// Set the clock back by `us` (no more than it reads).
    fn rebase(&self, us: u64) {
        self.state().0 += us;
    }

    /// Stop or restart the clock; false if it already was.
    fn set_paused(&self, paused: bool) -> bool {
        let real = self.epoch.elapsed().as_micros() as u64;
        let mut st = self.state();
        match (paused, st.1) {
            (true, None) => st.1 = Some(real),
            (false, Some(t)) => *st = (st.0 + (real - t), None),
            _ => return false,
        }
        true
    }
}

#[derive(Clone, Debug)]
pub struct ServerConfig {
    /// Shown to joiners and on the LAN.
    pub name: String,
    pub rules: Ruleset,
    /// The arena side for up to four riders; more riders get more room.
    pub arena: u32,
    /// People to wait for before the first match (the host counts).
    pub humans: u16,
    /// Bot riders, by level.
    pub bots: Vec<ai::Level>,
    /// Most riders in a match; later arrivals watch.
    pub max_riders: u16,
    /// People ride (false: everyone connected only watches the bots, as
    /// the menu's backdrop does).
    pub seat_people: bool,
    pub seed: u64,
    /// Where to listen for QUIC; None for a local-only game.
    pub bind: Option<SocketAddr>,
    /// Advertise on the LAN over mDNS.
    pub advertise: bool,
    /// Seats the host's own players will take (with
    /// [`ServerHandle::join_local`]), so the advert doesn't offer them.
    pub reserved_seats: u16,
    /// How late an input may be stamped and still count where it was made
    /// (the rest are pulled forward): lag compensation.
    pub window_ms: u32,
    /// From everyone being there to the first countdown.
    pub start_delay_ms: u32,
    /// From a match ending to the next one's countdown.
    pub rematch_ms: u32,
    /// How long a rider whose player's connection dropped mid-match waits
    /// before a bot rides it for them (ADR 0011). A cycle nobody steers
    /// crashes within seconds, and a dropped connection is only noticed
    /// once it has been silent for a while, so by default at once.
    pub grace_ms: u32,
    /// Whether a bot rides for a dropped player until they come back.
    /// Without it, their rider goes straight on, unsteered.
    pub stand_in: bool,
}

impl Default for ServerConfig {
    fn default() -> Self {
        ServerConfig {
            name: "Wakeline game".into(),
            rules: Ruleset::default(),
            arena: Ruleset::default().arena,
            humans: 1,
            bots: vec![ai::Level::Normal],
            max_riders: 16,
            seat_people: true,
            seed: 1,
            bind: None,
            advertise: false,
            reserved_seats: 0,
            window_ms: 150,
            start_delay_ms: 1500,
            rematch_ms: 8000,
            grace_ms: 0,
            stand_in: true,
        }
    }
}

pub struct ServerHandle {
    inbound: ToGame,
    ids: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    net_stop: Option<tokio::sync::oneshot::Sender<()>>,
    game: Option<JoinHandle<()>>,
    net: Option<JoinHandle<()>>,
    _firewall: Option<discovery::FirewallNudge>,
    clock: Arc<GameClock>,
    pub addr: Option<SocketAddr>,
    pub fingerprint: Option<Fingerprint>,
    /// Non-fatal LAN discovery warning when advertising failed or degraded.
    pub discovery_warning: Option<String>,
    discovery_blocked: Arc<AtomicBool>,
}

/// Start a server: the game loop, and the QUIC listener if `bind` is set.
pub fn start(cfg: ServerConfig) -> Result<ServerHandle, String> {
    let (tx, rx, waiting) = ToGame::new();
    let ids = Arc::new(AtomicU64::new(1));
    let stop = Arc::new(AtomicBool::new(false));
    let clock = Arc::new(GameClock::new());
    let (mut addr, mut fingerprint, mut net, mut net_stop, mut firewall) =
        (None, None, None, None, None);
    if let Some(bind) = cfg.bind {
        if !bind.ip().is_loopback() {
            let nudge_port = if bind.port() != 0 {
                bind.port()
            } else {
                crate::DEFAULT_PORT
            };
            firewall = Some(discovery::FirewallNudge::start(nudge_port));
        }
        let (qcfg, fp) = tls::server_config()?;
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        let (itx, iids, iclock) = (tx.clone(), ids.clone(), clock.clone());
        net = Some(
            std::thread::Builder::new()
                .name("wakeline-net".into())
                .spawn(move || run_network(bind, qcfg, itx, iids, iclock, stop_rx, ready_tx))
                .map_err(|e| e.to_string())?,
        );
        addr = Some(
            ready_rx
                .recv()
                .map_err(|_| "network thread failed".to_string())??,
        );
        fingerprint = Some(fp);
        net_stop = Some(stop_tx);
    }
    let (advert, discovery_warning, advert_start_blocked) = match (cfg.advertise, addr) {
        (true, Some(a)) => {
            let info = GameInfo {
                name: cfg.name.clone(),
                major: proto::PROTOCOL_MAJOR,
                ruleset: cfg.rules.mode.key().into(),
                free: cfg.max_riders.saturating_sub(cfg.reserved_seats),
                seats: cfg.max_riders,
                fingerprint,
            };
            match discovery::advertise(&info, a.port()) {
                Ok(ad) => {
                    let warn = ad.warning().map(str::to_string);
                    (Some(ad), warn, false)
                }
                Err(e) => (
                    None,
                    Some(format!("LAN discovery couldn't start: {e}")),
                    e.permission_blocked(),
                ),
            }
        }
        _ => (None, None, false),
    };
    let discovery_blocked = Arc::new(AtomicBool::new(
        advert_start_blocked
            || advert
                .as_ref()
                .is_some_and(discovery::Advert::permission_blocked),
    ));
    let blocked_t = discovery_blocked.clone();
    let advert_port = addr.map(|a| a.port());
    let (s, gclock) = (stop.clone(), clock.clone());
    let game = std::thread::Builder::new()
        .name("wakeline-game".into())
        .spawn(move || {
            Game::new(
                cfg,
                gclock,
                advert,
                advert_port,
                fingerprint,
                advert_start_blocked,
                blocked_t,
            )
            .run(rx, &waiting, s)
        })
        .map_err(|e| e.to_string())?;
    Ok(ServerHandle {
        inbound: tx,
        ids,
        stop,
        net_stop,
        game: Some(game),
        net,
        _firewall: firewall,
        clock,
        addr,
        fingerprint,
        discovery_warning,
        discovery_blocked,
    })
}

impl ServerHandle {
    /// Join this server's game from the same process.
    pub fn join_local(&self, name: &str) -> LocalLink {
        let conn = self.ids.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        self.inbound.send(Inbound::Join {
            conn,
            major: proto::PROTOCOL_MAJOR,
            name: name.to_string(),
            resume: None,
            ip: None,
            out: Outbox::Local(tx.clone()),
        });
        LocalLink {
            conn,
            inbound: self.inbound.clone(),
            rx,
            own: tx,
            clock: self.clock.clone(),
        }
    }

    /// Pause or resume the game for everyone, as the host's app does while
    /// a phone has it in the background: the game's clock stands still, so
    /// no ticks pass and every countdown waits, and inputs are refused.
    pub fn set_paused(&self, paused: bool) {
        self.inbound.send(Inbound::Pause(paused));
    }

    /// Re-announce the LAN advert (e.g. after Android acquires its Wi-Fi
    /// multicast lock or receives local-network permission).
    pub fn refresh_discovery(&self) {
        self.inbound.send(Inbound::RefreshAdvert);
    }

    /// Whether the OS appears to be blocking LAN discovery while hosting.
    pub fn discovery_blocked(&self) -> bool {
        self.discovery_blocked.load(Ordering::Relaxed)
    }

    /// Where others on the LAN can join this game, best first: the
    /// machine's LAN addresses matching the listener's address family when
    /// listening on a wildcard address.
    pub fn lan_addrs(&self) -> Vec<SocketAddr> {
        match self.addr {
            Some(a) if a.ip().is_unspecified() => crate::discovery::lan_addrs()
                .into_iter()
                .filter(|ip| !a.is_ipv4() || ip.is_ipv4())
                .map(|ip| SocketAddr::new(ip, a.port()))
                .collect(),
            Some(a) => vec![a],
            None => Vec::new(),
        }
    }

    /// The game loop has ended.
    pub fn finished(&self) -> bool {
        self.game.as_ref().is_none_or(|g| g.is_finished())
    }
}

impl Drop for ServerHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(s) = self.net_stop.take() {
            let _ = s.send(());
        }
        if let Some(g) = self.game.take() {
            let _ = g.join();
        }
        if let Some(n) = self.net.take() {
            let _ = n.join();
        }
    }
}

/// A player in the hosting process: no network, same messages.
pub struct LocalLink {
    conn: u64,
    inbound: ToGame,
    rx: mpsc::Receiver<LinkEvent>,
    own: mpsc::Sender<LinkEvent>,
    clock: Arc<GameClock>,
}

impl Link for LocalLink {
    fn send(&mut self, msg: ClientMsg) {
        if let ClientMsg::Ping { sent_us } = msg {
            let host_us = self.clock.now_us();
            let _ = self.own.send(LinkEvent::Pong {
                sent_us,
                host_us,
                recv_us: crate::clock_us(),
            });
            return;
        }
        if !self.inbound.send(Inbound::Msg {
            conn: self.conn,
            msg,
        }) {
            let _ = self
                .own
                .send(LinkEvent::Closed("the game has ended".into()));
        }
    }
    fn try_recv(&mut self) -> Option<LinkEvent> {
        self.rx.try_recv().ok()
    }
}

impl Drop for LocalLink {
    fn drop(&mut self) {
        self.inbound.send(Inbound::Gone { conn: self.conn });
    }
}

// ---------- the game loop ----------

struct Conn {
    name: String,
    out: Outbox,
    /// The rider this connection plays in the current match.
    rider: Option<u16>,
    /// Shows that a later connection is the same player (ADR 0012).
    token: SeatToken,
    ip: Option<IpAddr>,
    /// When this connection was last sent a keyframe it asked for.
    keyframe_at: Option<Instant>,
}

struct Rider {
    name: String,
    conn: Option<u64>,
    /// The player's token: None for bots, and for a player who left on
    /// purpose (they're out for the rest of the match).
    token: Option<SeatToken>,
    /// When the player's connection dropped, while they're away.
    away_since: Option<Instant>,
    /// Where the player last connected from.
    ip: Option<IpAddr>,
    /// A bot seat's bot, or a bot riding for a player who's away.
    bot: Option<ai::Bot>,
    /// Input numbers already counted (copies come by datagram and stream).
    seen: BTreeSet<u32>,
    /// The bot's next input number.
    next_seq: u32,
}

impl Rider {
    /// Past every input number this rider has used, by its player or by
    /// a bot (`u32::MAX` is the host's own, for retiring).
    fn next_number(&self) -> u32 {
        let player = self.seen.range(..u32::MAX).next_back().map_or(0, |s| s + 1);
        player.max(self.next_seq)
    }
}

/// A fresh random seat token, from the same source as the TLS keys; None
/// if there's no randomness to be had (never expected).
fn new_token() -> Option<SeatToken> {
    let mut t = [0u8; 16];
    rustls::crypto::aws_lc_rs::default_provider()
        .secure_random
        .fill(&mut t)
        .ok()?;
    Some(t)
}

/// Tokens a game remembers, so a player can come back to it.
const KNOWN_TOKENS: usize = 4096;

enum Stage {
    /// Waiting for players; the match starts at `starts_at` once decided.
    Lobby { starts_at: Option<Tick> },
    Match {
        timeline: Box<Timeline>,
        riders: Vec<Rider>,
        last_hash: Tick,
        /// When a decided match gives way to the next.
        ends_at: Option<Tick>,
    },
}

struct Game {
    cfg: ServerConfig,
    clock: Arc<GameClock>,
    /// When the current pause began, in real time.
    paused_at: Option<Instant>,
    conns: BTreeMap<u64, Conn>,
    stage: Stage,
    advert: Option<discovery::Advert>,
    advert_port: Option<u16>,
    advert_retry: Option<(Instant, u8)>,
    advert_blocked: bool,
    discovery_blocked: Arc<AtomicBool>,
    fingerprint: Option<Fingerprint>,
    matches: u64,
    /// Every token this game has given out (the latest [`KNOWN_TOKENS`]).
    known: VecDeque<SeatToken>,
}

impl Game {
    fn new(
        cfg: ServerConfig,
        clock: Arc<GameClock>,
        advert: Option<discovery::Advert>,
        advert_port: Option<u16>,
        fingerprint: Option<Fingerprint>,
        advert_blocked: bool,
        discovery_blocked: Arc<AtomicBool>,
    ) -> Game {
        let starts_at = (cfg.humans == 0).then_some(0);
        Game {
            cfg,
            clock,
            paused_at: None,
            conns: BTreeMap::new(),
            stage: Stage::Lobby { starts_at },
            advert,
            advert_port,
            advert_retry: None,
            advert_blocked,
            discovery_blocked,
            fingerprint,
            matches: 0,
            known: VecDeque::new(),
        }
    }

    fn hz(&self) -> u32 {
        self.cfg.rules.tick_hz
    }

    fn now_us(&self) -> u64 {
        self.clock.now_us()
    }

    fn now_tick(&self) -> Tick {
        proto::us_to_tick(self.now_us(), self.hz())
    }

    fn ms_to_ticks(&self, ms: u32) -> Tick {
        (u64::from(ms) * u64::from(self.hz()) / 1000) as Tick
    }

    fn run(mut self, rx: mpsc::Receiver<Inbound>, waiting: &AtomicUsize, stop: Arc<AtomicBool>) {
        let hz = u64::from(self.hz().max(1));
        while !stop.load(Ordering::Relaxed) {
            // Sleep until the next tick boundary, or a message. While
            // paused there's no next tick, only messages.
            let us = self.now_us();
            let next = (us * hz / 1_000_000 + 1) * 1_000_000 / hz;
            let wait = if self.paused_at.is_some() {
                Duration::from_millis(50)
            } else {
                Duration::from_micros(next.saturating_sub(us).max(50))
            };
            match rx.recv_timeout(wait) {
                Ok(m) => {
                    // Rule on inputs against the present, not where the
                    // match was when this thread last ran: a starved host
                    // would otherwise move them into the sender's past.
                    self.advance();
                    waiting.fetch_sub(1, Ordering::Relaxed);
                    self.handle(m);
                    while let Ok(m) = rx.try_recv() {
                        waiting.fetch_sub(1, Ordering::Relaxed);
                        self.handle(m);
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            self.stand_in_for_the_away();
            self.retry_advert();
            self.discovery_blocked.store(
                self.advert_blocked
                    || self
                        .advert
                        .as_ref()
                        .is_some_and(discovery::Advert::permission_blocked),
                Ordering::Relaxed,
            );
            self.advance();
        }
    }

    fn handle(&mut self, m: Inbound) {
        match m {
            Inbound::Join {
                conn,
                major,
                name,
                resume,
                ip,
                out,
            } => self.join(conn, major, name, resume, ip, out),
            Inbound::Gone { conn } => self.leave(conn, false),
            Inbound::Msg { conn, msg } => match msg {
                ClientMsg::Input(s) => self.input(conn, s),
                ClientMsg::WantKeyframe => self.want_keyframe(conn),
                ClientMsg::Leave => self.leave(conn, true),
                ClientMsg::Hello { .. } | ClientMsg::Ping { .. } => {}
            },
            Inbound::Pause(p) => {
                if self.clock.set_paused(p) {
                    self.paused_at = p.then(Instant::now);
                    self.broadcast_lobby();
                }
            }
            Inbound::RefreshAdvert => self.refresh_advert(0),
        }
    }

    fn retry_advert(&mut self) {
        if let Some((at, attempt)) = self.advert_retry
            && Instant::now() >= at
        {
            self.advert_retry = None;
            if self.advert.is_none() {
                self.refresh_advert(attempt);
            }
        }
    }

    fn refresh_advert(&mut self, attempt: u8) {
        const MAX_RETRIES: u8 = 5;
        if !self.cfg.advertise {
            self.advert_retry = None;
            return;
        }
        let Some(port) = self.advert_port else {
            self.advert_retry = None;
            return;
        };
        let people = self.conns.len() as u16;
        let open = self
            .cfg
            .max_riders
            .saturating_sub(people + self.cfg.bots.len() as u16);
        if open == 0 {
            self.advert_retry = None;
            return;
        }
        // Drop first so any mDNS daemon or UDP responder started before
        // Android granted ACCESS_LOCAL_NETWORK / MulticastLock releases its
        // sockets and re-joins multicast cleanly.
        self.advert = None;
        let info = GameInfo {
            name: self.cfg.name.clone(),
            major: proto::PROTOCOL_MAJOR,
            ruleset: self.cfg.rules.mode.key().into(),
            free: open,
            seats: self.cfg.max_riders,
            fingerprint: self.fingerprint,
        };
        match discovery::advertise(&info, port) {
            Ok(ad) => {
                self.advert = Some(ad);
                self.advert_retry = None;
                self.advert_blocked = false;
            }
            Err(e) if attempt < MAX_RETRIES => {
                self.advert_blocked = e.permission_blocked();
                let delay = Duration::from_secs(1 << attempt);
                self.advert_retry = Some((Instant::now() + delay, attempt + 1));
            }
            Err(e) => {
                self.advert_blocked = e.permission_blocked();
                self.advert_retry = None;
            }
        }
    }

    /// A token this game gave out: one it remembers, or one a player or a
    /// rider in this match holds (so no number of strangers coming and
    /// going can make it forget those).
    fn knows(&self, t: SeatToken) -> bool {
        self.known.contains(&t)
            || self.conns.values().any(|c| c.token == t)
            || matches!(&self.stage, Stage::Match { riders, .. }
                if riders.iter().any(|r| r.token == Some(t)))
    }

    fn join(
        &mut self,
        conn: u64,
        major: u16,
        name: String,
        resume: Option<SeatToken>,
        ip: Option<IpAddr>,
        out: Outbox,
    ) {
        if major != proto::PROTOCOL_MAJOR {
            out.send(Downlink::Msg(ServerMsg::Refused {
                reason: format!(
                    "update required: this game needs protocol {}, you have {major}",
                    proto::PROTOCOL_MAJOR
                ),
            }));
            return;
        }
        // A token this game never gave out belongs to another game (one
        // that has ended, on the same address): it gets no place here.
        if resume.is_some_and(|t| !self.knows(t)) {
            out.send(Downlink::Msg(ServerMsg::Refused {
                reason: "That game has ended.".into(),
            }));
            return;
        }
        // The same player on a connection this one replaces (a phone that
        // changed networks before the old one was noticed gone).
        let stale = resume.and_then(|t| {
            self.conns
                .iter()
                .find(|(_, c)| c.token == t)
                .map(|(&id, _)| id)
        });
        if self.conns.len() - usize::from(stale.is_some()) >= 64 {
            out.send(Downlink::Msg(ServerMsg::Refused {
                reason: "this game is full".into(),
            }));
            return;
        }
        if let Some(c) = stale.and_then(|id| self.conns.remove(&id)) {
            c.out.send(Downlink::Msg(ServerMsg::Refused {
                reason: "You joined this game again from elsewhere.".into(),
            }));
        }
        // As asked for, and as no one else here has it.
        let asked = clean_name(&name, std::iter::empty());
        let mut name = clean_name(&name, self.conns.values().map(|c| c.name.as_str()));
        let Some(token) = resume.or_else(new_token) else {
            out.send(Downlink::Msg(ServerMsg::Refused {
                reason: "The host can't make a seat for you.".into(),
            }));
            return;
        };
        if resume.is_none() {
            self.known.push_back(token);
            if self.known.len() > KNOWN_TOKENS {
                self.known.pop_front();
            }
        }
        out.send(Downlink::Msg(ServerMsg::Welcome {
            host: self.cfg.name.clone(),
            tick_hz: self.hz(),
            token,
        }));
        let rider = self.take_back(conn, resume, &asked, ip, token);
        if rider.is_some() && resume.is_none() {
            // Back by name: under it, even if someone else took it meanwhile.
            name = asked;
        }
        self.conns.insert(
            conn,
            Conn {
                name,
                out,
                rider,
                token,
                ip,
                keyframe_at: None,
            },
        );
        if matches!(self.stage, Stage::Match { .. }) {
            self.send_sync(conn);
        }
        self.check_start();
        self.broadcast_lobby();
    }

    /// A rider in this match kept for a player who's back: found by their
    /// token, or else (an app that restarted) by name, if it's away and
    /// they're back at the address they left from.
    fn take_back(
        &mut self,
        conn: u64,
        resume: Option<SeatToken>,
        name: &str,
        ip: Option<IpAddr>,
        token: SeatToken,
    ) -> Option<u16> {
        let Stage::Match { riders, .. } = &mut self.stage else {
            return None;
        };
        let p = riders.iter().position(|r| match resume {
            Some(t) => r.token == Some(t),
            None => r.token.is_some() && r.conn.is_none() && r.name == name && r.ip == ip,
        })?;
        let r = &mut riders[p];
        r.conn = Some(conn);
        r.token = Some(token);
        r.ip = ip;
        r.away_since = None;
        if r.bot.take().is_some() {
            // Carry on numbering past the bot's inputs.
            r.next_seq = r.next_number();
        }
        Some(p as u16)
    }

    /// A connection has gone: on purpose (`Leave`) or not (dropped).
    fn leave(&mut self, conn: u64, on_purpose: bool) {
        let Some(c) = self.conns.remove(&conn) else {
            return;
        };
        let mut retire = None;
        if let (
            Some(p),
            Stage::Match {
                riders, timeline, ..
            },
        ) = (c.rider, &mut self.stage)
        {
            let r = &mut riders[usize::from(p)];
            r.conn = None;
            if on_purpose {
                // Out for the rest of the match, with no coming back to it.
                r.token = None;
                retire = Some(Stamped {
                    tick: timeline.tick(),
                    player: p,
                    seq: u32::MAX,
                    input: Input::Retire,
                });
            } else {
                // Kept for them to come back to (ADR 0011).
                r.away_since = Some(Instant::now());
            }
        }
        if let Some(s) = retire {
            self.rule_and_relay(s);
        }
        self.check_start();
        self.broadcast_lobby();
    }

    /// A bot rides for each player who has been away for the grace period,
    /// until they're back.
    fn stand_in_for_the_away(&mut self) {
        if !self.cfg.stand_in {
            return;
        }
        let grace = Duration::from_millis(u64::from(self.cfg.grace_ms));
        let seed = self.cfg.seed.wrapping_add(self.matches);
        let Stage::Match {
            riders, timeline, ..
        } = &mut self.stage
        else {
            return;
        };
        let mut changed = false;
        for (p, r) in riders.iter_mut().enumerate() {
            let due = r.token.is_some()
                && r.bot.is_none()
                && r.away_since.is_some_and(|t| t.elapsed() >= grace)
                && timeline.world().players.get(p).is_some_and(|x| x.active);
            if due {
                r.next_seq = r.next_number();
                r.bot = Some(ai::Bot::new(
                    p as u16,
                    ai::Level::Normal,
                    seed ^ 0x57a4d ^ p as u64,
                ));
                changed = true;
            }
        }
        if changed {
            self.broadcast_lobby();
        }
    }

    /// In the lobby: once enough people are here, set the start.
    fn check_start(&mut self) {
        let now = self.now_tick();
        let delay = self.ms_to_ticks(self.cfg.start_delay_ms);
        let humans = self.conns.len() as u16;
        if let Stage::Lobby { starts_at } = &mut self.stage {
            let ready = humans >= self.cfg.humans;
            if ready && starts_at.is_none() {
                *starts_at = Some(now + delay);
            } else if !ready && self.cfg.humans > 0 {
                *starts_at = None;
            }
        }
    }

    fn input(&mut self, conn: u64, s: Stamped) {
        let Some(rider) = self.conns.get(&conn).and_then(|c| c.rider) else {
            return;
        };
        if s.seq >= SEQ_MOST {
            return;
        }
        // While paused, only inputs that were on their way when the pause
        // began still count (at the tick it stopped at). Later ones are
        // refused, so nobody can line up moves while the world stands
        // still; a client that sends one anyway has its world corrected by
        // a keyframe.
        let window = Duration::from_millis(u64::from(self.cfg.window_ms));
        if self.paused_at.is_some_and(|t| t.elapsed() > window) {
            return;
        }
        self.rule_and_relay(Stamped { player: rider, ..s });
    }

    /// Settle an input's tick, apply it, and tell everyone.
    fn rule_and_relay(&mut self, s: Stamped) {
        let window = self.ms_to_ticks(self.cfg.window_ms);
        let Stage::Match {
            timeline, riders, ..
        } = &mut self.stage
        else {
            return;
        };
        let Some(r) = riders.get_mut(usize::from(s.player)) else {
            return;
        };
        if !r.seen.insert(s.seq) {
            return;
        }
        if r.seen.len() > 4096 {
            let low = *r.seen.iter().next().expect("not empty");
            r.seen.remove(&low);
        }
        let s = Stamped {
            tick: timeline.accept(s.tick, window),
            ..s
        };
        if timeline.insert(s).is_ok() {
            let m = ServerMsg::Input(s);
            for c in self.conns.values() {
                c.out.send(Downlink::Fast(m.clone()));
            }
        }
    }

    /// Run the match (or the lobby clock) up to the present.
    fn advance(&mut self) {
        let now = self.now_tick();
        match &mut self.stage {
            Stage::Lobby { starts_at } => {
                if starts_at.is_some_and(|t| now >= t) {
                    self.start_match();
                } else if starts_at.is_none() {
                    self.rebase_if_due();
                }
            }
            Stage::Match { .. } => self.run_match(now),
        }
    }

    fn run_match(&mut self, now: Tick) {
        let window = self.ms_to_ticks(self.cfg.window_ms);
        let rematch = self.ms_to_ticks(self.cfg.rematch_ms);
        let Stage::Match {
            timeline,
            riders,
            last_hash,
            ends_at,
        } = &mut self.stage
        else {
            return;
        };
        // Tick by tick, so bots look at every moment they're due to.
        let mut made = Vec::new();
        while timeline.tick() < now {
            for (p, r) in riders.iter_mut().enumerate() {
                if let Some(bot) = r.bot.as_mut()
                    && let Some(input) = bot.think(timeline.world())
                {
                    let s = Stamped {
                        tick: timeline.tick(),
                        player: p as u16,
                        seq: r.next_seq,
                        input,
                    };
                    r.next_seq = r.next_seq.wrapping_add(1);
                    if timeline.insert(s).is_ok() {
                        made.push(s);
                    }
                }
            }
            let t = timeline.tick() + 1;
            timeline.advance_to(t);
        }
        let _ = timeline.take_events();
        // Hashes of ticks no input can reach any more.
        let settled = now.saturating_sub(window + 1);
        let h_tick = settled / HASH_EVERY * HASH_EVERY;
        let hash = (h_tick > *last_hash)
            .then(|| timeline.hash_at(h_tick))
            .flatten();
        if hash.is_some() {
            *last_hash = h_tick;
        }
        let done = matches!(timeline.world().phase, Phase::Done { .. });
        if done && ends_at.is_none() {
            *ends_at = Some(now + rematch);
        }
        let next = ends_at.is_some_and(|t| now >= t);
        for s in made {
            let m = ServerMsg::Input(s);
            for c in self.conns.values() {
                c.out.send(Downlink::Fast(m.clone()));
            }
        }
        if let Some(h) = hash {
            for c in self.conns.values() {
                c.out.send(Downlink::Msg(ServerMsg::Hash {
                    tick: h_tick,
                    hash: h,
                }));
            }
        }
        if next {
            // Everyone still here rides the next one (if anyone is).
            if self.conns.is_empty() && self.cfg.humans > 0 {
                self.stage = Stage::Lobby { starts_at: None };
                self.broadcast_lobby();
            } else {
                self.start_match();
            }
        }
    }

    /// Between matches, start the game's clock again from 0 once it has
    /// run for weeks, so its tick count never wraps. Clients see the
    /// next keyframe far from where their clocks are and set them again.
    fn rebase_if_due(&mut self) {
        let ticks = u128::from(self.now_us()) * u128::from(self.hz()) / 1_000_000;
        if ticks >= REBASE_TICKS {
            self.clock.rebase(self.now_us());
        }
    }

    fn start_match(&mut self) {
        self.rebase_if_due();
        self.matches += 1;
        let max = usize::from(self.cfg.max_riders.max(1));
        let mut riders: Vec<Rider> = Vec::new();
        for (&id, c) in self.conns.iter_mut() {
            c.rider = None;
            if self.cfg.seat_people && riders.len() < max {
                c.rider = Some(riders.len() as u16);
                riders.push(Rider {
                    name: c.name.clone(),
                    conn: Some(id),
                    token: Some(c.token),
                    away_since: None,
                    ip: c.ip,
                    bot: None,
                    seen: BTreeSet::new(),
                    next_seq: 0,
                });
            }
        }
        let mut names = BotNames::new(self.cfg.seed ^ self.matches);
        for &level in &self.cfg.bots {
            if riders.len() >= max {
                break;
            }
            let p = riders.len() as u16;
            riders.push(Rider {
                name: names.next(level),
                conn: None,
                token: None,
                away_since: None,
                ip: None,
                bot: Some(ai::Bot::new(
                    p,
                    level,
                    self.cfg.seed.wrapping_add(self.matches),
                )),
                seen: BTreeSet::new(),
                next_seq: 0,
            });
        }
        let mut rules = self.cfg.rules.clone();
        rules.arena = Ruleset::arena_for(riders.len(), self.cfg.arena);
        // A moment's grace for the match to reach everyone before the
        // countdown starts.
        let start = self.now_tick() + self.ms_to_ticks(300);
        let world = World::new(rules, riders.len(), start);
        let keep = self.ms_to_ticks(self.cfg.window_ms) + 64;
        self.stage = Stage::Match {
            timeline: Box::new(Timeline::new(world, keep)),
            riders,
            last_hash: 0,
            ends_at: None,
        };
        let ids: Vec<u64> = self.conns.keys().copied().collect();
        for id in ids {
            self.send_sync(id);
        }
        self.broadcast_lobby();
    }

    /// A client lost track and asks for the match again: once the last
    /// keyframe it was sent is out, and not too often.
    fn want_keyframe(&mut self, conn: u64) {
        let Some(c) = self.conns.get_mut(&conn) else {
            return;
        };
        if c.out.keyframe_queued() || c.keyframe_at.is_some_and(|t| t.elapsed() < KEYFRAME_EVERY) {
            return;
        }
        c.keyframe_at = Some(Instant::now());
        self.send_sync(conn);
    }

    /// The match so far, to one connection (newcomers, the desynced).
    fn send_sync(&self, conn: u64) {
        let (
            Some(c),
            Stage::Match {
                timeline, riders, ..
            },
        ) = (self.conns.get(&conn), &self.stage)
        else {
            return;
        };
        let (world, inputs) = timeline.keyframe();
        c.out.send(Downlink::Msg(ServerMsg::Sync(Box::new(Sync {
            world,
            inputs,
            names: riders.iter().map(|r| r.name.clone()).collect(),
            bots: riders
                .iter()
                .map(|r| r.bot.is_some() && r.token.is_none())
                .collect(),
            you: c.rider,
            next_seq: c.rider.map_or(0, |p| riders[usize::from(p)].next_number()),
        }))));
    }

    fn broadcast_lobby(&mut self) {
        let racing = matches!(self.stage, Stage::Match { .. });
        let max = self.cfg.max_riders;
        let people = self.conns.len() as u16;
        let open = max.saturating_sub(people + self.cfg.bots.len() as u16);
        if let Some(a) = self.advert.as_mut() {
            a.set_open(open);
        }
        let starts_in_ms = match self.stage {
            Stage::Lobby { starts_at: Some(t) } => {
                let now = self.now_tick();
                Some((u64::from(t.saturating_sub(now)) * 1000 / u64::from(self.hz())) as u32)
            }
            _ => None,
        };
        let seat = |name: String, bot: bool, taken: bool| SeatView {
            name,
            bot,
            taken,
            rider: None,
            away: false,
            stand_in: false,
        };
        let mut seats: Vec<SeatView> = self
            .conns
            .values()
            .map(|c| SeatView {
                rider: c.rider,
                ..seat(c.name.clone(), false, true)
            })
            .collect();
        // Riders kept for players whose connection dropped.
        if let Stage::Match { riders, .. } = &self.stage {
            for (p, r) in riders.iter().enumerate() {
                if r.token.is_some() && r.conn.is_none() {
                    seats.push(SeatView {
                        rider: Some(p as u16),
                        away: true,
                        stand_in: r.bot.is_some(),
                        ..seat(r.name.clone(), false, true)
                    });
                }
            }
        }
        for _ in people..self.cfg.humans {
            seats.push(seat(String::new(), false, false));
        }
        for l in &self.cfg.bots {
            seats.push(seat(format!("{} bot", l.name()), true, true));
        }
        let lobby = Lobby {
            seats,
            starts_in_ms,
            racing,
            paused: self.paused_at.is_some(),
        };
        for c in self.conns.values() {
            c.out.send(Downlink::Msg(ServerMsg::Lobby(lobby.clone())));
        }
    }
}

/// A name nobody else here has, of sensible length.
fn clean_name<'a>(name: &str, taken: impl Iterator<Item = &'a str> + Clone) -> String {
    let base = proto::clean_text(name, proto::NAME_MOST);
    let base = if base.is_empty() {
        "Rider".to_string()
    } else {
        base
    };
    let mut n = 1;
    let mut out = base.clone();
    while taken.clone().any(|t| t == out) {
        n += 1;
        out = format!("{base} {n}");
    }
    out
}

/// Call signs for bots, shuffled per match.
struct BotNames {
    left: Vec<&'static str>,
    rng: u64,
}

const CALL_SIGNS: [&str; 16] = [
    "Kestrel", "Vesper", "Halyard", "Quill", "Ember", "Sable", "Tamsin", "Orrin", "Juniper",
    "Corvid", "Marlow", "Ione", "Pike", "Rook", "Wren", "Solace",
];

impl BotNames {
    fn new(seed: u64) -> BotNames {
        BotNames {
            left: CALL_SIGNS.to_vec(),
            rng: seed | 1,
        }
    }

    fn next(&mut self, _level: ai::Level) -> String {
        if self.left.is_empty() {
            self.left = CALL_SIGNS.to_vec();
        }
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        let i = (self.rng % self.left.len() as u64) as usize;
        self.left.swap_remove(i).to_string()
    }
}

// ---------- QUIC ----------

/// Connections open now, all told and by address.
#[derive(Default)]
struct Open {
    all: usize,
    by_ip: HashMap<IpAddr, usize>,
}

/// One connection's place in [`Open`], given back when it closes.
struct Place {
    open: Arc<Mutex<Open>>,
    ip: IpAddr,
}

impl Place {
    fn take(open: &Arc<Mutex<Open>>, ip: IpAddr) -> Option<Place> {
        let mut o = open.lock().unwrap_or_else(|e| e.into_inner());
        let here = o.by_ip.get(&ip).copied().unwrap_or(0);
        if o.all >= CONNS_MOST || here >= CONNS_PER_ADDR {
            return None;
        }
        o.all += 1;
        o.by_ip.insert(ip, here + 1);
        Some(Place {
            open: open.clone(),
            ip,
        })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut o = self.open.lock().unwrap_or_else(|e| e.into_inner());
        o.all -= 1;
        if let Some(n) = o.by_ip.get_mut(&self.ip) {
            *n -= 1;
            if *n == 0 {
                o.by_ip.remove(&self.ip);
            }
        }
    }
}

/// What one connection may send the game: a bucket of messages that
/// refills over time. Kept as the time the bucket would next be full
/// (the generic cell rate algorithm), so it needs no fractions.
struct Bucket {
    full_at: Instant,
}

impl Bucket {
    /// How long one message takes to come back.
    const EACH: Duration = Duration::from_micros(1_000_000 / SEND_RATE as u64);
    /// How far ahead of now the bucket may run: all but one message.
    const SLACK: Duration =
        Duration::from_micros((SEND_BURST as u64 - 1) * 1_000_000 / SEND_RATE as u64);

    fn new() -> Bucket {
        Bucket {
            full_at: Instant::now(),
        }
    }

    /// Take one message's worth, or say how long until there is one.
    fn take(&mut self) -> Result<(), Duration> {
        self.take_at(Instant::now())
    }

    fn take_at(&mut self, now: Instant) -> Result<(), Duration> {
        let full_at = self.full_at.max(now);
        let owed = full_at.duration_since(now);
        if owed > Self::SLACK {
            return Err(owed - Self::SLACK);
        }
        self.full_at = full_at + Self::EACH;
        Ok(())
    }
}

fn run_network(
    bind: SocketAddr,
    qcfg: quinn::ServerConfig,
    inbound: ToGame,
    ids: Arc<AtomicU64>,
    clock: Arc<GameClock>,
    stop: tokio::sync::oneshot::Receiver<()>,
    ready: mpsc::Sender<Result<SocketAddr, String>>,
) {
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            let _ = ready.send(Err(e.to_string()));
            return;
        }
    };
    rt.block_on(async move {
        let endpoint = match quinn::Endpoint::server(qcfg, bind) {
            Ok(e) => e,
            Err(e) => {
                let _ = ready.send(Err(format!("can't listen on {bind}: {e}")));
                return;
            }
        };
        let _ = ready.send(endpoint.local_addr().map_err(|e| e.to_string()));
        let open = Arc::new(Mutex::new(Open::default()));
        let mut stop = stop;
        loop {
            tokio::select! {
                _ = &mut stop => break,
                inc = endpoint.accept() => {
                    let Some(inc) = inc else { break };
                    // Make the sender show it's at the address it says
                    // (one more round trip), before anything is kept for
                    // it.
                    if !inc.remote_address_validated() {
                        let _ = inc.retry();
                        continue;
                    }
                    let ip = inc.remote_address().ip().to_canonical();
                    let Some(place) = Place::take(&open, ip) else {
                        inc.refuse();
                        continue;
                    };
                    let id = ids.fetch_add(1, Ordering::Relaxed);
                    let (tx, clock) = (inbound.clone(), clock.clone());
                    tokio::spawn(async move {
                        let _ = serve(inc, id, ip, &tx, clock).await;
                        tx.send(Inbound::Gone { conn: id });
                        drop(place);
                    });
                }
            }
        }
        endpoint.close(0u32.into(), b"server stopped");
        endpoint.wait_idle().await;
    });
}

async fn serve(
    inc: quinn::Incoming,
    id: u64,
    ip: IpAddr,
    inbound: &ToGame,
    clock: Arc<GameClock>,
) -> Result<(), String> {
    let conn = inc.await.map_err(|e| e.to_string())?;
    let mut de = proto::Deframer::with_limit(proto::MAX_CLIENT_FRAME);
    let (mut ctl_send, mut ctl_recv, hello) = tokio::time::timeout(HELLO_WITHIN, async {
        let (send, mut recv) = conn.accept_bi().await.map_err(|e| e.to_string())?;
        let hello = crate::link::read_msg::<ClientMsg>(&mut recv, &mut de).await?;
        Ok::<_, String>((send, recv, hello))
    })
    .await
    .map_err(|_| "no hello".to_string())??;
    let ClientMsg::Hello {
        major,
        name,
        resume,
        ..
    } = hello
    else {
        return Err("expected hello".into());
    };
    let (tx, mut rx) = tokio::sync::mpsc::channel(DOWNLINK_MOST);
    let keyframe = Arc::new(AtomicBool::new(false));
    if !inbound.send(Inbound::Join {
        conn: id,
        major,
        name,
        resume,
        ip: Some(ip),
        out: Outbox::Remote {
            tx,
            conn: conn.clone(),
            keyframe: keyframe.clone(),
        },
    }) {
        return Err("server gone".into());
    }

    // The first reply (welcome or refusal) goes back on the control stream;
    // everything after it on a stream of its own, inputs also as datagrams.
    let writer = {
        let conn = conn.clone();
        async move {
            match rx.recv().await {
                Some(Downlink::Msg(m @ ServerMsg::Welcome { .. })) => {
                    ctl_send
                        .write_all(&proto::frame(&m))
                        .await
                        .map_err(|e| e.to_string())?;
                }
                Some(Downlink::Msg(m)) => {
                    ctl_send
                        .write_all(&proto::frame(&m))
                        .await
                        .map_err(|e| e.to_string())?;
                    let _ = ctl_send.finish();
                    let _ = ctl_send.stopped().await;
                    return Err("refused".to_string());
                }
                _ => return Err("server gone".to_string()),
            }
            let mut world = conn.open_uni().await.map_err(|e| e.to_string())?;
            while let Some(d) = rx.recv().await {
                let m = match d {
                    Downlink::Fast(m) => {
                        let _ = conn.send_datagram(proto::encode(&m).into());
                        m
                    }
                    Downlink::Msg(m) => m,
                };
                world
                    .write_all(&proto::frame(&m))
                    .await
                    .map_err(|e| e.to_string())?;
                if matches!(m, ServerMsg::Sync(_)) {
                    keyframe.store(false, Ordering::Relaxed);
                }
            }
            // The game let this connection go (a refusal, or the end): see
            // the last of it read before the connection closes.
            let _ = world.finish();
            let _ = tokio::time::timeout(Duration::from_secs(1), world.stopped()).await;
            Ok::<(), String>(())
        }
    };
    let bucket = Mutex::new(Bucket::new());
    let take = || bucket.lock().unwrap_or_else(|e| e.into_inner()).take();
    let reader = async move {
        loop {
            let msg = crate::link::read_msg::<ClientMsg>(&mut ctl_recv, &mut de).await?;
            // Over its share, or the game is behind: this stream waits
            // (and so, in time, does its sender).
            while let Err(wait) = take() {
                tokio::time::sleep(wait).await;
            }
            while inbound.behind() {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            if !inbound.send(Inbound::Msg { conn: id, msg }) {
                return Err::<(), String>("server gone".into());
            }
        }
    };
    let datagrams = {
        let conn = conn.clone();
        async move {
            loop {
                let d = conn.read_datagram().await.map_err(|e| e.to_string())?;
                match proto::decode::<ClientMsg>(&d) {
                    // Answered here, at once, for the best clock estimate.
                    Ok(ClientMsg::Ping { sent_us }) => {
                        let host_us = clock.now_us();
                        let pong = ServerMsg::Pong { sent_us, host_us };
                        let _ = conn.send_datagram(proto::encode(&pong).into());
                    }
                    // Over its share, or the game is behind: dropped (the
                    // stream's copy will come).
                    Ok(msg @ ClientMsg::Input(_)) if take().is_ok() && !inbound.behind() => {
                        if !inbound.send(Inbound::Msg { conn: id, msg }) {
                            return Err::<(), String>("server gone".into());
                        }
                    }
                    _ => {}
                }
            }
        }
    };
    tokio::select! {
        r = writer => r,
        r = reader => r,
        r = datagrams => r,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(humans: u16) -> Game {
        let cfg = ServerConfig {
            humans,
            bots: Vec::new(),
            ..ServerConfig::default()
        };
        Game::new(
            cfg,
            Arc::new(GameClock::new()),
            None,
            None,
            None,
            false,
            Arc::new(AtomicBool::new(false)),
        )
    }

    /// A player in the host's own process, at `ip`; its messages.
    fn join(
        g: &mut Game,
        conn: u64,
        name: &str,
        ip: Option<IpAddr>,
        resume: Option<SeatToken>,
    ) -> mpsc::Receiver<LinkEvent> {
        let (tx, rx) = mpsc::channel();
        g.join(
            conn,
            proto::PROTOCOL_MAJOR,
            name.into(),
            resume,
            ip,
            Outbox::Local(tx),
        );
        rx
    }

    fn syncs(rx: &mpsc::Receiver<LinkEvent>) -> usize {
        rx.try_iter()
            .filter(|e| matches!(e, LinkEvent::Msg(ServerMsg::Sync(_))))
            .count()
    }

    fn rider(g: &Game, conn: u64) -> Option<u16> {
        g.conns.get(&conn).and_then(|c| c.rider)
    }

    #[test]
    fn keyframes_asked_for_come_no_faster_than_every_quarter_second() {
        let mut g = game(1);
        let rx = join(&mut g, 1, "Ada", None, None);
        g.start_match();
        syncs(&rx);
        for _ in 0..1000 {
            g.want_keyframe(1);
        }
        assert_eq!(syncs(&rx), 1);
        std::thread::sleep(KEYFRAME_EVERY);
        g.want_keyframe(1);
        assert_eq!(syncs(&rx), 1);
    }

    #[test]
    fn an_away_rider_is_rejoined_by_name_only_from_where_it_left() {
        let home: IpAddr = "192.168.1.20".parse().unwrap();
        let other: IpAddr = "192.168.1.66".parse().unwrap();
        let mut g = game(1);
        let _ada = join(&mut g, 1, "Ada", Some(home), None);
        g.start_match();
        assert_eq!(rider(&g, 1), Some(0));
        g.leave(1, false);
        let _eve = join(&mut g, 2, "Ada", Some(other), None);
        assert_eq!(rider(&g, 2), None, "a stranger took the rider by name");
        let _ada = join(&mut g, 3, "Ada", Some(home), None);
        assert_eq!(rider(&g, 3), Some(0));
    }

    #[test]
    fn strangers_coming_and_going_dont_make_the_game_forget_a_seat() {
        let mut g = game(1);
        let rx = join(&mut g, 1, "Ada", None, None);
        let token = rx
            .try_iter()
            .find_map(|e| match e {
                LinkEvent::Msg(ServerMsg::Welcome { token, .. }) => Some(token),
                _ => None,
            })
            .unwrap();
        g.start_match();
        g.leave(1, false);
        for i in 0..KNOWN_TOKENS as u64 + 10 {
            let _ = join(&mut g, 100 + i, "Eve", None, None);
            g.leave(100 + i, true);
        }
        assert!(!g.known.contains(&token));
        let _ada = join(&mut g, 2, "Ada", None, Some(token));
        assert_eq!(rider(&g, 2), Some(0));
    }

    #[test]
    fn inputs_numbered_near_the_top_are_refused() {
        let mut g = game(1);
        let _ada = join(&mut g, 1, "Ada", None, None);
        g.start_match();
        let s = Stamped {
            tick: 0,
            player: 0,
            seq: u32::MAX - 1,
            input: Input::Brake(true),
        };
        g.input(1, s);
        let Stage::Match { riders, .. } = &g.stage else {
            panic!("no match");
        };
        assert!(riders[0].seen.is_empty());
        assert_eq!(riders[0].next_number(), 0);
    }

    #[test]
    fn the_game_clock_starts_again_from_nothing() {
        let c = GameClock::new();
        std::thread::sleep(Duration::from_millis(5));
        let now = c.now_us();
        c.rebase(now);
        assert!(c.now_us() < now);
    }

    #[test]
    fn names_are_made_unique() {
        let taken = ["Ada", "Ada 2"];
        assert_eq!(clean_name("Ada", taken.iter().copied()), "Ada 3");
        assert_eq!(clean_name("  ", taken.iter().copied()), "Rider");
        assert_eq!(clean_name("Bo", taken.iter().copied()), "Bo");
        // Nothing hidden that would make one name pass for another.
        assert_eq!(clean_name("Ad\u{200B}a", taken.iter().copied()), "Ada 3");
        assert_eq!(
            clean_name("\u{202E}\u{2066}", taken.iter().copied()),
            "Rider"
        );
    }

    #[test]
    fn a_connection_sends_a_burst_then_its_rate() {
        let t0 = Instant::now();
        let mut b = Bucket { full_at: t0 };
        for _ in 0..SEND_BURST {
            assert_eq!(b.take_at(t0), Ok(()));
        }
        let wait = b.take_at(t0).expect_err("the burst is spent");
        assert!(wait > Duration::ZERO && wait <= Bucket::EACH);
        // A second on, a second's worth has come back, and no more.
        let t1 = t0 + Duration::from_secs(1);
        let mut sent = 0;
        while b.take_at(t1).is_ok() {
            sent += 1;
        }
        assert!((SEND_RATE - 1..=SEND_RATE).contains(&sent), "{sent}");
        // An idle connection fills back up only to the burst.
        let t2 = t1 + Duration::from_secs(60);
        let mut sent = 0;
        while b.take_at(t2).is_ok() {
            sent += 1;
        }
        assert_eq!(sent, SEND_BURST);
    }
}
