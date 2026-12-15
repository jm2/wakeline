// SPDX-License-Identifier: GPL-3.0-or-later
//! The camera: behind your rider (low or high) or straight down while you
//! ride, on another rider once you're out, and a slow orbit of the arena
//! behind the menu. Turns swing the camera round quickly but not instantly,
//! so a 90° turn reads as a turn; the rider itself is never smoothed.
//!
//! Coordinates: cell (x, y) is world (x, 0, y), north towards -z.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use bevy::prelude::*;
use sim::{Dir, Phase};

use crate::menu::Screen;
use crate::session::Session;
use crate::settings::{CamMode, Settings};

#[derive(Component)]
pub struct MainCamera;

#[derive(Resource, Default)]
pub struct Rig {
    yaw: f32,
    eye: Vec3,
    look: Vec3,
    fov: f32,
    /// Who the camera is on, to glide (not cut) to someone else.
    on: Option<u16>,
    mode: Option<CamMode>,
    /// Seconds of gliding left after a change of view.
    glide: f32,
    started: bool,
    /// Seconds the orbit has run.
    orbit: f32,
}

pub const FOV: f32 = 1.05;

/// A heading's angle: north 0, east a quarter turn, clockwise.
pub fn yaw_of(d: Dir) -> f32 {
    d.index() as f32 * FRAC_PI_2
}

/// The way a heading faces, in world space.
pub fn forward(yaw: f32) -> Vec3 {
    Vec3::new(yaw.sin(), 0.0, -yaw.cos())
}

/// `from` moved towards `to` by the shorter way round, a fraction `k`.
fn turn_towards(from: f32, to: f32, k: f32) -> f32 {
    let d = (to - from + PI).rem_euclid(TAU) - PI;
    from + d * k
}

/// The fraction of the way to close this frame for a time constant `tau`,
/// the same at any frame rate.
fn ease(dt: f32, tau: f32) -> f32 {
    if tau <= 0.0 {
        1.0
    } else {
        1.0 - (-dt / tau).exp()
    }
}

pub fn projection() -> Projection {
    Projection::Perspective(PerspectiveProjection {
        fov: FOV,
        far: 2000.0,
        ..default()
    })
}

/// Who to watch: you while you ride (and a moment after), else the rider
/// who got you, else whoever's still going.
fn subject(s: &Session) -> Option<u16> {
    let w = s.world()?;
    let alive = |p: u16| w.cycles.get(usize::from(p)).is_some_and(|c| c.alive);
    if let Some(me) = s.you() {
        let c = &w.cycles[usize::from(me)];
        let racing = matches!(w.phase, Phase::Countdown { .. } | Phase::Race);
        let recent = w.tick < c.died + w.rules.tick_hz.max(1) * 3 / 2;
        if c.alive || (racing && recent) || !matches!(w.phase, Phase::Race) {
            return Some(me);
        }
        if let Some(k) = c.killer.filter(|&k| alive(k)) {
            return Some(k);
        }
    }
    (0..w.cycles.len() as u16).find(|&p| alive(p))
}

