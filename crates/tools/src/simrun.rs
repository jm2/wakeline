// SPDX-License-Identifier: GPL-3.0-or-later
//! `simrun`: bot matches with no window, for tuning and checking the sim.
//!
//! Plays matches between bots as fast as the machine allows and reports
//! who won, how long rounds last, what a tick costs (the sim must run a
//! thousand a second with room to spare for rollbacks), and whether a
//! second run of the same match ends in the same state.
//!
//! usage: simrun [--players N] [--matches N] [--mode MODE] [--rounds N] [--seed N]
//!               [--arena N] [--levels easy,normal,hard] [--rule NAME=VALUE]...
//!
//! Bot levels are dealt round the seats from `--levels`, so
//! `--levels normal,hard` pits the two against each other evenly. Modes
//! are standing, points and deathmatch, each with its own default rules;
//! `--rounds` sets the round wins to take a standing match, or the rounds
//! in a points match.

use std::time::Instant;

use sim::{Event, Mode, Phase, Ruleset, Tick, World};

struct Opts {
    players: usize,
    matches: u32,
    mode: Mode,
    rounds: Option<u16>,
    seed: u64,
    arena: u32,
    levels: Vec<ai::Level>,
    /// Ruleset overrides, by field name (see sim's Ruleset).
    rules: Vec<(String, u32)>,
}

const USAGE: &str =
    "usage: simrun [--players N] [--matches N] [--mode MODE] [--rounds N] [--seed N]
              [--arena N] [--levels easy,normal,hard] [--rule NAME=VALUE]...
modes: standing, points, deathmatch
rules: speed, speed_max, ramp_after_ms, speed_ramp, walls_linger_ms, grind_accel, rubber,
       turn_delay_ms, trail, respawn_ms, time_limit_ms, kills_to_win, points_outlive,
       points_kill";

fn parse() -> Result<Opts, String> {
    let mut o = Opts {
        players: 6,
        matches: 3,
        mode: Mode::Standing,
        rounds: None,
        seed: 1,
        arena: 160,
        levels: ai::Level::ALL.to_vec(),
        rules: Vec::new(),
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
            "--rounds" => o.rounds = Some(num("--rounds")?.clamp(1, 100) as u16),
            "--mode" => {
                let v = args.next().ok_or("--mode needs a mode")?;
                o.mode = Mode::from_key(&v).ok_or_else(|| format!("--mode: no mode {v}"))?;
            }
            "--seed" => o.seed = num("--seed")?,
            "--arena" => o.arena = num("--arena")?.clamp(32, 1024) as u32,
            "--levels" => {
                let v = args.next().ok_or("--levels needs a list")?;
                o.levels = v
                    .split(',')
                    .map(|l| {
                        ai::Level::ALL
                            .into_iter()
                            .find(|x| x.name().eq_ignore_ascii_case(l.trim()))
                            .ok_or_else(|| format!("--levels: no level {l}"))
                    })
                    .collect::<Result<_, _>>()?;
                if o.levels.is_empty() {
                    return Err("--levels needs at least one level".into());
                }
            }
            "--rule" => {
                let v = args.next().ok_or("--rule needs NAME=VALUE")?;
                let (k, n) = v.split_once('=').ok_or("--rule needs NAME=VALUE")?;
                let n = n.parse().map_err(|_| format!("--rule {k}: not a number"))?;
                set_rule(&mut Ruleset::default(), k, n)?;
                o.rules.push((k.to_string(), n));
            }
            "-h" | "--help" => return Err(USAGE.into()),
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
    deaths: Vec<u16>,
    /// Each round's winner, if any.
    round_winners: Vec<Option<u16>>,
    /// Each round's racing time, in ticks.
    round_ticks: Vec<Tick>,
}

/// Set one ruleset field by name.
fn set_rule(r: &mut Ruleset, name: &str, v: u32) -> Result<(), String> {
    match name {
        "speed" => r.speed = v,
        "speed_max" => r.speed_max = v,
        "ramp_after_ms" => r.ramp_after_ms = v,
        "speed_ramp" => r.speed_ramp = v,
        "walls_linger_ms" => r.walls_linger_ms = v,
        "grind_accel" => r.grind_accel = v,
        "rubber" => r.rubber = v,
        "turn_delay_ms" => r.turn_delay_ms = v,
        "trail" => r.trail = v,
        "respawn_ms" => r.respawn_ms = v,
        "time_limit_ms" => r.time_limit_ms = v,
        "kills_to_win" => r.kills_to_win = v.min(u32::from(u16::MAX)) as u16,
        "points_outlive" => r.points_outlive = v.min(u32::from(u16::MAX)) as u16,
        "points_kill" => r.points_kill = v.min(u32::from(u16::MAX)) as u16,
        _ => return Err(format!("--rule: no rule {name}")),
    }
    Ok(())
}

/// The level a seat's bot plays at.
fn level_of(o: &Opts, p: usize) -> ai::Level {
    o.levels[p % o.levels.len()]
}

/// One match of bots, levels dealt round the seats.
fn play(o: &Opts, seed: u64) -> Outcome {
    let mut rules = Ruleset {
        arena: Ruleset::arena_for(o.players, o.arena),
        ..Ruleset::for_mode(o.mode)
    };
    if let Some(n) = o.rounds {
        rules.rounds_to_win = n;
        rules.rounds = n;
    }
    for (k, v) in &o.rules {
        let _ = set_rule(&mut rules, k, *v);
    }
    let mut w = World::new(rules, o.players, 0);
    let mut bots: Vec<ai::Bot> = (0..o.players)
        .map(|p| ai::Bot::new(p as u16, level_of(o, p), seed.wrapping_add(p as u64)))
        .collect();
    let mut events = Vec::new();
    let mut costs = Vec::new();
    let mut rounds = 0;
    let (mut round_winners, mut round_ticks, mut went) = (Vec::new(), Vec::new(), 0);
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
        for e in &events {
            match e {
                Event::Go => went = w.tick,
                Event::RoundOver { winner } => {
                    rounds += 1;
                    round_winners.push(*winner);
                    round_ticks.push(w.tick - went);
                }
                _ => {}
            }
        }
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
        deaths: w.players.iter().map(|p| p.deaths).collect(),
        round_winners,
        round_ticks,
    }
}

