//! Two real views, one verdict.
//!
//! The player's eye is **not** switched off when you fly away. It stays where it
//! was and keeps rendering, at the full size of the window, into an image. That
//! image is the inset. The observer is a second camera that draws the window and
//! shows you the same set of objects the player's eye picked — tinted by what
//! happened to each of them.
//!
//! Why the player's frame must really be drawn: occlusion, level of detail and
//! thinning are all decided from the size an object has **in that frame**. Give
//! the player's eye a small picture and you get a different verdict; switch it
//! off and you get no verdict at all.

use crate::config::DebugConfig;
use crate::source::{DebugCameras, DebugToolEntity, ViewInfo};
use crate::state::DebugState;
use bevy::camera::visibility::{RenderLayers, VisibleEntities};
use bevy::camera::{ImageRenderTarget, RenderTarget, ShadowLodOrigin};
use bevy::image::Image;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureFormat};
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow, WindowRef};

/// The render layer the tool draws its gizmos on, so they show up in the
/// observer's view and never inside the player's frame.
pub const DEBUG_LAYER: usize = 31;

/// Put this on the camera you want parked. Without it the tool picks the active
/// 3D camera with the highest `order` that renders to a window.
#[derive(Component, Debug, Default)]
pub struct DebugPlayerCamera;

/// The tool's own free-flying camera. Spawned and despawned by the tool.
#[derive(Component, Debug, Default)]
pub struct DebugObserverCamera;

/// The UI root the tool owns: the inset, the legend, the numbers, the menu.
#[derive(Component, Debug, Default)]
pub struct DebugUiRoot;

/// The node that shows the other camera's frame.
#[derive(Component, Debug, Default)]
pub struct DebugInsetImage;

/// The left-hand column: numbers, legend, metrics. Panels are **stacked**, not
/// placed by hand, so two of them can never cover each other however long their
/// text grows or however small the window is.
#[derive(Component, Debug, Default)]
pub struct DebugLeftColumn;

/// The right-hand column: the key menu above, the player's frame below.
#[derive(Component, Debug, Default)]
pub struct DebugRightColumn;

