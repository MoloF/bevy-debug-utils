//! GPU time per render pass, and what the machine is.
//!
//! # Two capabilities, not one
//!
//! Timing GPU work needs `TIMESTAMP_QUERY`, and Bevy enables it by itself:
//! under the default `WgpuSettingsPriority::Functionality` it asks the device
//! for everything the adapter supports (`bevy_render-0.19.0/src/renderer/mod.rs`,
//! `features = adapter.features()`), so a game normally needs no line at all.
//! [`request_timestamps`] exists for a game that has narrowed the priority.
//!
//! The capability that decides whether the numbers mean anything is a second
//! one, `TIMESTAMP_QUERY_INSIDE_PASSES`, and it cannot be forced: asking for a
//! feature the adapter lacks makes device creation fail outright.
//!
//! Bevy instruments its passes two ways. Small ones -- `upscaling`,
//! `clustering`, `msaa_writeback` -- use `time_span`, which writes timestamps
//! into the command encoder and needs only `INSIDE_ENCODERS`. The main ones --
//! the opaque 3D pass, the prepass, the deferred passes -- use `pass_span`,
//! which writes them inside the render pass and needs `INSIDE_PASSES`. Without
//! that, `DiagnosticsRecorder::write_timestamp` returns `None` and the pass is
//! **skipped in silence** (`bevy_render/src/diagnostic/internal.rs`,
//! `if is_inside_pass && !self.supports_timestamps_inside_passes`).
//!
//! On Metal the three are gated separately in wgpu-hal, and wgpu 30 split them
//! further than wgpu 29 did: `TIMESTAMP_QUERY` on `STAGE_BOUNDARIES`,
//! `INSIDE_ENCODERS` on **`ON_BLIT_ENCODER`** and `INSIDE_PASSES` on
//! `INSIDE_WGPU_PASSES` (`wgpu-hal-30.0.2/src/metal/adapter.rs`). In wgpu 29
//! the first two were set together from `STAGE_BOUNDARIES`, so having one meant
//! having the other; now an adapter may offer `TIMESTAMP_QUERY` alone. Plenty
//! of Apple GPUs have the first and not the third.
//!
//! So on those machines the passes that *can* be timed are the cheap ones, and
//! adding them up would report a frame's GPU time as a fraction of a
//! millisecond while the pass that does the work goes uncounted. That is the
//! wrong answer in the confident direction, so `gpu.total` is **unknown** there.
//!
//! # Why the timing is not even switched on there
//!
//! The timing itself is Bevy's `RenderDiagnosticsPlugin`, which wraps every
//! built-in pass. It makes a new query set whenever the GPU has not yet handed
//! back an old one, so a GPU that falls behind makes the pool grow. Metal gives a
//! process only so many (32, measured on an M4 Max), and the refusal is not an
//! error one can catch: wgpu reports the **device as lost** and Bevy quits the
//! game -- `Cannot allocate sample buffer`, then `Quitting the application due
//! to DeviceLost`.
//!
//! A debug tool that can take the game down for three rows reading `0.0 ms` is a
//! bad trade, so the plugin is switched on only where it can time the whole
//! frame. A game that adds `RenderDiagnosticsPlugin` itself has made its own
//! choice, and its rows are read as they come.

use bevy::diagnostic::{DiagnosticPath, DiagnosticsStore};
use bevy::prelude::*;
use bevy::render::diagnostic::RenderDiagnosticsPlugin;
use bevy::render::render_resource::WgpuFeatures;
use bevy::render::renderer::{RenderAdapterInfo, RenderDevice};
use bevy::render::settings::WgpuSettingsPriority;
use bevy::render::settings::{RenderCreation, WgpuSettings};
use bevy_debug_utils_core::{Environment, Group, track};

use super::{DebugMetrics, TOOL_VERSION};

/// Diagnostic paths of render passes start with this.
const RENDER_PREFIX: &str = "render/";
/// ... and GPU times end with this.
const GPU_SUFFIX: &str = "/elapsed_gpu";

/// What to tell a game whose adapter cannot time GPU work at all.
const NO_TIMESTAMPS: &str = "gpu pass times are unknown: this adapter gives no TIMESTAMP_QUERY, or no TIMESTAMP_QUERY_INSIDE_ENCODERS, and Bevy times nothing without both. Bevy enables whatever the adapter offers under the default priority; if your game narrows WgpuSettingsPriority, pass bevy_debug_utils::metrics::gpu::request_timestamps() to RenderPlugin to get it back. Neither the tool nor you should demand the features outright: a required feature the adapter lacks stops the device being created at all.";

