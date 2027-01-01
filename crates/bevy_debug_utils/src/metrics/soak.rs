//! An automatic run: drive the game for a while, write the report, leave with
//! an exit code a script can read.
//!
//! A run of minutes that writes frame percentiles, memory with the GPU's
//! share, counters over time and any hangs, judged against written-down
//! budgets, failing with a non-zero code when one is breached. Minutes rather
//! than seconds because loading can creep past the warm-up and read as a leak
//! on a short run; five is the shortest run that can judge memory.
//!
//! What moves the camera is not this module's business. Add [`DebugSoak`] and
//! whatever autopilot the game has; the soak counts, judges and reports.

use std::path::{Path, PathBuf};

use bevy::prelude::*;
use bevy::render::renderer::{RenderAdapterInfo, RenderDevice};
use bevy_debug_utils_core::Report;

use super::{DebugMetrics, gpu, watchdog};

/// Insert this resource and the run judges itself after `seconds`.
///
/// ```no_run
/// # use bevy::prelude::*;
/// # use bevy_debug_utils::metrics::DebugSoak;
/// # let mut app = App::new();
/// app.insert_resource(DebugSoak { seconds: 300.0, label: "forest".into(), ..default() });
/// ```
#[derive(Resource, Debug, Clone)]
pub struct DebugSoak {
    /// How long to run before judging.
    pub seconds: f64,
    /// Name of the run, used in the report and in the file name.
    pub label: String,
    /// Write the report to `report_dir`.
    pub write: bool,
    /// Print the report to stdout when the run ends.
    pub print: bool,
    /// Leave the process when the run ends, with the report's exit code: 0
    /// everything met its budget, 1 a budget was breached, 2 something a
    /// budget asked for could not be measured.
    pub exit: bool,
}

impl Default for DebugSoak {
    fn default() -> Self {
        Self { seconds: 300.0, label: "soak".into(), write: true, print: true, exit: true }
    }
}

/// Watches the clock; when the run is up, judges it.
pub(super) fn drive(world: &mut World) {
    let Some(soak) = world.get_resource::<DebugSoak>().cloned() else {
        return;
    };
    let Some(metrics) = world.get_resource::<DebugMetrics>() else {
        return;
    };
    if f64::from(metrics.elapsed_secs()) < soak.seconds {
        return;
    }
    let report = finish(world, &soak.label);
    if soak.print {
        print!("{}", report.to_markdown());
    }
    if soak.write {
        let folder = world.get_resource::<DebugMetrics>().map(|m| m.settings().report_dir.clone()).unwrap_or_default();
        match write_report(&folder, &soak.label, &report) {
            Ok(paths) => info!("soak report written: {}", paths.join(", ")),
            Err(e) => error!("soak report not written: {e}"),
        }
        // Проценты говорят, что прогон рвало; кадры говорят, какой кадр и чем.
        // Поэтому отчёт прибора пишется тем же прогоном, а не отдельным.
        if let Some(frames) = world.get_resource::<super::instrument::DebugFrames>() {
            match frames.write_report() {
                Ok(paths) => {
                    info!(
                        "frame report written: {}",
                        paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ")
                    );
                }
                Err(e) => error!("frame report not written: {e}"),
            }
        }
    }
    let code = report.exit_code();
    if soak.exit {
        // A run that cannot vouch for itself must not leave a zero behind.
        std::process::exit(code);
    }
    world.remove_resource::<DebugSoak>();
}

/// Closes the run and builds its report: trends get their last second, hangs
/// are collected, budgets are judged.
pub fn finish(world: &mut World, label: &str) -> Report {
    let hangs = watchdog::hangs(world);
    let environment = {
        let adapter = world.get_resource::<RenderAdapterInfo>().cloned();
        let device = world.get_resource::<RenderDevice>().cloned();
        let mut windows = world.query::<&Window>();
        let surface = windows.iter(world).next().map(|w| (w.physical_width().max(1), w.physical_height().max(1)));
        gpu::environment(adapter.as_ref(), device.as_ref(), surface)
    };
    let Some(mut metrics) = world.get_resource_mut::<DebugMetrics>() else {
        return Report::new(label, environment);
    };
    metrics.flush();
    let mut report = metrics.report(label, environment);
    report.hangs = hangs;
    // Hangs arrive after the budgets were judged, so judge again with them.
    let budgets = metrics.settings().budgets.clone();
    budgets.judge(&mut report);
    report
}

/// Writes a report as JSON and as Markdown, and returns both paths.
///
/// The file name carries the label and the start of the run, so two runs of
/// the same scene sit next to each other and sort by time.
pub fn write_report(folder: &Path, label: &str, report: &Report) -> Result<Vec<String>, std::io::Error> {
    std::fs::create_dir_all(folder)?;
    let safe: String =
        label.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect();
    let stem = format!("{safe}-{}", report.started_unix);
    let json: PathBuf = folder.join(format!("{stem}.json"));
    let markdown: PathBuf = folder.join(format!("{stem}.md"));
    std::fs::write(&json, report.to_json())?;
    std::fs::write(&markdown, report.to_markdown())?;
    Ok(vec![json.display().to_string(), markdown.display().to_string()])
}

/// Reads a report back off disk, for a comparison.
pub fn read_report(path: &Path) -> Result<Report, std::io::Error> {
    let text = std::fs::read_to_string(path)?;
    Report::from_json(&text).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))
}
