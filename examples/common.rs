//! Bits every example shares: command line, off-screen screenshots, a ground
//! plane.
//!
//! `--shots <dir>` runs the example without a window, walks through every mode
//! and writes a PNG per mode, then exits. That is how the pictures in the README
//! are made, and how a change to the overlay is checked without a human.

// Compiled once per example, and no single example uses all of it: `minimal`
// needs no frame comparison, `custom_source` no ground plane.
#![allow(dead_code)]

use bevy::app::ScheduleRunnerPlugin;
use bevy::camera::RenderTarget;
use bevy::image::{Image, TextureFormatPixelInfo};
use bevy::prelude::*;
use bevy::render::render_resource::{PollType, TextureFormat};
use bevy::render::renderer::RenderDevice;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured, save_to_disk};
use bevy::window::ExitCondition;
use bevy::winit::WinitPlugin;
use bevy_debug_utils::prelude::*;
use std::path::PathBuf;

/// Size of an off-screen frame.
pub const SIZE: UVec2 = UVec2::new(1920, 1080);

/// What a shot is for.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Shot {
    /// Just a picture.
    #[default]
    Save,
    /// A picture, and the frame every later check is judged against: the game
    /// as it looks with no tool at all.
    Remember,
    /// A picture of the **player's own target** while the tool is on, compared
    /// against the remembered frame. This is the tool's one promise: the frame
    /// the game really drew.
    ComparePlayerFrame,
    /// A picture of the window after the tool is switched off, compared against
    /// the remembered frame: everything must be put back.
    CompareWindow,
}

/// One picture: a name for the file and what to switch on first.
pub struct Step {
    /// File name, without the extension.
    pub name: &'static str,
    /// What this picture shows.
    pub apply: fn(&mut DebugState),
    /// Where to put the observer, as eye and target. `None` leaves it where the
    /// player stands, which is what you see the moment you press the key.
    pub place: Option<(Vec3, Vec3)>,
    /// Save, remember, or compare.
    pub shot: Shot,
    /// Frames to let the scene settle before the picture. Thirty is enough for
    /// the cameras and the panels; a picture *of* the metrics wants hundreds,
    /// so the first frame -- the one that builds every shader -- is long past.
    pub wait: u32,
}

/// The usual settling time, in frames.
pub const SETTLE: u32 = 30;

/// The screenshot run.
#[derive(Resource)]
pub struct Shots {
    /// Where the files go.
    pub dir: PathBuf,
    /// The pictures, in order.
    pub steps: Vec<Step>,
    /// Which one we are on.
    pub at: usize,
    /// Frames spent on this one. The first few are thrown away: a scene needs
    /// a moment to load, and a screenshot of a half-loaded scene is a lie.
    pub waited: u32,
    /// A capture is in flight.
    pub asked: bool,
    /// What the game's camera renders into.
    pub target: Option<Handle<Image>>,
    /// The frame the game draws with no tool at all, kept for comparison.
    pub reference: Option<Vec<u8>>,
    /// A comparison failed. The run carries on, so the pictures still get made
    /// and there is something to look at, and then leaves with a non-zero code:
    /// stopping dead would hide the evidence of why it stopped.
    pub failed: bool,
}

/// Read `--shots <dir>` from the command line.
pub fn shots_dir() -> Option<PathBuf> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--shots" {
            return Some(PathBuf::from(args.next().unwrap_or_else(|| ".".into())));
        }
    }
    None
}

/// Start an example: a window, or no window at all when taking pictures.
pub fn app(title: &str, steps: Vec<Step>) -> App {
    let mut app = App::new();
    match shots_dir() {
        Some(dir) => {
            std::fs::create_dir_all(&dir).expect("cannot make the shots folder");
            app.add_plugins(
                DefaultPlugins
                    .set(WindowPlugin { primary_window: None, exit_condition: ExitCondition::DontExit, ..default() })
                    .disable::<WinitPlugin>(),
            );
            // With no window there is no event loop, and the default runner
            // would update once and leave before a single picture was taken.
            app.add_plugins(ScheduleRunnerPlugin::run_loop(std::time::Duration::ZERO));
            app.insert_resource(Shots {
                dir,
                steps,
                at: 0,
                waited: 0,
                asked: false,
                target: None,
                reference: None,
                failed: false,
            });
            app.add_systems(Update, shoot);
            app.add_systems(First, wait_for_gpu);
        }
        None => {
            app.add_plugins(DefaultPlugins.set(WindowPlugin {
                primary_window: Some(Window {
                    title: title.to_owned(),
                    resolution: bevy::window::WindowResolution::new(SIZE.x, SIZE.y),
                    ..default()
                }),
                ..default()
            }));
        }
    }
    app.add_plugins(DebugUtilsPlugin::default());
    app
}

