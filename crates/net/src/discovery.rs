// SPDX-License-Identifier: GPL-3.0-or-later
//! LAN discovery over mDNS/DNS-SD (ADR 0008): hosts advertise
//! `_wakeline._udp`, and joiners browse for it.

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};

use crate::tls::Fingerprint;

pub const SERVICE: &str = "_wakeline._udp.local.";

/// Games a browser lists at most: anyone on the LAN can advertise, so a
/// flood of adverts mustn't grow the list without end.
const LISTED_MOST: usize = 64;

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

/// An advertised game; dropping it withdraws the advert.
pub struct Advert {
    daemon: ServiceDaemon,
    fullname: String,
    info: GameInfo,
    instance: String,
    host: String,
    port: u16,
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

/// How good `ip` on interface `iface` is for others to join at: lower is
/// better, None for never.
fn reach_rank(iface: &str, ip: IpAddr) -> Option<u8> {
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return None;
    }
    let class = match ip {
        IpAddr::V4(v4) if v4.is_link_local() => return None,
        IpAddr::V4(v4) if v4.is_private() => 0,
        IpAddr::V4(_) => 1,
        // Link-local IPv6 needs a scope to be typed, so it's no use here.
        IpAddr::V6(v6) if v6.segments()[0] & 0xffc0 == 0xfe80 => return None,
        // Unique local (fc00::/7), then global.
        IpAddr::V6(v6) if v6.segments()[0] & 0xfe00 == 0xfc00 => 2,
        IpAddr::V6(_) => 3,
    };
    const VIRTUAL: [&str; 11] = [
        "docker", "br-", "veth", "virbr", "vboxnet", "vmnet", "podman", "cni", "flannel", "lxc",
        "lxd",
    ];
    let virt = VIRTUAL.iter().any(|p| iface.starts_with(p));
    Some(class + if virt { 10 } else { 0 })
}

/// An address as people should type it: no port when it's the default.
pub fn address_text(a: SocketAddr) -> String {
    if a.port() == crate::DEFAULT_PORT {
        a.ip().to_string()
    } else {
        a.to_string()
    }
}

pub fn advertise(info: &GameInfo, port: u16) -> Result<Advert, String> {
    let daemon = ServiceDaemon::new().map_err(|e| e.to_string())?;
    // Instance names must be unique on the LAN: add a random suffix.
    let tag: u32 = rand_tag();
    let instance = format!("{} {:04x}", sanitize(&info.name), tag & 0xffff);
    let host = format!("wakeline-{tag:08x}.local.");
    let svc = service(info, &instance, &host, port)?;
    let fullname = svc.get_fullname().to_string();
    daemon.register(svc).map_err(|e| e.to_string())?;
    Ok(Advert {
        daemon,
        fullname,
        info: info.clone(),
        instance,
        host,
        port,
    })
}

impl Advert {
    /// Keep the advert in step with the lobby: withdraw it when no seat is
    /// open (full, or started), so browsers only list games they can join,
    /// and announce it again, under a fresh name, if seats open up.
    ///
    /// The open-seat count isn't updated in place: registering over our own
    /// live record makes the daemon see a name conflict and list the game
    /// twice.
    pub fn set_open(&mut self, open: u16) {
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
}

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

impl Drop for Advert {
    fn drop(&mut self) {
        let _ = self.daemon.unregister(&self.fullname);
        let _ = self.daemon.shutdown();
    }
}

/// A game found on the LAN.
#[derive(Clone, Debug)]
pub struct Found {
    pub info: GameInfo,
    pub addrs: Vec<SocketAddr>,
}

/// Browses for games. Call [`Browser::poll`] regularly; it returns the
/// current list.
pub struct Browser {
    daemon: ServiceDaemon,
    rx: mdns_sd::Receiver<ServiceEvent>,
    games: BTreeMap<String, Found>,
}

impl Browser {
    pub fn new() -> Result<Browser, String> {
        let daemon = ServiceDaemon::new().map_err(|e| e.to_string())?;
        let rx = daemon.browse(SERVICE).map_err(|e| e.to_string())?;
        Ok(Browser {
            daemon,
            rx,
            games: BTreeMap::new(),
        })
    }

    pub fn poll(&mut self) -> Vec<Found> {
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
                    // Only addresses a game could be at.
                    let mut addrs: Vec<SocketAddr> = s
                        .get_addresses_v4()
                        .into_iter()
                        .filter(|ip| {
                            !(ip.is_unspecified() || ip.is_multicast() || ip.is_broadcast())
                        })
                        .map(|ip| SocketAddr::new(ip.into(), port))
                        .collect();
                    addrs.sort();
                    let key = s.get_fullname().to_string();
                    if self.games.len() < LISTED_MOST || self.games.contains_key(&key) {
                        self.games.insert(key, Found { info, addrs });
                    }
                }
                ServiceEvent::ServiceRemoved(_, fullname) => {
                    self.games.remove(&fullname);
                }
                _ => {}
            }
        }
        self.games.values().cloned().collect()
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.daemon.stop_browse(SERVICE);
        let _ = self.daemon.shutdown();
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

    #[test]
    fn home_networks_come_first() {
        let rank = |iface: &str, a: &str| reach_rank(iface, ip(a));
        assert_eq!(rank("lo", "127.0.0.1"), None);
        assert_eq!(rank("wlan0", "169.254.3.4"), None);
        assert_eq!(rank("eth0", "fe80::1"), None);
        assert!(rank("wlan0", "192.168.1.20") < rank("tailscale0", "100.101.1.2"));
        assert!(rank("tailscale0", "100.101.1.2") < rank("eth0", "fd00::5"));
        assert!(rank("eth0", "fd00::5") < rank("eth0", "2001:db8::5"));
        // A container bridge's private address is last among IPv4.
        assert!(rank("docker0", "172.17.0.1") > rank("eth0", "2001:db8::5"));
    }

    #[test]
    fn the_default_port_goes_unsaid() {
        let a = |s: &str| s.parse::<SocketAddr>().unwrap();
        assert_eq!(address_text(a("192.168.1.20:47430")), "192.168.1.20");
        assert_eq!(address_text(a("192.168.1.20:5000")), "192.168.1.20:5000");
        assert_eq!(address_text(a("[fd00::5]:47430")), "fd00::5");
        assert_eq!(address_text(a("[fd00::5]:5000")), "[fd00::5]:5000");
    }
}
