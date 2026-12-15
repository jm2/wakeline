// SPDX-License-Identifier: GPL-3.0-or-later
//! The rules, checked on small hand-made situations.

use sim::{Dir, Event, Input, Phase, Pos, Ruleset, Turn, UNIT, World};

fn rules() -> Ruleset {
    Ruleset {
        arena: 64,
        ..Ruleset::default()
    }
}

/// Step until `done` or `max` ticks, collecting events.
fn run(w: &mut World, max: u32, mut done: impl FnMut(&World) -> bool) -> Vec<Event> {
    let mut ev = Vec::new();
    for _ in 0..max {
        if done(w) {
            break;
        }
        w.step(&mut ev);
    }
    ev
}

fn racing(w: &mut World) {
    run(w, 10_000, |w| w.phase == Phase::Race);
    assert_eq!(w.phase, Phase::Race);
}

/// Put rider `p` at a cell, heading `dir`, with a fresh wall.
fn place(w: &mut World, p: usize, x: i64, y: i64, dir: Dir) {
    let c = &mut w.cycles[p];
    c.pos = Pos::new(x * UNIT, y * UNIT);
    c.tail = c.pos;
    c.dir = dir;
}

#[test]
fn a_round_counts_down_then_races() {
    let mut w = World::new(rules(), 2, 100);
    assert!(matches!(w.phase, Phase::Countdown { .. }));
    let ev = run(&mut w, 10_000, |w| w.phase == Phase::Race);
    assert_eq!(ev, vec![Event::Go]);
    assert_eq!(w.tick, 100 + 3000);
}

#[test]
fn riders_cruise_at_the_set_speed_exactly() {
    let mut w = World::new(rules(), 2, 0);
    racing(&mut w);
    let start = w.cycles[0].pos;
    // Clear of every wall, one second of riding covers exactly 24 cells.
    place(&mut w, 0, 4, 32, Dir::East);
    place(&mut w, 1, 60, 20, Dir::West);
    let start0 = w.cycles[0].pos;
    run(&mut w, 1000, |_| false);
    assert_eq!(w.cycles[0].pos.x - start0.x, 24 * UNIT);
    assert_ne!(start, w.cycles[0].pos);
}

#[test]
fn rubber_holds_a_rider_off_the_rim_then_runs_out() {
    let mut w = World::new(rules(), 2, 0);
    racing(&mut w);
    place(&mut w, 0, 62, 10, Dir::East);
    place(&mut w, 1, 4, 50, Dir::East);
    let t = w.tuned().clone();
    // Two cells from the rim: pinned at the rubber gap before it's out.
    let ev = run(&mut w, 1000, |w| w.cycles[0].pinned);
    assert!(ev.is_empty());
    assert!(w.cycles[0].alive);
    assert_eq!(t.arena - w.cycles[0].pos.x, t.rubber_gap);
    let ev = run(&mut w, 1000, |w| !w.cycles[0].alive);
    assert!(ev.iter().any(|e| matches!(
        e,
        Event::Crashed {
            player: 0,
            killer: None,
            ..
        }
    )));
    // Rubber lasts its length of travel: 2.5 cells at 24 cells/s is ~104 ms.
    assert!(w.cycles[0].died > 0);
}

#[test]
fn turning_in_time_escapes_and_rubber_recovers() {
    let mut w = World::new(rules(), 2, 0);
    racing(&mut w);
    place(&mut w, 0, 62, 10, Dir::East);
    place(&mut w, 1, 4, 50, Dir::East);
    run(&mut w, 1000, |w| w.cycles[0].pinned);
    run(&mut w, 30, |_| false);
    let used = w.cycles[0].rubber;
    assert!(used > 0);
    w.apply(0, Input::Turn(Turn::Right));
    run(&mut w, 1500, |_| false);
    let c = &w.cycles[0];
    assert!(c.alive);
    assert_eq!(c.dir, Dir::South);
    assert_eq!(c.rubber, 0, "rubber comes back once clear");
    assert_eq!(w.round_walls().len(), 1, "the first leg is a finished wall");
}

