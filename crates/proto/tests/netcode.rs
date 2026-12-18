// SPDX-License-Identifier: GPL-3.0-or-later
//! The whole input path on a simulated network: followers make inputs at
//! their own present, the host rules on each one's tick and relays it, all
//! with random delays each way; at the end every follower's world must be
//! the host's, tick for tick.

use proto::{Follower, Stamped, Sync, Timeline};
use sim::{Input, Mode, Phase, Ruleset, Tick, Turn, World};

struct Lcg(u64);
impl Lcg {
    fn next(&mut self, n: u32) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as u32) % n
    }
}

const WINDOW: Tick = 150;

fn run(seed: u64, max_delay: u32, ticks: Tick) -> (u64, Vec<u64>, proto::Stats) {
    let players = 4u16;
    let start = 1000;
    let rules = Ruleset {
        rounds_to_win: 0,
        ..Ruleset::default()
    };
    let world = World::new(rules, usize::from(players), start);
    let mut host = Timeline::new(world.clone(), WINDOW + 50);
    let mut fs: Vec<Follower> = (0..players)
        .map(|p| {
            Follower::new(Sync {
                world: world.compacted(),
                inputs: vec![],
                names: vec![String::new(); usize::from(players)],
                bots: vec![false; usize::from(players)],
                you: Some(p),
                next_seq: 0,
            })
            .unwrap()
        })
        .collect();
    let mut g = Lcg(seed);
    // In flight: (arrival tick, to host?, follower index, input).
    let mut up: Vec<(Tick, Stamped)> = Vec::new();
    let mut down: Vec<(Tick, usize, Stamped)> = Vec::new();
    for now in start..start + ticks {
        host.advance_to(now);
        for f in &mut fs {
            f.timeline.advance_to(now + 1);
        }
        // Arrivals at the host: rule, apply, relay.
        let (here, later): (Vec<_>, Vec<_>) = up.drain(..).partition(|(t, _)| *t <= now);
        up = later;
        for (_, s) in here {
            let s = Stamped {
                tick: host.accept(s.tick, WINDOW),
                ..s
            };
            host.insert(s).expect("within the window");
            for i in 0..fs.len() {
                down.push((now + g.next(max_delay + 1), i, s));
            }
        }
        let (here, later): (Vec<_>, Vec<_>) = down.drain(..).partition(|(t, _, _)| *t <= now);
        down = later;
        for (_, i, s) in here {
            fs[i].relayed(s);
        }
        // Followers press keys now and then.
        for f in &mut fs {
            if g.next(60) == 0 {
                let input = match g.next(6) {
                    0 => Input::Brake(true),
                    1 => Input::Brake(false),
                    2 | 3 => Input::Turn(Turn::Left),
                    _ => Input::Turn(Turn::Right),
                };
                if let Some(s) = f.local(input) {
                    up.push((now + g.next(max_delay + 1), s));
                }
            }
        }
    }
    // Let everything land, then bring everyone to the same tick.
    let end = start + ticks + 2 * max_delay + 2;
    for now in start + ticks..end {
        host.advance_to(now);
        let (here, later): (Vec<_>, Vec<_>) = up.drain(..).partition(|(t, _)| *t <= now);
        up = later;
        for (_, s) in here {
            let s = Stamped {
                tick: host.accept(s.tick, WINDOW),
                ..s
            };
            host.insert(s).expect("within the window");
            for i in 0..fs.len() {
                down.push((now + 1, i, s));
            }
        }
        let (here, later): (Vec<_>, Vec<_>) = down.drain(..).partition(|(t, _, _)| *t <= now);
        down = later;
        for (_, i, s) in here {
            fs[i].relayed(s);
        }
    }
    host.advance_to(end);
    let mut hashes = Vec::new();
    let mut stats = proto::Stats::default();
    for f in &mut fs {
        assert!(!f.lost);
        f.timeline.advance_to(end);
        hashes.push(f.timeline.world().hash());
        stats.rollbacks += f.timeline.stats.rollbacks;
        stats.deepest = stats.deepest.max(f.timeline.stats.deepest);
    }
    assert!(!matches!(host.world().phase, Phase::Countdown { .. }));
    (host.world().hash(), hashes, stats)
}

#[test]
fn followers_agree_with_the_host_on_a_lan() {
    let (h, fs, stats) = run(1, 3, 30_000);
    assert!(fs.iter().all(|&f| f == h));
    assert!(stats.rollbacks > 100, "{stats:?}");
}

#[test]
fn followers_agree_with_the_host_on_a_slow_network() {
    // Up to 80 ms each way: rollbacks run deep, and the host pulls inputs
    // older than its window forward, which followers must follow.
    let (h, fs, stats) = run(2, 80, 30_000);
    assert!(fs.iter().all(|&f| f == h));
    assert!(stats.deepest > 80, "{stats:?}");
}

#[test]
fn a_keyframe_catches_a_newcomer_up() {
    let world = World::new(Ruleset::default(), 2, 0);
    let mut host = Timeline::new(world, 200);
    let mut g = Lcg(5);
    let mut seq = 0;
    for now in 0..20_000 {
        host.advance_to(now);
        if g.next(80) == 0 {
            let s = Stamped {
                tick: now.saturating_sub(g.next(40)),
                player: (g.next(2)) as u16,
                seq,
                input: Input::Turn(if g.next(2) == 0 {
                    Turn::Left
                } else {
                    Turn::Right
                }),
            };
            seq += 1;
            let s = Stamped {
                tick: host.accept(s.tick, WINDOW),
                ..s
            };
            host.insert(s).unwrap();
        }
    }
    let (w, inputs) = host.keyframe();
    let n = w.players.len();
    let mut f = Follower::new(Sync {
        world: w,
        inputs,
        names: vec![String::new(); n],
        bots: vec![false; n],
        you: None,
        next_seq: 0,
    })
    .unwrap();
    f.timeline.advance_to(host.tick());
    assert_eq!(f.timeline.world().hash(), host.world().hash());
}

