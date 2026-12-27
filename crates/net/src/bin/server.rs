// SPDX-License-Identifier: GPL-3.0-or-later
//! A headless Wakeline host for the LAN.
//!
//! ```text
//! wakeline-server [--humans N] [--bots N] [--level easy|normal|hard]
//!                 [--port P] [--name NAME] [--arena CELLS]
//!                 [--mode standing|points|deathmatch] [--rounds N]
//!                 [--minutes N] [--kills N] [--trail CELLS]
//!                 [--window MS] [--grace SECS] [--no-stand-in] [--no-advert]
//! ```
//!
//! `--rounds` is the round wins that take a standing match, or the rounds
//! in a points match; `--minutes` and `--kills` end a deathmatch; `--trail`
//! is how much of each trail stands (0 for all of it). Each mode has its
//! own defaults.
//!
//! A player whose connection drops mid-match keeps their rider, and a bot
//! rides it until they're back: after `--grace` seconds (default 0, since
//! a cycle nobody steers soon crashes), or never with `--no-stand-in`.

use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<(), String> {
    let mut cfg = net::ServerConfig {
        name: "Wakeline LAN game".into(),
        humans: 2,
        bots: Vec::new(),
        advertise: true,
        ..net::ServerConfig::default()
    };
    let mut port = net::DEFAULT_PORT;
    let mut bots = 0usize;
    let mut level = ai::Level::Normal;
    let mut mode = sim::Mode::Standing;
    let (mut rounds, mut minutes, mut kills, mut trail) = (None, None, None, None);
    let mut args = std::env::args().skip(1);
    fn num<T: std::str::FromStr>(v: Option<String>, flag: &str) -> Result<T, String> {
        v.and_then(|s| s.parse().ok())
            .ok_or_else(|| format!("{flag} needs a number"))
    }
    while let Some(a) = args.next() {
        match a.as_str() {
            "--humans" => cfg.humans = num(args.next(), "--humans")?,
            // Riders past 16 a match are never seated: past this, a number
            // means nothing but memory.
            "--bots" => bots = num::<usize>(args.next(), "--bots")?.min(64),
            "--level" => {
                let v = args.next().unwrap_or_default();
                level = ai::Level::ALL
                    .into_iter()
                    .find(|l| l.name().eq_ignore_ascii_case(&v))
                    .ok_or("--level needs easy, normal or hard")?;
            }
            "--port" => port = num(args.next(), "--port")?,
            "--name" => cfg.name = args.next().ok_or("--name needs a name")?,
            "--arena" => cfg.arena = num(args.next(), "--arena")?,
            "--mode" => {
                let v = args.next().unwrap_or_default();
                mode =
                    sim::Mode::from_key(&v).ok_or("--mode needs standing, points or deathmatch")?;
            }
            "--rounds" => rounds = Some(num::<u16>(args.next(), "--rounds")?),
            "--minutes" => minutes = Some(num::<u32>(args.next(), "--minutes")?),
            "--kills" => kills = Some(num::<u16>(args.next(), "--kills")?),
            "--trail" => trail = Some(num::<u32>(args.next(), "--trail")?),
            "--window" => cfg.window_ms = num(args.next(), "--window")?,
            "--grace" => {
                cfg.grace_ms = num::<u32>(args.next(), "--grace")?.saturating_mul(1000);
            }
            "--no-stand-in" => cfg.stand_in = false,
            "--no-advert" => cfg.advertise = false,
            "-h" | "--help" => {
                return Err("usage: wakeline-server [--humans N] [--bots N] \
                            [--level easy|normal|hard] [--port P] [--name NAME] \
                            [--arena CELLS] [--mode standing|points|deathmatch] \
                            [--rounds N] [--minutes N] [--kills N] [--trail CELLS] \
                            [--window MS] [--grace SECS] [--no-stand-in] [--no-advert]"
                    .into());
            }
            other => return Err(format!("unknown option {other}")),
        }
    }
    cfg.rules = sim::Ruleset::for_mode(mode);
    if let Some(n) = rounds {
        cfg.rules.rounds_to_win = n;
        cfg.rules.rounds = n;
    }
    if let Some(m) = minutes {
        cfg.rules.time_limit_ms = m.saturating_mul(60_000);
    }
    if let Some(k) = kills {
        cfg.rules.kills_to_win = k;
    }
    if let Some(t) = trail {
        cfg.rules.trail = t.saturating_mul(1000);
    }
    cfg.bots = vec![level; bots];
    cfg.bind = Some(std::net::SocketAddr::from(([0, 0, 0, 0], port)));
    let handle = net::start(cfg.clone())?;
    if let (Some(a), Some(fp)) = (handle.addr, handle.fingerprint) {
        println!("{} on {a}", cfg.name);
        println!("waiting for {} player(s); {} bot(s)", cfg.humans, bots);
        println!("certificate fingerprint {}", fp.short());
        if let Some(w) = &handle.discovery_warning {
            eprintln!("warning: {w}");
        }
        let addrs: Vec<String> = handle
            .lan_addrs()
            .into_iter()
            .map(net::discovery::address_text)
            .collect();
        if !addrs.is_empty() {
            println!(
                "players can pick it from Join LAN game, or join by address: {}",
                addrs.join(", ")
            );
        }
    }
    while !handle.finished() {
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    Ok(())
}
