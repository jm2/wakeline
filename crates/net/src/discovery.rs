// SPDX-License-Identifier: GPL-3.0-or-later
//! LAN discovery over mDNS/DNS-SD plus a lightweight UDP broadcast probe
//! fallback (ADR 0008): hosts advertise `_wakeline._udp` and answer UDP
//! probes on [`DISCOVERY_PORT`], and joiners listen to both, deduplicating
//! hosts by certificate fingerprint.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[cfg(not(target_os = "macos"))]
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};

#[cfg(target_os = "macos")]
#[path = "discovery_macos.rs"]
mod macos;

#[cfg(target_os = "macos")]
use macos::{MdnsAdvert, MdnsBrowser};

use crate::tls::Fingerprint;

pub const SERVICE: &str = "_wakeline._udp.local.";
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) const SERVICE_REGTYPE: &str = "_wakeline._udp";

/// UDP port used for LAN broadcast discovery probes (separate from the QUIC
/// game port so custom `--port` hosts are still found).
pub const DISCOVERY_PORT: u16 = 47_431;

const PROBE_MAGIC: [u8; 8] = *b"WLDISC1\0";
const REPLY_MAGIC: [u8; 8] = *b"WLDREP1\0";
const PROBE_LEN: usize = 16;
const MAX_REPLY_LEN: usize = 512;
const MAX_NAME_BYTES: usize = 120;
const MAX_RULESET_BYTES: usize = 64;

/// Games a browser lists at most: anyone on the LAN can advertise, so a
/// flood of adverts mustn't grow the list without end.
const LISTED_MOST: usize = 64;

/// How often the UDP probe browser re-broadcasts while open.
const UDP_PROBE_EVERY: Duration = Duration::from_secs(2);

/// How long a UDP-discovered game stays listed without another reply.
const UDP_EXPIRE_AFTER: Duration = Duration::from_secs(6);

/// Cap UDP replies per second so a host can't be abused for LAN amplification.
const MAX_REPLIES_PER_SEC: u32 = 32;

/// Cap UDP packets drained per `poll()` call so a flood can't stall a UI frame.
const MAX_DRAIN_PER_POLL: usize = 128;

/// Maximum addresses retained per discovered game so a spoofed peer cannot
/// grow a single entry's address list without bound.
const MAX_ADDRS_PER_GAME: usize = 8;

/// What a host tells the LAN about its game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameInfo {
    pub name: String,
    pub major: u16,
    pub ruleset: String,
    pub free: u16,
    pub seats: u16,
    pub fingerprint: Option<Fingerprint>,
}

/// Candidate non-zero TCP ports tried when nudging Windows Defender Firewall.
///
/// Windows Defender Firewall (`NotifyOnListen` / Event 5031) ignores sockets
/// bound to ephemeral port `0` and can miss sockets closed immediately after
/// `listen()`. Binding an explicit non-zero port on `0.0.0.0` and keeping the
/// listener open while hosting or browsing triggers the standard "Allow
/// access" dialog (which allows both TCP and UDP for this binary).
#[cfg(any(windows, test))]
fn firewall_nudge_ports(preferred: u16) -> Vec<u16> {
    let mut ports = Vec::with_capacity(11);
    let mut push = |p: u16| {
        if p != 0 && !ports.contains(&p) {
            ports.push(p);
        }
    };
    push(preferred);
    push(DISCOVERY_PORT);
    push(crate::DEFAULT_PORT);
    for offset in 1..=8u16 {
        push(DISCOVERY_PORT.saturating_add(offset));
    }
    ports
}

/// Keeps an explicit-port wildcard TCP listener open on Windows while a LAN
/// host or browser is active so Windows Defender Firewall prompts the user to
/// allow incoming traffic. No-op on other platforms.
pub(crate) struct FirewallNudge {
    #[cfg(windows)]
    _listener: Option<std::net::TcpListener>,
}

impl FirewallNudge {
    #[cfg(windows)]
    pub(crate) fn start(preferred_port: u16) -> Self {
        let listener = firewall_nudge_ports(preferred_port)
            .into_iter()
            .find_map(|port| {
                let l = std::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).ok()?;
                let _ = l.set_nonblocking(true);
                Some(l)
            });
        Self {
            _listener: listener,
        }
    }

    #[cfg(not(windows))]
    pub(crate) fn start(_preferred_port: u16) -> Self {
        Self {}
    }
}

/// The addresses other machines on the LAN can reach this one at, best
/// first: private IPv4 (home and office networks), other IPv4, then IPv6.
/// Loopback and link-local addresses are left out, and virtual interfaces
/// (containers, VMs) go last. For people to type when discovery can't
/// reach them.
pub fn lan_addrs() -> Vec<IpAddr> {
    let Ok(ifaces) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    let mut found: Vec<(u8, IpAddr)> = ifaces
        .iter()
        .filter(|i| i.oper_status != if_addrs::IfOperStatus::Down)
        .filter_map(|i| reach_rank(&i.name, i.ip()).map(|r| (r, i.ip())))
        .collect();
    found.sort();
    found.dedup_by_key(|(_, ip)| *ip);
    found.into_iter().map(|(_, ip)| ip).collect()
}

fn is_virtual_iface(iface: &str) -> bool {
    const VIRTUAL: [&str; 14] = [
        "docker",
        "br-",
        "veth",
        "virbr",
        "vboxnet",
        "vmnet",
        "podman",
        "cni",
        "flannel",
        "lxc",
        "lxd",
        "vethernet",
        "wsl",
        "hyper-v",
    ];
    let lower = iface.to_ascii_lowercase();
    VIRTUAL.iter().any(|p| lower.starts_with(p))
}

/// How good `ip` on interface `iface` is for others to join at: lower is
/// better, None for never.
fn reach_rank(iface: &str, ip: IpAddr) -> Option<u8> {
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return None;
    }
    let class = match ip {
        IpAddr::V4(v4) if v4.is_link_local() || v4.is_broadcast() => return None,
        IpAddr::V4(v4) if v4.is_private() => 0,
        IpAddr::V4(_) => 1,
        // Link-local IPv6 needs a scope to be typed, so it's no use here.
        IpAddr::V6(v6) if v6.segments()[0] & 0xffc0 == 0xfe80 => return None,
        // Unique local (fc00::/7), then global.
        IpAddr::V6(v6) if v6.segments()[0] & 0xfe00 == 0xfc00 => 2,
        IpAddr::V6(_) => 3,
    };
    Some(class + if is_virtual_iface(iface) { 10 } else { 0 })
}

/// An address as people should type it: no port when it's the default.
pub fn address_text(a: SocketAddr) -> String {
    if a.port() == crate::DEFAULT_PORT {
        a.ip().to_string()
    } else {
        a.to_string()
    }
}

/// Active, non-virtual IPv4 `(ip, netmask)` pairs on this machine.
fn local_ipv4_subnets() -> Vec<(Ipv4Addr, Ipv4Addr)> {
    let Ok(ifaces) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    ifaces
        .into_iter()
        .filter(|i| i.oper_status != if_addrs::IfOperStatus::Down && !is_virtual_iface(&i.name))
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(v4)
                if !v4.ip.is_loopback()
                    && !v4.ip.is_unspecified()
                    && !v4.ip.is_link_local()
                    && !v4.ip.is_multicast() =>
            {
                Some((v4.ip, v4.netmask))
            }
            _ => None,
        })
        .collect()
}

