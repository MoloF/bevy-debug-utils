//! A scene with something to look at: a field of trees with three levels of
//! detail each, a wall that hides part of the field, and a few rocks.
//!
//! ```sh
//! cargo run --example forest
//! cargo run --example forest -- --shots shots
//! ```
//!
//! Press F3, fly up and back, and press C twice: the level colours draw the
//! switch distances across the field as rings. Fly behind the wall and the
//! trees it hides keep the colour of the reason they are gone, not of the place
//! you are standing in.

mod common;

use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::VisibilityRange;
use bevy::mesh::skinning::{SkinnedMesh, SkinnedMeshInverseBindposes};
use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
use bevy::prelude::*;
use bevy_debug_utils::prelude::*;
use common::{SETTLE, Shot, Step};

/// Trees along one side of the field. 14 x 14 is 196 trees, 784 meshes: thin
/// enough that a box round every one of them is still a picture you can read,
/// and deep enough to show all three switch distances.
const SIDE: i32 = 14;
/// Metres between trees. Wide, so the rings where the levels change are rings
/// and not a smear.
const STEP: f32 = 11.0;

fn main() -> AppExit {
    common::app("forest", shots())
        .add_systems(Startup, setup)
        // Where the player may walk: a yard with a wall across it, worked out
        // from the wall's own box rather than from a list written by hand.
        .add_debug_zones("yard", yard_zones)
        .run()
}