#[test]
fn quick_turns_queue_and_keep_their_spacing() {
    let mut w = World::new(rules(), 2, 0);
    racing(&mut w);
    place(&mut w, 0, 30, 30, Dir::North);
    w.apply(0, Input::Turn(Turn::Right));
    w.apply(0, Input::Turn(Turn::Right));
    let mut turned = Vec::new();
    let mut ev = Vec::new();
    for _ in 0..200 {
        ev.clear();
        w.step(&mut ev);
        if ev.contains(&Event::Turned { player: 0 }) {
            turned.push(w.tick);
        }
    }
    assert_eq!(turned.len(), 2);
    assert_eq!(turned[1] - turned[0], w.tuned().turn_delay);
    assert_eq!(w.cycles[0].dir, Dir::South);
    assert!(
        w.cycles[0].alive,
        "a U-turn a rider wide clears its own wall"
    );
}

#[test]
fn grinding_alongside_a_wall_speeds_a_rider_up() {
    let mut w = World::new(rules(), 2, 0);
    racing(&mut w);
    // Rider 1 lays a long wall up column 20 and turns off; then rider 0
    // rides up beside it, a cell away.
    place(&mut w, 1, 20, 62, Dir::North);
    place(&mut w, 0, 40, 62, Dir::North);
    run(&mut w, 3000, |w| w.cycles[1].pos.y < 6 * UNIT);
    w.apply(1, Input::Turn(Turn::Left));
    run(&mut w, 2, |_| false);
    place(&mut w, 0, 21, 60, Dir::North);
    let cruise = w.tuned().speed;
    run(&mut w, 50, |_| false);
    assert!(w.cycles[0].grind > 0);
    assert_eq!(w.cycles[1].grind, 0, "nothing beside the leader yet");
    run(&mut w, 450, |_| false);
    assert!(w.cycles[0].alive && w.cycles[1].alive);
    assert!(
        w.cycles[0].speed > cruise * 13 / 10,
        "{} vs {cruise}",
        w.cycles[0].speed
    );
}

#[test]
fn riding_into_a_rival_wall_credits_the_rival() {
    let mut w = World::new(rules(), 2, 0);
    racing(&mut w);
    place(&mut w, 1, 30, 40, Dir::North);
    place(&mut w, 0, 20, 30, Dir::East);
    let ev = run(&mut w, 3000, |w| w.phase != Phase::Race);
    assert!(ev.contains(&Event::RoundOver { winner: Some(1) }));
    assert!(!w.cycles[0].alive);
    assert_eq!(w.cycles[0].killer, Some(1));
    assert_eq!(w.players[1].kills, 1);
    assert_eq!(w.players[1].score, 1);
}

#[test]
fn head_on_riders_both_go_out() {
    let mut w = World::new(rules(), 2, 0);
    racing(&mut w);
    place(&mut w, 0, 20, 30, Dir::East);
    place(&mut w, 1, 40, 30, Dir::West);
    let ev = run(&mut w, 3000, |w| w.phase != Phase::Race);
    assert!(ev.contains(&Event::RoundOver { winner: None }), "{ev:?}");
    assert_eq!(w.players[0].score + w.players[1].score, 0);
}

#[test]
fn rounds_follow_until_someone_takes_the_match() {
    let mut r = rules();
    r.rounds_to_win = 2;
    let mut w = World::new(r, 2, 0);
    for round in 0..2 {
        racing(&mut w);
        assert_eq!(w.round, round);
        w.apply(0, Input::Brake(false));
        // Rider 0 rides into the rim; rider 1 wins.
        place(&mut w, 0, 62, 10, Dir::East);
        place(&mut w, 1, 4, 50, Dir::North);
        run(&mut w, 10_000, |w| matches!(w.phase, Phase::Over { .. }));
        assert_eq!(
            w.phase,
            Phase::Over {
                until: w.tick + w.tuned().round_end,
                winner: Some(1)
            }
        );
        let ev = run(&mut w, 10_000, |w| !matches!(w.phase, Phase::Over { .. }));
        if round == 0 {
            assert_eq!(ev, vec![Event::NewRound { round: 1 }]);
            assert!(w.round_walls().is_empty(), "a new round clears the floor");
        } else {
            assert_eq!(ev, vec![Event::MatchOver { winner: Some(1) }]);
        }
    }
    assert_eq!(w.phase, Phase::Done { winner: Some(1) });
}

