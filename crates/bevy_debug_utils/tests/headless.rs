//! What the tool must survive, checked without a window or a GPU.
//!
//! Every test here answers a way the tool could take a game down with it: a
//! headless app, a camera that vanishes, a scene that is replaced, two cameras,
//! a hundred toggles. A crash, a hang or a leak in a debug tool is worse than
//! the bug it was meant to find.

use bevy::asset::AssetPlugin;
use bevy::camera::visibility::VisibleEntities;
use bevy::camera::{CameraPlugin, RenderTarget};
use bevy::input::InputPlugin;
use bevy::prelude::*;
use bevy_debug_utils::cameras::{DebugObserverCamera, DebugPlayerCamera, Parked};
use bevy_debug_utils::config::DebugConfig;
use bevy_debug_utils::prelude::*;
use std::any::TypeId;
use std::time::Duration;

/// An app with everything the tool needs and nothing it does not: visibility,
/// transforms, input and assets, but no window, no renderer and no GPU.
fn app() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default(), InputPlugin, TransformPlugin, CameraPlugin));
    app.init_asset::<Image>().init_asset::<Mesh>();
    // Bevy's own `update_skinned_mesh_bounds` asks for this one, and a system
    // that asks for a missing resource takes the whole app down.
    app.init_asset::<bevy::mesh::skinning::SkinnedMeshInverseBindposes>();
    app.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(Duration::from_millis(16)));
    // A file in the working directory must not change what a test checks.
    app.add_plugins(DebugUtilsPlugin::with(DebugConfig::default()));
    app
}

/// A camera standing in for the game's, looking down -Z from the origin.
fn player(app: &mut App) -> Entity {
    app.world_mut()
        .spawn((
            Camera3d::default(),
            DebugPlayerCamera,
            Transform::from_xyz(0.0, 0.0, 0.0).looking_at(Vec3::new(0.0, 0.0, -10.0), Vec3::Y),
        ))
        .id()
}

/// A mesh with a box round it, so the visibility pass has something to judge.
fn thing(app: &mut App, at: Vec3) -> Entity {
    let handle = app.world_mut().resource_mut::<Assets<Mesh>>().reserve_handle();
    app.world_mut()
        .spawn((
            Mesh3d(handle),
            bevy::camera::primitives::Aabb::from_min_max(Vec3::splat(-1.0), Vec3::splat(1.0)),
            Transform::from_translation(at),
        ))
        .id()
}

fn turn_on(app: &mut App) {
    app.world_mut().resource_mut::<DebugState>().on = true;
}

fn frames(app: &mut App, how_many: usize) {
    for _ in 0..how_many {
        app.update();
    }
}

/// A game with no window, no input and no assets must not be taken down by the
/// tool; it must not even wake up.
#[test]
fn the_tool_sleeps_in_a_headless_app() {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins);
    app.add_plugins(DebugUtilsPlugin::with(DebugConfig::default()));
    // Switched on by hand, to prove it is the missing plugins that stop it and
    // not the switch.
    app.world_mut().resource_mut::<DebugState>().on = true;
    frames(&mut app, 10);
    assert!(
        app.world().get_resource::<Parked>().is_some_and(|p| p.observer.is_none()),
        "nothing should have been spawned in an app with no window"
    );
}

/// The whole point: the player's eye stays where it was.
#[test]
fn the_player_camera_does_not_move_while_the_observer_flies() {
    let mut app = app();
    let player = player(&mut app);
    frames(&mut app, 2);
    let before = *app.world().get::<Transform>(player).unwrap();

    turn_on(&mut app);
    frames(&mut app, 3);
    // Fly: press the keys the observer answers to.
    for _ in 0..100 {
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::KeyW);
        app.update();
    }
    let after = *app.world().get::<Transform>(player).unwrap();
    assert_eq!(before.translation, after.translation, "the parked eye moved");
    assert_eq!(before.rotation, after.rotation, "the parked eye turned");

    let observer = app.world().resource::<Parked>().observer.expect("no observer");
    let flown = app.world().get::<Transform>(observer).unwrap().translation;
    assert!(flown.distance(before.translation) > 1.0, "the observer did not fly, it is at {flown}");
}