/// UDP broadcast destinations to probe on `port`: directed subnet broadcasts
/// for active non-virtual IPv4 interfaces, plus limited broadcast and loopback
/// (so same-machine sessions also discover each other).
fn broadcast_targets(port: u16) -> Vec<SocketAddr> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut push = |ip: Ipv4Addr| {
        if seen.insert(ip) {
            out.push(SocketAddr::new(IpAddr::V4(ip), port));
        }
    };
    if let Ok(ifaces) = if_addrs::get_if_addrs() {
        for i in ifaces {
            if i.oper_status == if_addrs::IfOperStatus::Down || is_virtual_iface(&i.name) {
                continue;
            }
            if let if_addrs::IfAddr::V4(v4) = i.addr {
                if v4.ip.is_loopback()
                    || v4.ip.is_unspecified()
                    || v4.ip.is_link_local()
                    || v4.ip.is_multicast()
                {
                    continue;
                }
                if let Some(bcast) = v4.broadcast {
                    push(bcast);
                } else if v4.netmask != Ipv4Addr::BROADCAST {
                    let ip = u32::from(v4.ip);
                    let mask = u32::from(v4.netmask);
                    push(Ipv4Addr::from(ip | !mask));
                }
            }
        }
    }
    push(Ipv4Addr::BROADCAST);
    push(Ipv4Addr::LOCALHOST);
    out
}

fn same_v4_subnet(ip: Ipv4Addr, subnets: &[(Ipv4Addr, Ipv4Addr)]) -> bool {
    let target = u32::from(ip);
    subnets.iter().any(|&(local, mask)| {
        let m = u32::from(mask);
        m != 0 && (target & m) == (u32::from(local) & m)
    })
}

/// Filter and rank addresses reported for a discovered host so the address
/// matching our own LAN subnet comes first instead of Docker/WSL/APIPA NICs.
fn rank_discovered_addrs(
    addrs: impl IntoIterator<Item = SocketAddr>,
    local_subnets: &[(Ipv4Addr, Ipv4Addr)],
) -> Vec<SocketAddr> {
    let mut ranked: Vec<(u8, SocketAddr)> = Vec::new();
    let mut loopback: Vec<SocketAddr> = Vec::new();
    for a in addrs {
        let ip = a.ip();
        if ip.is_unspecified() || ip.is_multicast() {
            continue;
        }
        if ip.is_loopback() {
            loopback.push(a);
            continue;
        }
        let tier = match ip {
            IpAddr::V4(v4) if v4.is_link_local() || v4.is_broadcast() => continue,
            IpAddr::V4(v4) if same_v4_subnet(v4, local_subnets) => 0,
            // Prefer 192.168/16 and 10/8 over 172.16/12 (Docker/WSL bridges)
            // when the client subnet wasn't matched directly.
            IpAddr::V4(v4) if v4.octets()[0] == 192 && v4.octets()[1] == 168 => 1,
            IpAddr::V4(v4) if v4.octets()[0] == 10 => 1,
            IpAddr::V4(v4) if v4.is_private() => 2,
            IpAddr::V4(_) => 3,
            IpAddr::V6(v6) if v6.segments()[0] & 0xffc0 == 0xfe80 => continue,
            IpAddr::V6(v6) if v6.segments()[0] & 0xfe00 == 0xfc00 => 4,
            IpAddr::V6(_) => 5,
        };
        ranked.push((tier, a));
    }
    if ranked.is_empty() {
        loopback.sort();
        loopback.dedup();
        return loopback;
    }
    ranked.sort();
    ranked.dedup_by_key(|(_, a)| *a);
    ranked.into_iter().map(|(_, a)| a).collect()
}

// ---------- UDP probe wire codec ----------

fn encode_probe(major: u16) -> [u8; PROBE_LEN] {
    let mut buf = [0u8; PROBE_LEN];
    buf[..8].copy_from_slice(&PROBE_MAGIC);
    buf[8..10].copy_from_slice(&major.to_le_bytes());
    buf
}

fn is_valid_probe(buf: &[u8]) -> bool {
    buf.len() == PROBE_LEN && buf[..8] == PROBE_MAGIC
}

fn truncate_utf8(s: &str, max_bytes: usize) -> &[u8] {
    if s.len() <= max_bytes {
        return s.as_bytes();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s.as_bytes()[..end]
}

fn encode_reply(info: &GameInfo, open: u16, game_port: u16) -> Vec<u8> {
    let name = truncate_utf8(&info.name, MAX_NAME_BYTES);
    let ruleset = truncate_utf8(&info.ruleset, MAX_RULESET_BYTES);
    let mut out = Vec::with_capacity(64 + name.len() + ruleset.len());
    out.extend_from_slice(&REPLY_MAGIC);
    out.extend_from_slice(&info.major.to_le_bytes());
    out.extend_from_slice(&game_port.to_le_bytes());
    out.extend_from_slice(&open.to_le_bytes());
    out.extend_from_slice(&info.seats.to_le_bytes());
    match info.fingerprint {
        Some(fp) => {
            out.push(1);
            out.extend_from_slice(&fp.0);
        }
        None => out.push(0),
    }
    out.push(name.len() as u8);
    out.extend_from_slice(name);
    out.push(ruleset.len() as u8);
    out.extend_from_slice(ruleset);
    out
}

fn decode_reply(buf: &[u8]) -> Option<(GameInfo, u16)> {
    if buf.len() < 19 || buf.len() > MAX_REPLY_LEN || buf[..8] != REPLY_MAGIC {
        return None;
    }
    let major = u16::from_le_bytes([buf[8], buf[9]]);
    let game_port = u16::from_le_bytes([buf[10], buf[11]]);
    if game_port == 0 {
        return None;
    }
    let free = u16::from_le_bytes([buf[12], buf[13]]);
    let seats = u16::from_le_bytes([buf[14], buf[15]]);
    let mut pos = 16;
    let fingerprint = match *buf.get(pos)? {
        0 => {
            pos += 1;
            None
        }
        1 => {
            pos += 1;
            let bytes: [u8; 32] = buf.get(pos..pos + 32)?.try_into().ok()?;
            pos += 32;
            Some(Fingerprint(bytes))
        }
        _ => return None,
    };
    let name_len = usize::from(*buf.get(pos)?);
    pos += 1;
    if name_len > MAX_NAME_BYTES {
        return None;
    }
    let name_raw = std::str::from_utf8(buf.get(pos..pos + name_len)?).ok()?;
    pos += name_len;
    let ruleset_len = usize::from(*buf.get(pos)?);
    pos += 1;
    if ruleset_len > MAX_RULESET_BYTES {
        return None;
    }
    let ruleset_raw = std::str::from_utf8(buf.get(pos..pos + ruleset_len)?).ok()?;
    pos += ruleset_len;
    if pos != buf.len() {
        return None;
    }
    let name = proto::clean_text(name_raw, 40);
    if name.is_empty() {
        return None;
    }
    let ruleset = proto::clean_text(ruleset_raw, 16);
    Some((
        GameInfo {
            name,
            major,
            ruleset,
            free,
            seats,
            fingerprint,
        },
        game_port,
    ))
}

// ---------- DNS-SD helpers (shared with macOS Bonjour and tested everywhere) ----------

/// `kDNSServiceErr_PolicyDenied` (-65570) and `kDNSServiceErr_NoAuth` (-65555)
/// from Apple's `<dns_sd.h>`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const DNS_SD_ERR_POLICY_DENIED: i32 = -65570;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const DNS_SD_ERR_NO_AUTH: i32 = -65555;

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn is_dns_sd_policy_denied(err: i32) -> bool {
    matches!(err, DNS_SD_ERR_POLICY_DENIED | DNS_SD_ERR_NO_AUTH)
}

/// Whether a UDP `send_to` error on a LAN target indicates local-network
/// permission/policy blocking. On macOS 15+, Local Network Privacy surfaces
/// blocked LAN UDP sends as `EHOSTUNREACH` (65) or `EPERM` (1).
fn is_lan_send_blocked_raw(kind: ErrorKind, raw: Option<i32>, macos: bool) -> bool {
    if kind == ErrorKind::PermissionDenied {
        return true;
    }
    if macos && matches!(raw, Some(1 | 13 | 65)) {
        return true;
    }
    false
}

fn is_lan_send_blocked(err: &std::io::Error) -> bool {
    is_lan_send_blocked_raw(err.kind(), err.raw_os_error(), cfg!(target_os = "macos"))
}

/// Encode [`GameInfo`] as an RFC 6763 DNS-SD TXT record (`<len><key=value>...`).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn encode_txt_record(info: &GameInfo) -> Vec<u8> {
    let major = info.major.to_string();
    let free = info.free.to_string();
    let seats = info.seats.to_string();
    let fp = info.fingerprint.map(Fingerprint::to_hex);
    let mut entries: Vec<(&str, &str)> = vec![
        ("v", &major),
        ("name", &info.name),
        ("rules", &info.ruleset),
        ("free", &free),
        ("seats", &seats),
    ];
    if let Some(ref hex) = fp {
        entries.push(("fp", hex));
    }
    let mut out = Vec::with_capacity(160);
    for (k, v) in entries {
        let overhead = k.len().saturating_add(1);
        if overhead >= 255 {
            continue;
        }
        let val = truncate_utf8(v, 255 - overhead);
        let len = (overhead + val.len()) as u8;
        out.push(len);
        out.extend_from_slice(k.as_bytes());
        out.push(b'=');
        out.extend_from_slice(val);
    }
    if out.is_empty() {
        out.push(0);
    }
    out
}

