// SPDX-License-Identifier: GPL-3.0-or-later
//! The rider: one wheel exactly as tall as the wall, with a pod riding
//! level inside it. The wall starts at the wheel's centre, where the wheel
//! meets the floor, so the wheel looks as if it rolls the wall out behind
//! it.
//!
//! Built from cross-sections and rings in code, flat-shaded, so it needs
//! no model files and its facets stay crisp under bloom. Coordinates are
//! the scene's: the model faces -z with the front of the tyre at the origin
//! (the point the sim moves), y up, cells as units. The wheel's parts are
//! built round its own centre ([`centre`]) so they can turn about x; the
//! rest are built in the model's frame.

use std::f32::consts::TAU;

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;

/// The wheel's radius: half the wall's height, so it stands as tall as the
/// wall it lays.
pub const RADIUS: f32 = crate::scene::WALL_H / 2.0;
/// Where the wall begins, behind the front of the tyre: the wheel's centre.
pub const WAKE_AT: f32 = RADIUS;
/// Half the tyre's width.
const TYRE: f32 = 0.13;
/// Lit blocks round the tread.
const BLOCKS: usize = 20;
/// Facets round a whole ring.
const FACETS: usize = 48;

/// The pod's cross-sections, round the wheel's centre: (z, half-width at
/// the keel, at the chine and at the deck, and the heights of keel, chine
/// and deck).
const POD: [(f32, [f32; 6]); 5] = [
    (-0.29, [0.03, 0.05, 0.03, -0.05, 0.00, 0.05]),
    (-0.20, [0.06, 0.10, 0.06, -0.14, -0.01, 0.13]),
    (0.00, [0.07, 0.11, 0.07, -0.17, -0.01, 0.16]),
    (0.18, [0.06, 0.10, 0.06, -0.15, -0.01, 0.13]),
    (0.28, [0.03, 0.06, 0.03, -0.08, -0.01, 0.07]),
];

/// The canopy, on the pod's nose: (z, half-width at its foot and top,
/// their heights).
const CANOPY: [(f32, [f32; 4]); 4] = [
    (-0.265, [0.03, 0.01, 0.03, 0.07]),
    (-0.18, [0.06, 0.035, 0.07, 0.15]),
    (0.00, [0.065, 0.04, 0.10, 0.175]),
    (0.08, [0.055, 0.02, 0.11, 0.15]),
];

/// The wheel's centre in the model's frame.
pub fn centre() -> Vec3 {
    Vec3::new(0.0, RADIUS, RADIUS)
}

/// How far the wheel turns in a frame `dt` seconds long, in radians, when
/// the rider covers `speed` cells a second.
///
/// Rolling for real (`speed / RADIUS`, over eight turns a second at
/// cruising speed) would carry the tread blocks past faster than any frame
/// rate can show: they'd strobe, or seem to turn backwards. So the tread
/// turns with speed up to a point, and never more than under half a block
/// in a frame.
pub fn spin(speed: f32, dt: f32) -> f32 {
    /// Radians of turn per cell covered.
    const PER_CELL: f32 = 0.3;
    let most = TAU / BLOCKS as f32 * 0.45;
    (speed.max(0.0) * PER_CELL * dt).clamp(0.0, most)
}

type Tri = [Vec3; 3];

/// Turn a triangle to face away from `inside`; None if it has no area.
fn outward(t: Tri, inside: Vec3) -> Option<Tri> {
    let n = (t[1] - t[0]).cross(t[2] - t[0]);
    if n.length_squared() < 1e-12 {
        return None;
    }
    let c = (t[0] + t[1] + t[2]) / 3.0;
    Some(if n.dot(c - inside) < 0.0 {
        [t[0], t[2], t[1]]
    } else {
        t
    })
}

fn quad(out: &mut Vec<Tri>, p: [Vec3; 4], inside: Vec3) {
    out.extend(outward([p[0], p[1], p[2]], inside));
    out.extend(outward([p[0], p[2], p[3]], inside));
}