/// Where the game's camera should draw: the window, or the off-screen image the
/// pictures are taken from.
pub fn target(shots: Option<&mut Shots>, images: &mut Assets<Image>) -> RenderTarget {
    match shots {
        Some(shots) => {
            let handle = images.add(Image::new_target_texture(SIZE.x, SIZE.y, TextureFormat::Rgba8UnormSrgb, None));
            shots.target = Some(handle.clone());
            RenderTarget::Image(handle.into())
        }
        None => RenderTarget::default(),
    }
}

/// Let the GPU finish before starting another frame.
///
/// A window does this on its own: there are only so many images to present.
/// With no window nothing holds the CPU back, and on a busy GPU the frames it
/// has not drawn yet pile up, each with its buffers -- the process was seen at
/// 3.5 GB where it needs one. A picture of the metrics would then show the
/// queue, not the tool.
///
/// The timeout is for a device that is gone: waiting for it forever would turn
/// an error into a hang.
fn wait_for_gpu(device: Option<Res<RenderDevice>>) {
    if let Some(device) = device {
        let limit = Some(std::time::Duration::from_secs(10));
        // A failed wait is not this system's business: whatever broke the
        // device is reported by the renderer, and the run ends there.
        let _ = device.poll(PollType::Wait { submission_index: None, timeout: limit });
    }
}

/// Walk the modes and write a picture of each.
fn shoot(
    mut commands: Commands,
    mut shots: ResMut<Shots>,
    mut state: ResMut<DebugState>,
    mut observers: Query<(&mut Transform, &mut bevy_debug_utils::fly::Fly)>,
    parked: Res<bevy_debug_utils::cameras::Parked>,
    mut exit: MessageWriter<AppExit>,
) {
    // Copied out, not borrowed: the counters below are on the same resource.
    let Some((name, apply, place, kind, wait)) =
        shots.steps.get(shots.at).map(|s| (s.name, s.apply, s.place, s.shot, s.wait))
    else {
        exit.write(if shots.failed { AppExit::error() } else { AppExit::Success });
        return;
    };
    if shots.waited == 0 {
        apply(&mut state);
    }
    // Placed every frame, not once: the observer is spawned a frame after the
    // key, and anything that re-made it would otherwise leave the picture at
    // the player's feet. Clearing the angles makes the flight code read them
    // back off the transform instead of snapping to its last heading.
    let mut at = Vec3::ZERO;
    if let Some((eye, look)) = place {
        for (mut transform, mut fly) in observers.iter_mut() {
            *transform = Transform::from_translation(eye).looking_at(look, Vec3::Y);
            (fly.yaw, fly.pitch) = (f32::NAN, f32::NAN);
            at = eye;
        }
    } else if let Some((transform, _)) = observers.iter().next() {
        at = transform.translation;
    }
    // Two cameras, a swapped target and a UI tree settle within a few frames;
    // a picture of the metrics wants hundreds, so each step says how long.
    if shots.waited < wait {
        shots.waited += 1;
        return;
    }
    if shots.asked {
        return;
    }
    // A comparison looks at the player's own target, not at the window: that is
    // the frame the tool promises to leave alone.
    let handle = match kind {
        Shot::ComparePlayerFrame => parked.frame.clone(),
        _ => shots.target.clone(),
    };
    let Some(handle) = handle else {
        eprintln!("{name}: nothing to take a picture of");
        exit.write(AppExit::error());
        return;
    };
    shots.asked = true;
    let path = shots.dir.join(format!("{name}.png"));
    println!("shot {} observer at {:.0} {:.0} {:.0}", name, at.x, at.y, at.z);
    let named = path.clone();
    let mut shot = commands.spawn(Screenshot::image(handle));
    // A frame taken only to be compared is evidence, not a picture: it would
    // just sit in the repository looking like a duplicate.
    if matches!(kind, Shot::Save | Shot::Remember) {
        shot.observe(save_to_disk(path));
    }
    shot.observe(move |shot: On<ScreenshotCaptured>, mut shots: ResMut<Shots>, mut exit: MessageWriter<AppExit>| {
        // A picture of one colour is not a picture. Catching it here is the
        // difference between a broken README and a failed run.
        if one_colour(&shot.image) {
            eprintln!("{}: the frame is a single colour, nothing was drawn", named.display());
            exit.write(AppExit::error());
            return;
        }
        let taken = shot.image.data.clone().unwrap_or_default();
        match kind {
            Shot::Remember => shots.reference = Some(taken),
            Shot::ComparePlayerFrame | Shot::CompareWindow => {
                let Some(reference) = shots.reference.as_ref() else {
                    eprintln!("{}: nothing was remembered to compare against", named.display());
                    exit.write(AppExit::error());
                    return;
                };
                if let Err(why) = same_picture(reference, &taken) {
                    eprintln!("{}: {why}", named.display());
                    exit.write(AppExit::error());
                    return;
                }
                println!("{} matches the game's own frame", named.display());
            }
            Shot::Save => {}
        }
        shots.at += 1;
        shots.waited = 0;
        shots.asked = false;
    });
}