/// The walkable yard, as a grid of cells plus one box for the corridor.
///
/// A real game would ask its collision or its height field; this asks a rule
/// simple enough to check by eye, which is the point of an example.
fn yard_zones(mut zones: ResMut<DebugZones>, walls: Query<(&GlobalTransform, &DebugGroup)>) {
    let mut z = zones.source("yard");
    z.note("a toy rule: inside the yard, away from the wall and the trunks");
    let wall: Vec<Vec3> = walls.iter().filter(|(_, group)| group.0 == "wall").map(|(at, _)| at.translation()).collect();

    // The yard runs from the camera to past the wall, so the wall divides it.
    let step = 2.0f32;
    let (across, deep) = (20i32, 34i32);
    for cx in -across..=across {
        for cz in -deep..=0 {
            let center = Vec3::new(cx as f32 * step, 0.05, cz as f32 * step);
            // The wall is 80 wide, 2 deep, standing at z = -52.
            let blocked = wall.iter().any(|w| (center.z - w.z).abs() < 2.5 && (center.x - w.x).abs() < 35.0);
            z.zone(DebugZone {
                shape: ZoneShape::Cell { center, size: Vec2::splat(step * 0.9) },
                walkable: if blocked { Walkable::no("wall") } else { Walkable::Yes },
                ..default()
            });
        }
    }
    // And one box for the gap the player is meant to go through.
    z.walkable_box("gap", Bounds::new(Vec3::new(0.0, 1.0, -52.0), Vec3::new(2.0, 1.0, 2.0)));
}

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
    mut bindposes: ResMut<Assets<SkinnedMeshInverseBindposes>>,
    shots: Option<ResMut<common::Shots>>,
) {
    let target = common::target(shots.map(ResMut::into_inner), &mut images);
    commands.spawn((
        Name::new("player camera"),
        Camera3d::default(),
        target,
        Transform::from_xyz(0.0, 2.0, 0.0).looking_at(Vec3::new(0.0, 2.0, -60.0), Vec3::Y),
    ));
    common::sun(&mut commands);
    let reach = SIDE as f32 * STEP * 2.5;
    common::ground(&mut commands, &mut meshes, &mut materials, reach);

    // Three levels of the same tree. A level is a child of the tree, and the
    // distances at which each takes over are what the tool reads back as
    // `level N of 3`.
    let trunk = meshes.add(Cylinder::new(0.35, 6.0));
    let crown_fine = meshes.add(Sphere::new(2.2).mesh().ico(4).expect("ico 4"));
    let crown_coarse = meshes.add(Sphere::new(2.2).mesh().ico(1).expect("ico 1"));
    let billboard = meshes.add(Cuboid::new(0.6, 7.0, 0.6));
    let bark = materials.add(StandardMaterial {
        base_color: Color::srgb(0.30, 0.22, 0.16),
        perceptual_roughness: 1.0,
        ..default()
    });
    let needles = materials.add(StandardMaterial {
        base_color: Color::srgb(0.16, 0.38, 0.20),
        perceptual_roughness: 1.0,
        ..default()
    });

    for x in -SIDE / 2..SIDE / 2 {
        for z in -SIDE..0 {
            let at = Vec3::new(x as f32 * STEP, 0.0, z as f32 * STEP);
            // A little scatter, so the rings read as distance rather than as a
            // grid artefact.
            let jitter = Vec3::new(wobble(x, z) * 2.0, 0.0, wobble(z, x) * 2.0);
            commands.spawn((
                Name::new(format!("tree {x} {z}")),
                DebugGroup("tree".into()),
                Transform::from_translation(at + jitter),
                Visibility::default(),
                children![
                    (
                        Name::new("tree level 0"),
                        DebugGroup("tree".into()),
                        Mesh3d(crown_fine.clone()),
                        MeshMaterial3d(needles.clone()),
                        Transform::from_xyz(0.0, 6.0, 0.0),
                        VisibilityRange::abrupt(0.0, 60.0),
                    ),
                    (
                        Name::new("tree level 1"),
                        DebugGroup("tree".into()),
                        Mesh3d(crown_coarse.clone()),
                        MeshMaterial3d(needles.clone()),
                        Transform::from_xyz(0.0, 6.0, 0.0),
                        VisibilityRange::abrupt(60.0, 140.0),
                    ),
                    (
                        Name::new("tree level 2"),
                        DebugGroup("tree".into()),
                        Mesh3d(billboard.clone()),
                        MeshMaterial3d(needles.clone()),
                        Transform::from_xyz(0.0, 3.5, 0.0),
                        VisibilityRange::abrupt(140.0, 260.0),
                    ),
                    (
                        Name::new("trunk"),
                        DebugGroup("trunk".into()),
                        Mesh3d(trunk.clone()),
                        MeshMaterial3d(bark.clone()),
                        Transform::from_xyz(0.0, 3.0, 0.0),
                    ),
                ],
            ));
        }
    }

    // The wall. Stand in front of it and a third of the field is behind it:
    // Bevy's CPU culling cannot tell you that, and the tool says `unknown`
    // rather than pretending otherwise. A renderer with an occlusion pass
    // reports `occluded` here through its own source.
    commands.spawn((
        Name::new("wall"),
        DebugGroup("wall".into()),
        Mesh3d(meshes.add(Cuboid::new(80.0, 14.0, 2.0))),
        MeshMaterial3d(materials.add(Color::srgb(0.42, 0.40, 0.38))),
        Transform::from_xyz(0.0, 7.0, -52.0),
    ));

    // Something with bones, standing clear of the trees so the skeleton view
    // has a skeleton to show and nothing in front of it.
    banner(&mut commands, &mut meshes, &mut materials, &mut bindposes, BANNER);

    let rock = meshes.add(Sphere::new(1.6).mesh().ico(2).expect("ico 2"));
    let stone = materials.add(Color::srgb(0.45, 0.45, 0.48));
    for k in 0..40 {
        let angle = k as f32 * 0.91;
        let radius = 12.0 + (k % 7) as f32 * 9.0;
        commands.spawn((
            Name::new(format!("rock {k}")),
            DebugGroup("rock".into()),
            Mesh3d(rock.clone()),
            MeshMaterial3d(stone.clone()),
            Transform::from_xyz(angle.cos() * radius, 0.8, -angle.sin().abs() * radius - 4.0)
                .with_scale(Vec3::splat(0.6 + (k % 5) as f32 * 0.25)),
        ));
    }
}

