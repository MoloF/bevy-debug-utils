//! Acceptance for the frame instrument: plant a stall in the render world and
//! check that the instrument names it, and names the right frame.
//!
//! This one cannot live in `cargo test`: the render world only exists with a
//! real device, and the stalls have to happen inside the render schedule. It
//! runs without a window all the same, so it fits in the acceptance script.
//!
//! ```sh
//! cargo run --example stall                 # the check, exit code 0 or 1
//! cargo run --example stall -- --shots dir  # three pictures of the panel
//! ```
//!
//! The pictures are taken of the same planted stalls, so what they show is a
//! real measurement and not a drawing of one.
//!
//! Exit code 0 when every planted stall was found and correctly named, 1 when
//! one was missed or misnamed.

mod common;

use bevy::image::Image;
use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, save_to_disk};
use bevy::render::{Render, RenderApp, RenderSystems};
use bevy_debug_utils::metrics::{DebugFrames, Lang};
use bevy_debug_utils::prelude::*;

/// How long the planted stalls last.
const STALL: std::time::Duration = std::time::Duration::from_millis(40);
/// Which frames get one, and in which part of the render world.
const IN_PREPARE: u32 = 30;
const IN_RENDER: u32 = 60;
/// How many frames the run lasts.
const FRAMES: u32 = 260;
/// A 4K-class window, so the strip is judged at the size it will be seen at.
const SHOT_SIZE: UVec2 = UVec2::new(3200, 1800);

/// Where the pictures go, when they are asked for.
#[derive(Resource)]
struct Shots {
    dir: std::path::PathBuf,
    target: Handle<Image>,
    taken: usize,
}

fn main() -> AppExit {
    let shots = std::env::args().skip_while(|a| a != "--shots").nth(1).map(std::path::PathBuf::from);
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
    if let Some(dir) = shots {
        std::fs::create_dir_all(&dir).expect("cannot make the pictures folder");
        app.insert_resource(Shots { dir, target: Handle::default(), taken: 0 });
        app.add_systems(Startup, for_shots.after(setup));
        app.add_systems(Last, shoot.before(judge));
    }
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

/// Sets the example up the way a player would see it: a large window, the
/// panel in Russian, the strip on and nothing else, and a display to judge
/// the picture against -- a game on a real screen has one, a run without a
/// window does not.
fn for_shots(
    mut shots: ResMut<Shots>,
    mut images: ResMut<Assets<Image>>,
    mut cameras: Query<&mut bevy::camera::RenderTarget>,
    mut config: ResMut<bevy_debug_utils::config::DebugConfig>,
    mut state: ResMut<bevy_debug_utils::state::DebugState>,
    mut frames: ResMut<DebugFrames>,
    mut scale: ResMut<bevy::ui::UiScale>,
) {
    let image = images.add(Image::new_target_texture(
        SHOT_SIZE.x,
        SHOT_SIZE.y,
        bevy::render::render_resource::TextureFormat::Rgba8UnormSrgb,
        None,
    ));
    for mut target in &mut cameras {
        *target = bevy::camera::RenderTarget::Image(image.clone().into());
    }
    shots.target = image;
    config.view.language = "ru".into();
    // The font Bevy ships has Latin and nothing else, so a Russian panel needs
    // one that has Cyrillic. Any game that speaks another alphabet does this.
    for path in ["/System/Library/Fonts/Supplemental/Arial Unicode.ttf", "/System/Library/Fonts/Supplemental/Arial.ttf"]
    {
        if std::path::Path::new(path).exists() {
            config.view.font = path.into();
            break;
        }
    }
    frames.speak(Lang::Ru);
    frames.set_display_hz(Some(120.0));
    // A retina window draws its interface at twice the points; the pictures
    // must be taken the way the panel will actually be seen.
    scale.0 = 2.0;
    let _ = &mut state;
}

/// Takes the three pictures: the strip while the game runs, the strip stopped
/// with the keys standing on the spike, and a row whose frames reached the
/// screen late.
#[allow(clippy::too_many_arguments)]
fn shoot(
    mut commands: Commands,
    mut state: ResMut<bevy_debug_utils::state::DebugState>,
    count: Res<bevy::diagnostic::FrameCount>,
    mut shots: ResMut<Shots>,
    mut frames: ResMut<DebugFrames>,
    mut cursor: ResMut<bevy_debug_utils::frames_panel::Cursor>,
) {
    let at = count.0;
    // The picture is of an ordinary game: the strip on, the observer off.
    (state.frames, state.on) = (true, false);
    // Late enough that the worst hundredth means something and the frames of
    // loading have walked off the left of the strip.
    let (first, second, third) = (IN_RENDER + 150, IN_RENDER + 160, IN_RENDER + 175);
    if at == first {
        take(&mut commands, &mut shots, "panel-playing");
    }
    // Loading is over: the spikes of the first seconds are not how the game
    // plays. Before the planted stalls, so they are still what the run is
    // judged on.
    if at == IN_PREPARE - 10 {
        frames.restart();
    }
    if at == second - 8 {
        // Stop on the spike and stand on it, as the keys would.
        frames.pause();
        cursor.0 = Some(u64::from(IN_RENDER));
    }
    if at == second {
        take(&mut commands, &mut shots, "panel-stopped-on-spike");
    }
    // Ten frames before the picture: the panel redraws every four, and a
    // picture taken two frames after a change shows the state before it.
    if at == third - 10 {
        frames.resume();
        // Every other frame reaching the screen a step late: the fault the eye
        // sees when no frame is slow. Told to the instrument the way a game
        // would tell it, frame by frame.
        let ring: Vec<(u64, f64)> = frames.frames().frames().iter().map(|frame| (frame.index, frame.at)).collect();
        let mut shown = ring.first().map_or(0.0, |(_, at)| *at);
        for (k, (index, _)) in ring.iter().enumerate() {
            shown += if k.is_multiple_of(2) { 1.0 / 120.0 } else { 2.0 / 120.0 };
            frames.presented(*index, shown);
        }
    }
    if at == third {
        take(&mut commands, &mut shots, "panel-late-frames");
    }
}

fn take(commands: &mut Commands, shots: &mut Shots, name: &str) {
    let path = shots.dir.join(format!("{name}.png"));
    println!("снимок {}", path.display());
    shots.taken += 1;
    commands.spawn(Screenshot::image(shots.target.clone())).observe(save_to_disk(path));
}

fn stall_in_prepare(count: Res<bevy::diagnostic::FrameCount>) {
    if count.0 == IN_PREPARE {
        std::thread::sleep(STALL);
    }
}

fn stall_in_render(count: Res<bevy::diagnostic::FrameCount>, shots: Option<Res<Shots>>) {
    // Before each picture as well, so the line under the strip is pointing at
    // a stall we planted and not at the cost of taking the picture itself.
    let for_pictures = shots.is_some() && [IN_RENDER + 144, IN_RENDER + 154, IN_RENDER + 169].contains(&count.0);
    if count.0 == IN_RENDER || for_pictures {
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