/// The observer draws exactly what the player's eye picked, not what it can see
/// itself.
#[test]
fn the_observer_draws_what_the_player_picked() {
    let mut app = app();
    let player = player(&mut app);
    // One in front of the player, one behind: the player sees one, an observer
    // looking the other way would see the other.
    thing(&mut app, Vec3::new(0.0, 0.0, -20.0));
    thing(&mut app, Vec3::new(0.0, 0.0, 20.0));
    frames(&mut app, 2);
    turn_on(&mut app);
    frames(&mut app, 4);

    let observer = app.world().resource::<Parked>().observer.expect("no observer");
    // Turn the observer right round, so its own frustum holds the other one.
    app.world_mut().get_mut::<Transform>(observer).unwrap().look_at(Vec3::new(0.0, 0.0, 20.0), Vec3::Y);
    frames(&mut app, 2);

    let mesh = TypeId::of::<Mesh3d>();
    let seen = |world: &World, entity: Entity| -> Vec<Entity> {
        let mut list = world.get::<VisibleEntities>(entity).unwrap().get(mesh).to_vec();
        list.sort();
        list
    };
    let by_player = seen(app.world(), player);
    let by_observer = seen(app.world(), observer);
    assert_eq!(by_player, by_observer, "the observer drew a different set");
    assert_eq!(by_player.len(), 1, "the player should see exactly one of the two");
}

/// A hundred toggles must leave the world the size it started.
#[test]
fn a_hundred_toggles_leave_no_residue() {
    let mut app = app();
    let player = player(&mut app);
    thing(&mut app, Vec3::new(0.0, 0.0, -20.0));
    frames(&mut app, 3);
    // Live entities, not `entities().len()`: that one counts every slot ever
    // handed out and never goes down, so it would call a doubling Vec a leak
    // and would miss a real one behind a reused slot.
    let before = app.world().iter_entities().count();
    let target_before = format!("{:?}", app.world().get::<RenderTarget>(player).unwrap());

    for _ in 0..100 {
        turn_on(&mut app);
        frames(&mut app, 2);
        app.world_mut().resource_mut::<DebugState>().on = false;
        frames(&mut app, 2);
    }

    let after = app.world().iter_entities().count();
    assert_eq!(before, after, "entities grew from {before} to {after} over a hundred toggles");
    let target_after = format!("{:?}", app.world().get::<RenderTarget>(player).unwrap());
    assert_eq!(target_before, target_after, "the game's camera was not given its target back");

    // And nothing of ours is left standing.
    let mut observers = app.world_mut().query::<&DebugObserverCamera>();
    assert_eq!(observers.iter(app.world()).count(), 0, "an observer was left behind");
    let mut roots = app.world_mut().query::<&bevy_debug_utils::cameras::DebugUiRoot>();
    assert_eq!(roots.iter(app.world()).count(), 0, "a panel was left behind");
}

/// The game despawns its camera. The tool must notice and stand down.
#[test]
fn the_tool_survives_the_player_camera_vanishing() {
    let mut app = app();
    let player = player(&mut app);
    frames(&mut app, 2);
    turn_on(&mut app);
    frames(&mut app, 3);
    assert!(app.world().resource::<Parked>().observer.is_some());

    app.world_mut().entity_mut(player).despawn();
    frames(&mut app, 5);
    assert!(app.world().resource::<Parked>().player.is_none(), "it is still holding a dead camera");

    // And when a new camera arrives, it takes over.
    let second = self::player(&mut app);
    frames(&mut app, 3);
    assert_eq!(app.world().resource::<Parked>().player, Some(second));
}

