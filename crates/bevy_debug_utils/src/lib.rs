//! Park the player's eye, fly away, and look at the frame the game really drew.
//!
//! ```no_run
//! use bevy::prelude::*;
//! use bevy_debug_utils::prelude::*;
//!
//! App::new()
//!     .add_plugins(DefaultPlugins)
//!     .add_plugins(DebugUtilsPlugin::default())
//!     .run();
//! ```
//!
//! Press **`` ` ``** (backquote). The game's camera stops where it is and keeps rendering, at
//! full size, into the inset in the corner. You fly the second camera with the
//! mouse, WASD, Q and E; the wheel changes the speed. Every object is boxed in
//! the colour of what happened to it in the player's frame: drawn, off screen,
//! occluded, too far, thinned, hidden, unknown. Press **C** to colour by level
//! of detail instead, and the switch lines appear as edges in the scene.
//!
//! One thing to add to your own game, if you have your own input:
//!
//! ```ignore
//! app.add_systems(Update, player_input.run_if(game_has_input));
//! ```
//!
//! Without it the player walks while you fly.
//!
//! Add the plugin **after** `DefaultPlugins`: it looks at what the app has
//! before deciding what it can do.
//!
//! # What it knows about your renderer
//!
//! Nothing. Everything on screen arrives through [`source`]: a source is an
//! ordinary Bevy system that pushes objects, verdicts, levels and counters into
//! [`DebugFrame`](source::DebugFrame). Ordinary Bevy meshes have a source built
//! in; for your own renderer, write twenty lines and call
//! [`add_debug_source`](DebugUtilsApp::add_debug_source).
//!
//! # Honest numbers
//!
//! What cannot be measured is `unknown`, never zero. A tool that quietly shows
//! a zero for a thing it failed to measure is worse than no tool.
//!
//! # Cost
//!
//! Switched off, the tool reads one key. Switched on it draws the scene twice,
//! once for each eye, so the frame time you see while flying is **not** the
//! frame time of the game: read the player's own numbers in the panel, or
//! switch the tool off to measure.

#![forbid(unsafe_code)]

pub mod config;
pub mod source;
pub mod state;

#[cfg(feature = "cameras")]
pub mod cameras;
#[cfg(feature = "cameras")]
mod eye_ids;
#[cfg(feature = "cameras")]
pub mod fly;
#[cfg(all(feature = "overlays", feature = "metrics"))]
pub mod frames_panel;
#[cfg(feature = "cameras")]
pub mod mesh_source;
#[cfg(feature = "overlays")]
pub mod modes;
#[cfg(feature = "overlays")]
pub mod overlay;
#[cfg(all(feature = "overlays", feature = "metrics"))]
pub mod panel;
#[cfg(feature = "overlays")]
pub mod select;
#[cfg(feature = "overlays")]
pub mod zones;

#[cfg(feature = "metrics")]
pub mod metrics;

use bevy::camera::visibility::VisibilitySystems;
use bevy::ecs::system::ScheduleSystem;
use bevy::prelude::*;

/// Everything a game needs in one `use`.
pub mod prelude {
    pub use crate::DebugUtilsApp;
    pub use crate::DebugUtilsPlugin;
    pub use crate::config::DebugConfig;
    pub use crate::source::{
        Bounds, CullStage, DebugCameras, DebugFrame, DebugItem, DebugOverrides, DebugSystems, ItemId, Lod, SourceCaps,
        SourceId, Tint, Verdict, ViewInfo, debug_wanted,
    };
    pub use crate::state::{DebugInput, DebugState, Reach, debug_on, game_has_input, observer_has_input};

    #[cfg(feature = "cameras")]
    pub use crate::cameras::{DebugObserverCamera, DebugPlayerCamera, ObserverCopies};
    #[cfg(feature = "cameras")]
    pub use crate::mesh_source::{DebugGroup, DebugIgnore};
    #[cfg(feature = "overlays")]
    pub use crate::zones::{DebugZone, DebugZones, Walkable, ZoneShape};
}

/// The tool.
///
/// `DebugUtilsPlugin::default()` reads `debug_utils.ron` from the working
/// directory, falling back to the built-in defaults when there is no file. Give
/// it a [`DebugConfig`](config::DebugConfig) to skip the file entirely.
#[derive(Default)]
pub struct DebugUtilsPlugin {
    /// Settings. `None` means "read `debug_utils.ron`, or use the defaults".
    pub config: Option<config::DebugConfig>,
}

