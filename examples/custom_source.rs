//! Your own renderer, in twenty lines.
//!
//! ```sh
//! cargo run --example custom_source
//! ```
//!
//! The "renderer" here is a grid of points that are not Bevy entities at all —
//! think clusters, chunks, splats, instances. The source hands the tool a
//! verdict and a level for each of them, and from that moment they appear in
//! the legend, the numbers line, the boxes and the selection like anything else.
//!
//! The two things that make a source honest:
//!
//! * judge against [`DebugCameras::judging`], never against the observer;
//! * say `None` for what you cannot measure. The panel prints `unknown`, which
//!   is true, where a zero would be a lie.

mod common;

use bevy::prelude::*;
use bevy_debug_utils::prelude::*;
use common::{SETTLE, Shot, Step};

/// What a real renderer would keep: a list of things it draws itself.
#[derive(Resource)]
struct Clusters {
    places: Vec<Vec3>,
}

fn main() -> AppExit {
    let mut app = common::app("custom source", shots());
    app.insert_resource(Clusters { places: grid() })
        .add_systems(Startup, setup)
        // This is the whole hook-up.
        .add_debug_source("clusters", clusters_source)
        .run()
}

/// The source. An ordinary system: read your own state, push what you know.
fn clusters_source(
    mut frame: ResMut<DebugFrame>,
    cams: Res<DebugCameras>,
    overrides: Res<DebugOverrides>,
    clusters: Res<Clusters>,
) {
    // The verdict belongs to the player's eye. Ours is parked; theirs is not.
    let Some(eye) = cams.judging() else { return };

    let mut s = frame
        .source("clusters", SourceCaps { verdict: true, lod: true, screen_size: true, overrides: true, ..default() });
    s.note("cluster triangle counts live on the GPU: unknown on purpose");

    let (mut considered, mut kept) = (0u64, 0u64);
    for (index, place) in clusters.places.iter().enumerate() {
        considered += 1;
        let bounds = Bounds::new(*place, Vec3::splat(1.2));
        let id = s.id(index as u64);
        let distance = eye.translation.distance(*place);
        let points = eye.screen_points(&bounds);

        // A renderer's own rules, whatever they are. Here: a far limit, a size
        // below which it thins out, and four levels by distance.
        let verdict = if !overrides.allows(id) {
            Verdict::Hidden
        } else if points.is_none() {
            Verdict::OffScreen
        } else if distance > 220.0 {
            Verdict::TooFar
        } else if points.is_some_and(|p| p < 6.0) {
            Verdict::Thinned
        } else {
            Verdict::Drawn
        };
        if verdict.visible() {
            kept += 1;
        }
        let level = overrides.held(id).unwrap_or_else(|| ((distance / 60.0) as u8).min(3));

        s.item(DebugItem {
            id,
            name: format!("cluster {index}").into(),
            group: "clusters".into(),
            bounds: Some(bounds),
            verdict,
            lod: Some(Lod::new(level, 4)),
            distance: Some(distance),
            screen_points: points,
            // Not known from here, and we will not invent it.
            ..default()
        });
    }
    s.stage("clusters", considered, kept);
    s.stage_blind("gpu depth", kept);
}

/// Where the clusters sit. No meshes: the tool never looks for one.
fn grid() -> Vec<Vec3> {
    let mut places = Vec::new();
    for x in -10..=10 {
        for z in -20..=0 {
            places.push(Vec3::new(x as f32 * 11.0, 1.2, z as f32 * 11.0));
        }
    }
    places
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
        Transform::from_xyz(0.0, 3.0, 10.0).looking_at(Vec3::new(0.0, 3.0, -80.0), Vec3::Y),
    ));
    common::sun(&mut commands);
    common::ground(&mut commands, &mut meshes, &mut materials, 400.0);
}

/// Up and behind, so the whole grid and the parked frustum are in shot.
const ABOVE: (Vec3, Vec3) = (Vec3::new(70.0, 90.0, 80.0), Vec3::new(0.0, 0.0, -100.0));

fn shots() -> Vec<Step> {
    vec![
        Step {
            name: "custom-verdict",
            apply: |s| {
                s.on = true;
                s.tint = Tint::Verdict;
            },
            place: Some(ABOVE),
            shot: Shot::Save,
            wait: SETTLE,
        },
        Step {
            name: "custom-lod",
            apply: |s| {
                s.on = true;
                s.tint = Tint::Lod;
            },
            place: Some(ABOVE),
            shot: Shot::Save,
            wait: SETTLE,
        },
    ]
}