/// Wgpu settings that ask for GPU timing explicitly.
///
/// Usually unnecessary: under the default priority Bevy already enables every
/// feature the adapter offers. Use it when the game narrows the priority and
/// still wants pass times.
///
/// It **requires nothing**. It asks for the full-functionality priority, under
/// which Bevy enables every feature the adapter offers, timestamps among them.
///
/// Demanding a feature is not an option here. A required feature the adapter
/// lacks makes device creation fail (`bevy_render/src/renderer/mod.rs`, the
/// `unwrap` on `request_device`), and a debug tool must never be the reason a
/// game refuses to start. `TIMESTAMP_QUERY_INSIDE_PASSES` is missing on many
/// Apple GPUs, and since wgpu 30 `TIMESTAMP_QUERY_INSIDE_ENCODERS` can be
/// missing there as well, because Metal gates it on `ON_BLIT_ENCODER` rather
/// than on the same flag as `TIMESTAMP_QUERY`.
///
/// Nor would asking for `TIMESTAMP_QUERY` alone help: Bevy's recorder checks
/// `supports_timestamps_inside_encoders` first and returns `None` for every
/// span without it (`bevy_render/src/diagnostic/internal.rs`,
/// `fn write_timestamp`). Timing needs **both**, and both are the adapter's to
/// give.
///
/// A game that must keep a narrower priority and still wants pass times has to
/// ask for `TIMESTAMP_QUERY | TIMESTAMP_QUERY_INSIDE_ENCODERS` itself, and only
/// after reading them off its own adapter.
pub fn request_timestamps() -> WgpuSettings {
    WgpuSettings { priority: WgpuSettingsPriority::Functionality, ..default() }
}

/// What the adapter can actually time, decided once the device exists.
#[derive(Resource, Debug, Clone, Copy)]
pub struct GpuTiming {
    /// The adapter can time GPU work at all.
    pub timestamps: bool,
    /// The adapter can write timestamps inside a render pass. Without this the
    /// main 3D passes are not measured and no sum over passes is a frame time.
    pub inside_passes: bool,
}

impl GpuTiming {
    /// Reads the two capabilities off the device.
    pub fn of(device: &RenderDevice) -> Self {
        let features = device.features();
        Self {
            timestamps: features.contains(WgpuFeatures::TIMESTAMP_QUERY),
            inside_passes: features.contains(WgpuFeatures::TIMESTAMP_QUERY_INSIDE_PASSES),
        }
    }

    /// Whether adding the measured passes up is a defensible whole.
    pub fn total_is_honest(self) -> bool {
        self.timestamps && self.inside_passes
    }
}

/// The same as a ready-made [`RenderCreation`].
pub fn timestamp_render_creation() -> RenderCreation {
    RenderCreation::Automatic(Box::new(request_timestamps()))
}

/// Whether to switch Bevy's render diagnostics on, given what the game asked
/// for, whether it already runs them itself, and what the adapter can time.
fn worth_switching_on(wanted: bool, already_on: bool, timing: Option<GpuTiming>) -> bool {
    wanted && !already_on && timing.is_some_and(GpuTiming::total_is_honest)
}

/// Once the device exists: records what it can time, switches the timing on
/// where that is safe and whole, and says so in the log where it is not. A run
/// that silently reports nothing is worse than one that explains itself.
///
/// Here and not in `build`, because the answer depends on the adapter, and
/// there is no adapter yet when plugins are built.
pub(super) fn finish(app: &mut App) {
    if !app.world().contains_resource::<DebugMetrics>() {
        return;
    }
    let timing = app.world().get_resource::<RenderDevice>().map(GpuTiming::of);
    if let Some(timing) = timing {
        app.insert_resource(timing);
    }
    let wanted = app.world().resource::<DebugMetrics>().settings().gpu_passes;
    if !wanted {
        return;
    }
    let already_on = app.is_plugin_added::<RenderDiagnosticsPlugin>();
    if worth_switching_on(wanted, already_on, timing) {
        app.init_resource::<DiagnosticsStore>();
        // By hand, because plugins can no longer be added at this point. Both
        // halves only insert resources and systems, as Bevy's own `finish` does.
        RenderDiagnosticsPlugin.build(app);
        RenderDiagnosticsPlugin.finish(app);
        return;
    }
    let note = match timing {
        Some(timing) if timing.total_is_honest() => return,
        Some(timing) if timing.timestamps && already_on => PARTIAL,
        Some(timing) if timing.timestamps => LEFT_OFF,
        _ => NO_TIMESTAMPS,
    };
    let mut metrics = app.world_mut().resource_mut::<DebugMetrics>();
    metrics.mark_unknown(track::GPU_TOTAL, "ms", Group::Time);
    metrics.note(note);
    warn!("{note}");
}

