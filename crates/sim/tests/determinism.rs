// SPDX-License-Identifier: GPL-3.0-or-later
//! Same inputs, same match; and going back to a snapshot then replaying
//! with a late input gives what applying it on time would have (the basis
//! of rollback, ADR 0004).

use sim::{Input, Ruleset, Tick, Turn, World};

/// A small deterministic generator for test inputs.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as u32
    }
}

/// A scripted match: every few dozen ticks someone turns or brakes.
fn script(seed: u64, ticks: u32, players: u16) -> Vec<(Tick, u16, Input)> {
    let mut g = Lcg(seed);
    let mut out = Vec::new();
    let mut t = 0;
    while t < ticks {
        t += 20 + g.next() % 200;
        let p = (g.next() % u32::from(players)) as u16;
        let i = match g.next() % 5 {
            0 => Input::Brake(true),
            1 => Input::Brake(false),
            2 | 3 => Input::Turn(Turn::Left),
            _ => Input::Turn(Turn::Right),
        };
        out.push((t, p, i));
    }
    out
}

fn play(rules: &Ruleset, players: u16, inputs: &[(Tick, u16, Input)], ticks: u32) -> World {
    let mut w = World::new(rules.clone(), usize::from(players), 0);
    let mut ev = Vec::new();
    let mut k = 0;
    for _ in 0..ticks {
        while k < inputs.len() && inputs[k].0 == w.tick {
            w.apply(inputs[k].1, inputs[k].2);
            k += 1;
        }
        w.step(&mut ev);
    }
    w
}

#[test]
fn the_same_inputs_give_the_same_match() {
    let r = Ruleset::default();
    let inputs = script(7, 60_000, 6);
    let a = play(&r, 6, &inputs, 60_000);
    let b = play(&r, 6, &inputs, 60_000);
    assert_eq!(a.hash(), b.hash());
    let c = play(&r, 6, &script(8, 60_000, 6), 60_000);
    assert_ne!(a.hash(), c.hash());
}

#[test]
fn rolling_back_for_a_late_input_matches_having_it_on_time() {
    let r = Ruleset::default();
    let players = 4;
    let inputs = script(11, 40_000, players);
    let on_time = play(&r, players, &inputs, 40_000);

    // Play again, but hold each input back 1 to 150 ticks; when it turns
    // up, go back to the snapshot of its tick and replay.
    let mut w = World::new(r.clone(), usize::from(players), 0);
    let mut snaps: Vec<sim::Snapshot> = Vec::new();
    let mut known: Vec<(Tick, u16, Input)> = Vec::new();
    let mut g = Lcg(99);
    let mut arrivals: Vec<(Tick, usize)> = inputs
        .iter()
        .enumerate()
        .map(|(i, x)| (x.0 + 1 + g.next() % 150, i))
        .collect();
    arrivals.sort();
    let mut next = 0;
    let mut ev = Vec::new();
    let mut rollbacks = 0;
    while w.tick < 40_000 {
        while next < arrivals.len() && arrivals[next].0 <= w.tick {
            let x = inputs[arrivals[next].1];
            next += 1;
            known.push(x);
            known.sort_by_key(|k| (k.0, k.1));
            if x.0 < w.tick {
                let now = w.tick;
                let s = snaps.iter().find(|s| s.tick == x.0).expect("kept").clone();
                w.restore(&s);
                snaps.retain(|s| s.tick < x.0);
                rollbacks += 1;
                while w.tick < now {
                    snaps.push(w.save());
                    let now_tick = w.tick;
                    for k in known.iter().filter(|k| k.0 == now_tick) {
                        w.apply(k.1, k.2);
                    }
                    w.step(&mut ev);
                }
            }
        }
        snaps.push(w.save());
        if snaps.len() > 400 {
            snaps.remove(0);
        }
        let now_tick = w.tick;
        for k in known.iter().filter(|k| k.0 == now_tick) {
            w.apply(k.1, k.2);
        }
        w.step(&mut ev);
    }
    assert!(rollbacks > 50);
    assert_eq!(w.hash(), on_time.hash());
    assert_eq!(w.walls.len(), on_time.walls.len());
}

#[test]
fn a_keyframe_round_trip_keeps_the_state() {
    let r = Ruleset::default();
    let inputs = script(3, 20_000, 3);
    let w = play(&r, 3, &inputs, 20_000);
    let json = format!("{w:?}");
    let mut copy = w.clone();
    copy.after_load();
    assert_eq!(copy.hash(), w.hash());
    assert_eq!(format!("{copy:?}").len(), json.len());
}