/// A new scene: everything despawned, everything spawned again.
#[test]
fn the_tool_survives_a_new_scene() {
    let mut app = app();
    let first = player(&mut app);
    let prop = thing(&mut app, Vec3::new(0.0, 0.0, -20.0));
    frames(&mut app, 2);
    turn_on(&mut app);
    frames(&mut app, 3);

    app.world_mut().entity_mut(first).despawn();
    app.world_mut().entity_mut(prop).despawn();
    frames(&mut app, 2);
    let second = player(&mut app);
    thing(&mut app, Vec3::new(0.0, 0.0, -30.0));
    frames(&mut app, 4);

    assert_eq!(app.world().resource::<Parked>().player, Some(second));
    assert!(app.world().resource::<Parked>().observer.is_some(), "no observer after the new scene");
}

/// Hands, a portal and a minimap are cameras too. Once a camera is parked it
/// stops drawing a window, and a tool that re-picks every frame would jump
/// between them.
#[test]
fn a_second_camera_does_not_steal_the_job() {
    let mut app = app();
    let chosen =
        app.world_mut().spawn((Camera3d::default(), Camera { order: 1, ..default() }, Transform::default())).id();
    // A second camera, lower order, also on the window: the hands view.
    app.world_mut().spawn((Camera3d::default(), Camera { order: 0, ..default() }, Transform::default()));
    frames(&mut app, 2);
    assert_eq!(app.world().resource::<Parked>().player, Some(chosen), "the highest order should win");

    turn_on(&mut app);
    frames(&mut app, 6);
    assert_eq!(
        app.world().resource::<Parked>().player,
        Some(chosen),
        "the parked camera changed under us once it stopped drawing the window"
    );
    let mut query = app.world_mut().query::<&DebugObserverCamera>();
    let observers = query.iter(app.world()).count();
    assert_eq!(observers, 1, "exactly one observer, always");
}

/// A culling chain must add up: no step passes on more than it was handed, and
/// every object has exactly one verdict.
#[test]
fn the_culling_chain_adds_up() {
    use bevy::camera::visibility::VisibilityRange;
    let mut app = app();
    player(&mut app);
    // In front, behind, far away, and a pair of levels.
    thing(&mut app, Vec3::new(0.0, 0.0, -20.0));
    thing(&mut app, Vec3::new(0.0, 0.0, 20.0));
    thing(&mut app, Vec3::new(400.0, 0.0, -400.0));
    let near = thing(&mut app, Vec3::new(3.0, 0.0, -30.0));
    let far = thing(&mut app, Vec3::new(3.0, 0.0, -30.0));
    app.world_mut().entity_mut(near).insert(VisibilityRange::abrupt(0.0, 25.0));
    app.world_mut().entity_mut(far).insert(VisibilityRange::abrupt(25.0, 500.0));

    turn_on(&mut app);
    frames(&mut app, 5);

    let frame = app.world().resource::<DebugFrame>();
    assert!(!frame.items.is_empty(), "the mesh source reported nothing");
    let tally: usize = frame.tally().iter().sum();
    assert_eq!(tally, frame.items.len(), "every item must have exactly one verdict");

    let source = frame.sources.iter().find(|s| s.name == "bevy meshes").expect("no mesh source");
    assert_eq!(source.items, frame.items.len());
    let mut previous: Option<u64> = None;
    for stage in &source.stages {
        let passed = stage.passed.expect("the mesh source knows every step");
        assert!(
            passed <= stage.considered,
            "step \"{}\" passed {passed} of {}: a step cannot hand on more than it got",
            stage.name,
            stage.considered
        );
        if let Some(previous) = previous {
            assert_eq!(stage.considered, previous, "step \"{}\" was handed a different number", stage.name);
        }
        previous = Some(passed);
    }
}

