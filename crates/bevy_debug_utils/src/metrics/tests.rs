//! Headless tests: no window, no GPU.
//!
//! The leak tests plant a leak on purpose and insist the tool names it, and
//! the clean run insists it says nothing. Both matter: a hunter that cries
//! every run is worse than none, because its findings stop being read.

use bevy::asset::AssetPlugin;
use bevy::prelude::*;
use bevy_debug_utils_core::{Group, LeakRules, MetricsSettings, track};

use super::{DebugMetrics, DebugMetricsSettings, MetricsPlugin, record_custom};

/// A component planted to be leaked.
#[derive(Component)]
struct Leaky;

/// Handles the game forgets to let go of. A dropped handle releases its asset
/// on the next cleanup, so holding them is what an asset leak actually is.
#[derive(Resource, Default)]
struct Kept(Vec<Handle<Mesh>>);

/// Settings for a test: no threads, no wall clock, counters every second.
fn test_settings() -> MetricsSettings {
    MetricsSettings {
        watchdog_secs: 0.0,
        memory: false,
        gpu_passes: false,
        refresh_every_frames: 1,
        // These tests drive a stand-in clock; a settle window would swallow
        // the short runs whole. The settle rule has its own test in core.
        settle_secs: 0.0,
        counts_every_secs: 1.0,
        component_floor_entities: 1,
        leak: LeakRules { count_per_min: 10.0, ..default() },
        ..default()
    }
}

/// An app with the metrics plugin and nothing that needs a screen.
fn harness(settings: MetricsSettings) -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()));
    app.init_asset::<Mesh>();
    app.insert_resource(DebugMetricsSettings(settings));
    app.add_plugins(MetricsPlugin);
    app
}

/// Runs `ticks` frames, each one a second later than the last on the stand-in
/// clock, so a run of minutes takes milliseconds.
fn run(app: &mut App, ticks: u32, mut each: impl FnMut(&mut App, u32)) {
    if let Some(mut metrics) = app.world_mut().get_resource_mut::<DebugMetrics>() {
        metrics.set_clock(Some(0.0));
    }
    for tick in 0..ticks {
        each(app, tick);
        app.update();
        if let Some(mut metrics) = app.world_mut().get_resource_mut::<DebugMetrics>() {
            metrics.advance_clock(1.0);
        }
    }
    if let Some(mut metrics) = app.world_mut().get_resource_mut::<DebugMetrics>() {
        metrics.flush();
    }
}

#[test]
fn switched_off_the_plugin_leaves_no_trace() {
    let app = harness(MetricsSettings { enabled: false, ..test_settings() });
    assert!(app.world().get_resource::<DebugMetrics>().is_none(), "a disabled metric must not even exist");
}

#[test]
fn a_plain_run_fills_the_frame_and_entity_tracks() {
    let mut app = harness(test_settings());
    run(&mut app, 30, |_, _| {});
    let metrics = app.world().resource::<DebugMetrics>();
    let frame = metrics.track(track::FRAME).expect("a frame track");
    assert!(frame.known());
    assert!(frame.recent().len() > 10, "{} readings", frame.recent().len());
    assert!(frame.stats().expect("refreshed").p50 >= 0.0);
    assert!(metrics.track(track::ENTITIES).is_some());
    assert!(metrics.track(track::CPU_MAIN).expect("main world").latest().is_some());
    assert_eq!(metrics.frames(), 30);
}

#[test]
fn a_headless_run_calls_the_render_world_unknown_not_zero() {
    let mut app = harness(test_settings());
    run(&mut app, 5, |_, _| {});
    let metrics = app.world().resource::<DebugMetrics>();
    let render = metrics.track(track::CPU_RENDER).expect("a row, even with no renderer");
    assert!(!render.known(), "there is no render world here, so it cannot be timed");
    assert_eq!(render.latest(), None);
}

