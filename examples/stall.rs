//! Acceptance for the frame instrument: plant a stall in the render world and
//! check that the instrument names it, and names the right frame.
//!
//! This one cannot live in `cargo test`: the render world only exists with a
//! real device, and the stalls have to happen inside the render schedule. It
//! runs without a window all the same, so it fits in the acceptance script.
//!
//! ```sh
//! cargo run --example stall
//! ```
//!
//! Exit code 0 when every planted stall was found and correctly named, 1 when
//! one was missed or misnamed.

mod common;

use bevy::prelude::*;
use bevy::render::{Render, RenderApp, RenderSystems};
use bevy_debug_utils::metrics::{DebugFrames, Lang};
use bevy_debug_utils::prelude::*;

/// How long the planted stalls last.
const STALL: std::time::Duration = std::time::Duration::from_millis(40);
/// Which frames get one, and in which part of the render world.
const IN_PREPARE: u32 = 30;
const IN_RENDER: u32 = 60;
/// How many frames the run lasts.
const FRAMES: u32 = 90;

fn main() -> AppExit {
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
    app.add_plugins(DebugUtilsPlugin::default());
    app.add_systems(Startup, setup);
    app.add_systems(Last, judge);
    if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
        render_app.add_systems(
            Render,
            (
                // `Queue` runs before `Prepare` in Bevy's own order, so the
                // stalls sit inside the sets themselves: one inside preparing,
                // one inside drawing. That is where the instrument measures.
                stall_in_prepare.in_set(RenderSystems::Prepare),
                stall_in_render.in_set(RenderSystems::Render),
            ),
        );
    }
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
}

fn stall_in_prepare(count: Res<bevy::diagnostic::FrameCount>) {
    if count.0 == IN_PREPARE {
        std::thread::sleep(STALL);
    }
}

fn stall_in_render(count: Res<bevy::diagnostic::FrameCount>) {
    if count.0 == IN_RENDER {
        std::thread::sleep(STALL);
    }
}

/// Reads the instrument's own record and says whether it found what we buried.
fn judge(count: Res<bevy::diagnostic::FrameCount>, frames: Res<DebugFrames>, mut leaving: MessageWriter<AppExit>) {
    if count.0 < FRAMES {
        return;
    }
    let ring: Vec<_> = frames.frames().frames().iter().collect();
    let mut bad = 0;
    for (planted, part) in [(IN_PREPARE, "prepare"), (IN_RENDER, "render")] {
        let Some(frame) = ring.iter().find(|f| f.index == u64::from(planted)) else {
            println!("кадра {planted} в записи нет — прибор его потерял");
            bad += 1;
            continue;
        };
        let stages = frame.stages.named();
        let (worst, took) = stages
            .iter()
            .filter(|(name, _)| ["prepare", "render", "present"].contains(name))
            .copied()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap_or(("—", 0.0));
        let ok = worst == part && took > 30.0;
        println!(
            "подложено {STALL:?} в «{part}» на кадре {planted}: прибор говорит «{worst}» {took:.1} мс{}",
            if ok { "" } else { "  ← не сходится" }
        );
        if !ok {
            bad += 1;
        }
        // The frame after it is the one that waited for the render world.
        if let Some(next) = ring.iter().find(|f| f.index == u64::from(planted) + 1) {
            println!(
                "    следующий кадр ждал мир рисования {:.1} мс, сама передача {:.1} мс",
                next.stages.wait_render, next.stages.extract
            );
        }
    }
    let verdict = frames.verdict();
    println!("приговор: {}", verdict.headline(Lang::Ru));
    println!("ИТОГ bad={bad}");
    leaving.write(if bad == 0 { AppExit::Success } else { AppExit::from_code(1) });
}
