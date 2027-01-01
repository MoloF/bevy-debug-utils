//! What the frame instrument costs, measured rather than asserted.
//!
//! Runs the same scene with the instrument on and with it off, timing the
//! frames with its own clock so the measurement does not lean on the thing
//! being measured. Also times the worst frame at the moment a report is
//! written, because a tool that stutters while telling you about stutters is
//! worse than no tool.
//!
//! ```sh
//! cargo run --example cost -- [on|off] [frames]
//! ```
//!
//! One variant a run: the machine is never in the same mood twice, so the
//! script that calls this interleaves the variants and takes the median of
//! several runs rather than trusting one.

mod common;

use bevy::prelude::*;
use bevy_debug_utils::metrics::{DebugFrames, DebugMetricsSettings, Settings};
use bevy_debug_utils::prelude::*;

/// Frames to run when the caller names no number.
const FRAMES: u32 = 1200;
/// Frames at the start that are thrown away: pipelines, assets, first draws.
const WARM: u32 = 300;

#[derive(Resource)]
struct Run {
    /// Wall-clock length of every frame, milliseconds, by this example's own
    /// clock.
    spent: Vec<f32>,
    began: std::time::Instant,
    frames: u32,
    /// Ask for a report on this frame, to see what writing one costs.
    report_on: u32,
    /// How long writing the report took on the frame itself.
    report_here: Option<f32>,
    /// And how long the frame gave up when it hands the writing over.
    report_detached: Option<f32>,
    on: bool,
}

fn main() -> AppExit {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let on = args.first().map(String::as_str) != Some("off");
    let frames: u32 = args.get(1).and_then(|n| n.parse().ok()).unwrap_or(FRAMES);

    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: bevy::window::ExitCondition::DontExit,
                ..default()
            })
            .disable::<bevy::winit::WinitPlugin>(),
    );
    app.add_plugins(bevy::app::ScheduleRunnerPlugin::run_loop(std::time::Duration::ZERO));
    // The whole difference between the two variants is this one setting.
    app.insert_resource(DebugMetricsSettings(Settings { frames: on, ..default() }));
    app.add_plugins(DebugUtilsPlugin::default());
    app.insert_resource(Run {
        spent: Vec::with_capacity(frames as usize),
        began: std::time::Instant::now(),
        frames,
        report_on: frames / 2,
        report_here: None,
        report_detached: None,
        on,
    });
    app.add_systems(Startup, setup);
    app.add_systems(First, tick);
    app.run()
}

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
) {
    let target = common::target(None, &mut images);
    commands.spawn((
        Name::new("player camera"),
        Camera3d::default(),
        target,
        Transform::from_xyz(0.0, 2.5, 8.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    common::sun(&mut commands);
    common::ground(&mut commands, &mut meshes, &mut materials, 40.0);
    // Something to draw, and something for the instrument to carry: a game
    // with one cube would flatter it.
    for k in 0..400 {
        let at = Vec3::new((k % 20) as f32 - 10.0, 0.5, (k / 20) as f32 - 10.0);
        commands.spawn((
            Name::new(format!("cube {k}")),
            DebugGroup("cubes".into()),
            Mesh3d(meshes.add(Cuboid::new(0.6, 0.6, 0.6))),
            MeshMaterial3d(materials.add(Color::srgb(0.6, 0.6, 0.7))),
            Transform::from_translation(at),
        ));
    }
}

fn tick(mut run: ResMut<Run>, mut frames: Option<ResMut<DebugFrames>>, mut leaving: MessageWriter<AppExit>) {
    let now = std::time::Instant::now();
    let spent = now.duration_since(run.began).as_secs_f32() * 1000.0;
    run.began = now;
    run.spent.push(spent);
    let at = run.spent.len() as u32;
    // A game's own stages, so the instrument carries what a game would give it
    if let Some(frames) = frames.as_mut() {
        frames.mark("example: cubes", 0.4);
        if at.is_multiple_of(120) {
            frames.event("example: something happened");
        }
        if at == run.report_on {
            // Both ways, so the answer is not "it depends": here and now, and
            // the way the key does it.
            let began = std::time::Instant::now();
            let _ = frames.write_report();
            run.report_here = Some(began.elapsed().as_secs_f32() * 1000.0);
            let began = std::time::Instant::now();
            frames.write_report_detached();
            run.report_detached = Some(began.elapsed().as_secs_f32() * 1000.0);
        }
    }
    if at < run.frames {
        return;
    }
    let mut played: Vec<f32> = run.spent.iter().skip(WARM as usize).copied().collect();
    played.sort_by(f32::total_cmp);
    let at_share = |share: f32| played[((played.len() as f32 - 1.0) * share) as usize];
    // The report's own frame lands in the same run, so it is named apart: the
    // question "does writing stop the frame" wants its own answer.
    let after = match (run.report_here, run.report_detached) {
        (Some(here), Some(away)) => format!(", запись отчёта в кадре {here:.2} мс, с передачей в поток {away:.2} мс"),
        _ => String::new(),
    };
    println!(
        "прибор {}: кадров {}, p50 {:.2} мс, p95 {:.2}, p99 {:.2}, худший {:.2}{after}",
        if run.on { "включён" } else { "выключен" },
        played.len(),
        at_share(0.50),
        at_share(0.95),
        at_share(0.99),
        played[played.len() - 1],
    );
    leaving.write(AppExit::Success);
}