/// How far two renders of the same scene may differ, per colour channel.
///
/// Zero would be the honest answer on one machine with one scene, but the tone
/// curve dithers and clustered lighting sums its lights in whatever order the
/// views were built, so a step or two out of 255 is the same picture drawn
/// twice.
const CHANNEL_SLACK: u8 = 2;

/// And how much of the frame may differ by that much: a tenth of a percent.
///
/// A missing shadow, a missing level of detail or a missing object covers
/// thousands of pixels; a tenth of a percent of a 1920x1080 frame is two
/// thousand, so nothing that matters can hide under this.
const PIXEL_SLACK: f64 = 0.001;

/// Are these two frames the same picture?
fn same_picture(reference: &[u8], taken: &[u8]) -> Result<(), String> {
    if reference.len() != taken.len() {
        return Err(format!("different sizes: {} bytes against {}", reference.len(), taken.len()));
    }
    let mut differing = 0usize;
    let mut worst = 0u8;
    for (a, b) in reference.iter().zip(taken) {
        let gap = a.abs_diff(*b);
        worst = worst.max(gap);
        if gap > CHANNEL_SLACK {
            differing += 1;
        }
    }
    let share = differing as f64 / reference.len().max(1) as f64;
    if share > PIXEL_SLACK {
        return Err(format!(
            "the player's frame changed: {:.2}% of the channels differ by more than {CHANNEL_SLACK}, worst {worst}",
            share * 100.0
        ));
    }
    Ok(())
}

/// Is every pixel the same? Then the camera drew nothing and the run has
/// failed, however happily it finished.
fn one_colour(image: &Image) -> bool {
    let Some(data) = image.data.as_ref() else { return true };
    let Ok(pixel) = image.texture_descriptor.format.pixel_size() else { return true };
    if data.len() < pixel * 2 {
        return true;
    }
    let first = &data[..pixel];
    data.chunks_exact(pixel).all(|other| other == first)
}

/// A grey ground plane, so the scene has a floor and a shadow to fall on.
pub fn ground(commands: &mut Commands, meshes: &mut Assets<Mesh>, materials: &mut Assets<StandardMaterial>, size: f32) {
    commands.spawn((
        Name::new("ground"),
        DebugGroup("ground".into()),
        Mesh3d(meshes.add(Plane3d::default().mesh().size(size, size))),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: Color::srgb(0.22, 0.24, 0.22),
            perceptual_roughness: 0.95,
            ..default()
        })),
    ));
}

/// A sun, so the scene is lit the same way in every picture.
pub fn sun(commands: &mut Commands) {
    commands.spawn((
        Name::new("sun"),
        DirectionalLight { illuminance: 9_000.0, shadow_maps_enabled: true, ..default() },
        Transform::from_xyz(40.0, 80.0, 30.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
}