#[test]
fn a_planted_entity_leak_is_found_and_named_by_its_component() {
    let mut app = harness(test_settings());
    run(&mut app, 400, |app, _| {
        app.world_mut().spawn((Leaky, Transform::default()));
        app.world_mut().spawn((Leaky, Transform::default()));
    });
    let metrics = app.world().resource::<DebugMetrics>();
    // Diagnose in order: readings, then trend, then verdict. A bare "nothing
    // found" would not say which of the three broke.
    let whole = metrics.track(track::ENTITIES).expect("an entity count");
    assert!(
        whole.history().len() > 200,
        "the trend needs a reading a second: history has {} over {:.0} s",
        whole.history().len(),
        whole.history().span_secs()
    );
    let per_min = whole.slope_per_min(1.0 / 3.0).expect("a trend over 400 readings");
    assert!((per_min - 120.0).abs() < 5.0, "two a second is 120 a minute, got {per_min}");
    let leaks = metrics.leaks();
    assert!(!leaks.is_empty(), "two entities a second for 400 s and nothing found");

    // Naming the component is the point of the whole exercise, and it needs
    // Bevy's `debug` feature. Where that feature is off the rows cannot be
    // labelled -- then the tool owes the reader a note saying why, because a
    // row that quietly vanishes reads as "nothing is growing".
    let named = leaks.iter().find(|leak| leak.series.contains("Leaky"));
    match named {
        Some(leak) => {
            assert!((leak.per_min - 120.0).abs() < 5.0, "{}", leak.per_min);
            assert!(leak.summary().contains("Leaky"), "{}", leak.summary());
        }
        None => assert!(
            metrics.notes().iter().any(|note| note.contains("strips component names")),
            "no component named and no note explaining why; notes: {:?}",
            metrics.notes()
        ),
    }
    // The total has to be caught as well, not only the component.
    assert!(leaks.iter().any(|leak| leak.series == track::ENTITIES), "{leaks:#?}");
}

/// The tool's own entities must not be counted as the game's, or its panel
/// grows and the game is blamed.
#[test]
fn the_tools_own_entities_are_counted_apart() {
    use super::DebugToolEntity;
    let mut app = harness(test_settings());
    app.world_mut().spawn_batch((0..10).map(|_| (Leaky, Transform::default())));
    run(&mut app, 100, |app, tick| {
        // The tool's panel grows; the game's scene does not.
        if tick % 2 == 0 {
            app.world_mut().spawn((DebugToolEntity, Transform::default()));
        }
    });
    let metrics = app.world().resource::<DebugMetrics>();
    let tool = metrics.track(track::TOOL_ENTITIES).expect("a row for the tool");
    assert!(tool.latest().unwrap_or(0.0) >= 50.0, "{:?}", tool.latest());
    // The game's count must not have moved with the tool's panel.
    let game = metrics.track(track::ENTITIES).expect("a row for the game");
    let points = game.history().to_vec();
    let (first, last) = (points.first().map_or(0.0, |p| p.1), points.last().map_or(0.0, |p| p.1));
    assert!((last - first).abs() < 1.0, "the game's count moved from {first} to {last}");
    assert!(
        !metrics.leaks().iter().any(|leak| leak.series == track::ENTITIES),
        "the tool's own panel must never be reported as the game leaking: {:#?}",
        metrics.leaks()
    );
}

#[test]
fn a_planted_asset_leak_is_found_and_named_by_its_kind() {
    let mut app = harness(test_settings());
    app.init_resource::<Kept>();
    run(&mut app, 400, |app, _| {
        let handle = app.world_mut().resource_mut::<Assets<Mesh>>().add(Mesh::new(
            bevy::render::render_resource::PrimitiveTopology::TriangleList,
            bevy::asset::RenderAssetUsages::default(),
        ));
        app.world_mut().resource_mut::<Kept>().0.push(handle);
    });
    let metrics = app.world().resource::<DebugMetrics>();
    let leak = metrics
        .leaks()
        .iter()
        .find(|leak| leak.series == format!("{}mesh", track::ASSETS_PREFIX))
        .unwrap_or_else(|| panic!("the asset kind must be named; found {:#?}", metrics.leaks()));
    assert!((leak.per_min - 60.0).abs() < 3.0, "{}", leak.per_min);
}

#[test]
fn a_clean_run_raises_no_false_alarm() {
    let mut app = harness(test_settings());
    // A steady scene: entities come and go, the count does not climb.
    app.world_mut().spawn_batch((0..500).map(|_| (Leaky, Transform::default())));
    run(&mut app, 400, |app, tick| {
        if tick % 2 == 0 {
            if let Some(entity) = app.world_mut().query_filtered::<Entity, With<Leaky>>().iter(app.world()).next() {
                app.world_mut().despawn(entity);
            }
            app.world_mut().spawn((Leaky, Transform::default()));
        }
    });
    let metrics = app.world().resource::<DebugMetrics>();
    assert!(metrics.leaks().is_empty(), "a steady run must be quiet: {:#?}", metrics.leaks());
}

