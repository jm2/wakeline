// SPDX-License-Identifier: GPL-3.0-or-later
//! `simrun`: bot matches with no window, for tuning and checking the sim.
//!
//! Plays matches between bots as fast as the machine allows and reports
//! who won, how long rounds last, what a tick costs (the sim must run a
//! thousand a second with room to spare for rollbacks), and whether a
//! second run of the same match ends in the same state.
//!
//! usage: simrun [--players N] [--matches N] [--rounds N] [--seed N] [--arena N]

use std::time::Instant;

use sim::{Event, Phase, Ruleset, Tick, World};

struct Opts {
    players: usize,
    matches: u32,
    rounds: u16,
    seed: u64,
    arena: u32,
}

fn parse() -> Result<Opts, String> {
    let mut o = Opts {
        players: 6,
        matches: 3,
        rounds: 5,
        seed: 1,
        arena: 160,
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut num = |name: &str| -> Result<u64, String> {
            args.next()
                .and_then(|v| v.parse().ok())
                .ok_or_else(|| format!("{name} needs a number"))
        };
        match a.as_str() {
            "--players" => o.players = num("--players")?.clamp(1, 16) as usize,
            "--matches" => o.matches = num("--matches")?.max(1) as u32,
            "--rounds" => o.rounds = num("--rounds")?.clamp(1, 100) as u16,
            "--seed" => o.seed = num("--seed")?,
            "--arena" => o.arena = num("--arena")?.clamp(32, 1024) as u32,
            "-h" | "--help" => {
                return Err(
                    "usage: simrun [--players N] [--matches N] [--rounds N] [--seed N] [--arena N]"
                        .into(),
                );
            }
            other => return Err(format!("unknown option {other}")),
        }
    }
    Ok(o)
}

struct Outcome {
    hash: u64,
    ticks: Tick,
    winner: Option<u16>,
    rounds: u16,
    /// Nanoseconds per tick, sorted.
    costs: Vec<u64>,
    kills: Vec<u16>,
}

/// One match of bots, levels dealt round the seats.
fn play(o: &Opts, seed: u64) -> Outcome {
    let rules = Ruleset {
        rounds_to_win: o.rounds,
        arena: Ruleset::arena_for(o.players, o.arena),
        ..Ruleset::default()
    };
    let mut w = World::new(rules, o.players, 0);
    let mut bots: Vec<ai::Bot> = (0..o.players)
        .map(|p| ai::Bot::new(p as u16, ai::Level::ALL[p % 3], seed.wrapping_add(p as u64)))
        .collect();
    let mut events = Vec::new();
    let mut costs = Vec::new();
    let mut rounds = 0;
    let limit = 20 * 60 * w.rules.tick_hz;
    while !matches!(w.phase, Phase::Done { .. }) && w.tick < limit {
        let t0 = Instant::now();
        for (p, b) in bots.iter_mut().enumerate() {
            if let Some(i) = b.think(&w) {
                w.apply(p as u16, i);
            }
        }
        events.clear();
        w.step(&mut events);
        costs.push(t0.elapsed().as_nanos() as u64);
        rounds += events
            .iter()
            .filter(|e| matches!(e, Event::RoundOver { .. }))
            .count() as u16;
    }
    costs.sort_unstable();
    Outcome {
        hash: w.hash(),
        ticks: w.tick,
        winner: match w.phase {
            Phase::Done { winner } => winner,
            _ => None,
        },
        rounds,
        costs,
        kills: w.players.iter().map(|p| p.kills).collect(),
    }
}

fn main() {
    let o = match parse() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let mut wins = [0u32; 3];
    let mut all_costs = Vec::new();
    let mut ticks: u64 = 0;
    let mut rounds: u64 = 0;
    let mut same = true;
    for m in 0..o.matches {
        let seed = o.seed.wrapping_add(u64::from(m) * 7919);
        let a = play(&o, seed);
        let b = play(&o, seed);
        same &= a.hash == b.hash && a.ticks == b.ticks;
        let level = a.winner.map(|p| usize::from(p) % 3);
        if let Some(l) = level {
            wins[l] += 1;
        }
        println!(
            "match {}: {} rounds in {}.{:03} s of play, winner {}, kills {:?}",
            m + 1,
            a.rounds,
            a.ticks / 1000,
            a.ticks % 1000,
            match (a.winner, level) {
                (Some(p), Some(l)) => format!("rider {p} ({})", ai::Level::ALL[l].name()),
                _ => "none (time limit)".into(),
            },
            a.kills
        );
        ticks += u64::from(a.ticks);
        rounds += u64::from(a.rounds);
        all_costs.extend(a.costs);
    }
    all_costs.sort_unstable();
    let at = |q: usize| all_costs[(all_costs.len() - 1) * q / 100];
    let mean = all_costs.iter().sum::<u64>() / all_costs.len().max(1) as u64;
    println!(
        "wins by level: Easy {}, Normal {}, Hard {}",
        wins[0], wins[1], wins[2]
    );
    let round_ms = ticks * 1000 / rounds.max(1) / 1000;
    println!(
        "{} riders: {} rounds, {} ticks; mean round {}.{} s",
        o.players,
        rounds,
        ticks,
        round_ms / 1000,
        round_ms % 1000 / 100
    );
    println!(
        "tick cost (sim and bots): mean {} ns, median {} ns, 99th {} ns, max {} ns",
        mean,
        at(50),
        at(99),
        all_costs.last().copied().unwrap_or(0)
    );
    // ns per tick × 1000 ticks = ns per second of play; / 1000 for µs.
    println!(
        "a second of play (1000 ticks) costs about {} µs of one core",
        mean
    );
    println!(
        "replaying each match from its seed: {}",
        if same { "identical" } else { "DIFFERENT" }
    );
    if !same {
        std::process::exit(1);
    }
}
