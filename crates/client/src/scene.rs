// SPDX-License-Identifier: GPL-3.0-or-later
//! The 3D scene, in Nodewright's luminous-tabletop look: a dark glossy
//! floor with a steel-blue lattice, gunmetal models with emissive trims, a
//! cool key light, a blue fill and a navy ambient. Walls are translucent
//! ribbons in the rider's colour with a bright top edge for the bloom.
//!
//! Riders are uniwheels as tall as their walls, which they roll out from
//! the wheel's centre (see [`crate::rider`]).
//!
//! Coordinates: cell (x, y) is world (x, 0, y), north towards -z. Models
//! face -z, their front at the origin (the point the sim moves).

use std::f32::consts::FRAC_PI_2;

use bevy::asset::RenderAssetUsages;
use bevy::light::NotShadowCaster;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use std::collections::HashMap;

use sim::geom::Seg;
use sim::{Dir, Event, UNIT, Wall};

use crate::camera::{forward, yaw_of};
use crate::palette;
use crate::rider::{self, WAKE_AT};
use crate::session::Session;
use crate::settings::Settings;

/// Wall height and thickness, in cells.
pub const WALL_H: f32 = 0.9;
const WALL_T: f32 = 0.08;
const PLAYERS: usize = 16;

/// Everything belonging to the arena on show, cleared for a new one.
#[derive(Component)]
pub struct OnArena;

/// The shadow-casting key light.
#[derive(Component)]
pub struct KeyLight;

#[derive(Component)]
pub struct RiderModel {
    player: u16,
    yaw: f32,
    roll: f32,
    /// The wheel's turning parts, and how far they've turned.
    wheel: Entity,
    turned: f32,
    /// Where the rider was last frame, for how far it moved.
    last: Option<Vec2>,
}

/// A rider's wheel, which turns about x as the rider moves.
#[derive(Component)]
pub struct Wheel;

/// Wheels, apart from the riders and open walls whose transforms
/// [`sync_riders`] also moves.
type JustWheels = (With<Wheel>, Without<RiderModel>, Without<OpenWall>);

#[derive(Component)]
pub struct OpenWall(u16);

#[derive(Component)]
pub struct Shard {
    vel: Vec3,
    spin: Vec3,
    life: f32,
    max: f32,
    size: f32,
}

#[derive(Component)]
pub struct Flash {
    life: f32,
    mat: Handle<StandardMaterial>,
    colour: Color,
}

pub fn bloom() -> bevy::post_process::bloom::Bloom {
    use bevy::post_process::bloom::Bloom;
    Bloom {
        intensity: 0.22,
        ..Bloom::NATURAL
    }
}

/// Shared meshes and materials.
#[derive(Resource)]
pub struct Kit {
    cube: Handle<Mesh>,
    ball: Handle<Mesh>,
    rider: rider::Meshes,
    steel: Handle<StandardMaterial>,
    /// The tyre and the pod's underside.
    dark: Handle<StandardMaterial>,
    glass: Handle<StandardMaterial>,
    lamp: Handle<StandardMaterial>,
    rim: Handle<StandardMaterial>,
    rim_top: Handle<StandardMaterial>,
    /// Per player: wall body, wall top, trim, the pod's paint and the glow
    /// on the floor.
    wall: Vec<Handle<StandardMaterial>>,
    top: Vec<Handle<StandardMaterial>>,
    trim: Vec<Handle<StandardMaterial>>,
    paint: Vec<Handle<StandardMaterial>>,
    pool: Vec<Handle<StandardMaterial>>,
}

#[derive(Resource, Default)]
pub struct SceneState {
    /// The arena side the floor was built for.
    arena: Option<u32>,
    /// A drawn wall per world wall index: its entity, the wall, and the
    /// part of it that stands.
    walls: Vec<Option<(Entity, Wall, Seg)>>,
    /// The world's `walls_floor` the slots were laid out for.
    floor: Option<u32>,
    riders: Vec<Entity>,
    opens: Vec<Entity>,
    /// How lit each player's walls are (`None` until synced for this session,
    /// `Some(1.0)` riding, fading once out).
    lit: Vec<Option<f32>>,
}

fn metal(
    mats: &mut Assets<StandardMaterial>,
    c: Color,
    metallic: f32,
    rough: f32,
) -> Handle<StandardMaterial> {
    mats.add(StandardMaterial {
        base_color: c,
        metallic,
        perceptual_roughness: rough,
        ..default()
    })
}

