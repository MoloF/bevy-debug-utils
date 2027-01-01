//! Frame metrics, counters, leak hunting and run reports.
//!
//! What this answers that a frame counter does not:
//!
//! - where a frame went: main world, render world, and each GPU pass;
//! - whether anything is growing, and **which** series -- named down to the
//!   component path or the asset kind;
//! - whether a run met its budgets, with an exit code a script can read.
//!
//! Everything is read through one resource, [`DebugMetrics`]. The maths live
//! in `bevy_debug_utils_core`, which knows nothing about Bevy and is tested
//! without a GPU.
//!
//! # Honest numbers
//!
//! A reading this machine cannot take is unknown, never zero. GPU pass times
//! need `TIMESTAMP_QUERY`, which Bevy does not request by default -- see
//! [`gpu::request_timestamps`]. Process memory is read by asking the operating
//! system, with no extra crates, so where that is impossible it stays unknown
//! as well.
//!
//! # Cost
//!
//! Switched off, the plugin inserts no resource and adds no system, so it
//! costs nothing. Switched on it stays well under a fifth of a millisecond of
//! main-thread time a frame: the sweeps that cost anything -- archetypes,
//! assets, memory -- run once a second, and the memory probe runs on its own
//! thread.
//!
//! # Settings
//!
//! Insert a [`MetricsSettings`] resource before adding the plugin to change
//! anything; without one the defaults stand. The settings have a `.ron`
//! schema, so a game can keep them in a file.

pub mod counts;
pub mod frame;
pub mod gpu;
pub mod instrument;
pub mod memory;
pub mod soak;
pub mod watchdog;

#[cfg(test)]
mod tests;

use std::collections::HashMap;

use bevy::prelude::*;
use bevy::render::renderer::{RenderAdapterInfo, RenderDevice};
use bevy_debug_utils_core::{
    Environment, Group, Leak, MetricSummary, MetricsSettings, Report, Track, VERSION, scan, track,
};

pub use bevy_debug_utils_core::MetricsSettings as Settings;
pub use bevy_debug_utils_core::frames::{
    Blame, Event as FrameEvent, Frame, Frames, Lang, Pacing, Spike, Stages, Verdict,
};
pub use instrument::{DebugFrames, write_frames_report};
pub use soak::{DebugSoak, write_report};
pub use watchdog::DebugWatchdog;

/// The metrics settings as a Bevy resource.
///
/// The settings themselves live in `bevy_debug_utils_core`, which does not
/// depend on Bevy and therefore cannot derive `Resource`; that is the whole
/// point of the split, because it is what lets the maths be tested without a
/// GPU. So they travel in this wrapper. Insert one before adding the plugin:
///
/// ```no_run
/// # use bevy::prelude::*;
/// # use bevy_debug_utils::metrics::{DebugMetricsSettings, MetricsPlugin};
/// # use bevy_debug_utils_core::MetricsSettings;
/// # let mut app = App::new();
/// app.insert_resource(DebugMetricsSettings(MetricsSettings {
///     watchdog_secs: 10.0,
///     ..default()
/// }));
/// app.add_plugins(MetricsPlugin);
/// ```
#[derive(Resource, Debug, Clone, Default, Deref, DerefMut)]
pub struct DebugMetricsSettings(pub MetricsSettings);

impl From<MetricsSettings> for DebugMetricsSettings {
    fn from(settings: MetricsSettings) -> Self {
        Self(settings)
    }
}

/// Version of the tool, for a report's environment block.
pub const TOOL_VERSION: &str = VERSION;

// The marker lives in `source.rs`, outside this optional feature: the
// observer camera and the panels are spawned by modules that exist without
// `metrics`, and one marker on the same entities is the only way the two
// cannot drift apart.
pub use crate::source::DebugToolEntity;

