//! Frame time, and where the CPU spent it: main world and render world apart.
//!
//! The two worlds run on different threads when pipelined rendering is on, so
//! adding them up is not the frame time and never was. They are reported
//! separately on purpose: a frame that is long because the main world is slow
//! and one that is long because the render world is slow want different fixes.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use bevy::prelude::*;
use bevy::render::{Render, RenderApp, RenderSystems};
use bevy_debug_utils_core::{Group, track};

use super::DebugMetrics;

/// Start of the main world's work this frame.
#[derive(Resource)]
pub(super) struct MainStart(Instant);

/// Nanoseconds the main world's schedules took, last frame.
#[derive(Resource)]
pub(super) struct MainElapsed(u64);

/// Nanoseconds the render world's schedule took, shared with the render app.
/// An atomic rather than a channel: a reading that arrives a frame late is
/// fine, a frame that waits on the renderer is not.
#[derive(Resource, Clone, Default)]
pub(super) struct RenderElapsed(Arc<AtomicU64>);

/// Start of the render schedule, kept in the render world.
#[derive(Resource)]
pub(super) struct RenderStart(Instant);

/// Adds the timing systems to both worlds.
pub(super) fn build(app: &mut App) {
    app.insert_resource(MainStart(Instant::now()));
    app.insert_resource(MainElapsed(0));
    app.add_systems(First, main_start);
    app.add_systems(Last, main_end.after(super::DebugMetricsSystems::Digest));

    // The shared counter exists only where there is a render world to fill it.
    // Inserting it regardless would leave the reading at zero for ever with no
    // way to tell "headless" from "not measured yet", and a row that never
    // says anything is worse than a row that says unknown.
    let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
        return;
    };
    let shared = RenderElapsed::default();
    render_app.insert_resource(shared.clone());
    render_app.insert_resource(RenderStart(Instant::now()));
    render_app.add_systems(
        Render,
        (render_begin.before(RenderSystems::ExtractCommands), render_finish.after(RenderSystems::PostCleanup)),
    );
    app.insert_resource(shared);
}

fn main_start(mut start: ResMut<MainStart>) {
    start.0 = Instant::now();
}

/// Measured at the very end of `Last`, after the metrics themselves, so the
/// tool's own cost is inside the number it reports. Anything else would be
/// flattering.
fn main_end(start: Res<MainStart>, mut elapsed: ResMut<MainElapsed>) {
    elapsed.0 = start.0.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
}

fn render_begin(mut start: ResMut<RenderStart>) {
    start.0 = Instant::now();
}

fn render_finish(start: Res<RenderStart>, elapsed: Res<RenderElapsed>) {
    let nanos = start.0.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
    elapsed.0.store(nanos, Ordering::Relaxed);
}

/// Wall clock between frames, and the two CPU numbers.
pub(super) fn collect(
    mut metrics: ResMut<DebugMetrics>,
    time: Res<Time<Real>>,
    main: Res<MainElapsed>,
    render: Option<Res<RenderElapsed>>,
) {
    let ms = |nanos: u64| nanos as f64 / 1e6;
    // Real time's delta is exactly frame to frame on the wall clock, which is
    // what a player feels; the sum of the two worlds is not.
    let frame = f64::from(time.delta_secs()) * 1000.0;
    // The very first frame has no previous one to measure against.
    if frame > 0.0 {
        metrics.push(track::FRAME, "ms", Group::Time, frame);
    }
    metrics.push(track::CPU_MAIN, "ms", Group::Time, ms(main.0));
    match render {
        Some(render) => {
            let nanos = render.0.load(Ordering::Relaxed);
            if nanos > 0 {
                metrics.push(track::CPU_RENDER, "ms", Group::Time, ms(nanos));
            }
        }
        // No render app at all: headless, and saying so beats a zero.
        None => metrics.mark_unknown(track::CPU_RENDER, "ms", Group::Time),
    }
}