#[test]
fn retiring_leaves_the_round_to_the_rest() {
    let mut w = World::new(rules(), 3, 0);
    racing(&mut w);
    w.apply(2, Input::Retire);
    assert!(!w.cycles[2].alive);
    w.apply(1, Input::Retire);
    let ev = run(&mut w, 10, |w| w.phase != Phase::Race);
    assert!(ev.contains(&Event::RoundOver { winner: Some(0) }));
    // With one rider left the match is over.
    let ev = run(&mut w, 10_000, |w| matches!(w.phase, Phase::Done { .. }));
    assert_eq!(ev, vec![Event::MatchOver { winner: Some(0) }]);
}

#[test]
fn braking_slows_for_a_while_then_runs_out() {
    let r = Ruleset {
        arena: 256,
        ..Ruleset::default()
    };
    let mut w = World::new(r, 2, 0);
    racing(&mut w);
    place(&mut w, 0, 128, 250, Dir::North);
    place(&mut w, 1, 60, 250, Dir::North);
    w.apply(0, Input::Brake(true));
    run(&mut w, 300, |_| false);
    let t = w.tuned().clone();
    assert!(w.cycles[0].speed < t.speed);
    run(&mut w, 2000, |_| false);
    assert_eq!(
        w.cycles[0].brake,
        t.brake_ticks * 1000,
        "the brake is spent"
    );
    w.apply(0, Input::Brake(false));
    run(&mut w, 2000, |_| false);
    assert_eq!(w.cycles[0].speed, t.speed, "back to cruising");
}

#[test]
fn spawns_are_on_whole_cells_and_apart() {
    for n in 1..=16 {
        let w = World::new(Ruleset::default(), n, 0);
        for (i, a) in w.cycles.iter().enumerate() {
            assert!(a.alive);
            assert_eq!(a.pos.x % UNIT, 0);
            for b in &w.cycles[i + 1..] {
                let d = (a.pos.x - b.pos.x).abs() + (a.pos.y - b.pos.y).abs();
                assert!(d >= 8 * UNIT, "{n} riders: too close");
            }
        }
    }
}

#[test]
fn your_own_wall_is_named_but_no_kill() {
    let mut w = World::new(rules(), 2, 0);
    racing(&mut w);
    place(&mut w, 0, 10, 10, Dir::East);
    place(&mut w, 1, 4, 50, Dir::East);
    // East, south, a short way west, then north into the first leg.
    run(&mut w, 100, |_| false);
    w.apply(0, Input::Turn(Turn::Right));
    run(&mut w, 100, |_| false);
    w.apply(0, Input::Turn(Turn::Right));
    run(&mut w, 50, |_| false);
    w.apply(0, Input::Turn(Turn::Right));
    let ev = run(&mut w, 2000, |w| !w.cycles[0].alive);
    assert!(!w.cycles[0].alive);
    assert!(ev.iter().any(|e| matches!(
        e,
        Event::Crashed {
            player: 0,
            killer: Some(0),
            ..
        }
    )));
    assert_eq!(w.cycles[0].killer, Some(0));
    assert_eq!(w.players[0].kills, 0, "no credit for your own wall");
}

#[test]
fn long_rounds_speed_up() {
    let r = Ruleset {
        arena: 400,
        ramp_after_ms: 500,
        speed_ramp: 6_000,
        ..Ruleset::default()
    };
    let cruise = |mc: i64| mc * UNIT / 1000;
    let mut w = World::new(r, 2, 0);
    racing(&mut w);
    let start = w.cycles[0].speed;
    assert_eq!(w.cruise(), cruise(24_000));
    let ev = run(&mut w, 499, |_| false);
    assert_eq!(
        w.cruise(),
        cruise(24_000),
        "nothing changes for the first half second"
    );
    assert!(!ev.contains(&Event::SpeedUp));
    let ev = run(&mut w, 1001, |_| false);
    // A second into the ramp: 6 cells a second faster.
    assert_eq!(w.cruise(), cruise(30_000));
    assert_eq!(ev.iter().filter(|e| **e == Event::SpeedUp).count(), 1);
    assert!(w.cycles[0].alive && w.cycles[0].speed > start);
    // The top speed rises with it, keeping the room grinding has.
    assert_eq!(w.top_speed() - w.cruise(), cruise(90_000 - 24_000));
}