/// Order of the metrics work inside a frame. A game's own metric systems go in
/// [`DebugMetricsSystems::Collect`] -- that is what `add_debug_metric` does.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DebugMetricsSystems {
    /// Readings are taken: frame time, memory, counters, GPU passes.
    Collect,
    /// Percentiles refreshed, leaks rescanned, reports written.
    Digest,
}

/// Collects frame times, memory and counters; hunts leaks; writes reports.
///
/// Settings come from a [`MetricsSettings`] resource when the app has one,
/// otherwise from the defaults.
#[derive(Default)]
pub struct MetricsPlugin;

impl Plugin for MetricsPlugin {
    fn build(&self, app: &mut App) {
        let settings =
            app.world().get_resource::<DebugMetricsSettings>().map(|wrapped| wrapped.0.clone()).unwrap_or_default();
        // Switched off means not present: a disabled metric must not cost even
        // the branch of a system that still runs every frame.
        if !settings.enabled {
            return;
        }
        app.insert_resource(DebugMetrics::new(settings.clone()));
        app.insert_resource(DebugMetricsSettings(settings));
        app.configure_sets(Last, (DebugMetricsSystems::Collect, DebugMetricsSystems::Digest).chain());
        app.add_systems(
            Last,
            (
                (frame::collect, memory::collect, counts::collect, gpu::collect).in_set(DebugMetricsSystems::Collect),
                (digest, soak::drive).chain().in_set(DebugMetricsSystems::Digest),
            ),
        );
        frame::build(app);
        instrument::build(app);
        watchdog::build(app);
    }

    fn finish(&self, app: &mut App) {
        gpu::finish(app);
    }
}

/// Every metric of this run, plus what was found in them.
///
/// Read-only for a game and for a drawer; only the collecting systems write.
/// Hand a drawer [`tracks`](Self::tracks) and it has everything a graph needs:
/// each [`Track`] carries a fine ring for the last few seconds and a coarse
/// one, a reading a second, for the whole run.
#[derive(Resource)]
pub struct DebugMetrics {
    tracks: Vec<Track>,
    index: HashMap<String, usize>,
    settings: MetricsSettings,
    started: std::time::Instant,
    /// When set, this stands in for the wall clock. A test drives a five
    /// minute run in a few milliseconds with it, and a replay of a recorded
    /// run uses it to place readings at the times they really happened.
    manual_secs: Option<f32>,
    frames: u64,
    since_refresh: u32,
    /// Seconds at the last leak scan.
    last_scan: f32,
    leaks: Vec<Leak>,
    notes: Vec<String>,
    /// A report was asked for, by a key or by the game.
    wanted_report: Option<String>,
}

impl DebugMetrics {
    fn new(settings: MetricsSettings) -> Self {
        Self {
            tracks: Vec::new(),
            index: HashMap::new(),
            settings,
            started: std::time::Instant::now(),
            manual_secs: None,
            frames: 0,
            since_refresh: 0,
            last_scan: f32::MIN,
            leaks: Vec::new(),
            notes: Vec::new(),
            wanted_report: None,
        }
    }

    /// Every track, in the order they were first measured.
    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    /// One track by name, for example `frame` or `memory.process`.
    pub fn track(&self, name: &str) -> Option<&Track> {
        self.index.get(name).map(|&at| &self.tracks[at])
    }

    /// Every track of one group, for a panel section.
    pub fn group(&self, group: Group) -> impl Iterator<Item = &Track> {
        self.tracks.iter().filter(move |t| t.group() == group)
    }

    /// What is growing, fastest first. Rescanned on the refresh cadence.
    ///
    /// Empty while [`warming_up`](Self::warming_up) is true: twenty seconds
    /// into a run the readings are the scene loading, and the honest trend
    /// through them is hundreds of megabytes a minute.
    pub fn leaks(&self) -> &[Leak] {
        &self.leaks
    }