/// Decode an RFC 6763 DNS-SD TXT record into key/value strings.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn decode_txt_record(mut bytes: &[u8]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    while let Some((&len, rest)) = bytes.split_first() {
        let n = usize::from(len);
        if n > rest.len() {
            break;
        }
        let (item, tail) = rest.split_at(n);
        bytes = tail;
        if let Some(eq) = item.iter().position(|&b| b == b'=')
            && let (Ok(k), Ok(v)) = (
                std::str::from_utf8(&item[..eq]),
                std::str::from_utf8(&item[eq + 1..]),
            )
            && !k.is_empty()
        {
            out.entry(k.to_ascii_lowercase())
                .or_insert_with(|| v.to_string());
        }
    }
    out
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn game_info_from_props(
    props: &BTreeMap<String, String>,
    fallback_name: &str,
) -> GameInfo {
    let get = |k: &str| props.get(k).map(String::as_str);
    let raw_name = get("name").unwrap_or(fallback_name);
    GameInfo {
        name: proto::clean_text(raw_name, 40),
        major: get("v").and_then(|v| v.parse().ok()).unwrap_or(u16::MAX),
        ruleset: proto::clean_text(get("rules").unwrap_or_default(), 16),
        free: get("free").and_then(|v| v.parse().ok()).unwrap_or(0),
        seats: get("seats").and_then(|v| v.parse().ok()).unwrap_or(0),
        fingerprint: get("fp").and_then(Fingerprint::from_hex),
    }
}

/// Parse an IPv4 (`AF_INET = 2`) or IPv6 (`AF_INET6 = 30`) address from a
/// BSD/macOS `sockaddr` byte slice.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn parse_bsd_sockaddr(sa_family: u8, bytes: &[u8]) -> Option<IpAddr> {
    const AF_INET_BSD: u8 = 2;
    const AF_INET6_BSD: u8 = 30;
    match sa_family {
        AF_INET_BSD if bytes.len() >= 8 => Some(IpAddr::V4(Ipv4Addr::new(
            bytes[4], bytes[5], bytes[6], bytes[7],
        ))),
        AF_INET6_BSD if bytes.len() >= 24 => {
            let octets: [u8; 16] = bytes[8..24].try_into().ok()?;
            Some(IpAddr::V6(std::net::Ipv6Addr::from(octets)))
        }
        _ => None,
    }
}

pub(crate) enum MdnsError {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    PolicyDenied,
    Other(String),
}

impl std::fmt::Display for MdnsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MdnsError::PolicyDenied => f.write_str("local network access denied by system policy"),
            MdnsError::Other(s) => f.write_str(s),
        }
    }
}

// ---------- Advert (mDNS + UDP responder) ----------

#[cfg(not(target_os = "macos"))]
struct MdnsAdvert {
    daemon: ServiceDaemon,
    fullname: String,
    info: GameInfo,
    instance: String,
    host: String,
    port: u16,
}

#[cfg(not(target_os = "macos"))]
impl MdnsAdvert {
    fn start(info: &GameInfo, port: u16) -> Result<MdnsAdvert, MdnsError> {
        let daemon = ServiceDaemon::new().map_err(|e| MdnsError::Other(e.to_string()))?;
        // Instance names must be unique on the LAN: add a random suffix.
        let tag: u32 = rand_tag();
        let instance = format!("{} {:04x}", sanitize(&info.name), tag & 0xffff);
        let host = format!("wakeline-{tag:08x}.local.");
        let svc = service(info, &instance, &host, port).map_err(MdnsError::Other)?;
        let fullname = svc.get_fullname().to_string();
        daemon
            .register(svc)
            .map_err(|e| MdnsError::Other(e.to_string()))?;
        Ok(MdnsAdvert {
            daemon,
            fullname,
            info: info.clone(),
            instance,
            host,
            port,
        })
    }

    fn set_open(&mut self, open: u16) {
        let live = self.info.free > 0;
        if open == 0 && live {
            let _ = self.daemon.unregister(&self.fullname);
            self.info.free = 0;
        } else if open > 0 && !live {
            self.info.free = open;
            let tag = rand_tag();
            self.instance = format!("{} {:04x}", sanitize(&self.info.name), tag & 0xffff);
            if let Ok(svc) = service(&self.info, &self.instance, &self.host, self.port) {
                self.fullname = svc.get_fullname().to_string();
                let _ = self.daemon.register(svc);
            }
        }
    }

    fn permission_blocked(&self) -> bool {
        false
    }
}

#[cfg(not(target_os = "macos"))]
impl Drop for MdnsAdvert {
    fn drop(&mut self) {
        let _ = self.daemon.unregister(&self.fullname);
        let _ = self.daemon.shutdown();
    }
}

