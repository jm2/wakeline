// SPDX-License-Identifier: GPL-3.0-or-later
//! The rider: a faceted dart hovering just off the floor, with a swept
//! emitter fin at the stern. The wall a rider lays streams out of that
//! fin: the fin is as thin as the wall and as tall, and its trailing edge
//! is where the wall begins ([`WAKE_AT`] behind the nose), from the floor
//! up.
//!
//! Built from cross-sections in code, flat-shaded, so it needs no model
//! files and reads clearly at the size a rider is on screen. Coordinates
//! are the scene's: the model faces -z with its nose at the origin (the
//! point the sim moves), y up, cells as units.

use bevy::asset::RenderAssetUsages;
use bevy::mesh::PrimitiveTopology;
use bevy::prelude::*;

/// Where the wall begins, behind the nose.
pub const WAKE_AT: f32 = 1.35;
/// The hull's underside clears the floor by this much.
const HOVER: f32 = 0.14;

/// The hull's cross-sections: (z, half-width at the keel, at the chine and
/// at the deck, and the heights of keel, chine and deck).
const HULL: [(f32, [f32; 6]); 6] = [
    (0.00, [0.01, 0.02, 0.01, 0.20, 0.23, 0.25]),
    (0.22, [0.08, 0.15, 0.07, 0.16, 0.24, 0.33]),
    (0.55, [0.13, 0.23, 0.11, HOVER, 0.26, 0.41]),
    (0.95, [0.14, 0.24, 0.12, HOVER, 0.27, 0.42]),
    (1.18, [0.13, 0.21, 0.10, 0.15, 0.27, 0.39]),
    (1.30, [0.11, 0.18, 0.08, 0.17, 0.26, 0.35]),
];

/// The canopy, on the deck: (z, half-width at its foot and top, their
/// heights).
const CANOPY: [(f32, [f32; 4]); 4] = [
    (0.26, [0.07, 0.02, 0.34, 0.36]),
    (0.42, [0.10, 0.06, 0.39, 0.52]),
    (0.68, [0.11, 0.06, 0.41, 0.54]),
    (0.90, [0.10, 0.02, 0.42, 0.45]),
];

/// The emitter fin's side view, (z, y), clockwise from the root of its
/// leading edge. Its trailing edge runs from the floor to the wall's top.
fn fin_profile(wall_h: f32) -> [Vec2; 6] {
    [
        Vec2::new(0.78, 0.40),
        Vec2::new(1.12, wall_h),
        Vec2::new(WAKE_AT, wall_h),
        Vec2::new(WAKE_AT, 0.02),
        Vec2::new(1.16, 0.02),
        Vec2::new(0.95, HOVER + 0.02),
    ]
}

type Tri = [Vec3; 3];