/// n / d to one decimal place.
fn tenths(n: u64, d: u64) -> String {
    let x = n * 10 / d.max(1);
    format!("{}.{}", x / 10, x % 10)
}

fn main() {
    let o = match parse() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    // Match wins, round wins and kills, by level (indexed as Level::ALL).
    let mut wins = [0u32; 3];
    let mut round_wins = [0u32; 3];
    let mut kills = [0u32; 3];
    let mut deaths = [0u32; 3];
    let mut seats = [0u32; 3];
    let mut lengths: Vec<Tick> = Vec::new();
    let idx = |l: ai::Level| ai::Level::ALL.iter().position(|&x| x == l).unwrap_or(0);
    let mut all_costs = Vec::new();
    let mut ticks: u64 = 0;
    let mut rounds: u64 = 0;
    let mut same = true;
    for m in 0..o.matches {
        let seed = o.seed.wrapping_add(u64::from(m) * 7919);
        let a = play(&o, seed);
        let b = play(&o, seed);
        same &= a.hash == b.hash && a.ticks == b.ticks;
        let level = a.winner.map(|p| idx(level_of(&o, usize::from(p))));
        if let Some(l) = level {
            wins[l] += 1;
        }
        for &rw in a.round_winners.iter().flatten() {
            round_wins[idx(level_of(&o, usize::from(rw)))] += 1;
        }
        for (p, &k) in a.kills.iter().enumerate() {
            kills[idx(level_of(&o, p))] += u32::from(k);
        }
        for (p, &d) in a.deaths.iter().enumerate() {
            deaths[idx(level_of(&o, p))] += u32::from(d);
        }
        for p in 0..o.players {
            seats[idx(level_of(&o, p))] += 1;
        }
        lengths.extend(&a.round_ticks);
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
    // Per seat, so a level dealt more seats isn't flattered.
    for (i, l) in ai::Level::ALL.iter().enumerate() {
        if seats[i] == 0 {
            continue;
        }
        let per_seat = |n: u32| tenths(u64::from(n), u64::from(seats[i]));
        println!(
            "{:<6} match wins {:>3}, per seat: round wins {:>5}, kills {:>5}, deaths {:>5}",
            l.name(),
            wins[i],
            per_seat(round_wins[i]),
            per_seat(kills[i]),
            per_seat(deaths[i]),
        );
    }
    lengths.sort_unstable();
    let pick = |q: usize| {
        lengths
            .get((lengths.len().max(1) - 1) * q / 100)
            .copied()
            .unwrap_or(0)
    };
    // Ticks are milliseconds at the default rate.
    let secs = |t: Tick| tenths(u64::from(t), 1000);
    if !lengths.is_empty() {
        println!(
            "racing time per round: median {} s, 90th {} s, longest {} s",
            secs(pick(50)),
            secs(pick(90)),
            secs(lengths.last().copied().unwrap_or(0)),
        );
    }
    let per = |n: u64| tenths(ticks / n.max(1), 1000);
    println!(
        "{} riders, {}: {} rounds, {} ticks; mean match {} s, mean round {} s",
        o.players,
        o.mode.key(),
        rounds,
        ticks,
        per(u64::from(o.matches)),
        per(rounds),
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