/// A camera that appeared while the tool was off must be the one that gets
/// parked: a cut scene an hour ago should not decide what the toggle stops today.
#[test]
fn a_camera_that_arrived_while_off_takes_over() {
    let mut app = app();
    let first =
        app.world_mut().spawn((Camera3d::default(), Camera { order: 0, ..default() }, Transform::default())).id();
    frames(&mut app, 2);
    assert_eq!(app.world().resource::<Parked>().player, Some(first));

    // The game switches to another camera; the old one stays alive and active,
    // as a hands view or a spare would.
    let second =
        app.world_mut().spawn((Camera3d::default(), Camera { order: 5, ..default() }, Transform::default())).id();
    frames(&mut app, 2);
    turn_on(&mut app);
    frames(&mut app, 4);
    assert_eq!(
        app.world().resource::<Parked>().player,
        Some(second),
        "the tool parked the camera the game had left behind"
    );
}

/// The player's frame must be the size of the window and at the window's own
/// scale, and must follow a resize. Before this was checked, the two happened to
/// agree and the agreement was luck.
#[test]
fn the_player_frame_follows_the_window() {
    use bevy::window::{PrimaryWindow, Window, WindowRef, WindowResolution};
    let mut app = app();
    app.world_mut().spawn((
        Window {
            // A dense screen: 1600 physical pixels at scale 2 is 800 points.
            resolution: WindowResolution::new(1600, 900).with_scale_factor_override(2.0),
            ..default()
        },
        PrimaryWindow,
    ));
    let player = app
        .world_mut()
        .spawn((Camera3d::default(), DebugPlayerCamera, RenderTarget::Window(WindowRef::Primary), Transform::default()))
        .id();
    frames(&mut app, 2);
    turn_on(&mut app);
    frames(&mut app, 4);

    let parked = app.world().resource::<Parked>();
    assert_eq!(parked.frame_size, UVec2::new(1600, 900), "the player's frame is not the size of the window");
    assert_eq!(parked.frame_scale, 2.0, "the player's frame is not at the window's scale");
    let handle = parked.frame.clone().expect("no frame image");

    // Steady: the image must not be re-made, nor resized, on a quiet frame.
    frames(&mut app, 10);
    assert_eq!(app.world().resource::<Parked>().frame.as_ref(), Some(&handle), "the frame image was re-made");
    assert_eq!(app.world().resource::<Parked>().frame_size, UVec2::new(1600, 900));

    // The window is resized while the eye is parked.
    let mut windows = app.world_mut().query_filtered::<&mut Window, With<PrimaryWindow>>();
    windows.single_mut(app.world_mut()).unwrap().resolution.set_physical_resolution(1280, 720);
    frames(&mut app, 3);
    let parked = app.world().resource::<Parked>();
    assert_eq!(parked.frame_size, UVec2::new(1280, 720), "the player's frame did not follow the window");
    assert_eq!(parked.frame.as_ref(), Some(&handle), "a resize must change the image, not replace it");

    // And the eye still has the window's own numbers, not ours.
    let cams = app.world().resource::<DebugCameras>();
    let eye = cams.judging().expect("no player view");
    assert_eq!(eye.entity, player);
    assert_eq!(eye.pixels, UVec2::new(1280, 720));
    assert_eq!(eye.scale, 2.0);
}

/// Leaving the tool must not start a game the player had paused.
#[test]
fn the_game_keeps_its_own_pause() {
    let mut app = app();
    player(&mut app);
    frames(&mut app, 2);
    app.world_mut().resource_mut::<Time<Virtual>>().pause();

    turn_on(&mut app);
    frames(&mut app, 2);
    // Our own pause on, then off again, then out of the tool altogether.
    press(&mut app, KeyCode::KeyP);
    press(&mut app, KeyCode::Backquote);
    frames(&mut app, 2);
    assert!(app.world().resource::<Time<Virtual>>().is_paused(), "the game's own pause was lifted");
}

/// Press a key for exactly one frame. Bevy clears `just_pressed` in
/// `PreUpdate`, so the press has to happen inside the frame.
fn press(app: &mut App, key: KeyCode) {
    app.add_systems(First, move |mut input: ResMut<ButtonInput<KeyCode>>| input.press(key));
    app.update();
    // One system per press is fine for a test; the schedule is thrown away with
    // the app.
}