fn mean(points: impl Iterator<Item = Vec3>) -> Vec3 {
    let (sum, n) = points.fold((Vec3::ZERO, 0.0), |(s, n), p| (s + p, n + 1.0));
    sum / f32::max(n, 1.0)
}

/// A solid through convex rings of (x, y) points, each at its own z,
/// capped at both ends.
fn loft(sections: &[(f32, Vec<Vec2>)]) -> Vec<Tri> {
    let at = |z: f32, p: Vec2| Vec3::new(p.x, p.y, z);
    let mut tris = Vec::new();
    for pair in sections.windows(2) {
        let ((za, a), (zb, b)) = (&pair[0], &pair[1]);
        let inside = mean(
            a.iter()
                .map(|&p| at(*za, p))
                .chain(b.iter().map(|&p| at(*zb, p))),
        );
        for k in 0..a.len() {
            let j = (k + 1) % a.len();
            quad(
                &mut tris,
                [at(*za, a[k]), at(*za, a[j]), at(*zb, b[j]), at(*zb, b[k])],
                inside,
            );
        }
    }
    let solid = mean(
        sections
            .iter()
            .flat_map(|(z, r)| r.iter().map(|&p| at(*z, p))),
    );
    for (z, ring) in [sections.first(), sections.last()].into_iter().flatten() {
        let c = mean(ring.iter().map(|&p| at(*z, p)));
        // The cap faces away from the rest of the solid.
        let inside = Vec3::new(c.x, c.y, solid.z);
        for k in 0..ring.len() {
            let j = (k + 1) % ring.len();
            tris.extend(outward([c, at(*z, ring[k]), at(*z, ring[j])], inside));
        }
    }
    tris
}

/// The pod's ring at a station, anticlockwise round the section.
fn pod_ring(s: [f32; 6]) -> Vec<Vec2> {
    let [keel, chine, deck, y0, y1, y2] = s;
    vec![
        Vec2::new(-keel, y0),
        Vec2::new(keel, y0),
        Vec2::new(chine, y1),
        Vec2::new(deck, y2),
        Vec2::new(-deck, y2),
        Vec2::new(-chine, y1),
    ]
}

fn canopy_ring(s: [f32; 4]) -> Vec<Vec2> {
    let [foot, top, y0, y1] = s;
    vec![
        Vec2::new(-foot, y0),
        Vec2::new(foot, y0),
        Vec2::new(top, y1),
        Vec2::new(-top, y1),
    ]
}

/// Thin strips just proud of the pod's chines, from station `from` to
/// station `to`, both sides.
fn chine_strips(from: usize, to: usize, half: f32) -> Vec<Tri> {
    let mut tris = Vec::new();
    for sign in [-1.0, 1.0] {
        for pair in POD[from..=to].windows(2) {
            let ((za, a), (zb, b)) = (pair[0], pair[1]);
            let p = |z: f32, s: [f32; 6], dy: f32| Vec3::new(sign * (s[1] + 0.006), s[4] + dy, z);
            let inside = Vec3::new(0.0, (a[4] + b[4]) / 2.0, (za + zb) / 2.0);
            quad(
                &mut tris,
                [
                    p(za, a, -half),
                    p(zb, b, -half),
                    p(zb, b, half),
                    p(za, a, half),
                ],
                inside,
            );
        }
    }
    tris
}

/// Panels just proud of the pod's lower flanks, from the keel to the chine.
fn belly() -> Vec<Tri> {
    let mut tris = Vec::new();
    for sign in [-1.0, 1.0] {
        for pair in POD[1..=3].windows(2) {
            let ((za, a), (zb, b)) = (pair[0], pair[1]);
            let p = |z: f32, s: [f32; 6], t: f32| {
                let x = s[1] + (s[0] - s[1]) * t;
                let y = s[4] + (s[3] - s[4]) * t;
                Vec3::new(sign * (x + 0.004), y, z)
            };
            let inside = Vec3::new(0.0, (a[4] + b[4]) / 2.0, (za + zb) / 2.0);
            quad(
                &mut tris,
                [p(za, a, 0.15), p(zb, b, 0.15), p(zb, b, 1.0), p(za, a, 1.0)],
                inside,
            );
        }
    }
    tris
}