fn wall_body(c: Color, lit: f32) -> StandardMaterial {
    StandardMaterial {
        base_color: c.with_alpha(0.38 * lit),
        emissive: palette::glow(c, 1.1 * lit),
        alpha_mode: AlphaMode::Blend,
        perceptual_roughness: 0.3,
        double_sided: true,
        cull_mode: None,
        ..default()
    }
}

fn wall_top(c: Color, lit: f32) -> StandardMaterial {
    StandardMaterial {
        base_color: c.with_alpha(lit),
        emissive: palette::glow(c, 7.0 * lit),
        alpha_mode: AlphaMode::Blend,
        unlit: true,
        ..default()
    }
}

impl Kit {
    fn new(meshes: &mut Assets<Mesh>, mats: &mut Assets<StandardMaterial>) -> Self {
        let team: Vec<Color> = (0..PLAYERS as u16).map(palette::team).collect();
        Kit {
            cube: meshes.add(Cuboid::new(1.0, 1.0, 1.0)),
            ball: meshes.add(Sphere::new(0.5).mesh().ico(2).expect("ico")),
            rider: rider::Meshes::new(meshes),
            steel: metal(mats, palette::STEEL, 0.85, 0.32),
            dark: metal(mats, palette::DARKM, 0.3, 0.5),
            // Smoked glass with the cockpit's faint ice glow behind it, so the
            // canopy reads against the pod.
            glass: mats.add(StandardMaterial {
                base_color: Color::srgba(0.10, 0.16, 0.30, 0.9),
                emissive: palette::glow(palette::ICE, 0.12),
                metallic: 0.1,
                perceptual_roughness: 0.06,
                reflectance: 0.9,
                alpha_mode: AlphaMode::Blend,
                ..default()
            }),
            lamp: mats.add(StandardMaterial {
                base_color: palette::ICE,
                emissive: palette::glow(palette::ICE, 10.0),
                ..default()
            }),
            rim: metal(mats, palette::STEEL2, 0.8, 0.38),
            rim_top: mats.add(StandardMaterial {
                base_color: palette::ICE,
                emissive: palette::glow(palette::ICE, 2.2),
                unlit: true,
                ..default()
            }),
            wall: team.iter().map(|&c| mats.add(wall_body(c, 1.0))).collect(),
            top: team.iter().map(|&c| mats.add(wall_top(c, 1.0))).collect(),
            trim: team
                .iter()
                .map(|&c| {
                    mats.add(StandardMaterial {
                        base_color: c,
                        emissive: palette::glow(c, 6.0),
                        ..default()
                    })
                })
                .collect(),
            // The rider's colour, painted on: faceted, so it catches the key
            // light, with a faint glow so it holds its colour in shadow.
            paint: team
                .iter()
                .map(|&c| {
                    mats.add(StandardMaterial {
                        base_color: c,
                        emissive: palette::glow(c, 0.14),
                        metallic: 0.3,
                        perceptual_roughness: 0.34,
                        ..default()
                    })
                })
                .collect(),
            // Added light: the pool's vertex colours fade it out to nothing.
            pool: team
                .iter()
                .map(|&c| {
                    mats.add(StandardMaterial {
                        base_color: c,
                        alpha_mode: AlphaMode::Add,
                        unlit: true,
                        ..default()
                    })
                })
                .collect(),
        }
    }
}