/// A message to the follower: an input, or a hash (tick, hash).
type Down = Result<Stamped, (Tick, u64)>;

/// A whole match the way the game plays it: bots on the host, a bot-driven
/// follower stamping its own inputs a frame late, inputs reaching the
/// follower up to 300 ticks late (rollbacks across crashes and round ends),
/// and every hash the host would send checked as it would be.
fn bots_match(seed: u64, late: u32, mode: Mode) -> (u32, proto::Stats) {
    let players = 6u16;
    let start = 500;
    let rules = Ruleset {
        countdown_ms: 400,
        round_end_ms: 400,
        rounds_to_win: 0,
        rounds: 0,
        time_limit_ms: 0,
        kills_to_win: 0,
        ..Ruleset::for_mode(mode)
    };
    let rules = Ruleset {
        arena: Ruleset::arena_for(usize::from(players), 96),
        ..rules
    };
    let world = World::new(rules, usize::from(players), start);
    let mut host = Timeline::new(world.clone(), WINDOW + 64);
    let me = 5u16;
    let mut f = Follower::new(Sync {
        world: world.compacted(),
        inputs: vec![],
        names: vec![String::new(); usize::from(players)],
        bots: vec![true; usize::from(players)],
        you: Some(me),
        next_seq: 0,
    })
    .unwrap();
    let mut bots: Vec<ai::Bot> = (0..me)
        .map(|p| ai::Bot::new(p, ai::Level::ALL[usize::from(p) % 3], seed + u64::from(p)))
        .collect();
    let mut pilot = ai::Bot::new(me, ai::Level::Hard, seed);
    let mut g = Lcg(seed);
    let mut up: Vec<(Tick, Stamped)> = Vec::new();
    // The host's messages to the follower, in order (one reliable stream):
    // (arrival, input or hash).
    let mut down: std::collections::VecDeque<(Tick, Down)> = Default::default();
    let send = |down: &mut std::collections::VecDeque<_>, at: Tick, m| {
        let at = down.back().map_or(at, |&(t, _): &(Tick, _)| t.max(at));
        down.push_back((at, m));
    };
    let mut seqs = vec![0u32; usize::from(me)];
    let mut frame_end = start;
    let ticks = 60_000;
    for now in start..start + ticks {
        // Host: bots think on the host's world at the present.
        host.advance_to(now);
        for (p, b) in bots.iter_mut().enumerate() {
            if let Some(input) = b.think(host.world()) {
                let s = Stamped {
                    tick: now,
                    player: p as u16,
                    seq: seqs[p],
                    input,
                };
                seqs[p] += 1;
                host.insert(s).unwrap();
                send(&mut down, now + g.next(late + 1), Ok(s));
            }
        }
        let (here, later): (Vec<_>, Vec<_>) = up.drain(..).partition(|(t, _)| *t <= now);
        up = later;
        for (_, s) in here {
            let s = Stamped {
                tick: host.accept(s.tick, WINDOW),
                ..s
            };
            host.insert(s).expect("within the window");
            send(&mut down, now + g.next(late + 1), Ok(s));
        }
        let settled = now.saturating_sub(WINDOW + 1);
        if settled.is_multiple_of(proto::HASH_EVERY)
            && let Some(h) = host.hash_at(settled)
        {
            send(&mut down, now + g.next(late + 1), Err((settled, h)));
        }
        // Follower: frames of 5 to 60 ticks. Inputs land; then its own
        // input, at the tick last shown; then on to the present.
        if now >= frame_end {
            while down.front().is_some_and(|(t, _)| *t <= now) {
                match down.pop_front().expect("checked").1 {
                    Ok(s) => f.relayed(s),
                    Err((t, h)) => f.host_hash(t, h),
                }
            }
            assert!(
                !f.lost,
                "follower lost the match at {now}: {} desyncs after {} checks",
                f.desyncs, f.checked
            );
            if let Some(i) = pilot.think(f.timeline.world())
                && let Some(s) = f.local(i)
            {
                up.push((now + g.next(late.min(40) + 1), s));
            }
            f.timeline.advance_to(now + 1);
            frame_end = now + 5 + g.next(56);
        }
    }
    assert_eq!(f.desyncs, 0, "after {} checks", f.checked);
    if mode == Mode::Deathmatch {
        let w = host.world();
        assert!(w.walls_floor > 0, "fallen walls were swept");
        assert!(w.cycles.iter().any(|c| c.life > 0), "riders rode again");
    }
    (f.checked, f.timeline.stats)
}

#[test]
fn a_bot_match_stays_in_step_with_late_inputs() {
    for (seed, late) in [(1, 20), (2, 120), (3, 300)] {
        let (checked, stats) = bots_match(seed, late, Mode::Standing);
        assert!(checked > 150, "{checked}");
        eprintln!("late up to {late}: {checked} checks, {stats:?}");
    }
}

#[test]
fn points_and_deathmatch_stay_in_step_with_late_inputs() {
    for (seed, late, mode) in [
        (4, 120, Mode::Points),
        (5, 40, Mode::Deathmatch),
        (6, 300, Mode::Deathmatch),
    ] {
        let (checked, stats) = bots_match(seed, late, mode);
        assert!(checked > 150, "{checked}");
        eprintln!("{mode:?}, late up to {late}: {checked} checks, {stats:?}");
    }
}