/// The hull's ring at a station, anticlockwise round the section.
fn hull_ring(s: [f32; 6]) -> Vec<Vec2> {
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

/// A convex side-view profile of (z, y) points, `thick` wide, centred on
/// x = 0.
fn slab(profile: &[Vec2], thick: f32) -> Vec<Tri> {
    let h = thick / 2.0;
    let side = |x: f32| -> Vec<Vec3> { profile.iter().map(|p| Vec3::new(x, p.y, p.x)).collect() };
    let (l, r) = (side(-h), side(h));
    let inside = mean(l.iter().chain(&r).copied());
    let mut tris = Vec::new();
    for face in [&l, &r] {
        let c = mean(face.iter().copied());
        for k in 0..face.len() {
            let j = (k + 1) % face.len();
            tris.extend(outward([c, face[k], face[j]], inside));
        }
    }
    for k in 0..l.len() {
        let j = (k + 1) % l.len();
        quad(&mut tris, [l[k], l[j], r[j], r[k]], inside);
    }
    tris
}

/// Thin glowing strips just proud of the hull's chines, from station
/// `from` to station `to`, both sides.
fn chine_strips(from: usize, to: usize) -> Vec<Tri> {
    let mut tris = Vec::new();
    for sign in [-1.0, 1.0] {
        for pair in HULL[from..=to].windows(2) {
            let ((za, a), (zb, b)) = (pair[0], pair[1]);
            let p = |z: f32, s: [f32; 6], dy: f32| Vec3::new(sign * (s[1] + 0.006), s[4] + dy, z);
            let inside = Vec3::new(0.0, (a[4] + b[4]) / 2.0, (za + zb) / 2.0);
            quad(
                &mut tris,
                [
                    p(za, a, -0.011),
                    p(zb, b, -0.011),
                    p(zb, b, 0.011),
                    p(za, a, 0.011),
                ],
                inside,
            );
        }
    }
    tris
}

/// The strip of light along the keel, seen from low down.
fn keel_strip() -> Vec<Tri> {
    let y = HOVER - 0.004;
    let (w, z0, z1) = (0.05, 0.5, 1.2);
    let mut tris = Vec::new();
    quad(
        &mut tris,
        [
            Vec3::new(-w, y, z0),
            Vec3::new(w, y, z0),
            Vec3::new(w, y, z1),
            Vec3::new(-w, y, z1),
        ],
        Vec3::new(0.0, 1.0, 0.8),
    );
    tris
}

/// The thruster's glow on the stern face.
fn stern_glow() -> Vec<Tri> {
    let z = HULL[HULL.len() - 1].0 + 0.004;
    let mut tris = Vec::new();
    quad(
        &mut tris,
        [
            Vec3::new(-0.07, 0.235, z),
            Vec3::new(0.07, 0.235, z),
            Vec3::new(0.07, 0.275, z),
            Vec3::new(-0.07, 0.275, z),
        ],
        Vec3::new(0.0, 0.255, 0.0),
    );
    tris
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

/// The rider's meshes, made once.
pub struct Meshes {
    pub hull: Handle<Mesh>,
    pub canopy: Handle<Mesh>,
    pub fin: Handle<Mesh>,
    pub fin_edge: Handle<Mesh>,
    pub trim: Handle<Mesh>,
    pub lamps: Handle<Mesh>,
    pub keel: Handle<Mesh>,
    pub stern: Handle<Mesh>,
}

impl Meshes {
    pub fn new(meshes: &mut Assets<Mesh>, wall_h: f32, wall_t: f32) -> Meshes {
        let hull: Vec<(f32, Vec<Vec2>)> = HULL.iter().map(|&(z, s)| (z, hull_ring(s))).collect();
        let canopy: Vec<(f32, Vec<Vec2>)> =
            CANOPY.iter().map(|&(z, s)| (z, canopy_ring(s))).collect();
        let fin = fin_profile(wall_h);
        // The fin's leading edge and top, a little wider than the fin, lit:
        // two bands, each convex.
        let (root, tip, back) = (fin[0], fin[1], fin[2]);
        let d = (tip - root).normalize();
        let into = Vec2::new(d.y, -d.x) * 0.05;
        let lead = [root, tip, tip + into, root + into];
        let top = [tip, back, back - Vec2::Y * 0.06, tip - Vec2::Y * 0.06];
        let mut edge = slab(&lead, wall_t * 1.6);
        edge.extend(slab(&top, wall_t * 1.6));
        Meshes {
            hull: meshes.add(mesh(&loft(&hull))),
            canopy: meshes.add(mesh(&loft(&canopy))),
            fin: meshes.add(mesh(&slab(&fin, wall_t))),
            fin_edge: meshes.add(mesh(&edge)),
            trim: meshes.add(mesh(&chine_strips(1, HULL.len() - 1))),
            lamps: meshes.add(mesh(&chine_strips(0, 1))),
            keel: meshes.add(mesh(&keel_strip())),
            stern: meshes.add(mesh(&stern_glow())),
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
    fn the_hull_hovers_and_points_forward() {
        let hull: Vec<(f32, Vec<Vec2>)> = HULL.iter().map(|&(z, s)| (z, hull_ring(s))).collect();
        let tris = loft(&hull);
        faces_out(&tris);
        let (lo, hi) = bounds(&tris);
        assert!(
            lo.z.abs() < 1e-6 && hi.z < WAKE_AT,
            "nose at the origin, stern before the wake"
        );
        assert!((lo.y - HOVER).abs() < 1e-6, "clear of the floor");
        assert!(hi.x <= 0.25, "narrow enough to grind close");
    }

    #[test]
    fn the_wall_streams_from_the_fin() {
        let tris = slab(&fin_profile(0.9), 0.08);
        faces_out(&tris);
        let (lo, hi) = bounds(&tris);
        // The trailing edge is where the wall starts, floor to top.
        assert!((hi.z - WAKE_AT).abs() < 1e-6);
        assert!((hi.y - 0.9).abs() < 1e-6 && lo.y < 0.05);
        assert!((hi.x - 0.04).abs() < 1e-6, "as thin as the wall");
    }
}
