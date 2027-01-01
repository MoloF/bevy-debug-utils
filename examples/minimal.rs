//! The whole tool on a cube.
//!
//! ```sh
//! cargo run --example minimal
//! ```
//!
//! Press ` (backquote), fly away with the mouse and WASD, and watch the cube's box change
//! colour as it leaves the parked eye's frame.

mod common;

use bevy::prelude::*;
use bevy_debug_utils::prelude::*;
use common::{SETTLE, Shot, Step};

fn main() -> AppExit {
    // Three lines: the plugin, the run condition, and a key. That is the whole
    // installation; everything below is the cube.
    common::app("minimal", shots()).add_systems(Startup, setup).run()
}

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
    shots: Option<ResMut<common::Shots>>,
) {
    let target = common::target(shots.map(ResMut::into_inner), &mut images);
    commands.spawn((
        Name::new("player camera"),
        Camera3d::default(),
        target,
        Transform::from_xyz(0.0, 2.5, 8.0).looking_at(Vec3::new(0.0, 0.5, 0.0), Vec3::Y),
    ));
    common::sun(&mut commands);
    common::ground(&mut commands, &mut meshes, &mut materials, 40.0);
    commands.spawn((
        Name::new("cube"),
        DebugGroup("cube".into()),
        Mesh3d(meshes.add(Cuboid::new(1.5, 1.5, 1.5))),
        MeshMaterial3d(materials.add(Color::srgb(0.8, 0.5, 0.2))),
        Transform::from_xyz(0.0, 0.75, 0.0),
    ));
}

fn shots() -> Vec<Step> {
    vec![
        Step { name: "minimal-off", apply: |s| s.on = false, place: None, shot: Shot::Save, wait: SETTLE },
        Step {
            name: "minimal-observer",
            apply: |s| {
                s.on = true;
                s.help = true;
            },
            place: Some((Vec3::new(14.0, 7.0, 14.0), Vec3::new(0.0, 0.5, 0.0))),
            shot: Shot::Save,
            wait: SETTLE,
        },
    ]
}