/// The crate root's `add_debug_metric` pipes a system returning `f64` into
/// `record_custom`; this checks the landing, which is the part that is ours.
#[test]
fn a_games_own_metric_lands_in_the_panel_and_the_report() {
    fn leaky_count(query: Query<(), With<Leaky>>, metrics: Option<ResMut<DebugMetrics>>) {
        if let Some(mut metrics) = metrics {
            record_custom(&mut metrics, "leaky", "count", query.iter().count() as f64);
        }
    }
    let mut app = harness(test_settings());
    app.add_systems(Last, leaky_count.in_set(super::DebugMetricsSystems::Collect));
    run(&mut app, 20, |app, _| {
        app.world_mut().spawn((Leaky, Transform::default()));
    });
    let metrics = app.world().resource::<DebugMetrics>();
    let own = metrics.track("leaky").expect("the game's own metric");
    assert_eq!(own.group(), Group::Custom);
    assert_eq!(own.unit(), "count");
    assert_eq!(own.latest(), Some(20.0));
    let report = metrics.report("test", bevy_debug_utils_core::Environment::here("test"));
    assert!(report.metric("leaky").is_some(), "it has to reach the report too");
}

#[test]
fn a_report_judges_its_budgets_and_says_what_it_could_not_measure() {
    let mut settings = test_settings();
    settings.budgets.frame_p99_ms = Some(1000.0);
    settings.budgets.memory_mb = Some(4000.0);
    settings.budgets.memory_mb_per_min = None;
    let mut app = harness(settings);
    run(&mut app, 30, |_, _| {});
    let metrics = app.world().resource::<DebugMetrics>();
    let report = metrics.report("test", bevy_debug_utils_core::Environment::here("test"));
    let frame = report.checks.iter().find(|c| c.name == "frame p99").expect("a frame check");
    assert_eq!(frame.outcome, bevy_debug_utils_core::Outcome::Pass);
    let memory = report.checks.iter().find(|c| c.name == "peak memory").expect("a memory check");
    assert_eq!(
        memory.outcome,
        bevy_debug_utils_core::Outcome::Unmeasured,
        "memory is off in this run, and a budget that asked for it must not pass"
    );
    assert_eq!(report.exit_code(), 2, "cannot judge is not a pass");
    assert!(report.to_markdown().contains("frame p99"));
}

#[test]
fn switching_the_plugin_on_and_off_a_hundred_times_does_not_pile_up() {
    // The tool must survive what a person does to it with a key, and the
    // thing most likely to leak in a leak hunter is the hunter.
    for _ in 0..100 {
        let mut app = harness(test_settings());
        run(&mut app, 3, |_, _| {});
        drop(app);
    }
}

#[test]
fn an_empty_scene_and_no_assets_do_not_panic() {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins);
    app.insert_resource(DebugMetricsSettings(test_settings()));
    app.add_plugins(MetricsPlugin);
    run(&mut app, 5, |_, _| {});
    let metrics = app.world().resource::<DebugMetrics>();
    // Bevy spawns entities of its own, so the count is small, not zero.
    let alive = metrics
        .track(track::ENTITIES)
        .and_then(bevy_debug_utils_core::Track::latest)
        .expect("a count, even on an empty scene");
    assert!(alive < 1000.0, "an empty scene should not hold {alive} entities");
    // No asset collections at all: the estimate must be unknown, not zero.
    let estimate = metrics.track(track::VRAM_ESTIMATE).expect("a row");
    assert!(!estimate.known());
}

/// Does asking the operating system for memory jolt a frame?
///
/// On macOS and Windows the probe is a subprocess, which is why it runs on its
/// own thread -- but a subprocess still competes for the CPU, and the question
/// is whether that shows up as a long frame. Two runs per variant, because one
/// run catches randomness rather than a cause.
///
/// Ignored by default: it takes about a minute and wants a quiet machine. Run
/// it with `-- --ignored --nocapture memory_probe_cost`.
#[test]
#[ignore = "takes about a minute and needs a quiet machine"]
fn memory_probe_cost() {
    use bevy_debug_utils_core::Stats;

    /// Frames per run. 900 at a 60 Hz target is fifteen seconds, long enough
    /// for fifteen probes at the default step.
    const FRAMES: u32 = 900;
    const TARGET: std::time::Duration = std::time::Duration::from_micros(16_667);

    fn one_run(memory: bool, every_secs: f64) -> Stats {
        let mut app = harness(MetricsSettings { memory, memory_every_secs: every_secs, ..test_settings() });
        app.world_mut().spawn_batch((0..5000).map(|_| (Leaky, Transform::default())));
        for _ in 0..60 {
            app.update();
        }
        let mut frames = Vec::with_capacity(FRAMES as usize);
        for _ in 0..FRAMES {
            let started = std::time::Instant::now();
            app.update();
            let spent = started.elapsed();
            frames.push(spent.as_secs_f64() * 1000.0);
            // Hold a steady rate, or the probe never lands inside a frame.
            if let Some(left) = TARGET.checked_sub(spent) {
                std::thread::sleep(left);
            }
        }
        Stats::of(&frames)
    }

    let mut worst_with: f64 = 0.0;
    let mut worst_without: f64 = 0.0;
    for run in 1..=2 {
        let without = one_run(false, 1.0);
        let with = one_run(true, 1.0);
        println!(
            "run {run}: memory off  p50 {:.3} p95 {:.3} p99 {:.3} worst {:.3} ms",
            without.p50, without.p95, without.p99, without.worst
        );
        println!(
            "run {run}: memory on   p50 {:.3} p95 {:.3} p99 {:.3} worst {:.3} ms",
            with.p50, with.p95, with.p99, with.worst
        );
        worst_with = worst_with.max(with.p99);
        worst_without = worst_without.max(without.p99);
    }
    println!(
        "memory probe cost at p99, worst of two runs each: {:+.3} ms ({} -> {})",
        worst_with - worst_without,
        worst_without,
        worst_with
    );
    // Half a millisecond at p99 would be a third of a frame, which is a jolt
    // worth hearing about rather than a measurement error.
    assert!(
        worst_with - worst_without < 0.5,
        "the memory probe added {:.3} ms at p99; raise memory_every_secs",
        worst_with - worst_without
    );
}