/// The cameras the tool may park: every active 3D camera but its own.
type Candidates<'w, 's> = Query<'w, 's, (Entity, &'static Camera), (With<Camera3d>, Without<DebugObserverCamera>)>;

/// Cameras a game marked itself.
type Marked<'w, 's> = Query<'w, 's, Entity, (With<DebugPlayerCamera>, With<Camera>)>;

/// Everything the observer copies at birth, apart from the projection, which
/// comes from the mutable query below.
type PlayerBits<'w, 's> = Query<'w, 's, (&'static GlobalTransform, &'static Camera, Option<&'static RenderLayers>)>;

/// What we took over, so we can put it all back.
#[derive(Resource, Default, Debug)]
pub struct Parked {
    /// The camera we parked.
    pub player: Option<Entity>,
    /// Its render target before we touched it.
    original_target: Option<RenderTarget>,
    /// The window-sized image one of the two cameras renders into.
    pub frame: Option<Handle<Image>>,
    /// Size of that image, in physical pixels.
    pub frame_size: UVec2,
    /// Physical pixels per logical point of that image: the game's own number,
    /// not ours, or a dense screen would hand the player a different frame.
    pub frame_scale: f32,
    /// The observer camera, while it exists.
    pub observer: Option<Entity>,
    /// Cursor visibility and grab mode before we took the mouse.
    cursor_before: Option<(bool, CursorGrabMode)>,
    /// We put `ShadowLodOrigin` on the player's camera ourselves, so we know to
    /// take it off again. A game that had one of its own keeps it.
    gave_shadow_origin: bool,
}

/// Components copied from the player's camera to the observer, so the observer
/// sees the game's picture and not a raw one.
///
/// The built-in list covers Bevy's own look components. Add your own with
/// [`copy_to_observer`](crate::DebugUtilsApp::copy_to_observer) — a post-process
/// setting, a custom view uniform, anything the picture depends on.
#[derive(Resource, Default)]
pub struct ObserverCopies(pub Vec<fn(&mut World, Entity, Entity)>);

impl ObserverCopies {
    /// Copy one component type, when the player's camera has it.
    pub fn add<T: Component + Clone>(&mut self) {
        self.0.push(|world, from, to| {
            if let Some(value) = world.get::<T>(from).cloned()
                && let Ok(mut entity) = world.get_entity_mut(to)
            {
                entity.insert(value);
            }
        });
    }
}

/// Copy the player camera's look onto the observer.
///
/// Only the registered component types move. Cloning the whole entity would
/// drag the game's own markers along, and the game's `Single<&Hands>` would
/// then find two.
pub struct CopyLook {
    /// The player's camera.
    pub from: Entity,
    /// The observer.
    pub to: Entity,
}

impl Command for CopyLook {
    type Out = ();

    fn apply(self, world: &mut World) {
        let copies = match world.get_resource::<ObserverCopies>() {
            Some(copies) => copies.0.clone(),
            None => return,
        };
        for copy in copies {
            copy(world, self.from, self.to);
        }
    }
}

/// `RenderTarget` has no `PartialEq`, and we only ever compare the two values we
/// put there ourselves.
fn same_target(a: &RenderTarget, b: &RenderTarget) -> bool {
    match (a, b) {
        // `WindowRef` has no `PartialEq` either.
        (RenderTarget::Window(WindowRef::Primary), RenderTarget::Window(WindowRef::Primary)) => true,
        (RenderTarget::Window(WindowRef::Entity(x)), RenderTarget::Window(WindowRef::Entity(y))) => x == y,
        (RenderTarget::Image(x), RenderTarget::Image(y)) => x == y,
        (RenderTarget::TextureView(x), RenderTarget::TextureView(y)) => x == y,
        (RenderTarget::None { size: x }, RenderTarget::None { size: y }) => x == y,
        _ => false,
    }
}

/// Find the camera to park. An explicit [`DebugPlayerCamera`] wins; otherwise
/// the active camera with the highest `order` that draws a window, ties broken
/// by entity so that two cameras give the same answer every frame.
///
/// `held` is the camera already parked, and only while the tool is **on**: once
/// parked it draws into our image, so "draws a window" stops being true of it,
/// and a hands camera, a portal or a minimap would win the next frame and the
/// view would jump between them. While the tool is off we re-pick every frame,
/// or a cut scene that switched cameras an hour ago would still be parked
/// instead of the one the player is looking through.
fn pick_player(
    held: Option<Entity>,
    marked: &Marked,
    cameras: &Candidates,
    targets: &Query<&mut RenderTarget>,
) -> Option<Entity> {
    if let Some(entity) = marked.iter().min() {
        return Some(entity);
    }
    if let Some(held) = held
        && cameras.get(held).is_ok_and(|(_, camera)| camera.is_active)
    {
        return Some(held);
    }
    let mut best: Option<(bool, isize, Entity)> = None;
    for (entity, camera) in cameras.iter() {
        if !camera.is_active {
            continue;
        }
        let on_window = targets.get(entity).is_ok_and(|t| matches!(t, RenderTarget::Window(_)));
        let key = (on_window, camera.order, entity);
        let better = match best {
            None => true,
            // A window camera beats an off-screen one; then the highest order;
            // then the lowest entity, so the answer never flickers.
            Some(old) => (key.0, key.1, std::cmp::Reverse(key.2)) > (old.0, old.1, std::cmp::Reverse(old.2)),
        };
        if better {
            best = Some(key);
        }
    }
    best.map(|(_, _, entity)| entity)
}

/// Make the world match [`DebugState::on`]. Runs every frame and is
/// idempotent, which is what lets the tool survive a scene change, a vanished
/// camera, a resized window and a hundred toggles in a row.
#[expect(clippy::too_many_arguments, reason = "one system, and every argument is a thing it must keep in step")]
pub fn sync(
    mut commands: Commands,
    state: Res<DebugState>,
    config: Res<DebugConfig>,
    mut parked: ResMut<Parked>,
    mut images: ResMut<Assets<Image>>,
    marked: Marked,
    cameras: Candidates,
    mut targets: Query<&mut RenderTarget>,
    player_bits: PlayerBits,
    mut projections: Query<&mut Projection>,
    observers: Query<Entity, With<DebugObserverCamera>>,
    shadow_origins: Query<Has<ShadowLodOrigin>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut cursor: Query<&mut CursorOptions, With<PrimaryWindow>>,
) {
    // Held only while the tool is on; see `pick_player`.
    let held = state.on.then_some(parked.player).flatten();
    let player = pick_player(held, &marked, &cameras, &targets);

    // The camera we parked may have been despawned, or the scene replaced.
    if parked.player != player {
        if let Some(old) = parked.player
            && let Some(original) = parked.original_target.take()
            && let Ok(mut target) = targets.get_mut(old)
        {
            *target = original;
        }
        parked.player = player;
        parked.original_target = None;
    }

    let wanted = state.on && player.is_some();
    if !wanted {
        teardown(&mut commands, &mut parked, &mut targets, &mut cursor);
        return;
    }
    let player = player.expect("checked above");

    // Remember the game's own target once, and only once: from here on it is
    // the only honest answer to "how big is the player's frame".
    if parked.original_target.is_none()
        && let Ok(target) = targets.get(player)
    {
        parked.original_target = Some(target.clone());
    }
    let Some(original) = parked.original_target.clone() else { return };

    // One window-sized image, reused: a small target would hand us a different
    // verdict than the player's eye really made. The size comes from the game's
    // own target, never from our image -- otherwise a resized window would
    // never reach the player's frame again.
    let (size, scale) = frame_size(&windows, &original, &images);
    let size = size.max(UVec2::ONE);
    parked.frame_scale = scale;
    match parked.frame.clone() {
        Some(handle) if parked.frame_size != size => {
            if let Some(mut image) = images.get_mut(&handle) {
                image.resize(Extent3d { width: size.x, height: size.y, depth_or_array_layers: 1 });
            }
            parked.frame_size = size;
        }
        Some(_) => {}
        None => {
            parked.frame =
                Some(images.add(Image::new_target_texture(size.x, size.y, TextureFormat::Rgba8UnormSrgb, None)));
            parked.frame_size = size;
        }
    }
    let frame = parked.frame.clone().expect("just made");
    // The scale factor must match the game's own target, or a game that lays
    // out its HUD or picks its levels by logical size gets a frame twice the
    // size it asked for on a dense screen.
    let to_image = RenderTarget::Image(ImageRenderTarget { handle: frame.clone(), scale_factor: scale });

    // Exactly one observer, always: a stray one would render over ours and the
    // view would jump between them, and a lost one would be an entity leak.
    let mut living = observers.iter();
    let first = living.next();
    for extra in living {
        commands.entity(extra).try_despawn();
    }
    if parked.observer != first {
        parked.observer = first;
    }

    // Spawn the observer where the player stands, so the first frame after the
    // key looks exactly like the game.
    if parked.observer.is_none() {
        let projection = projections.get(player).cloned().unwrap_or_default();
        let (transform, order, layers) = match player_bits.get(player) {
            Ok((global, camera, layers)) => {
                (global.compute_transform(), camera.order, layers.cloned().unwrap_or_default())
            }
            Err(_) => (Transform::default(), 0, RenderLayers::default()),
        };
        // Born with the target it will keep. A camera that starts out pointed at
        // `Window(Primary)` has no target at all in a windowless run, and a
        // camera with no target never renders -- which is a blank picture that
        // looks exactly like a scene with nothing in it.
        let born_with = if state.swapped { to_image.clone() } else { original.clone() };
        let observer = commands
            .spawn((
                Name::new("debug observer camera"),
                DebugToolEntity,
                DebugObserverCamera,
                Camera3d::default(),
                Camera { order: order.saturating_add(1), ..default() },
                born_with,
                projection,
                transform,
                // The observer sees everything the player sees, plus our gizmos.
                layers.with(DEBUG_LAYER),
                crate::fly::Fly::new(&config.fly),
            ))
            .id();
        // Exposure, tone curve, fog, sky: without them a game lit in real units
        // comes out white or black. Only known components are copied, never the
        // whole entity -- a game's own marker on the observer would break its
        // `single()`.
        commands.queue(CopyLook { from: player, to: observer });
        parked.observer = Some(observer);
        // The camera only exists after the commands are applied; the targets
        // below are set on the next frame, which is one frame of the player's
        // own picture and nothing worse.
        return;
    }
    let observer = parked.observer.expect("alive");

    // Exactly one of the two draws the window; the other fills the inset.
    let (big, small) = if state.swapped { (player, observer) } else { (observer, player) };
    let mut moved = false;
    for (camera, wanted) in [(big, &original), (small, &to_image)] {
        let Ok(mut target) = targets.get_mut(camera) else { continue };
        if same_target(&target, wanted) {
            continue;
        }
        *target = wanted.clone();
        moved = true;
        // Bevy works out a camera's target size when the camera is added, when
        // the window or the image changes, or when the projection changes --
        // **not** when the target itself is swapped (`bevy_render/src/camera.rs`,
        // the `camera_system` condition). Without this nudge the camera keeps
        // the old target's size, and a camera that never had one never renders
        // at all: a black picture that looks exactly like an empty scene.
        if let Ok(mut projection) = projections.get_mut(camera) {
            projection.set_changed();
        }
    }
    if moved {
        info!(
            "bevy_debug_utils: {} draws the picture, {} the inset",
            if state.swapped { "player" } else { "observer" },
            if state.swapped { "observer" } else { "player" },
        );
    }

    // Shadows pick their level of detail from one eye, and by default that is
    // "a camera that renders to a window" -- which, once we park the player, is
    // the observer. Without this the player's own frame loses the shadows of
    // every object that has levels: the game's frame would stop being the
    // game's frame, which is the one promise this tool must keep.
    if !parked.gave_shadow_origin && shadow_origins.get(player).is_ok_and(|has| !has) {
        commands.entity(player).insert(ShadowLodOrigin);
        parked.gave_shadow_origin = true;
    }

    if config.start.grab_cursor
        && parked.cursor_before.is_none()
        && let Ok(mut options) = cursor.single_mut()
    {
        parked.cursor_before = Some((options.visible, options.grab_mode));
        options.visible = false;
        options.grab_mode = CursorGrabMode::Locked;
    }
}

/// Put everything back exactly as it was.
fn teardown(
    commands: &mut Commands,
    parked: &mut Parked,
    targets: &mut Query<&mut RenderTarget>,
    cursor: &mut Query<&mut CursorOptions, With<PrimaryWindow>>,
) {
    if let Some(observer) = parked.observer.take() {
        commands.entity(observer).try_despawn();
    }
    if let Some(player) = parked.player {
        if let Some(original) = parked.original_target.take()
            && let Ok(mut target) = targets.get_mut(player)
        {
            *target = original;
        }
        if parked.gave_shadow_origin
            && let Ok(mut entity) = commands.get_entity(player)
        {
            entity.remove::<ShadowLodOrigin>();
        }
    }
    parked.gave_shadow_origin = false;
    if let Some((visible, grab)) = parked.cursor_before.take()
        && let Ok(mut options) = cursor.single_mut()
    {
        options.visible = visible;
        options.grab_mode = grab;
    }
    // The image handle is kept on purpose: making a window-sized texture on
    // every toggle is exactly the kind of churn that shows up as a leak.
}

/// How big the player's frame must be, and at what scale: taken from the game's
/// **own** target, so a resized window still reaches the parked eye.
fn frame_size(
    windows: &Query<&Window, With<PrimaryWindow>>,
    original: &RenderTarget,
    images: &Assets<Image>,
) -> (UVec2, f32) {
    match original {
        RenderTarget::Image(target) => {
            let size = images.get(&target.handle).map(Image::size).unwrap_or(UVec2::new(1280, 720));
            (size, target.scale_factor)
        }
        RenderTarget::None { size } => (*size, 1.0),
        // A window, by reference or by default: both mean the primary window
        // here, because a camera on another window is not the one we park.
        _ => match windows.single() {
            Ok(window) => (window.physical_size(), window.scale_factor()),
            Err(_) => (UVec2::new(1280, 720), 1.0),
        },
    }
}

/// Read both cameras into [`DebugCameras`], every frame, so sources and panels
/// never have to touch the ECS.
pub fn read_cameras(
    state: Res<DebugState>,
    parked: Res<Parked>,
    mut cams: ResMut<DebugCameras>,
    views: Query<(&GlobalTransform, &Projection, &Camera)>,
    images: Res<Assets<Image>>,
    windows: Query<&Window, With<PrimaryWindow>>,
) {
    let frame_pixels = parked.frame.as_ref().and_then(|h| images.get(h)).map(|i| i.size()).unwrap_or(parked.frame_size);
    let scale = if parked.frame_scale > 0.0 {
        parked.frame_scale
    } else {
        windows.single().map(Window::scale_factor).unwrap_or(1.0)
    };

    let frozen = state.on && parked.observer.is_some();
    let read = |entity: Option<Entity>, on_image: bool| -> Option<ViewInfo> {
        let entity = entity?;
        let (global, projection, camera) = views.get(entity).ok()?;
        let pixels = if on_image { frame_pixels } else { camera.physical_viewport_size().unwrap_or(frame_pixels) };
        Some(view_info(entity, global, projection, pixels, scale))
    };

    cams.frozen = frozen;
    cams.swapped = state.swapped;
    cams.player = read(parked.player, frozen && !state.swapped);
    cams.observer = read(parked.observer, frozen && state.swapped);
}

/// Everything a source needs about one eye.
pub fn view_info(
    entity: Entity,
    global: &GlobalTransform,
    projection: &Projection,
    pixels: UVec2,
    scale: f32,
) -> ViewInfo {
    let (fov_y, near) = match projection {
        Projection::Perspective(p) => (Some(p.fov), p.near),
        Projection::Orthographic(p) => (None, p.near),
        // A custom projection keeps its near plane to itself; we do not guess.
        Projection::Custom(_) => (None, 0.0),
    };
    let far = projection.far();
    ViewInfo {
        entity,
        translation: global.translation(),
        rotation: global.rotation(),
        fov_y,
        near,
        far: far.is_finite().then_some(far),
        pixels,
        scale,
        clip_from_world: projection.get_clip_from_view() * global.affine().inverse(),
    }
}

/// Hand the observer the player's list of visible objects.
///
/// This is the whole trick for ordinary Bevy meshes: `VisibleEntities` is the
/// list a view will draw, so copying it makes the observer draw the player's
/// choice — level of detail and distance culling included, because those are
/// already baked into the list by the time this runs.
///
/// It must run after `CheckVisibility` (the list is filled there) and before
/// `MarkNewlyHiddenEntitiesInvisible` (which would otherwise hide an object
/// that only the player can see).
pub fn copy_visible(parked: Res<Parked>, mut views: Query<&mut VisibleEntities>) {
    let (Some(player), Some(observer)) = (parked.player, parked.observer) else {
        return;
    };
    if player == observer {
        return;
    }
    let Ok([from, mut to]) = views.get_many_mut([player, observer]) else {
        return;
    };
    *to = (*from).clone();
}

/// Spawn the tool's UI root once, and keep it pointed at whichever camera draws
/// the window.
pub fn sync_ui(
    mut commands: Commands,
    state: Res<DebugState>,
    config: Res<DebugConfig>,
    parked: Res<Parked>,
    roots: Query<(Entity, Option<&UiTargetCamera>), With<DebugUiRoot>>,
    mut insets: Query<(&mut ImageNode, &mut Node), With<DebugInsetImage>>,
) {
    let live = state.on && parked.observer.is_some();
    if !live {
        for (entity, _) in roots.iter() {
            commands.entity(entity).try_despawn();
        }
        return;
    }
    let window_camera = if state.swapped { parked.player } else { parked.observer };
    let (Some(window_camera), Some(frame)) = (window_camera, parked.frame.clone()) else { return };

    if roots.is_empty() {
        let view = &config.view;
        let border = config.colors.inset_border;
        let column = |width: f32, align: AlignItems, flow: FlexDirection| Node {
            flex_direction: flow,
            justify_content: JustifyContent::SpaceBetween,
            align_items: align,
            row_gap: Val::Px(6.0),
            max_width: Val::Percent(width),
            max_height: Val::Percent(100.0),
            // Nothing may spill out of its column and over its neighbour.
            overflow: Overflow::clip(),
            ..default()
        };
        commands.spawn((
            Name::new("debug utils ui"),
            DebugToolEntity,
            DebugUiRoot,
            UiTargetCamera(window_camera),
            GlobalZIndex(1000),
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Start,
                column_gap: Val::Px(8.0),
                padding: UiRect::all(Val::Px(view.inset_margin)),
                ..default()
            },
            children![
                (DebugToolEntity, DebugLeftColumn, column(38.0, AlignItems::Start, FlexDirection::Column)),
                (
                    DebugToolEntity,
                    DebugRightColumn,
                    // Reversed, because children are appended in the order the
                    // panels are built and the frame is built first: reversing
                    // puts it at the bottom and the key menu above it, without
                    // anyone having to care who spawns when.
                    column(34.0, AlignItems::End, FlexDirection::ColumnReverse),
                    children![(
                        DebugToolEntity,
                        DebugInsetImage,
                        Node {
                            width: Val::Percent(view.inset_share.clamp(0.1, 0.6) * 100.0),
                            border: UiRect::all(Val::Px(view.inset_border)),
                            ..default()
                        },
                        BorderColor::all(Color::srgb(border[0], border[1], border[2])),
                        ImageNode::new(frame.clone()),
                    )],
                ),
            ],
        ));
        return;
    }

    for (entity, target) in roots.iter() {
        if target.map(|t| t.0) != Some(window_camera) {
            commands.entity(entity).insert(UiTargetCamera(window_camera));
        }
    }
    for (mut image, mut node) in insets.iter_mut() {
        if image.image != frame {
            image.image = frame.clone();
        }
        // The inset is a share of the column, and the column a share of the
        // window, so the two multiply: undo the column's share here.
        let width = Val::Percent((config.view.inset_share.clamp(0.1, 0.6) * 100.0 / 0.34).min(100.0));
        if node.width != width {
            node.width = width;
        }
    }
}
