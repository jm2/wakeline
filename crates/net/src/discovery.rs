// SPDX-License-Identifier: GPL-3.0-or-later
//! LAN discovery over mDNS/DNS-SD (ADR 0008): hosts advertise
//! `_wakeline._udp`, and joiners browse for it.

use std::collections::BTreeMap;
use std::net::SocketAddr;

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};

use crate::tls::Fingerprint;

pub const SERVICE: &str = "_wakeline._udp.local.";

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
                    let info = GameInfo {
                        name: get("name").unwrap_or_else(|| s.get_fullname().to_string()),
                        major: get("v").and_then(|v| v.parse().ok()).unwrap_or(u16::MAX),
                        ruleset: get("rules").unwrap_or_default(),
                        free: get("free").and_then(|v| v.parse().ok()).unwrap_or(0),
                        seats: get("seats").and_then(|v| v.parse().ok()).unwrap_or(0),
                        fingerprint: get("fp").and_then(|v| Fingerprint::from_hex(&v)),
                    };
                    let port = s.get_port();
                    let mut addrs: Vec<SocketAddr> = s
                        .get_addresses_v4()
                        .into_iter()
                        .map(|ip| SocketAddr::new(ip.into(), port))
                        .collect();
                    addrs.sort();
                    self.games
                        .insert(s.get_fullname().to_string(), Found { info, addrs });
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