/// What to tell a game whose adapter times only the passes outside a render
/// pass -- most Apple GPUs -- when the game has not asked for those itself.
const LEFT_OFF: &str = "gpu.total is unknown and gpu pass times are left off: this adapter has no TIMESTAMP_QUERY_INSIDE_PASSES, so Bevy cannot time its main 3D passes (opaque, prepass, deferred), only a few cheap ones. Common on Apple GPUs. Timing those alone is not worth its price: when Metal runs out of counter buffers, wgpu loses the device and Bevy quits the game. To see them anyway, add bevy::render::diagnostic::RenderDiagnosticsPlugin to your app; its rows will show up here.";

/// The same adapter, but the game runs Bevy's render diagnostics itself.
const PARTIAL: &str = "gpu.total is unknown: this adapter has no TIMESTAMP_QUERY_INSIDE_PASSES, so Bevy's main 3D passes (opaque, prepass, deferred) are skipped in silence and only the passes timed outside a render pass are left. Their sum is not the frame's GPU time. The gpu.pass.* rows that are present are real. Common on Apple GPUs; the feature cannot be forced, because a required feature the adapter lacks stops the device being created at all.";

/// Reads every render pass Bevy timed this frame into its own track, and their
/// sum into `gpu.total` -- but only where that sum means something.
pub(super) fn collect(
    mut metrics: ResMut<DebugMetrics>,
    diagnostics: Option<Res<DiagnosticsStore>>,
    timing: Option<Res<GpuTiming>>,
) {
    if !metrics.settings().gpu_passes {
        return;
    }
    let Some(diagnostics) = diagnostics else {
        metrics.mark_unknown(track::GPU_TOTAL, "ms", Group::Time);
        return;
    };
    let passes: Vec<(String, f64)> = diagnostics
        .iter()
        .filter_map(|diagnostic| {
            let path = diagnostic.path().as_str();
            let pass = path.strip_prefix(RENDER_PREFIX)?.strip_suffix(GPU_SUFFIX)?;
            // Nested passes come through as `parent/child`; the slash would
            // read as a path separator in a report, so flatten it.
            Some((pass.replace('/', "."), diagnostic.value()?))
        })
        .collect();
    let mut total = 0.0;
    for (pass, ms) in &passes {
        total += ms;
        metrics.push(&format!("{}{pass}", track::GPU_PASS_PREFIX), "ms", Group::Time, *ms);
    }
    // A sum over passes is the frame's GPU time only when every pass could be
    // timed. Where the main ones are skipped it is a small number standing in
    // for a big one, which is worse than no number.
    let honest = timing.is_none_or(|t| t.total_is_honest());
    if !passes.is_empty() && honest {
        metrics.push(track::GPU_TOTAL, "ms", Group::Time, total);
    } else {
        metrics.mark_unknown(track::GPU_TOTAL, "ms", Group::Time);
    }
}

/// Sum of the GPU passes of the last frame, read straight from the
/// diagnostics. Handy for a game that wants the number without the tracks.
pub fn total_pass_ms(diagnostics: &DiagnosticsStore) -> Option<f64> {
    let mut total = None;
    for diagnostic in diagnostics.iter() {
        let path = diagnostic.path().as_str();
        if path.starts_with(RENDER_PREFIX)
            && path.ends_with(GPU_SUFFIX)
            && let Some(ms) = diagnostic.value()
        {
            *total.get_or_insert(0.0) += ms;
        }
    }
    total
}

/// One pass by name, milliseconds on the GPU.
pub fn pass_ms(diagnostics: &DiagnosticsStore, pass: &str) -> Option<f64> {
    let path = DiagnosticPath::new(format!("{RENDER_PREFIX}{pass}{GPU_SUFFIX}"));
    diagnostics.get(&path).and_then(bevy::diagnostic::Diagnostic::value)
}

