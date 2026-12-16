// SPDX-License-Identifier: GPL-3.0-or-later
//! The match modes, trail length and respawns, on small hand-made
//! situations.

use sim::{Dir, Event, Input, Mode, Phase, Pos, Ruleset, Turn, UNIT, World};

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

fn place(w: &mut World, p: usize, x: i64, y: i64, dir: Dir) {
    let c = &mut w.cycles[p];
    c.pos = Pos::new(x * UNIT, y * UNIT);
    c.tail = c.pos;
    c.dir = dir;
}

fn rules(mode: Mode) -> Ruleset {
    Ruleset {
        arena: 64,
        ..Ruleset::for_mode(mode)
    }
}

#[test]
fn points_pay_for_outliving_and_for_kills() {
    let mut w = World::new(rules(Mode::Points), 3, 0);
    racing(&mut w);
    // Rider 0 rides into the rim first; then rider 1 into rider 2's wall.
    place(&mut w, 0, 62, 4, Dir::East);
    place(&mut w, 2, 30, 50, Dir::North);
    place(&mut w, 1, 6, 30, Dir::East);
    let ev = run(&mut w, 3000, |w| w.phase != Phase::Race);
    assert!(ev.contains(&Event::RoundOver { winner: Some(2) }), "{ev:?}");
    assert_eq!(w.cycles[1].killer, Some(2));
    let score = |p: usize| w.players[p].score;
    // Outliving rider 0 is a point each; outliving and killing rider 1
    // is one more and two more.
    assert_eq!((score(0), score(1), score(2)), (0, 1, 4));
}

#[test]
fn points_matches_play_their_rounds_and_a_shared_lead_plays_on() {
    let r = Ruleset {
        rounds: 2,
        ..rules(Mode::Points)
    };
    let mut w = World::new(r, 2, 0);
    let over = |w: &mut World| {
        w.phase = Phase::Over {
            until: w.tick + 1,
            winner: None,
        };
    };
    over(&mut w);
    assert_eq!(
        run(&mut w, 5, |_| false),
        vec![Event::NewRound { round: 1 }]
    );
    // The last round ends level: another round.
    w.players[0].score = 3;
    w.players[1].score = 3;
    over(&mut w);
    assert_eq!(
        run(&mut w, 5, |_| false),
        vec![Event::NewRound { round: 2 }]
    );
    w.players[1].score = 5;
    over(&mut w);
    assert_eq!(
        run(&mut w, 5, |_| false),
        vec![Event::MatchOver { winner: Some(1) }]
    );
}

#[test]
fn only_the_last_stretch_of_a_trail_stands() {
    let r = Ruleset {
        trail: 10_000,
        ..rules(Mode::Standing)
    };
    let mut w = World::new(r, 2, 0);
    racing(&mut w);
    place(&mut w, 0, 4, 10, Dir::East);
    place(&mut w, 1, 4, 60, Dir::East);
    // 12 cells east, then south.
    run(&mut w, 500, |_| false);
    w.apply(0, Input::Turn(Turn::Right));
    run(&mut w, 250, |_| false);
    let mut total = 0;
    w.each_standing(|seg, owner| {
        if owner == 0 {
            total += seg.len();
        }
    });
    assert_eq!(total, 10 * UNIT, "ten cells of trail stand");
    // The start of the first leg has fallen: a ray across it finds the rim.
    let hit = w.ray(Pos::new(6 * UNIT, 30 * UNIT), Dir::North, 64 * UNIT);
    assert_eq!(hit.map(|h| h.0), Some(30 * UNIT));
    // Its end still stands.
    let hit = w.ray(Pos::new(15 * UNIT, 30 * UNIT), Dir::North, 64 * UNIT);
    assert_eq!(hit.map(|h| h.0), Some(20 * UNIT));
}