/// A strip of cloth on two joints: the smallest honest skinned mesh.
///
/// Two bones, four segments, the top segment bound to the upper joint and the
/// bottom to the lower, so the bones view has a real hierarchy to draw rather
/// than a single point.
fn banner(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    bindposes: &mut Assets<SkinnedMeshInverseBindposes>,
    at: Vec3,
) {
    let segments = 4usize;
    let (width, height) = (2.0f32, 8.0f32);
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut joint_index = Vec::new();
    let mut joint_weight = Vec::new();
    let mut indices = Vec::new();
    for row in 0..=segments {
        let share = row as f32 / segments as f32;
        let y = height * share;
        for side in 0..2 {
            positions.push([if side == 0 { -width / 2.0 } else { width / 2.0 }, y, 0.0]);
            normals.push([0.0, 0.0, 1.0]);
            // Bottom half on the lower joint, top half on the upper one.
            joint_index.push([0u16, 1, 0, 0]);
            joint_weight.push([1.0 - share, share, 0.0, 0.0]);
        }
        if row < segments {
            let base = (row * 2) as u32;
            indices.extend_from_slice(&[base, base + 1, base + 2, base + 1, base + 3, base + 2]);
        }
    }
    let mesh = meshes.add(
        Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
            .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
            .with_inserted_attribute(Mesh::ATTRIBUTE_JOINT_INDEX, VertexAttributeValues::Uint16x4(joint_index))
            .with_inserted_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT, joint_weight)
            .with_inserted_indices(Indices::U32(indices)),
    );
    let inverse_bindposes = bindposes.add(SkinnedMeshInverseBindposes::from(vec![
        Mat4::IDENTITY,
        Mat4::from_translation(Vec3::new(0.0, -height, 0.0)),
    ]));

    let lower = commands.spawn((Name::new("banner joint 0"), Transform::from_translation(at))).id();
    let upper =
        commands.spawn((Name::new("banner joint 1"), Transform::from_xyz(0.0, height, 0.0), ChildOf(lower))).id();
    commands.spawn((
        Name::new("banner"),
        DebugGroup("banner".into()),
        Mesh3d(mesh),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: Color::srgb(0.70, 0.25, 0.25),
            double_sided: true,
            cull_mode: None,
            ..default()
        })),
        Transform::from_translation(at),
        SkinnedMesh { inverse_bindposes, joints: vec![lower, upper] },
    ));
}

/// A cheap repeatable scatter: the same tree lands in the same place on every
/// machine, which is what makes two screenshots comparable.
fn wobble(a: i32, b: i32) -> f32 {
    let mut hash = (a.wrapping_mul(73_856_093) ^ b.wrapping_mul(19_349_663)) as u32;
    hash ^= hash >> 13;
    hash = hash.wrapping_mul(1_274_126_177);
    (hash >> 8) as f32 / (1 << 24) as f32 - 0.5
}

/// Where the cloth on two bones stands: in the player's frame, because the
/// observer draws only what the player's eye drew. Out of it, the bones would
/// hang in the air with no cloth on them.
const BANNER: Vec3 = Vec3::new(-5.0, 0.0, -16.0);

/// Beside and above the player, looking across its line of sight: that is the
/// one place where the parked eye, its frustum, the rings where the levels
/// change and the trees behind the wall are all in the same picture.
const ABOVE: (Vec3, Vec3) = (Vec3::new(78.0, 30.0, 14.0), Vec3::new(-8.0, 0.0, -70.0));

/// Straight down on the yard, so the walkable ground, the wall and the cells it
/// blocks are all laid out flat.
const OVERHEAD: (Vec3, Vec3) = (Vec3::new(0.0, 96.0, 24.0), Vec3::new(0.0, 0.0, -34.0));

/// In front of the banner, on the line from the player's eye: that line is
/// clear, or the player would not see the banner either.
const AT_BANNER: (Vec3, Vec3) =
    (Vec3::new(BANNER.x + 3.0, 5.5, BANNER.z + 9.5), Vec3::new(BANNER.x + 1.5, 4.0, BANNER.z));