impl DebugUtilsPlugin {
    /// Run with settings from code rather than from a file.
    pub fn with(config: config::DebugConfig) -> Self {
        Self { config: Some(config) }
    }
}

impl Plugin for DebugUtilsPlugin {
    fn build(&self, app: &mut App) {
        let config = match self.config.clone() {
            Some(config) => config,
            None => match config::DebugConfig::read() {
                Ok(config) => config,
                Err(e) => {
                    // A broken settings file must not take the game down with
                    // it: say exactly where it is wrong and carry on.
                    error!("bevy_debug_utils: {e}");
                    config::DebugConfig::default()
                }
            },
        };
        let state = state::DebugState::from_config(&config);

        app.insert_resource(state)
            .init_resource::<state::DebugInput>()
            .init_resource::<source::DebugFrame>()
            .init_resource::<source::DebugCameras>()
            .init_resource::<source::DebugOverrides>();

        use source::DebugSystems::*;
        app.configure_sets(
            PostUpdate,
            // Bevy has already decided what is visible by the time we look.
            (Prepare, Collect, Resolve, Draw)
                .chain()
                .after(VisibilitySystems::MarkNewlyHiddenEntitiesInvisible)
                .run_if(ready),
        );
        app.add_systems(PostUpdate, clear_frame.in_set(Prepare));
        app.add_systems(Update, (state::keys, state::follow_state).chain().run_if(ready));

        #[cfg(feature = "cameras")]
        {
            app.init_resource::<cameras::Parked>();
            app.init_resource::<mesh_source::LodIndex>();
            let mut copies = cameras::ObserverCopies::default();
            look_components(&mut copies);
            app.insert_resource(copies);
            app.add_systems(
                Update,
                (cameras::sync, fly::fly.run_if(state::observer_has_input))
                    .chain()
                    .after(state::follow_state)
                    .run_if(ready),
            );
            app.add_systems(
                PostUpdate,
                (mesh_source::index_lods, mesh_source::apply_overrides, cameras::copy_visible)
                    .chain()
                    .after(VisibilitySystems::CheckVisibility)
                    .before(VisibilitySystems::MarkNewlyHiddenEntitiesInvisible)
                    .run_if(ready)
                    .run_if(state::debug_on),
            );
            app.add_systems(PostUpdate, cameras::read_cameras.in_set(Prepare).after(clear_frame));
            app.add_systems(PostUpdate, cameras::sync_ui.in_set(Draw));
            app.add_debug_source("bevy meshes", mesh_source::mesh_source);
            app.add_plugins(eye_ids::plugin);
        }

        #[cfg(feature = "overlays")]
        // Gizmo groups bring systems that need `Assets<GizmoAsset>`, so they go
        // in only where there is a gizmo plugin to answer for them: an app with
        // no renderer would otherwise fall over in `Last`.
        if app.is_plugin_added::<bevy::gizmos::GizmoPlugin>() {
            app.init_gizmo_group::<overlay::DebugGizmos>();
            app.init_gizmo_group::<overlay::GhostGizmos>();
            app.init_gizmo_group::<modes::BoneGizmos>();
            app.init_gizmo_group::<zones::ZoneGizmos>();
            app.init_resource::<modes::OurWireframes>();
            app.init_resource::<zones::DebugZones>();
            app.init_resource::<zones::CellsBuilt>();
            app.add_systems(Startup, (overlay::setup_gizmos, modes::setup_gizmos, zones::setup_gizmos));
            app.add_systems(PostUpdate, zones::clear_zones.in_set(Prepare).after(clear_frame));
            // The wireframe needs its own pipeline, and Bevy does not add it by
            // default. Adding it twice would be an error, so ask first.
            if !app.is_plugin_added::<bevy::pbr::wireframe::WireframePlugin>() {
                app.add_plugins(bevy::pbr::wireframe::WireframePlugin::default());
            }
            app.add_systems(
                PostUpdate,
                (
                    overlay::build_panels,
                    select::build,
                    select::select,
                    select::update,
                    overlay::draw_frustum,
                    overlay::draw_boxes,
                    overlay::update_stats,
                    overlay::update_legend,
                    overlay::update_help,
                    modes::skeleton,
                    zones::draw_zones,
                )
                    .chain()
                    .in_set(Draw)
                    .after(cameras::sync_ui)
                    .run_if(state::debug_on),
            );
            // These two leave something behind -- a `Wireframe` component, a
            // retained drawing -- so they must still run with the tool off, to
            // take it away again. Each is a cheap early return when idle.
            app.add_systems(PostUpdate, (modes::wireframe, zones::draw_cells).in_set(Draw));
            #[cfg(feature = "metrics")]
            app.add_systems(
                PostUpdate,
                (panel::build, panel::update).chain().in_set(Draw).after(overlay::update_help).run_if(state::debug_on),
            );
        } else {
            info!("bevy_debug_utils: no gizmo plugin, the overlay is off");
        }

        // The strip of frames is not part of the observer and must not wait
        // for it: a stutter is hunted while playing, and a second camera
        // changes the very frame somebody came to look at. Its own key, its
        // own place at the bottom of the window, no gizmos needed.
        #[cfg(all(feature = "overlays", feature = "metrics"))]
        {
            app.init_resource::<frames_panel::Cursor>();
            app.init_resource::<frames_panel::StripSize>();
            app.init_resource::<frames_panel::PanelFont>();
            app.add_systems(PostUpdate, (frames_panel::load_font, frames_panel::build, frames_panel::update).chain());
            app.add_systems(Update, frames_panel::walk);
        }

        #[cfg(feature = "metrics")]
        {
            // The metrics layer reaches into the render world, so it only goes
            // in when there is one. Its own settings come from our file unless
            // the game inserted them itself.
            if app.is_plugin_added::<bevy::render::RenderPlugin>() {
                // The settings type is engine-free, so it cannot be a Bevy
                // resource itself; the metrics layer wraps it.
                if !app.world().contains_resource::<metrics::DebugMetricsSettings>() {
                    app.insert_resource(metrics::DebugMetricsSettings(config.metrics.clone()));
                }
                app.add_plugins(metrics::MetricsPlugin);
            } else {
                info!("bevy_debug_utils: no render plugin, metrics are off");
            }
        }

        app.insert_resource(config);
    }
}