/// What the report should say about the machine. Fields that cannot be found
/// out -- a headless run has no adapter at all -- stay `None`.
///
/// `surface` is the render surface in physical pixels; culling and level of
/// detail depend on it, so a report without it cannot be compared with another.
pub fn environment(
    adapter: Option<&RenderAdapterInfo>,
    device: Option<&RenderDevice>,
    surface: Option<(u32, u32)>,
) -> Environment {
    let mut environment = Environment::here(TOOL_VERSION);
    environment.engine_version = Some(format!("bevy {BEVY_VERSION}"));
    if let Some(adapter) = adapter {
        environment.gpu = Some(adapter.name.clone());
        environment.backend = Some(format!("{:?}", adapter.backend).to_lowercase());
    }
    if let Some(device) = device {
        let timing = GpuTiming::of(device);
        environment.gpu_timestamps = timing.timestamps;
        environment.gpu_timestamps_inside_passes = timing.inside_passes;
    }
    environment.surface = surface;
    environment
}

/// The primary window's size in physical pixels, if there is a window.
pub fn surface_of(windows: &Query<&Window>) -> Option<(u32, u32)> {
    windows.iter().next().map(|window| (window.physical_width().max(1), window.physical_height().max(1)))
}

/// Which Bevy this branch is built against. One branch of the repository per
/// Bevy release, so this is a constant; it is pinned in the manifest with `=`.
const BEVY_VERSION: &str = "0.20";

#[cfg(test)]
mod tests {
    use super::*;

    /// The failure this prevents: on an adapter that times `upscaling` and
    /// `clustering` but not the opaque pass, adding the two up gives a tenth
    /// of a millisecond and calls it the frame's GPU time, while the pass that
    /// does the work goes uncounted. Small, confident and wrong.
    #[test]
    fn a_sum_over_passes_is_only_offered_when_every_pass_could_be_timed() {
        let whole = GpuTiming { timestamps: true, inside_passes: true };
        assert!(whole.total_is_honest());

        let partial = GpuTiming { timestamps: true, inside_passes: false };
        assert!(!partial.total_is_honest(), "the main passes are missing from this sum");

        let none = GpuTiming { timestamps: false, inside_passes: false };
        assert!(!none.total_is_honest());
    }

    /// The failure this prevents: Metal refusing one more counter buffer, which
    /// wgpu reports as a lost device and Bevy answers by quitting the game.
    #[test]
    fn timing_is_switched_on_only_where_it_times_the_whole_frame() {
        let whole = Some(GpuTiming { timestamps: true, inside_passes: true });
        let partial = Some(GpuTiming { timestamps: true, inside_passes: false });
        assert!(worth_switching_on(true, false, whole));
        assert!(!worth_switching_on(true, false, partial), "three cheap rows are not worth a crash");
        assert!(!worth_switching_on(true, false, None), "no renderer, nothing to time");
        assert!(!worth_switching_on(false, false, whole), "the settings said no");
        assert!(!worth_switching_on(true, true, whole), "the game already runs it; twice would count twice");
    }

    /// Asking for a required feature the adapter lacks stops the device being
    /// created, and plenty of Apple GPUs lack this one. A debug tool must
    /// never be the reason a game refuses to start.
    #[test]
    fn the_helper_never_forces_the_capability_that_cannot_be_forced() {
        let asked = request_timestamps().features;
        // Not one of the three is demanded: a required feature the adapter
        // lacks stops the device being created, and the game with it. The
        // priority is what asks for them, and it asks for whatever is there.
        assert!(!asked.contains(WgpuFeatures::TIMESTAMP_QUERY));
        assert!(!asked.contains(WgpuFeatures::TIMESTAMP_QUERY_INSIDE_PASSES));
        assert!(!asked.contains(WgpuFeatures::TIMESTAMP_QUERY_INSIDE_ENCODERS));
        assert!(matches!(request_timestamps().priority, WgpuSettingsPriority::Functionality));
    }

    #[test]
    fn the_note_names_what_is_wrong_and_what_is_still_true() {
        assert!(PARTIAL.contains("TIMESTAMP_QUERY_INSIDE_PASSES"));
        assert!(PARTIAL.contains("Apple"), "the common case is worth naming");
        assert!(PARTIAL.contains("are real"), "the measured rows must not be doubted too");
        assert!(LEFT_OFF.contains("RenderDiagnosticsPlugin"), "how to get the rows anyway");
        assert!(NO_TIMESTAMPS.contains("TIMESTAMP_QUERY"));
    }
}