/// The tool must not be the leak.
///
/// Five real minutes with everything on -- memory probe, counters, leak scan
/// -- and the tool's own memory has to come out flat. A ring of readings is
/// constant memory by construction and there is a unit test for that, but
/// construction is not evidence: the tracks themselves, the per-component map
/// and the notes all grow if something is wrong, and only a real run of the
/// length the tool advertises can say.
///
/// Ignored by default: it takes five minutes. Run it with
/// `-- --ignored --nocapture the_tool_does_not_leak_over_five_minutes`.
#[test]
#[ignore = "takes five minutes by design"]
fn the_tool_does_not_leak_over_five_minutes() {
    use bevy_debug_utils_core::Group;

    const SECONDS: f64 = 330.0;
    let mut app = harness(MetricsSettings {
        // Everything on, including the probe that costs a subprocess.
        memory: true,
        memory_every_secs: 1.0,
        counts_every_secs: 1.0,
        ..test_settings()
    });
    app.world_mut().spawn_batch((0..5000).map(|_| (Leaky, Transform::default())));

    let started = std::time::Instant::now();
    let mut frames = 0u64;
    while started.elapsed().as_secs_f64() < SECONDS {
        app.update();
        frames += 1;
        // A real frame rate, or the probe never lands between frames.
        std::thread::sleep(std::time::Duration::from_micros(16_667));
    }
    let mut metrics = app.world_mut().resource_mut::<DebugMetrics>();
    metrics.flush();

    let memory = metrics.track(track::MEMORY).expect("a memory row");
    assert!(memory.known(), "this test only means something where memory can be read");
    let per_min = memory.slope_per_min(1.0 / 3.0).expect("five minutes of readings");
    let (first, last) =
        (memory.history().after_warmup(1.0 / 3.0).first().map(|p| p.1).unwrap_or(0.0), memory.latest().unwrap_or(0.0));
    println!(
        "{frames} frames over {:.0} s, {} tracks, {} notes, memory {first:.0} -> {last:.0} MB, trend {per_min:+.3} MB/min",
        started.elapsed().as_secs_f64(),
        metrics.tracks().len(),
        metrics.notes().len()
    );
    // Half a megabyte a minute is 30 MB an hour: not flat, and worth finding.
    assert!(per_min < 0.5, "the tool's own memory grows {per_min:+.3} MB/min");
    // Nothing of ours may grow without bound either.
    assert!(metrics.tracks().len() < 200, "{} tracks", metrics.tracks().len());
    assert!(metrics.notes().len() < 20, "{:?}", metrics.notes());
    assert!(
        metrics.group(Group::Counts).all(|t| t.history().len() <= t.history().capacity()),
        "a ring must never hold more than its capacity"
    );
}

/// A frame of metrics must cost less than a fifth of a millisecond. The bound
/// here is looser, because a test machine under load is not a bench; the point
/// is to catch an order of magnitude, and the real number is printed.
#[test]
fn collecting_metrics_costs_little() {
    let mut app = harness(MetricsSettings {
        // The honest worst case: counters every frame, not once a second.
        counts_every_secs: 0.0,
        ..test_settings()
    });
    app.world_mut().spawn_batch((0..5000).map(|_| (Leaky, Transform::default())));
    for _ in 0..20 {
        app.update();
    }
    let started = std::time::Instant::now();
    const FRAMES: u32 = 200;
    for _ in 0..FRAMES {
        app.update();
    }
    let per_frame = started.elapsed().as_secs_f64() * 1000.0 / f64::from(FRAMES);
    println!("whole frame with metrics on, 5000 entities: {per_frame:.3} ms");
    assert!(per_frame < 5.0, "a frame of a bare app with metrics took {per_frame:.3} ms");
}