/// Run condition: the app really has what our systems ask for.
///
/// A headless app — `MinimalPlugins`, a dedicated server, a game's own test —
/// has no keyboard and no image assets, and a system that asks for a missing
/// resource takes the program down with it. So we check first and the tool
/// simply never wakes up.
pub fn ready(
    keys: Option<Res<ButtonInput<KeyCode>>>,
    images: Option<Res<Assets<Image>>>,
    meshes: Option<Res<Assets<Mesh>>>,
    time: Option<Res<Time<Virtual>>>,
    mut said: Local<bool>,
) -> bool {
    let ready = keys.is_some() && images.is_some() && meshes.is_some() && time.is_some();
    if !ready && !*said {
        *said = true;
        info!("bevy_debug_utils: no window, input or assets in this app; the tool stays asleep");
    }
    ready
}

/// Empty last frame's data before the sources speak.
fn clear_frame(mut frame: ResMut<source::DebugFrame>) {
    frame.clear();
}

/// The Bevy components that decide what a camera's picture looks like.
///
/// Without them the observer renders the same scene with none of the game's
/// exposure or tone curve, which in a game lit in real units comes out white or
/// black.
#[cfg(feature = "cameras")]
fn look_components(copies: &mut cameras::ObserverCopies) {
    use bevy::camera::{Exposure, Hdr};
    use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
    use bevy::light::{EnvironmentMapLight, ShadowFilteringMethod};
    use bevy::pbr::DistanceFog;
    use bevy::render::view::{ColorGrading, Msaa};

    copies.add::<Tonemapping>();
    copies.add::<DebandDither>();
    copies.add::<Exposure>();
    copies.add::<ColorGrading>();
    copies.add::<Msaa>();
    copies.add::<Hdr>();
    copies.add::<DistanceFog>();
    copies.add::<ShadowFilteringMethod>();
    copies.add::<EnvironmentMapLight>();
}

/// Adding your own sources, metrics, layers and look components.
pub trait DebugUtilsApp {
    /// Add a source of objects and verdicts.
    ///
    /// The system runs in [`DebugSystems::Collect`](source::DebugSystems) and
    /// only while the tool is on, so a game pays nothing for a source it is not
    /// looking at. Write into [`DebugFrame`](source::DebugFrame) with
    /// [`DebugFrame::source`](source::DebugFrame::source).
    fn add_debug_source<M>(&mut self, name: &str, system: impl IntoScheduleConfigs<ScheduleSystem, M>) -> &mut Self;