pub fn setup_kit(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut mats: ResMut<Assets<StandardMaterial>>,
    settings: Res<Settings>,
) {
    commands.insert_resource(Kit::new(&mut meshes, &mut mats));

    // Nodewright's two-light setup: a cool key from the left with shadows,
    // a blue fill from the right, and a faint navy ambient.
    // On Android (phones and laptops), two shadow cascades halve shadow-pass
    // draw calls and VRAM while keeping riders sharp.
    let mut key = commands.spawn((
        DirectionalLight {
            color: Color::srgb(0.86, 0.9, 1.0),
            illuminance: 3200.0,
            shadow_maps_enabled: settings.shadows,
            ..default()
        },
        Transform::from_xyz(-8.0, 7.5, 1.0).looking_at(Vec3::ZERO, Vec3::Y),
        KeyLight,
    ));
    if cfg!(target_os = "android") {
        key.insert(
            bevy::light::CascadeShadowConfigBuilder {
                num_cascades: 2,
                first_cascade_far_bound: 18.0,
                maximum_distance: 120.0,
                ..default()
            }
            .build(),
        );
    }
    commands.spawn((
        DirectionalLight {
            color: Color::srgb(0.35, 0.6, 1.0),
            illuminance: 1800.0,
            ..default()
        },
        Transform::from_xyz(7.5, 3.5, 3.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    commands.insert_resource(GlobalAmbientLight {
        color: Color::srgb(0.25, 0.32, 0.55),
        brightness: 80.0,
        ..default()
    });
}

/// Flat quads along `lines`, `width` wide, at height `y`.
fn strips(lines: &[(Vec2, Vec2)], width: f32, y: f32) -> Mesh {
    let mut pos = Vec::new();
    let mut idx = Vec::new();
    for &(a, b) in lines {
        let d = (b - a).normalize_or_zero();
        let n = Vec2::new(-d.y, d.x) * width / 2.0;
        let i = pos.len() as u32;
        for p in [a - n, a + n, b + n, b - n] {
            pos.push([p.x, y, p.y]);
        }
        idx.extend_from_slice(&[i, i + 1, i + 2, i, i + 2, i + 3]);
    }
    let normals = vec![[0.0, 1.0, 0.0]; pos.len()];
    let uvs = vec![[0.0, 0.0]; pos.len()];
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, pos)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
    .with_inserted_indices(Indices::U32(idx))
}

/// Remove everything of the arena on show (a new session starts).
pub fn clear(commands: &mut Commands, st: &mut SceneState, q: &Query<Entity, With<OnArena>>) {
    for e in q {
        commands.entity(e).despawn();
    }
    *st = SceneState::default();
}

/// Floor, lattice and rim for the arena, and a model and an open wall per
/// rider, when they change.
pub fn build_arena(
    mut commands: Commands,
    mut st: ResMut<SceneState>,
    s: Res<Session>,
    kit: Res<Kit>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut mats: ResMut<Assets<StandardMaterial>>,
    old: Query<Entity, With<OnArena>>,
) {
    let Some(w) = s.world() else { return };
    build_arena_for(
        &mut commands,
        &mut st,
        w,
        &kit,
        &mut meshes,
        &mut mats,
        &old,
    );
}

fn build_arena_for(
    commands: &mut Commands,
    st: &mut SceneState,
    w: &sim::World,
    kit: &Kit,
    meshes: &mut Assets<Mesh>,
    mats: &mut Assets<StandardMaterial>,
    old: &Query<Entity, With<OnArena>>,
) {
    let side = w.rules.arena;
    if st.arena != Some(side) {
        clear(commands, st, old);
        st.arena = Some(side);
        spawn_floor(commands, kit, meshes, mats, side as f32);
    }
    while st.riders.len() < w.cycles.len() {
        let p = st.riders.len() as u16;
        let rider = spawn_rider(commands, kit, p);
        let open = commands
            .spawn((
                Transform::default(),
                Visibility::Hidden,
                OpenWall(p),
                OnArena,
            ))
            .with_children(|c| wall_parts(c, kit, p))
            .id();
        st.riders.push(rider);
        st.opens.push(open);
        st.lit.push(None);
    }
}

fn spawn_floor(
    commands: &mut Commands,
    kit: &Kit,
    meshes: &mut Assets<Mesh>,
    mats: &mut Assets<StandardMaterial>,
    a: f32,
) {
    let mid = Vec3::new(a / 2.0, 0.0, a / 2.0);
    // The void beyond the arena, a shade darker than the floor.
    commands.spawn((
        Mesh3d(meshes.add(Plane3d::default().mesh().size(a * 6.0, a * 6.0))),
        MeshMaterial3d(mats.add(StandardMaterial {
            base_color: palette::BG,
            unlit: true,
            ..default()
        })),
        Transform::from_translation(mid - Vec3::Y * 0.02),
        NotShadowCaster,
        OnArena,
    ));
    // The floor: dark and a little glossy.
    commands.spawn((
        Mesh3d(meshes.add(Plane3d::default().mesh().size(a, a))),
        MeshMaterial3d(mats.add(StandardMaterial {
            base_color: palette::FLOOR,
            metallic: 0.0,
            perceptual_roughness: 0.42,
            reflectance: 0.3,
            ..default()
        })),
        Transform::from_translation(mid),
        NotShadowCaster,
        OnArena,
    ));
    // The lattice: a fine line every 4 cells, a brighter one every 16.
    let n = a as u32;
    let mut fine = Vec::new();
    let mut major = Vec::new();
    for i in (0..=n).step_by(4) {
        let v = i as f32;
        let lines = if i % 16 == 0 { &mut major } else { &mut fine };
        lines.push((Vec2::new(v, 0.0), Vec2::new(v, a)));
        lines.push((Vec2::new(0.0, v), Vec2::new(a, v)));
    }
    let line = |c: Color, k: f32| StandardMaterial {
        base_color: c,
        emissive: palette::glow(c, k),
        alpha_mode: AlphaMode::Blend,
        unlit: true,
        ..default()
    };
    commands.spawn((
        Mesh3d(meshes.add(strips(&fine, 0.06, 0.003))),
        MeshMaterial3d(mats.add(line(palette::GRID, 0.3))),
        NotShadowCaster,
        OnArena,
    ));
    commands.spawn((
        Mesh3d(meshes.add(strips(&major, 0.12, 0.004))),
        MeshMaterial3d(mats.add(line(palette::STEEL2, 0.55))),
        NotShadowCaster,
        OnArena,
    ));
    // The rim: gunmetal walls with an ice-blue edge.
    const RIM_H: f32 = 1.6;
    const RIM_T: f32 = 0.6;
    // (centre of the rim block, its size, and which way is inwards)
    for (centre, size, inward) in [
        (
            Vec3::new(a / 2.0, 0.0, -RIM_T / 2.0),
            Vec3::new(a + 2.0 * RIM_T, 0.0, RIM_T),
            Vec3::Z,
        ),
        (
            Vec3::new(a / 2.0, 0.0, a + RIM_T / 2.0),
            Vec3::new(a + 2.0 * RIM_T, 0.0, RIM_T),
            Vec3::NEG_Z,
        ),
        (
            Vec3::new(-RIM_T / 2.0, 0.0, a / 2.0),
            Vec3::new(RIM_T, 0.0, a),
            Vec3::X,
        ),
        (
            Vec3::new(a + RIM_T / 2.0, 0.0, a / 2.0),
            Vec3::new(RIM_T, 0.0, a),
            Vec3::NEG_X,
        ),
    ] {
        commands.spawn((
            Mesh3d(kit.cube.clone()),
            MeshMaterial3d(kit.rim.clone()),
            Transform::from_translation(centre + Vec3::Y * RIM_H / 2.0)
                .with_scale(size + Vec3::Y * RIM_H),
            OnArena,
        ));
        // A thin lit edge along the inner top corner.
        const EDGE: f32 = 0.08;
        let across = inward.abs();
        let strip = size * (Vec3::ONE - across) + across * EDGE + Vec3::Y * 0.05;
        commands.spawn((
            Mesh3d(kit.cube.clone()),
            MeshMaterial3d(kit.rim_top.clone()),
            Transform::from_translation(
                centre + inward * (RIM_T / 2.0 - EDGE / 2.0 + 0.01) + Vec3::Y * (RIM_H + 0.01),
            )
            .with_scale(strip),
            NotShadowCaster,
            OnArena,
        ));
    }
}

/// A wall's body and bright top edge, one cell long along local x (the
/// parent scales x to the wall's length).
fn wall_parts(c: &mut ChildSpawnerCommands, kit: &Kit, p: u16) {
    let i = usize::from(p) % PLAYERS;
    c.spawn((
        Mesh3d(kit.cube.clone()),
        MeshMaterial3d(kit.wall[i].clone()),
        Transform::from_xyz(0.0, WALL_H / 2.0, 0.0).with_scale(Vec3::new(1.0, WALL_H, WALL_T)),
        NotShadowCaster,
    ));
    c.spawn((
        Mesh3d(kit.cube.clone()),
        MeshMaterial3d(kit.top[i].clone()),
        Transform::from_xyz(0.0, WALL_H, 0.0).with_scale(Vec3::new(1.0, 0.07, WALL_T * 1.6)),
        NotShadowCaster,
    ));
}

/// Where a wall from `a` to `b` (cells) goes: centred, turned along it, and
/// stretched to its length.
fn wall_transform(a: Vec2, b: Vec2) -> Transform {
    let mid = (a + b) / 2.0;
    let d = b - a;
    let along_x = d.x.abs() >= d.y.abs();
    let len = d.length() + WALL_T;
    Transform::from_xyz(mid.x, 0.0, mid.y)
        .with_rotation(Quat::from_rotation_y(if along_x { 0.0 } else { FRAC_PI_2 }))
        .with_scale(Vec3::new(len, 1.0, 1.0))
}

fn cells(x: i64, y: i64) -> Vec2 {
    Vec2::new(x as f32 / UNIT as f32, y as f32 / UNIT as f32)
}

fn spawn_rider(commands: &mut Commands, kit: &Kit, p: u16) -> Entity {
    let i = usize::from(p) % PLAYERS;
    let part = |mesh: &Handle<Mesh>, mat: &Handle<StandardMaterial>| {
        (
            Mesh3d(mesh.clone()),
            MeshMaterial3d(mat.clone()),
            Transform::default(),
        )
    };
    let m = &kit.rider;
    let wheel = commands
        .spawn((
            Transform::from_translation(rider::centre()),
            Visibility::Inherited,
            Wheel,
        ))
        .with_children(|c| {
            c.spawn(part(&m.tyre, &kit.dark));
            c.spawn(part(&m.rim, &kit.steel));
            c.spawn((part(&m.tread, &kit.trim[i]), NotShadowCaster));
            c.spawn((part(&m.sidewalls, &kit.trim[i]), NotShadowCaster));
        })
        .id();
    commands
        .spawn((
            Transform::default(),
            Visibility::Hidden,
            RiderModel {
                player: p,
                yaw: 0.0,
                roll: 0.0,
                wheel,
                turned: 0.0,
                last: None,
            },
            OnArena,
        ))
        .with_children(|c| {
            c.spawn(part(&m.pod, &kit.paint[i]));
            c.spawn(part(&m.belly, &kit.dark));
            c.spawn(part(&m.canopy, &kit.glass));
            c.spawn((part(&m.trim, &kit.trim[i]), NotShadowCaster));
            c.spawn((part(&m.lamps, &kit.lamp), NotShadowCaster));
            c.spawn((part(&m.pool, &kit.pool[i]), NotShadowCaster));
        })
        .add_child(wheel)
        .id()
}

/// Bring the drawn walls in line with the world's (rollbacks can take
/// walls back, and a new round starts from none).
pub fn sync_walls(
    mut commands: Commands,
    mut st: ResMut<SceneState>,
    s: Res<Session>,
    kit: Res<Kit>,
) {
    let Some(w) = s.world() else { return };
    if st.arena.is_none() {
        return;
    }
    let floor = w.walls_floor as usize;
    let len = w.walls.len();
    let draw = |seg: &Seg| wall_transform(cells(seg.x0, seg.y0), cells(seg.x1, seg.y1));
    // A new round, or a sweep of fallen walls, numbers the walls afresh
    // (and a rollback can undo either): keep the drawn walls still there.
    if st.floor != Some(w.walls_floor) {
        let mut kept: HashMap<Wall, (Entity, Seg)> = st
            .walls
            .drain(..)
            .flatten()
            .map(|(e, wall, shown)| (wall, (e, shown)))
            .collect();
        st.walls.resize(len, None);
        for i in floor..len {
            if let Some((e, shown)) = kept.remove(&w.walls[i]) {
                st.walls[i] = Some((e, w.walls[i], shown));
            }
        }
        for (e, _) in kept.into_values() {
            commands.entity(e).despawn();
        }
        st.floor = Some(w.walls_floor);
    }
    // Walls fall (a rider out, or a trail shortening behind it), and
    // rollbacks take walls back or change them.
    for (i, slot) in st.walls.iter_mut().enumerate() {
        let Some((e, wall, shown)) = *slot else {
            continue;
        };
        let now = w
            .walls
            .get(i)
            .filter(|x| i >= floor && **x == wall)
            .and_then(|x| w.standing(x));
        match now {
            None => {
                commands.entity(e).despawn();
                *slot = None;
            }
            Some(seg) if seg != shown => {
                commands.entity(e).insert(draw(&seg));
                *slot = Some((e, wall, seg));
            }
            Some(_) => {}
        }
    }
    st.walls.resize(len, None);
    for i in floor..len {
        if st.walls[i].is_some() {
            continue;
        }
        let wall = w.walls[i];
        let Some(seg) = w.standing(&wall) else {
            continue;
        };
        let e = commands
            .spawn((draw(&seg), Visibility::Inherited, OnArena))
            .with_children(|c| wall_parts(c, &kit, wall.owner))
            .id();
        st.walls[i] = Some((e, wall, seg));
    }
}

/// Riders, the walls they're laying, and how lit everyone's walls are.
#[allow(clippy::too_many_arguments)]
pub fn sync_riders(
    time: Res<Time>,
    s: Res<Session>,
    mut st: ResMut<SceneState>,
    kit: Res<Kit>,
    mut mats: ResMut<Assets<StandardMaterial>>,
    mut riders: Query<(&mut RiderModel, &mut Transform, &mut Visibility), Without<OpenWall>>,
    mut opens: Query<(&OpenWall, &mut Transform, &mut Visibility), Without<RiderModel>>,
    mut wheels: Query<&mut Transform, JustWheels>,
) {
    let Some(w) = s.world() else { return };
    let dt = time.delta_secs().min(0.1);
    for (mut r, mut tf, mut vis) in &mut riders {
        let Some(c) = w.cycles.get(usize::from(r.player)) else {
            continue;
        };
        let shown = c.alive
            && w.players
                .get(usize::from(r.player))
                .is_some_and(|p| p.active);
        let want = if shown {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        if *vis != want {
            *vis = want;
        }
        let Some((pos, dir)) = s.rider_at(r.player) else {
            continue;
        };
        let target = yaw_of(dir);
        let diff = (target - r.yaw + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
            - std::f32::consts::PI;
        if !shown || diff.abs() > 3.0 {
            r.yaw = target;
        } else {
            // A quick swing into the turn, leaning with it.
            r.yaw += diff * (1.0 - (-dt / 0.03).exp());
        }
        let lean = (-diff * 0.6).clamp(-0.45, 0.45);
        r.roll += (lean - r.roll) * (1.0 - (-dt / 0.05).exp());
        tf.translation = Vec3::new(pos.x, 0.0, pos.y);
        tf.rotation = Quat::from_rotation_y(-r.yaw) * Quat::from_rotation_z(r.roll);
        // The wheel turns with how far the rider moved (none in the
        // countdown), forwards: its top towards -z.
        let moved = r.last.map_or(0.0, |last| (pos - last).length());
        r.last = Some(pos);
        if dt > 0.0 {
            r.turned = (r.turned - rider::spin(moved / dt, dt)).rem_euclid(std::f32::consts::TAU);
        }
        if let Ok(mut wheel) = wheels.get_mut(r.wheel) {
            wheel.rotation = Quat::from_rotation_x(r.turned);
        }
    }
    for (o, mut tf, mut vis) in &mut opens {
        let Some(c) = w.cycles.get(usize::from(o.0)) else {
            continue;
        };
        let (Some((pos, dir)), Some(laid)) = (s.rider_at(o.0), w.laying(o.0)) else {
            if *vis != Visibility::Hidden {
                *vis = Visibility::Hidden;
            }
            continue;
        };
        // The open wall runs from the last turn (or as far back as the
        // trail stands) to the back of the rider.
        let tail = match c.dir {
            Dir::East | Dir::South => cells(laid.x0, laid.y0),
            Dir::West | Dir::North => cells(laid.x1, laid.y1),
        };
        let fwd = forward(yaw_of(dir));
        let fwd = Vec2::new(fwd.x, fwd.z);
        let room = (pos - tail).dot(fwd);
        let end = pos - fwd * WAKE_AT.min(room.max(0.0) * 0.9);
        let show = (end - tail).length() > 0.01;
        let want = if show {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        if *vis != want {
            *vis = want;
        }
        if show {
            *tf = wall_transform(tail, end);
        }
    }
    // Walls light with their rider, dim once it's out, and fade away
    // before they fall.
    sync_wall_lit(&mut st, &kit, &mut mats, w);
}

fn sync_wall_lit(
    st: &mut SceneState,
    kit: &Kit,
    mats: &mut Assets<StandardMaterial>,
    w: &sim::World,
) {
    let hz = w.rules.tick_hz.max(1) as f32;
    let linger = w.tuned().walls_linger;
    for p in 0..st.lit.len().min(w.cycles.len()) {
        let c = &w.cycles[p];
        let lit = if c.alive {
            1.0
        } else if w.walls_up(p as u16) {
            let left = c.died.saturating_add(linger).saturating_sub(w.tick) as f32 / hz;
            0.55 * (left / 0.8).min(1.0)
        } else {
            0.0
        };
        if st.lit[p].is_none_or(|was| (was - lit).abs() > 0.01) {
            st.lit[p] = Some(lit);
            let i = p % PLAYERS;
            let colour = palette::team(p as u16);
            if let Some(mut m) = mats.get_mut(&kit.wall[i]) {
                *m = wall_body(colour, lit);
            }
            if let Some(mut m) = mats.get_mut(&kit.top[i]) {
                *m = wall_top(colour, lit);
            }
        }
    }
}

/// Crashes burst into shards and a flash.
pub fn effects(
    mut commands: Commands,
    s: Res<Session>,
    kit: Res<Kit>,
    mut mats: ResMut<Assets<StandardMaterial>>,
) {
    for &(tick, ev) in &s.events {
        let Event::Crashed { player, at, .. } = ev else {
            continue;
        };
        let i = usize::from(player) % PLAYERS;
        let colour = palette::team(player);
        let at = cells(at.x, at.y);
        let dir = s
            .world()
            .and_then(|w| w.cycles.get(usize::from(player)))
            .map_or(Vec3::ZERO, |c| forward(yaw_of(c.dir)));
        let origin = Vec3::new(at.x, 0.6, at.y) - dir * 0.6;
        // A cheap deterministic spray, different per crash.
        let mut seed = tick.wrapping_mul(2_654_435_761) ^ u32::from(player).wrapping_mul(40_503);
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed % 10_000) as f32 / 10_000.0
        };
        for k in 0..18 {
            let a = rnd() * std::f32::consts::TAU;
            let up = 2.5 + rnd() * 5.0;
            let out = 2.0 + rnd() * 6.0;
            let vel = Vec3::new(a.cos() * out, up, a.sin() * out) - dir * 3.0;
            let size = 0.08 + rnd() * 0.14;
            let mat = if k % 3 == 0 { &kit.steel } else { &kit.trim[i] };
            commands.spawn((
                Mesh3d(kit.cube.clone()),
                MeshMaterial3d(mat.clone()),
                Transform::from_translation(origin).with_scale(Vec3::splat(size)),
                Shard {
                    vel,
                    spin: Vec3::new(rnd() * 12.0, rnd() * 12.0, rnd() * 12.0),
                    life: 0.0,
                    max: 0.9 + rnd() * 0.8,
                    size,
                },
                NotShadowCaster,
                OnArena,
            ));
        }
        let mat = mats.add(StandardMaterial {
            base_color: colour.with_alpha(0.5),
            emissive: palette::glow(colour, 8.0),
            alpha_mode: AlphaMode::Add,
            unlit: true,
            ..default()
        });
        commands.spawn((
            Mesh3d(kit.ball.clone()),
            MeshMaterial3d(mat.clone()),
            Transform::from_translation(origin).with_scale(Vec3::splat(0.4)),
            Flash {
                life: 0.0,
                mat,
                colour,
            },
            NotShadowCaster,
            OnArena,
        ));
    }
}

/// Shards fly and fall; flashes swell and fade.
pub fn animate(
    mut commands: Commands,
    time: Res<Time>,
    mut mats: ResMut<Assets<StandardMaterial>>,
    mut shards: Query<(Entity, &mut Shard, &mut Transform), Without<Flash>>,
    mut flashes: Query<(Entity, &mut Flash, &mut Transform), Without<Shard>>,
) {
    let dt = time.delta_secs().min(0.1);
    for (e, mut sh, mut tf) in &mut shards {
        sh.life += dt;
        if sh.life >= sh.max {
            commands.entity(e).despawn();
            continue;
        }
        sh.vel.y -= 16.0 * dt;
        tf.translation += sh.vel * dt;
        if tf.translation.y < sh.size / 2.0 {
            tf.translation.y = sh.size / 2.0;
            sh.vel.y = -sh.vel.y * 0.35;
            sh.vel.x *= 0.6;
            sh.vel.z *= 0.6;
        }
        let spin = sh.spin * dt;
        tf.rotate(Quat::from_euler(EulerRot::XYZ, spin.x, spin.y, spin.z));
        let k = 1.0 - (sh.life / sh.max).powi(3);
        tf.scale = Vec3::splat(sh.size * k);
    }
    for (e, mut f, mut tf) in &mut flashes {
        f.life += dt;
        const LIFE: f32 = 0.45;
        if f.life >= LIFE {
            mats.remove(&f.mat);
            commands.entity(e).despawn();
            continue;
        }
        let t = f.life / LIFE;
        tf.scale = Vec3::splat(0.4 + 3.6 * t.sqrt());
        if let Some(mut m) = mats.get_mut(&f.mat) {
            let k = (1.0 - t).powi(2);
            m.base_color = f.colour.with_alpha(0.5 * k);
            m.emissive = palette::glow(f.colour, 8.0 * k);
        }
    }
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;

    use super::*;

    #[test]
    fn walls_are_stretched_along_their_axis() {
        let t = wall_transform(Vec2::new(2.0, 5.0), Vec2::new(10.0, 5.0));
        assert!((t.translation - Vec3::new(6.0, 0.0, 5.0)).length() < 1e-5);
        assert!((t.scale.x - (8.0 + WALL_T)).abs() < 1e-5);
        let t = wall_transform(Vec2::new(3.0, 1.0), Vec2::new(3.0, 7.0));
        // Turned a quarter: local x runs along world z.
        let along = t.rotation * Vec3::X;
        assert!(along.x.abs() < 1e-5 && along.z.abs() > 0.99);
        assert!((t.scale.x - (6.0 + WALL_T)).abs() < 1e-5);
    }

    #[test]
    fn new_session_restores_faded_wake_materials() {
        let mut meshes = Assets::<Mesh>::default();
        let mut mats = Assets::<StandardMaterial>::default();
        let kit = Kit::new(&mut meshes, &mut mats);
        let mut app = App::new();
        app.insert_resource(meshes)
            .insert_resource(mats)
            .insert_resource(kit)
            .insert_resource(SceneState::default());

        // Session 1: rider 1 crashes and its shared wake materials fade to 0.
        let mut w1 = sim::World::new(sim::Ruleset::default(), 2, 0);
        app.world_mut()
            .run_system_once(
                move |mut commands: Commands,
                      mut st: ResMut<SceneState>,
                      kit: Res<Kit>,
                      mut meshes: ResMut<Assets<Mesh>>,
                      mut mats: ResMut<Assets<StandardMaterial>>,
                      old: Query<Entity, With<OnArena>>| {
                    build_arena_for(
                        &mut commands,
                        &mut st,
                        &w1,
                        &kit,
                        &mut meshes,
                        &mut mats,
                        &old,
                    );
                    sync_wall_lit(&mut st, &kit, &mut mats, &w1);
                    w1.cycles[1].alive = false;
                    w1.cycles[1].died = 0;
                    w1.tick = w1.tuned().walls_linger + 1;
                    sync_wall_lit(&mut st, &kit, &mut mats, &w1);
                },
            )
            .unwrap();
        {
            let kit = app.world().resource::<Kit>();
            let mats = app.world().resource::<Assets<StandardMaterial>>();
            assert_eq!(mats.get(&kit.wall[1]).unwrap().base_color.alpha(), 0.0);
            assert_eq!(mats.get(&kit.top[1]).unwrap().base_color.alpha(), 0.0);
            assert!(mats.get(&kit.wall[0]).unwrap().base_color.alpha() > 0.3);
        }

        // Session 2: clear() wipes SceneState and build_arena_for rebuilds it
        // while Kit's shared wall materials are still faded out.
        let w2 = sim::World::new(sim::Ruleset::default(), 2, 0);
        app.world_mut()
            .run_system_once(
                move |mut commands: Commands,
                      mut st: ResMut<SceneState>,
                      kit: Res<Kit>,
                      mut meshes: ResMut<Assets<Mesh>>,
                      mut mats: ResMut<Assets<StandardMaterial>>,
                      old: Query<Entity, With<OnArena>>| {
                    clear(&mut commands, &mut st, &old);
                    build_arena_for(
                        &mut commands,
                        &mut st,
                        &w2,
                        &kit,
                        &mut meshes,
                        &mut mats,
                        &old,
                    );
                    sync_wall_lit(&mut st, &kit, &mut mats, &w2);
                },
            )
            .unwrap();
        let kit = app.world().resource::<Kit>();
        let mats = app.world().resource::<Assets<StandardMaterial>>();
        assert!((mats.get(&kit.wall[1]).unwrap().base_color.alpha() - 0.38).abs() < 1e-5);
        assert!((mats.get(&kit.top[1]).unwrap().base_color.alpha() - 1.0).abs() < 1e-5);
        assert_ne!(mats.get(&kit.top[1]).unwrap().emissive, LinearRgba::BLACK);
        assert_eq!(
            app.world().resource::<SceneState>().lit,
            vec![Some(1.0), Some(1.0)]
        );
    }
}
