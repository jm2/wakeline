// SPDX-License-Identifier: GPL-3.0-or-later
//! A headless Wakeline host for the LAN.
//!
//! ```text
//! wakeline-server [--humans N] [--bots N] [--level easy|normal|hard]
//!                 [--port P] [--name NAME] [--arena CELLS] [--rounds N]
//!                 [--window MS] [--no-advert]
//! ```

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
    let mut args = std::env::args().skip(1);
    fn num<T: std::str::FromStr>(v: Option<String>, flag: &str) -> Result<T, String> {
        v.and_then(|s| s.parse().ok())
            .ok_or_else(|| format!("{flag} needs a number"))
    }
    while let Some(a) = args.next() {
        match a.as_str() {
            "--humans" => cfg.humans = num(args.next(), "--humans")?,
            "--bots" => bots = num(args.next(), "--bots")?,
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
            "--rounds" => cfg.rules.rounds_to_win = num(args.next(), "--rounds")?,
            "--window" => cfg.window_ms = num(args.next(), "--window")?,
            "--no-advert" => cfg.advertise = false,
            "-h" | "--help" => {
                return Err("usage: wakeline-server [--humans N] [--bots N] \
                            [--level easy|normal|hard] [--port P] [--name NAME] \
                            [--arena CELLS] [--rounds N] [--window MS] [--no-advert]"
                    .into());
            }
            other => return Err(format!("unknown option {other}")),
        }
    }
    cfg.bots = vec![level; bots];
    cfg.bind = Some(std::net::SocketAddr::from(([0, 0, 0, 0], port)));
    let handle = net::start(cfg.clone())?;
    if let (Some(a), Some(fp)) = (handle.addr, handle.fingerprint) {
        println!("{} on {a}", cfg.name);
        println!("waiting for {} player(s); {} bot(s)", cfg.humans, bots);
        println!("certificate fingerprint {}", fp.short());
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