    /// Add a number of your own to the metrics panel and the report.
    ///
    /// The system returns the reading; the tool files it under `name` in
    /// `unit`, next to the frame time and the memory, with the same
    /// percentiles, graph and leak check.
    ///
    /// ```ignore
    /// app.add_debug_metric("splats.drawn", "count", |stats: Res<MyStats>| stats.drawn as f64);
    /// ```
    ///
    /// Without the `metrics` feature the system is not added at all.
    fn add_debug_metric<M, S: IntoSystem<(), f64, M>>(&mut self, name: &str, unit: &str, system: S) -> &mut Self;

    /// Add a drawing layer of your own: a system that draws gizmos or UI while
    /// the tool is on, switched by its own key.
    fn add_debug_layer<M>(
        &mut self,
        name: &str,
        key: KeyCode,
        system: impl IntoScheduleConfigs<ScheduleSystem, M>,
    ) -> &mut Self;

    /// Add a source of walkable zones: where the player may and may not stand.
    ///
    /// The system runs only while the zones layer is on, so a game pays nothing
    /// for a level's worth of cells it is not looking at. Write into
    /// [`DebugZones`](zones::DebugZones) with
    /// [`DebugZones::source`](zones::DebugZones::source).
    #[cfg(feature = "overlays")]
    fn add_debug_zones<M>(&mut self, name: &str, system: impl IntoScheduleConfigs<ScheduleSystem, M>) -> &mut Self;

    /// Copy one more component from the game's camera to the observer, so the
    /// observer's picture matches the game's.
    #[cfg(feature = "cameras")]
    fn copy_to_observer<T: Component + Clone>(&mut self) -> &mut Self;
}

impl DebugUtilsApp for App {
    fn add_debug_source<M>(&mut self, name: &str, system: impl IntoScheduleConfigs<ScheduleSystem, M>) -> &mut Self {
        debug!("bevy_debug_utils: source \"{name}\"");
        self.add_systems(PostUpdate, system.in_set(source::DebugSystems::Collect).run_if(source::debug_wanted))
    }

    #[cfg(feature = "metrics")]
    fn add_debug_metric<M, S: IntoSystem<(), f64, M>>(&mut self, name: &str, unit: &str, system: S) -> &mut Self {
        let (name, unit) = (name.to_owned(), unit.to_owned());
        let filed = IntoSystem::into_system(system).pipe(
            move |reading: In<f64>, metrics: Option<ResMut<metrics::DebugMetrics>>| {
                if let Some(mut metrics) = metrics {
                    metrics.push(&name, &unit, bevy_debug_utils_core::Group::Custom, *reading);
                }
            },
        );
        self.add_systems(PostUpdate, filed.in_set(source::DebugSystems::Collect).run_if(source::debug_wanted))
    }

    #[cfg(not(feature = "metrics"))]
    fn add_debug_metric<M, S: IntoSystem<(), f64, M>>(&mut self, name: &str, _unit: &str, _system: S) -> &mut Self {
        debug!("bevy_debug_utils: metric \"{name}\" ignored, the metrics feature is off");
        self
    }

    fn add_debug_layer<M>(
        &mut self,
        name: &str,
        key: KeyCode,
        system: impl IntoScheduleConfigs<ScheduleSystem, M>,
    ) -> &mut Self {
        debug!("bevy_debug_utils: layer \"{name}\" on {key:?}");
        self.init_resource::<state::DebugLayers>();
        self.world_mut().resource_mut::<state::DebugLayers>().add(name, key);
        let name = name.to_owned();
        self.add_systems(
            PostUpdate,
            system
                .in_set(source::DebugSystems::Draw)
                // A layer belongs to the tool: when the tool goes, so does it.
                .run_if(state::debug_on)
                .run_if(move |layers: Res<state::DebugLayers>| layers.on(&name)),
        )
    }

    #[cfg(feature = "overlays")]
    fn add_debug_zones<M>(&mut self, name: &str, system: impl IntoScheduleConfigs<ScheduleSystem, M>) -> &mut Self {
        debug!("bevy_debug_utils: zones \"{name}\"");
        self.add_systems(PostUpdate, system.in_set(source::DebugSystems::Collect).run_if(zones::zones_wanted))
    }

    #[cfg(feature = "cameras")]
    fn copy_to_observer<T: Component + Clone>(&mut self) -> &mut Self {
        self.init_resource::<cameras::ObserverCopies>();
        self.world_mut().resource_mut::<cameras::ObserverCopies>().add::<T>();
        self
    }
}