#[allow(clippy::too_many_arguments)]
pub fn follow(
    time: Res<Time>,
    s: Res<Session>,
    settings: Res<Settings>,
    screen: Res<Screen>,
    mut rig: ResMut<Rig>,
    mut cam: Query<(&mut Transform, &mut Projection), With<MainCamera>>,
) {
    let dt = time.delta_secs().min(0.1);
    let Ok((mut tf, mut proj)) = cam.single_mut() else {
        return;
    };
    let arena = s.world().map_or(160.0, |w| w.rules.arena as f32);
    let centre = Vec3::new(arena / 2.0, 0.0, arena / 2.0);
    let backdrop = *screen == Screen::Menu;
    let who = if backdrop { None } else { subject(&s) };
    let mode = who.map(|p| {
        if Some(p) == s.you() {
            settings.camera
        } else {
            // Watching someone else: from higher up, to see the field.
            CamMode::High
        }
    });
    if who != rig.on || mode != rig.mode {
        rig.on = who;
        rig.mode = mode;
        rig.glide = if rig.started { 0.6 } else { 0.0 };
        if let Some((_, d)) = who.and_then(|p| s.rider_at(p))
            && !rig.started
        {
            rig.yaw = yaw_of(d);
        }
    }
    let mut fov = FOV;
    let (eye, look, up) = match who.and_then(|p| s.rider_at(p).map(|r| (p, r))) {
        Some((p, (pos, dir))) => {
            let w = s.world().expect("a rider means a world");
            let c = &w.cycles[usize::from(p)];
            let t = w.tuned();
            rig.yaw = turn_towards(rig.yaw, yaw_of(dir), ease(dt, 0.075));
            let at = Vec3::new(pos.x, 0.0, pos.y);
            let fwd = forward(rig.yaw);
            // Wider as you speed up: the sense of speed.
            let fast = ((c.speed - t.speed) as f32 / (t.speed_max - t.speed).max(1) as f32)
                .clamp(0.0, 1.0);
            fov = FOV + 0.28 * fast;
            if let Some((back, up, side)) = close_up() {
                // An art-review view (WAKELINE_CAMERA=back,up,side).
                let right = Vec3::new(-fwd.z, 0.0, fwd.x);
                return set(
                    &mut rig,
                    &mut tf,
                    &mut proj,
                    at - fwd * back + Vec3::Y * up + right * side,
                    at + Vec3::Y * 0.4,
                    Vec3::Y,
                    FOV * 0.6,
                );
            }
            match mode.unwrap_or(CamMode::Chase) {
                CamMode::Chase => (at - fwd * 6.0 + Vec3::Y * 3.0, at + fwd * 9.0, Vec3::Y),
                CamMode::High => (at - fwd * 12.0 + Vec3::Y * 10.0, at + fwd * 8.0, Vec3::Y),
                CamMode::Overhead => {
                    fov = FOV;
                    (at + Vec3::new(0.0, 40.0, 0.01), at, Vec3::NEG_Z)
                }
            }
        }
        None => {
            // A slow orbit, the arena shifted right of the menu column.
            rig.orbit += dt;
            let yaw = 0.7 + rig.orbit * 0.045;
            let back = Vec3::new(yaw.sin(), 0.0, yaw.cos());
            let right = Vec3::new(back.z, 0.0, -back.x);
            let focus = centre - right * arena * if backdrop { 0.2 } else { 0.0 };
            (
                focus + back * arena * 0.5 + Vec3::Y * arena * 0.22,
                focus + Vec3::Y * arena * 0.02,
                Vec3::Y,
            )
        }
    };
    // Behind a rider at the rim, stay inside the arena.
    let eye = if who.is_some() {
        Vec3::new(
            eye.x.clamp(1.0, arena - 1.0),
            eye.y,
            eye.z.clamp(1.0, arena - 1.0),
        )
    } else {
        eye
    };
    if !rig.started || rig.glide <= 0.0 {
        rig.eye = eye;
        rig.look = look;
        rig.fov = fov;
        rig.started = true;
    } else {
        let k = ease(dt, 0.12);
        rig.eye = rig.eye.lerp(eye, k);
        rig.look = rig.look.lerp(look, k);
        rig.glide -= dt;
    }
    rig.fov += (fov - rig.fov) * ease(dt, 0.4);
    *tf = Transform::from_translation(rig.eye).looking_at(rig.look, up);
    if let Projection::Perspective(p) = &mut *proj
        && (p.fov - rig.fov).abs() > 1e-4
    {
        p.fov = rig.fov;
    }
}

/// A fixed view for looking at the rider model: back, up and to the side
/// of it, in cells, from `WAKELINE_CAMERA`.
fn close_up() -> Option<(f32, f32, f32)> {
    static VIEW: std::sync::OnceLock<Option<(f32, f32, f32)>> = std::sync::OnceLock::new();
    *VIEW.get_or_init(|| {
        let v = std::env::var("WAKELINE_CAMERA").ok()?;
        let f: Vec<f32> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        match f[..] {
            [b, u, s] => Some((b, u, s)),
            _ => None,
        }
    })
}

fn set(
    rig: &mut Rig,
    tf: &mut Transform,
    proj: &mut Projection,
    eye: Vec3,
    look: Vec3,
    up: Vec3,
    fov: f32,
) {
    rig.eye = eye;
    rig.look = look;
    rig.started = true;
    *tf = Transform::from_translation(eye).looking_at(look, up);
    if let Projection::Perspective(p) = proj {
        p.fov = fov;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headings_face_the_right_way() {
        let f = |d| forward(yaw_of(d));
        assert!(f(Dir::North).distance(Vec3::NEG_Z) < 1e-5);
        assert!(f(Dir::East).distance(Vec3::X) < 1e-5);
        assert!(f(Dir::South).distance(Vec3::Z) < 1e-5);
        assert!(f(Dir::West).distance(Vec3::NEG_X) < 1e-5);
    }

    #[test]
    fn turning_takes_the_short_way_round() {
        let west = yaw_of(Dir::West);
        let north = yaw_of(Dir::North);
        let half = turn_towards(north, west, 0.5);
        assert!((half + FRAC_PI_2 / 2.0).abs() < 1e-5, "{half}");
        assert_eq!(ease(0.016, 0.0), 1.0);
        assert!((ease(0.1, 0.1) - (1.0 - (-1.0f32).exp())).abs() < 1e-6);
    }
}