/// The lamp on the pod's tail, facing back.
fn tail_lamp() -> Vec<Tri> {
    let z = POD[POD.len() - 1].0 + 0.004;
    let mut tris = Vec::new();
    quad(
        &mut tris,
        [
            Vec3::new(-0.035, -0.02, z),
            Vec3::new(0.035, -0.02, z),
            Vec3::new(0.035, 0.02, z),
            Vec3::new(-0.035, 0.02, z),
        ],
        Vec3::new(0.0, 0.0, 0.0),
    );
    tris
}

/// A ring round the x axis (a wheel's part) from radius `r0` to `r1`,
/// `hw` either side of x = 0, from angle `a0` to `a1` (0 at the top,
/// turning towards +z), in `n` facets. Capped at both ends unless whole.
fn ring(r0: f32, r1: f32, hw: f32, a0: f32, a1: f32, n: usize) -> Vec<Tri> {
    let p = |r: f32, a: f32, x: f32| Vec3::new(x, r * a.cos(), r * a.sin());
    let rm = (r0 + r1) / 2.0;
    let mut tris = Vec::new();
    for k in 0..n {
        let t0 = a0 + (a1 - a0) * k as f32 / n as f32;
        let t1 = a0 + (a1 - a0) * (k + 1) as f32 / n as f32;
        let inside = p(rm, (t0 + t1) / 2.0, 0.0);
        for r in [r0, r1] {
            quad(
                &mut tris,
                [p(r, t0, -hw), p(r, t1, -hw), p(r, t1, hw), p(r, t0, hw)],
                inside,
            );
        }
        for x in [-hw, hw] {
            quad(
                &mut tris,
                [p(r0, t0, x), p(r1, t0, x), p(r1, t1, x), p(r0, t1, x)],
                inside,
            );
        }
    }
    if (a1 - a0).abs() < TAU - 1e-4 {
        let into = 0.01 * (a1 - a0).signum();
        for (a, step) in [(a0, into), (a1, -into)] {
            quad(
                &mut tris,
                [p(r0, a, -hw), p(r1, a, -hw), p(r1, a, hw), p(r0, a, hw)],
                p(rm, a + step, 0.0),
            );
        }
    }
    tris
}

/// The dark tyre: its body and a narrower crown the tread sits on.
fn tyre() -> Vec<Tri> {
    let r = RADIUS;
    let mut tris = ring(r * 0.8, r * 0.955, TYRE, 0.0, TAU, FACETS);
    tris.extend(ring(r * 0.955, r * 0.985, TYRE * 0.78, 0.0, TAU, FACETS));
    tris
}

/// The lit blocks round the tread, flush with the wheel's full radius.
fn tread() -> Vec<Tri> {
    let step = TAU / BLOCKS as f32;
    (0..BLOCKS)
        .flat_map(|k| {
            let a = k as f32 * step;
            ring(RADIUS * 0.985, RADIUS, TYRE * 0.62, a, a + step * 0.5, 2)
        })
        .collect()
}

/// A lit ring on each sidewall.
fn sidewalls() -> Vec<Tri> {
    let mut tris = Vec::new();
    for sign in [-1.0, 1.0] {
        let shift = Vec3::X * sign * (TYRE + 0.004);
        tris.extend(
            ring(RADIUS * 0.855, RADIUS * 0.9, 0.004, 0.0, TAU, FACETS)
                .into_iter()
                .map(|t| t.map(|p| p + shift)),
        );
    }
    tris
}

/// The steel rim inside the tyre.
fn rim() -> Vec<Tri> {
    ring(RADIUS * 0.733, RADIUS * 0.8, TYRE * 0.8, 0.0, TAU, FACETS)
}

/// Move triangles built round the wheel's centre into the model's frame.
fn placed(tris: Vec<Tri>) -> Vec<Tri> {
    let c = centre();
    tris.into_iter().map(|t| t.map(|p| p + c)).collect()
}

fn pod() -> Vec<Tri> {
    let s: Vec<(f32, Vec<Vec2>)> = POD.iter().map(|&(z, s)| (z, pod_ring(s))).collect();
    loft(&s)
}