#[test]
fn deathmatch_riders_ride_again_with_room_around_them() {
    let r = Ruleset {
        arena: 128,
        ..rules(Mode::Deathmatch)
    };
    let mut w = World::new(r, 2, 0);
    racing(&mut w);
    place(&mut w, 0, 126, 4, Dir::East);
    place(&mut w, 1, 10, 120, Dir::North);
    run(&mut w, 1000, |w| !w.cycles[0].alive);
    assert!(!w.cycles[0].alive);
    assert_eq!(w.phase, Phase::Race, "no rounds to end");
    assert_eq!(w.players[0].deaths, 1);
    let died = w.cycles[0].died;
    let ev = run(&mut w, 5000, |w| w.cycles[0].alive);
    assert!(ev.contains(&Event::Respawned { player: 0 }));
    assert_eq!(w.tick, died + w.tuned().respawn);
    let c = w.cycles[0].clone();
    assert_eq!(c.life, 1);
    // The old life's walls are gone, and the new one starts in the open.
    assert!(w.round_walls().iter().all(|x| w.standing(x).is_none()));
    let room = w.ray(c.pos, c.dir, 64 * UNIT).map_or(64 * UNIT, |h| h.0);
    assert!(room >= 10 * UNIT, "{room}");
    for d in Dir::ALL {
        let near = w.ray(c.pos, d, 64 * UNIT).map_or(64 * UNIT, |h| h.0);
        assert!(near >= 4 * UNIT, "{d:?}: {near}");
    }
}

#[test]
fn deathmatch_ends_at_the_kill_target() {
    let r = Ruleset {
        kills_to_win: 1,
        ..rules(Mode::Deathmatch)
    };
    let mut w = World::new(r, 2, 0);
    racing(&mut w);
    place(&mut w, 1, 30, 40, Dir::North);
    place(&mut w, 0, 20, 30, Dir::East);
    let ev = run(&mut w, 3000, |w| w.phase != Phase::Race);
    assert!(ev.contains(&Event::MatchOver { winner: Some(1) }), "{ev:?}");
    assert_eq!(w.players[1].score, 1);
}

#[test]
fn deathmatch_time_runs_out_but_a_shared_lead_plays_on() {
    let r = Ruleset {
        arena: 400,
        time_limit_ms: 500,
        ..Ruleset::for_mode(Mode::Deathmatch)
    };
    let mut w = World::new(r, 2, 0);
    racing(&mut w);
    assert_eq!(w.time_left(), Some(500));
    run(&mut w, 600, |_| false);
    assert_eq!(w.time_left(), Some(0));
    assert_eq!(w.phase, Phase::Race, "level: overtime");
    w.players[0].score = 1;
    let ev = run(&mut w, 2, |_| false);
    assert_eq!(ev, vec![Event::MatchOver { winner: Some(0) }]);
}

/// A zigzag for everyone, the same for any run.
fn zigzag(w: &mut World) {
    if w.tick.is_multiple_of(40) {
        let t = if (w.tick / 40).is_multiple_of(2) {
            Turn::Right
        } else {
            Turn::Left
        };
        for p in 0..w.cycles.len() as u16 {
            w.apply(p, Input::Turn(t));
        }
    }
}

#[test]
fn sweeps_and_respawns_replay_exactly_after_a_rollback() {
    let r = Ruleset {
        arena: 200,
        trail: 12_000,
        ..Ruleset::for_mode(Mode::Deathmatch)
    };
    let mut w = World::new(r, 4, 0);
    let mut ev = Vec::new();
    let mut hashes = Vec::new();
    let mut snaps = Vec::new();
    let mut floors = 0;
    for _ in 0..30_000 {
        if w.tick.is_multiple_of(500) {
            snaps.push(w.save());
        }
        zigzag(&mut w);
        let floor = w.walls_floor;
        w.step(&mut ev);
        floors += u32::from(w.walls_floor != floor);
        hashes.push((w.tick, w.hash()));
    }
    assert!(floors >= 2, "the walls were swept ({floors} times)");
    assert!(ev.iter().any(|e| matches!(e, Event::Respawned { .. })));
    // Go back to each snapshot in turn and replay to the end.
    for s in snaps.iter().rev().step_by(7) {
        w.restore(s);
        for &(tick, h) in hashes.iter().filter(|x| x.0 > s.tick) {
            zigzag(&mut w);
            w.step(&mut ev);
            assert_eq!((w.tick, w.hash()), (tick, h));
        }
    }
}