struct UdpResponder {
    free: Arc<AtomicU16>,
    stop: Arc<AtomicBool>,
    send_blocked: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    #[cfg(test)]
    bound: SocketAddr,
}

impl UdpResponder {
    fn start(info: &GameInfo, game_port: u16, bind: SocketAddr) -> Result<UdpResponder, String> {
        let sock = UdpSocket::bind(bind).map_err(|e| format!("UDP discovery on {bind}: {e}"))?;
        sock.set_read_timeout(Some(Duration::from_millis(150)))
            .map_err(|e| format!("UDP discovery on {bind}: {e}"))?;
        #[cfg(test)]
        let bound = sock.local_addr().map_err(|e| e.to_string())?;
        let free = Arc::new(AtomicU16::new(info.free));
        let stop = Arc::new(AtomicBool::new(false));
        let send_blocked = Arc::new(AtomicBool::new(false));
        let free_t = free.clone();
        let stop_t = stop.clone();
        let blocked_t = send_blocked.clone();
        let info = info.clone();
        let thread = std::thread::Builder::new()
            .name("wakeline-disc".into())
            .spawn(move || {
                let mut buf = [0u8; 64];
                let mut window = Instant::now();
                let mut sent = 0u32;
                while !stop_t.load(Ordering::Relaxed) {
                    match sock.recv_from(&mut buf) {
                        Ok((n, src)) => {
                            let open = free_t.load(Ordering::Relaxed);
                            if open == 0 || !is_valid_probe(&buf[..n]) {
                                continue;
                            }
                            let now = Instant::now();
                            if now.duration_since(window) >= Duration::from_secs(1) {
                                window = now;
                                sent = 0;
                            }
                            if sent >= MAX_REPLIES_PER_SEC {
                                continue;
                            }
                            sent += 1;
                            let reply = encode_reply(&info, open, game_port);
                            match sock.send_to(&reply, src) {
                                Ok(_) => {
                                    if !src.ip().is_loopback() {
                                        blocked_t.store(false, Ordering::Relaxed);
                                    }
                                }
                                Err(e) if !src.ip().is_loopback() && is_lan_send_blocked(&e) => {
                                    blocked_t.store(true, Ordering::Relaxed);
                                }
                                Err(_) => {}
                            }
                        }
                        Err(e)
                            if matches!(
                                e.kind(),
                                ErrorKind::WouldBlock
                                    | ErrorKind::TimedOut
                                    | ErrorKind::Interrupted
                            ) => {}
                        Err(_) => std::thread::sleep(Duration::from_millis(10)),
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(UdpResponder {
            free,
            stop,
            send_blocked,
            thread: Some(thread),
            #[cfg(test)]
            bound,
        })
    }

    fn set_open(&self, open: u16) {
        self.free.store(open, Ordering::Relaxed);
    }

    fn permission_blocked(&self) -> bool {
        self.send_blocked.load(Ordering::Relaxed)
    }
}

impl Drop for UdpResponder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// An advertised game; dropping it withdraws the advert.
pub struct Advert {
    mdns: Option<MdnsAdvert>,
    udp: Option<UdpResponder>,
    mdns_blocked: bool,
    warning: Option<String>,
}

/// Failure when neither mDNS nor UDP LAN discovery could start.
#[derive(Clone, Debug)]
pub struct AdvertiseError {
    message: String,
    permission_blocked: bool,
}

impl AdvertiseError {
    /// Whether discovery failed due to OS local-network permission policy
    /// (such as macOS `kDNSServiceErr_PolicyDenied`).
    pub fn permission_blocked(&self) -> bool {
        self.permission_blocked
    }
}

impl std::fmt::Display for AdvertiseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for AdvertiseError {}

pub fn advertise(info: &GameInfo, port: u16) -> Result<Advert, AdvertiseError> {
    let mdns = MdnsAdvert::start(info, port);
    let udp = UdpResponder::start(info, port, SocketAddr::from(([0, 0, 0, 0], DISCOVERY_PORT)));
    match (mdns, udp) {
        (Ok(m), Ok(u)) => Ok(Advert {
            mdns: Some(m),
            udp: Some(u),
            mdns_blocked: false,
            warning: None,
        }),
        (Ok(m), Err(eu)) => Ok(Advert {
            mdns: Some(m),
            udp: None,
            mdns_blocked: false,
            warning: Some(format!(
                "UDP broadcast discovery unavailable ({eu}); using mDNS only"
            )),
        }),
        (Err(em), Ok(u)) => {
            let mdns_blocked = matches!(em, MdnsError::PolicyDenied);
            Ok(Advert {
                mdns: None,
                udp: Some(u),
                mdns_blocked,
                warning: Some(format!(
                    "mDNS discovery unavailable ({em}); using UDP broadcast only"
                )),
            })
        }
        (Err(em), Err(eu)) => Err(AdvertiseError {
            permission_blocked: matches!(em, MdnsError::PolicyDenied),
            message: format!("mDNS: {em}; UDP: {eu}"),
        }),
    }
}

impl Advert {
    /// Non-fatal degradation note when only one of mDNS or UDP broadcast
    /// could start.
    pub fn warning(&self) -> Option<&str> {
        self.warning.as_deref()
    }

    /// Whether the OS appears to be blocking LAN discovery (for example macOS
    /// Local Network Privacy `kDNSServiceErr_PolicyDenied` or blocked UDP
    /// probe replies).
    pub fn permission_blocked(&self) -> bool {
        self.mdns_blocked
            || self
                .mdns
                .as_ref()
                .is_some_and(MdnsAdvert::permission_blocked)
            || self
                .udp
                .as_ref()
                .is_some_and(UdpResponder::permission_blocked)
    }

    /// Keep the advert in step with the lobby: withdraw it when no seat is
    /// open (full, or started), so browsers only list games they can join,
    /// and announce it again, under a fresh name, if seats open up.
    ///
    /// On non-macOS (`mdns-sd`), the open-seat count isn't updated in place:
    /// registering over our own live record makes the daemon see a name
    /// conflict and list the game twice. Native macOS Bonjour updates its
    /// primary TXT record in place, and the UDP responder updates its live
    /// count atomically.
    pub fn set_open(&mut self, open: u16) {
        if let Some(m) = self.mdns.as_mut() {
            m.set_open(open);
        }
        if let Some(u) = self.udp.as_ref() {
            u.set_open(open);
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn service(info: &GameInfo, instance: &str, host: &str, port: u16) -> Result<ServiceInfo, String> {
    let mut props = vec![
        ("v".to_string(), info.major.to_string()),
        ("name".to_string(), info.name.clone()),
        ("rules".to_string(), info.ruleset.clone()),
        ("free".to_string(), info.free.to_string()),
        ("seats".to_string(), info.seats.to_string()),
    ];
    if let Some(fp) = info.fingerprint {
        props.push(("fp".to_string(), fp.to_hex()));
    }
    Ok(
        ServiceInfo::new(SERVICE, instance, host, "", port, &props[..])
            .map_err(|e| e.to_string())?
            .enable_addr_auto(),
    )
}

// ---------- Browser (mDNS + UDP probe) ----------

/// A game found on the LAN.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub info: GameInfo,
    pub addrs: Vec<SocketAddr>,
}

fn same_host(a: &Found, b: &Found) -> bool {
    match (a.info.fingerprint, b.info.fingerprint) {
        (Some(fa), Some(fb)) => fa == fb,
        (None, None) => a.addrs.iter().any(|addr| b.addrs.contains(addr)),
        _ => false,
    }
}

/// Merge mDNS and UDP-discovered games into one deduplicated, deterministically
/// ordered list. When both backends see the same host, the UDP reply's source
/// address (proven routable) goes first and UDP's live `free` count wins.
fn merge_found(mdns: &[Found], udp: &[Found]) -> Vec<Found> {
    let mut list: Vec<Found> = Vec::new();
    for g in udp.iter().filter(|g| !g.addrs.is_empty()) {
        if let Some(existing) = list.iter_mut().find(|e| same_host(e, g)) {
            existing.info = g.info.clone();
            for &a in &g.addrs {
                if !existing.addrs.contains(&a) && existing.addrs.len() < MAX_ADDRS_PER_GAME {
                    existing.addrs.push(a);
                }
            }
        } else if list.len() < LISTED_MOST {
            let mut copy = g.clone();
            copy.addrs.truncate(MAX_ADDRS_PER_GAME);
            list.push(copy);
        }
    }
    for g in mdns.iter().filter(|g| !g.addrs.is_empty()) {
        if let Some(existing) = list.iter_mut().find(|e| same_host(e, g)) {
            for &a in &g.addrs {
                if !existing.addrs.contains(&a) && existing.addrs.len() < MAX_ADDRS_PER_GAME {
                    existing.addrs.push(a);
                }
            }
        } else if list.len() < LISTED_MOST {
            let mut copy = g.clone();
            copy.addrs.truncate(MAX_ADDRS_PER_GAME);
            list.push(copy);
        }
    }
    list.sort_by(|a, b| {
        a.info
            .name
            .to_ascii_lowercase()
            .cmp(&b.info.name.to_ascii_lowercase())
            .then_with(|| a.addrs.first().cmp(&b.addrs.first()))
    });
    list.truncate(LISTED_MOST);
    list
}

#[cfg(not(target_os = "macos"))]
struct MdnsBrowser {
    daemon: ServiceDaemon,
    rx: mdns_sd::Receiver<ServiceEvent>,
    games: BTreeMap<String, Found>,
}

#[cfg(not(target_os = "macos"))]
impl MdnsBrowser {
    fn new() -> Result<MdnsBrowser, MdnsError> {
        let daemon = ServiceDaemon::new().map_err(|e| MdnsError::Other(e.to_string()))?;
        let rx = daemon
            .browse(SERVICE)
            .map_err(|e| MdnsError::Other(e.to_string()))?;
        Ok(MdnsBrowser {
            daemon,
            rx,
            games: BTreeMap::new(),
        })
    }

    fn refresh(&mut self) {
        self.games.clear();
        let _ = self.daemon.stop_browse(SERVICE);
        if let Ok(rx) = self.daemon.browse(SERVICE) {
            self.rx = rx;
        }
    }

    /// Returns any fingerprints explicitly removed by mDNS so the UDP cache
    /// can drop them promptly too.
    fn poll(&mut self, local_subnets: &[(Ipv4Addr, Ipv4Addr)]) -> Vec<Fingerprint> {
        let mut removed = Vec::new();
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                ServiceEvent::ServiceResolved(s) => {
                    let get = |k: &str| s.get_property_val_str(k).map(str::to_string);
                    // Shown as it reads (proto::clean_text): anyone on the
                    // LAN can advertise anything.
                    let name = get("name").unwrap_or_else(|| s.get_fullname().to_string());
                    let info = GameInfo {
                        name: proto::clean_text(&name, 40),
                        major: get("v").and_then(|v| v.parse().ok()).unwrap_or(u16::MAX),
                        ruleset: proto::clean_text(&get("rules").unwrap_or_default(), 16),
                        free: get("free").and_then(|v| v.parse().ok()).unwrap_or(0),
                        seats: get("seats").and_then(|v| v.parse().ok()).unwrap_or(0),
                        fingerprint: get("fp").and_then(|v| Fingerprint::from_hex(&v)),
                    };
                    let port = s.get_port();
                    let addrs = rank_discovered_addrs(
                        s.get_addresses()
                            .iter()
                            .map(|ip| SocketAddr::new(ip.to_ip_addr(), port)),
                        local_subnets,
                    );
                    let key = s.get_fullname().to_string();
                    if self.games.len() < LISTED_MOST || self.games.contains_key(&key) {
                        self.games.insert(key, Found { info, addrs });
                    }
                }
                ServiceEvent::ServiceRemoved(_, fullname) => {
                    if let Some(old) = self.games.remove(&fullname)
                        && let Some(fp) = old.info.fingerprint
                    {
                        removed.push(fp);
                    }
                }
                _ => {}
            }
        }
        removed
    }

    fn values(&self) -> Vec<Found> {
        self.games.values().cloned().collect()
    }

    fn permission_blocked(&self) -> bool {
        false
    }
}

#[cfg(not(target_os = "macos"))]
impl Drop for MdnsBrowser {
    fn drop(&mut self) {
        let _ = self.daemon.stop_browse(SERVICE);
        let _ = self.daemon.shutdown();
    }
}

struct UdpEntry {
    info: GameInfo,
    addrs: Vec<(SocketAddr, Instant)>,
}

impl UdpEntry {
    fn upsert_addr(
        &mut self,
        addr: SocketAddr,
        now: Instant,
        local_subnets: &[(Ipv4Addr, Ipv4Addr)],
    ) {
        if let Some((_, seen)) = self.addrs.iter_mut().find(|(a, _)| *a == addr) {
            *seen = now;
        } else {
            self.addrs.push((addr, now));
        }
        self.rank_and_cap(local_subnets);
    }

    fn rank_and_cap(&mut self, local_subnets: &[(Ipv4Addr, Ipv4Addr)]) {
        let times: HashMap<SocketAddr, Instant> = self.addrs.iter().copied().collect();
        let ranked = rank_discovered_addrs(times.keys().copied(), local_subnets);
        self.addrs = ranked
            .into_iter()
            .take(MAX_ADDRS_PER_GAME)
            .filter_map(|a| times.get(&a).map(|&t| (a, t)))
            .collect();
    }

    fn expire(&mut self, now: Instant, local_subnets: &[(Ipv4Addr, Ipv4Addr)]) {
        let before = self.addrs.len();
        self.addrs
            .retain(|&(_, seen)| now.duration_since(seen) <= UDP_EXPIRE_AFTER);
        if self.addrs.len() != before && !self.addrs.is_empty() {
            self.rank_and_cap(local_subnets);
        }
    }

    fn to_found(&self) -> Found {
        Found {
            info: self.info.clone(),
            addrs: self.addrs.iter().map(|&(a, _)| a).collect(),
        }
    }
}

struct UdpBrowser {
    sock: UdpSocket,
    targets: Vec<SocketAddr>,
    discovery_port: u16,
    custom_targets: bool,
    last_probe: Option<Instant>,
    send_blocked: bool,
    games: Vec<UdpEntry>,
}

impl UdpBrowser {
    fn new(discovery_port: u16) -> Result<UdpBrowser, String> {
        let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("UDP browser: {e}"))?;
        sock.set_broadcast(true)
            .map_err(|e| format!("UDP browser broadcast: {e}"))?;
        sock.set_nonblocking(true)
            .map_err(|e| format!("UDP browser nonblocking: {e}"))?;
        let mut b = UdpBrowser {
            sock,
            targets: broadcast_targets(discovery_port),
            discovery_port,
            custom_targets: false,
            last_probe: None,
            send_blocked: false,
            games: Vec::new(),
        };
        b.send_probes();
        Ok(b)
    }

    #[cfg(test)]
    fn new_for_targets(targets: Vec<SocketAddr>) -> Result<UdpBrowser, String> {
        let sock = UdpSocket::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        sock.set_nonblocking(true).map_err(|e| e.to_string())?;
        let mut b = UdpBrowser {
            sock,
            targets,
            discovery_port: 0,
            custom_targets: true,
            last_probe: None,
            send_blocked: false,
            games: Vec::new(),
        };
        b.send_probes();
        Ok(b)
    }

    fn send_probes(&mut self) {
        let probe = encode_probe(proto::PROTOCOL_MAJOR);
        let mut lan_attempted = 0usize;
        let mut lan_blocked = 0usize;
        let mut lan_ok = 0usize;
        for &target in &self.targets {
            let is_lan = !target.ip().is_loopback();
            if is_lan {
                lan_attempted += 1;
            }
            match self.sock.send_to(&probe, target) {
                Ok(_) if is_lan => lan_ok += 1,
                Err(e) if is_lan && is_lan_send_blocked(&e) => lan_blocked += 1,
                _ => {}
            }
        }
        if lan_ok > 0 {
            self.send_blocked = false;
        } else if lan_attempted > 0 && lan_blocked == lan_attempted {
            self.send_blocked = true;
        }
        self.last_probe = Some(Instant::now());
    }

    fn refresh(&mut self) {
        self.games.clear();
        self.send_blocked = false;
        if !self.custom_targets {
            self.targets = broadcast_targets(self.discovery_port);
        }
        self.send_probes();
    }

    fn remove_fingerprint(&mut self, fp: Fingerprint) {
        self.games.retain(|e| e.info.fingerprint != Some(fp));
    }

    fn record_reply(
        &mut self,
        info: GameInfo,
        addr: SocketAddr,
        now: Instant,
        local_subnets: &[(Ipv4Addr, Ipv4Addr)],
    ) {
        let existing = match info.fingerprint {
            Some(fp) => self
                .games
                .iter_mut()
                .find(|e| e.info.fingerprint == Some(fp)),
            None => self
                .games
                .iter_mut()
                .find(|e| e.info.fingerprint.is_none() && e.addrs.iter().any(|&(a, _)| a == addr)),
        };
        if let Some(entry) = existing {
            entry.info = info;
            entry.upsert_addr(addr, now, local_subnets);
        } else if self.games.len() < LISTED_MOST {
            let mut entry = UdpEntry {
                info,
                addrs: Vec::new(),
            };
            entry.upsert_addr(addr, now, local_subnets);
            if !entry.addrs.is_empty() {
                self.games.push(entry);
            }
        }
    }

    fn expire_entries(&mut self, now: Instant, local_subnets: &[(Ipv4Addr, Ipv4Addr)]) {
        for entry in &mut self.games {
            entry.expire(now, local_subnets);
        }
        self.games.retain(|e| !e.addrs.is_empty());
    }

    fn poll(&mut self, local_subnets: &[(Ipv4Addr, Ipv4Addr)]) {
        let now = Instant::now();
        if self
            .last_probe
            .is_none_or(|t| now.duration_since(t) >= UDP_PROBE_EVERY)
        {
            self.send_probes();
        }
        // Expire stale addresses and hosts before draining new replies so
        // expired entries cannot occupy the per-host or total caps.
        self.expire_entries(now, local_subnets);
        let mut buf = [0u8; MAX_REPLY_LEN];
        for _ in 0..MAX_DRAIN_PER_POLL {
            match self.sock.recv_from(&mut buf) {
                Ok((n, src)) => {
                    let Some((info, game_port)) = decode_reply(&buf[..n]) else {
                        continue;
                    };
                    if !src.ip().is_loopback() {
                        self.send_blocked = false;
                    }
                    let addr = SocketAddr::new(src.ip(), game_port);
                    self.record_reply(info, addr, now, local_subnets);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }
    }

    fn values(&self) -> Vec<Found> {
        self.games.iter().map(UdpEntry::to_found).collect()
    }

    fn permission_blocked(&self) -> bool {
        self.send_blocked
    }
}

/// Browses for games over both mDNS and UDP LAN probes. Call [`Browser::poll`]
/// regularly; it returns the current deduplicated list.
pub struct Browser {
    mdns: Option<MdnsBrowser>,
    udp: Option<UdpBrowser>,
    mdns_blocked: bool,
    local_subnets: Vec<(Ipv4Addr, Ipv4Addr)>,
    warning: Option<String>,
    _firewall: FirewallNudge,
}

impl Browser {
    pub fn new() -> Result<Browser, String> {
        let firewall = FirewallNudge::start(DISCOVERY_PORT);
        let local_subnets = local_ipv4_subnets();
        let mdns = MdnsBrowser::new();
        let udp = UdpBrowser::new(DISCOVERY_PORT);
        match (mdns, udp) {
            (Ok(m), Ok(u)) => Ok(Browser {
                mdns: Some(m),
                udp: Some(u),
                mdns_blocked: false,
                local_subnets,
                warning: None,
                _firewall: firewall,
            }),
            (Ok(m), Err(eu)) => Ok(Browser {
                mdns: Some(m),
                udp: None,
                mdns_blocked: false,
                local_subnets,
                warning: Some(format!("UDP broadcast unavailable ({eu}); using mDNS only")),
                _firewall: firewall,
            }),
            (Err(em), Ok(u)) => {
                let mdns_blocked = matches!(em, MdnsError::PolicyDenied);
                Ok(Browser {
                    mdns: None,
                    udp: Some(u),
                    mdns_blocked,
                    local_subnets,
                    warning: Some(format!("mDNS unavailable ({em}); using UDP broadcast only")),
                    _firewall: firewall,
                })
            }
            (Err(em), Err(eu)) => Err(format!("mDNS: {em}; UDP: {eu}")),
        }
    }

    /// Non-fatal note if only one discovery backend is active.
    pub fn warning(&self) -> Option<&str> {
        self.warning.as_deref()
    }

    /// Whether the OS appears to be blocking LAN discovery (for example macOS
    /// Local Network Privacy `kDNSServiceErr_PolicyDenied` or blocked UDP
    /// broadcast probes).
    pub fn permission_blocked(&self) -> bool {
        self.mdns_blocked
            || self
                .mdns
                .as_ref()
                .is_some_and(MdnsBrowser::permission_blocked)
            || self
                .udp
                .as_ref()
                .is_some_and(UdpBrowser::permission_blocked)
    }

    /// Clear cached entries and actively re-query both mDNS and UDP broadcast.
    pub fn refresh(&mut self) {
        self.local_subnets = local_ipv4_subnets();
        if let Some(m) = self.mdns.as_mut() {
            m.refresh();
        }
        if let Some(u) = self.udp.as_mut() {
            u.refresh();
        }
    }

    pub fn poll(&mut self) -> Vec<Found> {
        let mut removed = Vec::new();
        if let Some(m) = self.mdns.as_mut() {
            removed = m.poll(&self.local_subnets);
        }
        if let Some(u) = self.udp.as_mut() {
            for fp in removed {
                u.remove_fingerprint(fp);
            }
            u.poll(&self.local_subnets);
        }
        let mdns_list = self
            .mdns
            .as_ref()
            .map_or_else(Vec::new, MdnsBrowser::values);
        let udp_list = self.udp.as_ref().map_or_else(Vec::new, UdpBrowser::values);
        merge_found(&mdns_list, &udp_list)
    }
}

fn sanitize(name: &str) -> String {
    let s: String = name
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-')
        .take(40)
        .collect();
    if s.trim().is_empty() {
        "Wakeline game".to_string()
    } else {
        s
    }
}

fn rand_tag() -> u32 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    h.finish() as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn sa(s: &str) -> SocketAddr {
        s.parse().unwrap()
    }

    #[test]
    fn home_networks_come_first() {
        let rank = |iface: &str, a: &str| reach_rank(iface, ip(a));
        assert_eq!(rank("lo", "127.0.0.1"), None);
        assert_eq!(rank("wlan0", "169.254.3.4"), None);
        assert_eq!(rank("eth0", "fe80::1"), None);
        assert!(rank("wlan0", "192.168.1.20") < rank("tailscale0", "100.101.1.2"));
        assert!(rank("tailscale0", "100.101.1.2") < rank("eth0", "fd00::5"));
        assert!(rank("eth0", "fd00::5") < rank("eth0", "2001:db8::5"));
        // Container and VM bridges rank last.
        assert!(rank("docker0", "172.17.0.1") > rank("eth0", "2001:db8::5"));
        assert!(rank("vEthernet (WSL)", "172.24.0.1") > rank("eth0", "2001:db8::5"));
    }

    #[test]
    fn the_default_port_goes_unsaid() {
        assert_eq!(address_text(sa("192.168.1.20:47430")), "192.168.1.20");
        assert_eq!(address_text(sa("192.168.1.20:5000")), "192.168.1.20:5000");
        assert_eq!(address_text(sa("[fd00::5]:47430")), "fd00::5");
        assert_eq!(address_text(sa("[fd00::5]:5000")), "[fd00::5]:5000");
    }

    #[test]
    fn discovered_addrs_prefer_matching_subnet_over_virtual_bridges() {
        let local = vec![(
            Ipv4Addr::new(192, 168, 1, 50),
            Ipv4Addr::new(255, 255, 255, 0),
        )];
        let ranked = rank_discovered_addrs(
            [
                sa("169.254.10.2:47430"),
                sa("172.17.0.1:47430"),
                sa("100.64.0.9:47430"),
                sa("192.168.1.20:47430"),
                sa("[fe80::1]:47430"),
                sa("[fd00::7]:47430"),
            ],
            &local,
        );
        assert_eq!(ranked[0], sa("192.168.1.20:47430"));
        assert!(!ranked.contains(&sa("169.254.10.2:47430")));
        assert!(!ranked.contains(&sa("[fe80::1]:47430")));
        assert!(ranked.contains(&sa("[fd00::7]:47430")));
    }

    #[test]
    fn udp_reply_round_trips_and_rejects_garbage() {
        let info = GameInfo {
            name: "Alex's game".into(),
            major: proto::PROTOCOL_MAJOR,
            ruleset: "standing".into(),
            free: 2,
            seats: 4,
            fingerprint: Some(Fingerprint([0xAB; 32])),
        };
        let bytes = encode_reply(&info, 2, 47430);
        let (decoded, port) = decode_reply(&bytes).expect("valid reply");
        assert_eq!(decoded, info);
        assert_eq!(port, 47430);

        // Bad magic, truncated buffer, and zero port are all refused.
        assert!(decode_reply(b"not a reply").is_none());
        assert!(decode_reply(&bytes[..bytes.len() - 1]).is_none());
        let zero_port = encode_reply(&info, 2, 0);
        assert!(decode_reply(&zero_port).is_none());
    }

    #[test]
    fn merge_deduplicates_by_fingerprint_and_prefers_udp_source_ip() {
        let fp = Fingerprint([7u8; 32]);
        let mdns = vec![Found {
            info: GameInfo {
                name: "Alex's game".into(),
                major: proto::PROTOCOL_MAJOR,
                ruleset: "standing".into(),
                free: 3,
                seats: 4,
                fingerprint: Some(fp),
            },
            addrs: vec![sa("172.17.0.1:47430"), sa("192.168.1.20:47430")],
        }];
        let udp = vec![Found {
            info: GameInfo {
                name: "Alex's game".into(),
                major: proto::PROTOCOL_MAJOR,
                ruleset: "standing".into(),
                free: 1,
                seats: 4,
                fingerprint: Some(fp),
            },
            addrs: vec![sa("192.168.1.20:47430")],
        }];
        let merged = merge_found(&mdns, &udp);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].info.free, 1);
        assert_eq!(merged[0].addrs[0], sa("192.168.1.20:47430"));
        assert_eq!(merged[0].addrs.len(), 2);
    }

    #[test]
    fn udp_responder_and_browser_find_and_withdraw_on_loopback() {
        let info = GameInfo {
            name: "Loopback game".into(),
            major: proto::PROTOCOL_MAJOR,
            ruleset: "standing".into(),
            free: 2,
            seats: 4,
            fingerprint: Some(Fingerprint([0x42; 32])),
        };
        let responder = UdpResponder::start(&info, 47430, sa("127.0.0.1:0")).unwrap();
        let mut browser = UdpBrowser::new_for_targets(vec![responder.bound]).unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        let found = loop {
            browser.poll(&[]);
            if let Some(f) = browser.values().into_iter().next() {
                break f;
            }
            assert!(Instant::now() < deadline, "UDP probe did not resolve");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(found.info, info);
        assert_eq!(found.addrs, vec![sa("127.0.0.1:47430")]);

        // Closing open seats stops replies; refreshing drops the stale entry.
        responder.set_open(0);
        browser.refresh();
        std::thread::sleep(Duration::from_millis(120));
        browser.poll(&[]);
        assert!(browser.values().is_empty());
    }

    #[test]
    fn fingerprintless_hosts_merge_only_by_shared_addr() {
        let info = |name: &str| GameInfo {
            name: name.into(),
            major: proto::PROTOCOL_MAJOR,
            ruleset: "standing".into(),
            free: 1,
            seats: 2,
            fingerprint: None,
        };
        let host_a = Found {
            info: info("Wakeline game"),
            addrs: vec![sa("192.168.1.20:47430")],
        };
        let host_b = Found {
            info: info("Wakeline game"),
            addrs: vec![sa("192.168.1.30:47430")],
        };
        let host_a_mdns = Found {
            info: info("Wakeline game"),
            addrs: vec![sa("10.0.0.20:47430"), sa("192.168.1.20:47430")],
        };
        let merged = merge_found(&[host_a_mdns, host_b], &[host_a]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].addrs[0], sa("192.168.1.20:47430"));
        assert_eq!(merged[1].addrs, vec![sa("192.168.1.30:47430")]);
    }

    #[test]
    fn udp_entry_expires_stale_addrs_independently_and_caps_count() {
        let local = vec![(
            Ipv4Addr::new(192, 168, 1, 50),
            Ipv4Addr::new(255, 255, 255, 0),
        )];
        let t0 = Instant::now();
        let mut entry = UdpEntry {
            info: GameInfo {
                name: "Host".into(),
                major: proto::PROTOCOL_MAJOR,
                ruleset: "standing".into(),
                free: 1,
                seats: 2,
                fingerprint: Some(Fingerprint([1u8; 32])),
            },
            addrs: Vec::new(),
        };
        entry.upsert_addr(sa("192.168.1.20:47430"), t0, &local);
        let t1 = t0 + UDP_EXPIRE_AFTER + Duration::from_secs(1);
        entry.upsert_addr(sa("10.0.0.20:47430"), t1, &local);
        entry.expire(t1, &local);
        assert_eq!(entry.to_found().addrs, vec![sa("10.0.0.20:47430")]);

        for i in 1..=20u8 {
            entry.upsert_addr(
                SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 1, i)), 47430),
                t1,
                &local,
            );
        }
        assert_eq!(entry.addrs.len(), MAX_ADDRS_PER_GAME);
    }

    #[test]
    fn udp_browser_expires_stale_addrs_before_admitting_fresh_reply() {
        let fp = Fingerprint([0x77; 32]);
        let info = GameInfo {
            name: "Rehomed host".into(),
            major: proto::PROTOCOL_MAJOR,
            ruleset: "standing".into(),
            free: 2,
            seats: 4,
            fingerprint: Some(fp),
        };
        let responder = UdpResponder::start(&info, 47430, sa("127.0.0.1:0")).unwrap();
        let mut browser = UdpBrowser::new_for_targets(vec![responder.bound]).unwrap();
        let local = vec![(
            Ipv4Addr::new(192, 168, 1, 50),
            Ipv4Addr::new(255, 255, 255, 0),
        )];
        let stale = Instant::now() - UDP_EXPIRE_AFTER - Duration::from_secs(1);
        let stale_addrs = (1..=MAX_ADDRS_PER_GAME as u8)
            .map(|i| {
                (
                    SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 1, i)), 47430),
                    stale,
                )
            })
            .collect();
        browser.games.push(UdpEntry {
            info: info.clone(),
            addrs: stale_addrs,
        });

        // Wait until the responder's reply is queued in the socket buffer
        // without polling, then call poll() once so stale addresses and the
        // fresh reply compete in the same poll.
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut peek = [0u8; MAX_REPLY_LEN];
        loop {
            match browser.sock.peek_from(&mut peek) {
                Ok(_) => break,
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "UDP reply was not queued");
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("peek_from failed: {e}"),
            }
        }
        browser.poll(&local);
        let found = browser.values();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].addrs, vec![sa("127.0.0.1:47430")]);
    }

    #[test]
    fn firewall_nudge_ports_are_explicit_and_unique() {
        let from_game = firewall_nudge_ports(crate::DEFAULT_PORT);
        assert_eq!(from_game[0], crate::DEFAULT_PORT);
        assert_eq!(from_game[1], DISCOVERY_PORT);
        assert!(from_game.iter().all(|&p| p != 0));
        assert_eq!(
            from_game.len(),
            from_game.iter().collect::<HashSet<_>>().len()
        );

        // Ephemeral 0 is never included in the candidate list.
        let from_zero = firewall_nudge_ports(0);
        assert_eq!(from_zero[0], DISCOVERY_PORT);
        assert!(from_zero.iter().all(|&p| p != 0));
    }

    #[test]
    fn txt_record_round_trips_and_handles_edge_cases() {
        let info = GameInfo {
            name: "Alex's race".into(),
            major: proto::PROTOCOL_MAJOR,
            ruleset: "standing".into(),
            free: 2,
            seats: 4,
            fingerprint: Some(Fingerprint([0xCD; 32])),
        };
        let encoded = encode_txt_record(&info);
        let props = decode_txt_record(&encoded);
        assert_eq!(game_info_from_props(&props, "fallback"), info);

        // Truncated/garbage TXT bytes never panic and stop cleanly.
        let mut truncated = encoded.clone();
        truncated.pop();
        let partial = decode_txt_record(&truncated);
        assert_eq!(partial.get("name").map(String::as_str), Some("Alex's race"));
        assert!(decode_txt_record(&[0]).is_empty());
        assert!(decode_txt_record(&[200, b'a', b'=', b'b']).is_empty());

        // Oversized UTF-8 value truncates on a character boundary to <= 255 bytes.
        let long = GameInfo {
            name: "é".repeat(200),
            ..info
        };
        let encoded_long = encode_txt_record(&long);
        let props_long = decode_txt_record(&encoded_long);
        let decoded_name = props_long.get("name").expect("name key");
        assert!(decoded_name.len() <= 250);
        assert!(decoded_name.chars().all(|c| c == 'é'));
    }

    #[test]
    fn bsd_sockaddr_parses_ipv4_and_ipv6() {
        let mut v4 = [0u8; 16];
        v4[0] = 16;
        v4[1] = 2;
        v4[4..8].copy_from_slice(&[192, 168, 1, 42]);
        assert_eq!(parse_bsd_sockaddr(2, &v4), Some(ip("192.168.1.42")));
        assert_eq!(parse_bsd_sockaddr(2, &v4[..7]), None);

        let mut v6 = [0u8; 28];
        v6[0] = 28;
        v6[1] = 30;
        v6[8..24].copy_from_slice(&std::net::Ipv6Addr::new(0xfd00, 0, 0, 0, 0, 0, 0, 7).octets());
        assert_eq!(parse_bsd_sockaddr(30, &v6), Some(ip("fd00::7")));
        assert_eq!(parse_bsd_sockaddr(30, &v6[..23]), None);
        assert_eq!(parse_bsd_sockaddr(99, &v6), None);
    }

    #[test]
    fn policy_and_send_block_classifiers_cover_macos_errors() {
        assert!(is_dns_sd_policy_denied(-65570));
        assert!(is_dns_sd_policy_denied(-65555));
        assert!(!is_dns_sd_policy_denied(0));
        assert!(!is_dns_sd_policy_denied(-65554));

        assert!(is_lan_send_blocked_raw(
            ErrorKind::PermissionDenied,
            None,
            false
        ));
        assert!(is_lan_send_blocked_raw(ErrorKind::Other, Some(65), true));
        assert!(is_lan_send_blocked_raw(ErrorKind::Other, Some(1), true));
        assert!(!is_lan_send_blocked_raw(ErrorKind::Other, Some(65), false));
        assert!(!is_lan_send_blocked_raw(
            ErrorKind::WouldBlock,
            Some(35),
            true
        ));
    }
}