fn canopy() -> Vec<Tri> {
    let s: Vec<(f32, Vec<Vec2>)> = CANOPY.iter().map(|&(z, s)| (z, canopy_ring(s))).collect();
    loft(&s)
}

fn mesh(tris: &[Tri]) -> Mesh {
    let mut pos = Vec::with_capacity(tris.len() * 3);
    let mut normals = Vec::with_capacity(tris.len() * 3);
    for t in tris {
        let n = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero();
        for p in t {
            pos.push(p.to_array());
            normals.push(n.to_array());
        }
    }
    let uvs = vec![[0.0, 0.0]; pos.len()];
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, pos)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
}

/// A soft pool of light on the floor under the wheel: an ellipse, bright
/// in the middle and fading out at the edge, for an additive material in
/// the rider's colour. It lifts the rider off the floor from any camera,
/// and costs no light.
fn pool() -> Mesh {
    let (rx, rz, n) = (0.7, 1.0, 32);
    let mid = [0.0, 0.007, RADIUS];
    let mut pos = vec![mid];
    let mut colour = vec![[0.5; 4]];
    for k in 0..n {
        let a = k as f32 * TAU / n as f32;
        pos.push([rx * a.cos(), mid[1], mid[2] + rz * a.sin()]);
        colour.push([0.0; 4]);
    }
    let mut idx = Vec::new();
    for k in 0..n as u32 {
        idx.extend_from_slice(&[0, 1 + (k + 1) % n as u32, 1 + k]);
    }
    let len = pos.len();
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, pos)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0, 1.0, 0.0]; len])
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, vec![[0.0, 0.0]; len])
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colour)
    .with_inserted_indices(Indices::U32(idx))
}

/// The rider's meshes, made once.
pub struct Meshes {
    /// The wheel's turning parts, round its centre.
    pub tyre: Handle<Mesh>,
    pub tread: Handle<Mesh>,
    pub sidewalls: Handle<Mesh>,
    pub rim: Handle<Mesh>,
    /// The parts that stay level, in the model's frame.
    pub pod: Handle<Mesh>,
    pub belly: Handle<Mesh>,
    pub canopy: Handle<Mesh>,
    pub trim: Handle<Mesh>,
    pub lamps: Handle<Mesh>,
    pub pool: Handle<Mesh>,
}