    /// True while the run is too young to say anything about a trend. A panel
    /// should print "warming up" where the leak list would go, never a number
    /// and never the word leaking.
    pub fn warming_up(&self) -> bool {
        let judged = self.settings.leak.judge_from_secs * (1.0 / (1.0 - self.settings.leak.warmup_share).max(0.1));
        f64::from(self.elapsed_secs()) < judged
    }

    /// Seconds since the run began.
    pub fn elapsed_secs(&self) -> f32 {
        self.manual_secs.unwrap_or_else(|| self.started.elapsed().as_secs_f32())
    }

    /// Replaces the wall clock with a number the caller sets. Every reading
    /// taken afterwards is stamped with it, so a test or a replay can walk a
    /// run of minutes in moments. `None` gives the wall clock back.
    pub fn set_clock(&mut self, secs: Option<f32>) {
        self.manual_secs = secs;
    }

    /// Moves the stand-in clock forward. Does nothing on the wall clock.
    pub fn advance_clock(&mut self, secs: f32) {
        if let Some(now) = self.manual_secs {
            self.manual_secs = Some(now + secs);
        }
    }

    /// Frames counted since the run began.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// What the collector was told to do.
    pub fn settings(&self) -> &MetricsSettings {
        &self.settings
    }

    /// Lines worth reading before the numbers: a measurement that is not
    /// available, a feature that is off, a cap that was hit.
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// Adds a note, once. Repeating one warning every frame helps nobody.
    pub fn note(&mut self, note: impl Into<String>) {
        let note = note.into();
        if !self.notes.contains(&note) {
            self.notes.push(note);
        }
    }

    /// Asks for a report to be written at the end of this frame. Bind it to a
    /// key, or call it when something interesting happens.
    pub fn request_report(&mut self, label: impl Into<String>) {
        self.wanted_report = Some(label.into());
    }

    /// Adds a reading to a track, creating the track on its first reading.
    pub fn push(&mut self, name: &str, unit: &str, group: Group, value: f64) {
        let at = self.elapsed_secs();
        self.push_at(at, name, unit, group, value);
    }

    /// The same, stamped with a time the caller chooses. Times must not go
    /// backwards, or the trend is measured against the wrong span.
    ///
    /// A reading for a row that was marked unknown promotes it: the first GPU
    /// pass times and the first memory probe arrive a few frames into a run,
    /// and a row that could not recover would read "unknown" for the rest of
    /// it while the measurement worked perfectly well.
    pub fn push_at(&mut self, at: f32, name: &str, unit: &str, group: Group, value: f64) {
        let index = self.ensure(name, unit, group);
        if !self.tracks[index].known() {
            let (recent, history) = self.ring_sizes(name);
            self.tracks[index].becomes_known(recent, history);
        }
        if f64::from(at) < self.settings.settle_secs {
            self.tracks[index].push_history_only(at, value);
        } else {
            self.tracks[index].push(at, value);
        }
    }

    /// Marks a track as beyond this machine's reach, so the panel and the
    /// report show a dash in the right row instead of leaving the row out.
    pub fn mark_unknown(&mut self, name: &str, unit: &str, group: Group) {
        if self.index.contains_key(name) {
            return;
        }
        self.index.insert(name.to_owned(), self.tracks.len());
        self.tracks.push(Track::unknown(name, unit, group));
    }

    /// True when a track of this name already exists, measurable or not.
    pub fn has(&self, name: &str) -> bool {
        self.index.contains_key(name)
    }

    /// How many tracks start with `prefix`. Holds the per-component and
    /// per-asset families under their cap.
    pub fn count_with_prefix(&self, prefix: &str) -> usize {
        self.index.keys().filter(|name| name.starts_with(prefix)).count()
    }