fn shots() -> Vec<Step> {
    vec![
        Step { name: "forest-game", apply: |s| s.on = false, place: None, shot: Shot::Remember, wait: SETTLE },
        // The tool's one promise, checked rather than claimed: with the
        // observer far away, the player's own frame must still be the frame the
        // game drew with no tool at all.
        Step {
            name: "forest-player-frame",
            apply: |s| {
                s.on = true;
                s.tint = Tint::Verdict;
                s.swapped = false;
                s.help = false;
                s.bounds = true;
                s.zones = false;
                s.metrics = false;
            },
            place: Some(ABOVE),
            shot: Shot::ComparePlayerFrame,
            wait: SETTLE,
        },
        // And when the tool goes, everything goes back.
        Step {
            name: "forest-game-again",
            apply: |s| s.on = false,
            place: None,
            shot: Shot::CompareWindow,
            wait: SETTLE,
        },
        Step {
            name: "forest-player-frame-overhead",
            apply: |s| {
                s.on = true;
                s.swapped = false;
                s.tint = Tint::Verdict;
                s.bounds = true;
            },
            place: Some(OVERHEAD),
            shot: Shot::ComparePlayerFrame,
            wait: SETTLE,
        },
        Step {
            name: "forest-verdict",
            apply: |s| {
                s.on = true;
                s.tint = Tint::Verdict;
            },
            place: Some(ABOVE),
            shot: Shot::Save,
            wait: SETTLE,
        },
        Step {
            name: "forest-lod",
            apply: |s| {
                s.on = true;
                s.tint = Tint::Lod;
            },
            place: Some(ABOVE),
            shot: Shot::Save,
            wait: SETTLE,
        },
        Step {
            name: "forest-group",
            apply: |s| {
                s.on = true;
                s.tint = Tint::Group;
            },
            place: Some(ABOVE),
            shot: Shot::Save,
            wait: SETTLE,
        },
        Step {
            name: "forest-swapped",
            apply: |s| {
                s.on = true;
                s.tint = Tint::Verdict;
                s.swapped = true;
            },
            place: Some(ABOVE),
            shot: Shot::Save,
            wait: SETTLE,
        },
        Step {
            name: "forest-bones",
            apply: |s| {
                s.on = true;
                s.swapped = false;
                s.tint = Tint::Off;
                s.bounds = false;
                s.skeleton = Reach::All;
                s.wireframe = Reach::Off;
            },
            place: Some(AT_BANNER),
            shot: Shot::Save,
            wait: SETTLE,
        },
        Step {
            name: "forest-wireframe",
            apply: |s| {
                s.on = true;
                s.swapped = false;
                s.tint = Tint::Off;
                s.bounds = false;
                s.skeleton = Reach::Off;
                s.wireframe = Reach::All;
            },
            place: Some(AT_BANNER),
            shot: Shot::Save,
            wait: SETTLE,
        },
        Step {
            name: "forest-metrics",
            apply: |s| {
                s.on = true;
                s.swapped = false;
                s.tint = Tint::Off;
                s.bounds = false;
                s.skeleton = Reach::Off;
                s.wireframe = Reach::Off;
                s.metrics = true;
            },
            place: Some(ABOVE),
            shot: Shot::Save,
            // Hundreds of frames, so the one that built every shader is long
            // out of the percentiles and the panel shows the scene, not the
            // price of starting it.
            wait: 600,
        },
        Step {
            name: "forest-zones",
            apply: |s| {
                s.on = true;
                s.swapped = false;
                s.tint = Tint::Off;
                s.bounds = false;
                s.skeleton = Reach::Off;
                s.wireframe = Reach::Off;
                s.zones = true;
                s.metrics = false;
            },
            place: Some(OVERHEAD),
            shot: Shot::Save,
            wait: SETTLE,
        },
        Step {
            name: "forest-keys",
            apply: |s| {
                s.on = true;
                s.tint = Tint::Verdict;
                s.swapped = false;
                s.help = true;
                s.bounds = true;
                s.zones = false;
                s.metrics = false;
                s.skeleton = Reach::Off;
                s.wireframe = Reach::Off;
            },
            place: Some(ABOVE),
            shot: Shot::Save,
            wait: SETTLE,
        },
    ]
}