impl Meshes {
    pub fn new(meshes: &mut Assets<Mesh>) -> Meshes {
        let mut trim = chine_strips(1, POD.len() - 1, 0.012);
        trim.extend(tail_lamp());
        Meshes {
            tyre: meshes.add(mesh(&tyre())),
            tread: meshes.add(mesh(&tread())),
            sidewalls: meshes.add(mesh(&sidewalls())),
            rim: meshes.add(mesh(&rim())),
            pod: meshes.add(mesh(&placed(pod()))),
            belly: meshes.add(mesh(&placed(belly()))),
            canopy: meshes.add(mesh(&placed(canopy()))),
            trim: meshes.add(mesh(&placed(trim))),
            lamps: meshes.add(mesh(&placed(chine_strips(0, 1, 0.014)))),
            pool: meshes.add(pool()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(tris: &[Tri]) -> (Vec3, Vec3) {
        tris.iter().flatten().fold(
            (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
            |(lo, hi), &p| (lo.min(p), hi.max(p)),
        )
    }

    /// Every face of a closed solid points away from its middle.
    fn faces_out(tris: &[Tri]) {
        let (lo, hi) = bounds(tris);
        let mid = (lo + hi) / 2.0;
        let mut out = 0;
        for t in tris {
            let n = (t[1] - t[0]).cross(t[2] - t[0]);
            let c = (t[0] + t[1] + t[2]) / 3.0;
            if n.dot(c - mid) > 0.0 {
                out += 1;
            }
        }
        // Long thin solids can have a face or two square to the middle.
        assert!(
            out * 10 >= tris.len() * 9,
            "{out} of {} face out",
            tris.len()
        );
    }

    #[test]
    fn a_box_lofts_closed_and_outward() {
        let sq = vec![
            Vec2::new(-1.0, -1.0),
            Vec2::new(1.0, -1.0),
            Vec2::new(1.0, 1.0),
            Vec2::new(-1.0, 1.0),
        ];
        let tris = loft(&[(0.0, sq.clone()), (2.0, sq)]);
        // Four sides of two triangles, and two caps of four.
        assert_eq!(tris.len(), 8 + 8);
        for t in &tris {
            let n = (t[1] - t[0]).cross(t[2] - t[0]).normalize();
            let c = (t[0] + t[1] + t[2]) / 3.0;
            assert!(n.dot(c - Vec3::new(0.0, 0.0, 1.0)) > 0.0, "{t:?} faces in");
        }
    }

    #[test]
    fn a_ring_faces_away_from_its_own_middle() {
        // Whole, and a block of one with its ends capped.
        for (a0, a1, n) in [(0.0, TAU, 12), (1.0, 1.4, 2)] {
            for t in &ring(0.3, 0.4, 0.1, a0, a1, n) {
                let n = (t[1] - t[0]).cross(t[2] - t[0]);
                let c = (t[0] + t[1] + t[2]) / 3.0;
                // The nearest point on the circle through the ring's
                // middle, kept a little inside a block's ends.
                let mut a = c.z.atan2(c.y);
                if a1 - a0 < TAU {
                    a = a.clamp(a0 + 0.05, a1 - 0.05);
                }
                let mid = Vec3::new(0.0, 0.35 * a.cos(), 0.35 * a.sin());
                assert!(n.dot(c - mid) > 0.0, "{t:?} faces in");
            }
        }
    }

    #[test]
    fn the_wheel_is_as_tall_as_the_wall_and_lays_it_from_its_centre() {
        assert!((2.0 * RADIUS - crate::scene::WALL_H).abs() < 1e-6);
        let mut wheel = tyre();
        wheel.extend(tread());
        let (lo, hi) = bounds(&placed(wheel));
        assert!(lo.y.abs() < 1e-3, "on the floor");
        assert!(
            (hi.y - crate::scene::WALL_H).abs() < 1e-3,
            "level with the wall's top"
        );
        assert!(
            lo.z.abs() < 1e-3,
            "the tyre's front is the point the sim moves"
        );
        assert!((centre().z - WAKE_AT).abs() < 1e-6);
    }

    #[test]
    fn the_pod_rides_inside_the_rim() {
        let rim_inside = RADIUS * 0.733;
        let mut pod = pod();
        pod.extend(canopy());
        pod.extend(chine_strips(0, POD.len() - 1, 0.014));
        pod.extend(belly());
        pod.extend(tail_lamp());
        faces_out(&super::pod());
        for p in pod.iter().flatten() {
            assert!(
                Vec2::new(p.y, p.z).length() < rim_inside,
                "{p} hits the rim"
            );
            assert!(p.x.abs() < TYRE, "{p} sticks out of the wheel");
        }
    }

    #[test]
    fn narrow_enough_to_grind_close() {
        let mut all = placed(tyre());
        all.extend(placed(sidewalls()));
        all.extend(placed(rim()));
        all.extend(placed(pod()));
        let (lo, hi) = bounds(&all);
        assert!(hi.x <= 0.15 && lo.x >= -0.15);
    }

    #[test]
    fn the_tread_never_turns_fast_enough_to_strobe() {
        let block = TAU / BLOCKS as f32;
        for dt in [1.0 / 30.0, 1.0 / 60.0, 1.0 / 144.0, 1.0 / 1000.0] {
            assert_eq!(spin(0.0, dt), 0.0, "still when stopped");
            let mut last = 0.0;
            for speed in [4.0, 8.0, 24.0, 90.0, 1000.0] {
                let a = spin(speed, dt);
                assert!(a < block / 2.0, "{a} at {speed} cells/s, dt {dt}");
                assert!(a >= last, "faster never turns slower");
                last = a;
            }
        }
        // Below the limit it turns with speed.
        assert!(spin(8.0, 1.0 / 144.0) < spin(24.0, 1.0 / 144.0));
    }
}