    /// How long a track's two rings are. Per-item tracks keep a shorter
    /// history than the headline ones: a big game has hundreds of components,
    /// and a full-length ring for each would be the tool's own leak.
    fn ring_sizes(&self, name: &str) -> (usize, usize) {
        let per_item = name.starts_with(track::ENTITIES_COMPONENT_PREFIX)
            || name.starts_with(track::ASSETS_PREFIX)
            || name.starts_with(track::GPU_PASS_PREFIX);
        if per_item {
            (8, self.settings.component_history_seconds)
        } else {
            (self.settings.recent_samples, self.settings.history_samples())
        }
    }

    /// Index of a track, making it if needed.
    fn ensure(&mut self, name: &str, unit: &str, group: Group) -> usize {
        if let Some(&at) = self.index.get(name) {
            return at;
        }
        let (recent, history) = self.ring_sizes(name);
        let at = self.tracks.len();
        self.index.insert(name.to_owned(), at);
        self.tracks.push(Track::new(name, unit, group, recent, history));
        at
    }

    /// Everything this run came to, judged against its budgets.
    pub fn report(&self, label: impl Into<String>, environment: Environment) -> Report {
        let settings = &self.settings;
        let mut report = Report::new(label, environment);
        report.seconds = f64::from(self.elapsed_secs());
        report.frames = self.frames;
        report.metrics =
            self.tracks.iter().map(|t| MetricSummary::of(t, settings.warmup_share, settings.report_history)).collect();
        report.stutters = self.track(track::FRAME).map(|t| t.recent().stutters(settings.stutter_factor));
        report.leaks = self.leaks.clone();
        report.notes = self.notes.clone();
        if settings.settle_secs > 0.0 {
            report.notes.push(format!(
                "percentiles start after the first {:.0} s, which is loading; the trend and this report see every reading (settle_secs)",
                settings.settle_secs
            ));
        }
        settings.budgets.judge(&mut report);
        report
    }

    /// Closes every running second, so the last partial one reaches the trend.
    /// Called when a run ends, never mid-run.
    pub(crate) fn flush(&mut self) {
        for track in &mut self.tracks {
            track.flush();
            track.refresh();
        }
        let rules = self.settings.leak.clone();
        self.leaks = scan(self.tracks.iter(), &rules);
    }
}

/// Once a frame: refresh percentiles on a cadence, rescan for leaks, write a
/// report if one was asked for.
fn digest(
    mut metrics: ResMut<DebugMetrics>,
    adapter: Option<Res<RenderAdapterInfo>>,
    device: Option<Res<RenderDevice>>,
    windows: Query<&Window>,
) {
    metrics.frames += 1;
    metrics.since_refresh += 1;
    if metrics.since_refresh < metrics.settings.refresh_every_frames.max(1) {
        return;
    }
    metrics.since_refresh = 0;
    for track in &mut metrics.tracks {
        track.refresh();
    }
    // The trend only changes when the coarse ring does, which is once a
    // second; scanning more often is pure cost, and the scan is the one thing
    // here whose price grows with the number of tracks.
    let now = metrics.elapsed_secs();
    if now - metrics.last_scan >= 1.0 {
        metrics.last_scan = now;
        let rules = metrics.settings.leak.clone();
        metrics.leaks = scan(metrics.tracks.iter(), &rules);
    }
    if let Some(label) = metrics.wanted_report.take() {
        let surface = gpu::surface_of(&windows);
        let environment = gpu::environment(adapter.as_deref(), device.as_deref(), surface);
        let report = metrics.report(&label, environment);
        match write_report(&metrics.settings.report_dir, &label, &report) {
            Ok(paths) => info!("debug report written: {}", paths.join(", ")),
            Err(e) => error!("debug report not written: {e}"),
        }
    }
}

/// Records one reading of a game's own metric.
///
/// The public way in is `DebugUtilsApp::add_debug_metric`, in the crate root,
/// which pipes a system returning `f64` into this. One method, so there is no
/// question of which is the right one.
pub fn record_custom(metrics: &mut DebugMetrics, name: &str, unit: &str, value: f64) {
    metrics.push(name, unit, Group::Custom, value);
}
