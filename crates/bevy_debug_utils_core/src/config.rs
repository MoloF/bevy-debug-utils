//! Metrics settings, read from a `.ron` file.
//!
//! Every field has a default, so a file may name only what it changes, and an
//! unknown field is an error rather than a shrug: a typo that silently did
//! nothing would be worse than a message. The message names the file, the line
//! and the column.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::compare::Noise;
use crate::leak::LeakRules;
use crate::report::{Check, Limit, Report, track};

/// What the metrics layer collects and how it judges a run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct MetricsSettings {
    /// Collect at all. Off, and no resource is created: a disabled metric
    /// costs nothing, not a branch in a system that still runs.
    pub enabled: bool,
    /// Readings kept in the fine ring, which feeds the graph and the
    /// percentiles. 512 is about nine seconds at 60 Hz.
    pub recent_samples: usize,
    /// Seconds kept in the coarse ring, a reading a second, which feeds the
    /// trend. 1800 is half an hour.
    pub history_seconds: usize,
    /// Sort the fine ring for percentiles every this many frames. Sorting is
    /// the only cost here that grows with the ring, and nobody reads a panel
    /// 60 times a second.
    pub refresh_every_frames: u32,
    /// Seconds at the start of a run whose readings go to the trend but not to
    /// the percentiles.
    ///
    /// A frame during loading means something different from a frame during
    /// play: building shader pipelines takes seconds, and one 32-second frame
    /// in a short run makes p99 read 32 000 ms -- true of the window and
    /// useless as an answer to "how is it running". The trend and the report
    /// still see every reading, so nothing is hidden; only the percentiles
    /// start once the run has settled. Zero keeps everything.
    pub settle_secs: f64,
    /// A frame this many times the median counts as a stutter.
    pub stutter_factor: f64,
    /// Share of a run cut off the front before any trend is judged.
    pub warmup_share: f64,
    /// Measure process memory. Costs a subprocess on macOS, a file read on
    /// Linux, so it happens once a second, not once a frame.
    pub memory: bool,
    /// Seconds between memory readings.
    pub memory_every_secs: f64,
    /// Keep the last frames whole, stage by stage, with what each one was
    /// doing: the frame instrument. Off, none of its systems are added.
    pub frames: bool,
    /// How many frames it keeps for the panel. Spikes and frame lengths are
    /// kept for the whole run regardless.
    pub frames_kept: usize,
    /// Time the GPU passes with Bevy's render diagnostics, on adapters that can
    /// time all of them. Elsewhere the times stay unknown and the log says why.
    pub gpu_passes: bool,
    /// Count entities per component, which is what names a leak. Costs a walk
    /// of the archetypes, so it happens on `counts_every_secs`.
    pub entities_by_component: bool,
    /// Count assets by kind.
    pub assets: bool,
    /// Estimate texture and mesh bytes on the GPU.
    pub gpu_memory_estimate: bool,
    /// Seconds between counter sweeps: entities, assets, lights, triangles.
    pub counts_every_secs: f64,
    /// Keep no more than this many per-component tracks. A big game has
    /// hundreds of components, and a ring for each would be the tool's own
    /// leak; past the cap, new components are counted in the total only and a
    /// note says so.
    pub most_component_tracks: usize,
    /// A component is only given a track once this many entities carry it.
    /// Below that the noise outweighs the answer.
    pub component_floor_entities: usize,
    /// Seconds of history kept per component, asset kind and GPU pass. Shorter
    /// than the headline tracks, because there are many of them.
    pub component_history_seconds: usize,
    /// Seconds with no finished frame before the watchdog fires. Zero is off.
    pub watchdog_secs: f64,
    /// The same, for the stretch before any frame has finished. Loading a
    /// scene and building shader pipelines honestly takes tens of seconds on a
    /// cold start, so this is much longer: judged by `watchdog_secs` a slow
    /// first run would be called a hang every time, and taking a stack --
    /// which slows the process further -- would land in the middle of the
    /// loading it was meant to be watching. Never shorter than
    /// `watchdog_secs`.
    pub watchdog_first_frame_secs: f64,
    /// Where reports are written. Relative paths are relative to the working
    /// directory.
    pub report_dir: PathBuf,
    /// Write the coarse history into the report too. Off by default: it makes
    /// the file many times larger and only a grapher wants it.
    pub report_history: bool,
    /// What the run must meet.
    pub budgets: Budgets,
    /// When a series counts as leaking.
    pub leak: LeakRules,
    /// How far two runs may differ before it means anything.
    pub noise: Noise,
}

impl Default for MetricsSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            recent_samples: 512,
            history_seconds: 1800,
            refresh_every_frames: 15,
            settle_secs: 3.0,
            stutter_factor: 2.0,
            warmup_share: 1.0 / 3.0,
            memory: true,
            memory_every_secs: 1.0,
            frames: true,
            frames_kept: 600,
            gpu_passes: true,
            entities_by_component: true,
            assets: true,
            gpu_memory_estimate: true,
            counts_every_secs: 1.0,
            most_component_tracks: 64,
            component_floor_entities: 8,
            component_history_seconds: 600,
            watchdog_secs: 5.0,
            watchdog_first_frame_secs: 60.0,
            report_dir: PathBuf::from("target/debug-utils"),
            report_history: false,
            budgets: Budgets::default(),
            leak: LeakRules::default(),
            noise: Noise::default(),
        }
    }
}

impl MetricsSettings {
    /// Reads settings from a `.ron` file. A missing file is not an error:
    /// the defaults stand, and the caller is told so by `false`.
    pub fn load(path: impl AsRef<Path>) -> Result<(Self, bool), SettingsError> {
        let path = path.as_ref();
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text, path).map(|settings| (settings, true)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((Self::default(), false)),
            Err(e) => Err(SettingsError { path: path.to_path_buf(), line: 0, column: 0, message: e.to_string() }),
        }
    }

    /// Reads settings out of text. `path` only shapes the message.
    pub fn parse(text: &str, path: impl AsRef<Path>) -> Result<Self, SettingsError> {
        ron::from_str::<Self>(text).map_err(|e| SettingsError {
            path: path.as_ref().to_path_buf(),
            line: e.span.start.line,
            column: e.span.start.col,
            message: e.code.to_string(),
        })
    }

    /// The settings as `.ron`, pretty-printed: how a game gets a file to edit.
    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .unwrap_or_else(|e| format!("// could not be written: {e}\n"))
    }

    /// Readings the coarse ring must hold: one a second.
    pub fn history_samples(&self) -> usize {
        self.history_seconds
    }

    /// Settings that collect nothing.
    pub fn off() -> Self {
        Self { enabled: false, ..Self::default() }
    }
}

/// What a run must meet. `None` means the budget is not set and nothing is
/// checked -- not that the budget is infinite, which the report says plainly.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Budgets {
    /// 99th percentile frame, milliseconds.
    pub frame_p99_ms: Option<f64>,
    /// Longest frame, milliseconds.
    pub frame_worst_ms: Option<f64>,
    /// Peak process memory, megabytes.
    pub memory_mb: Option<f64>,
    /// Memory trend, megabytes a minute.
    pub memory_mb_per_min: Option<f64>,
    /// Growth in entity count over the run, percent of where it started.
    pub entities_percent: Option<f64>,
    /// Watchdog firings allowed.
    pub hangs: Option<u32>,
    /// Share of frames allowed to stutter, percent.
    pub stutter_share_percent: Option<f64>,
    /// A run shorter than this does not judge memory at all: loading can creep
    /// past the warm-up and read as a leak, so a short run would fail honest
    /// builds. Five minutes is the shortest that settles down.
    pub judge_memory_from_secs: f64,
}

impl Default for Budgets {
    fn default() -> Self {
        Self {
            frame_p99_ms: None,
            frame_worst_ms: None,
            memory_mb: None,
            memory_mb_per_min: Some(2.0),
            entities_percent: Some(5.0),
            hangs: Some(0),
            stutter_share_percent: None,
            judge_memory_from_secs: 300.0,
        }
    }
}

impl Budgets {
    /// Fills a report's `checks` from its metrics. Called once, when a run
    /// ends and the metrics are already summarised.
    ///
    /// A budget with no reading becomes `Unmeasured`, which fails the run:
    /// a silent measurement hides exactly the defect it was there to catch.
    /// The one exception is memory on a run too short to judge, which is
    /// recorded as deliberately not judged.
    pub fn judge(&self, report: &mut Report) {
        let metric = |name: &str| report.metric(name).cloned();
        let frame = metric(track::FRAME);
        let memory = metric(track::MEMORY);
        let entities = metric(track::ENTITIES);
        let mut checks = Vec::new();

        if let Some(bound) = self.frame_p99_ms {
            checks.push(Check::new(
                "frame p99",
                frame.as_ref().and_then(|m| m.stats).map(|s| s.p99),
                "ms",
                Limit::AtMost(bound),
            ));
        }
        if let Some(bound) = self.frame_worst_ms {
            checks.push(Check::new(
                "worst frame",
                frame.as_ref().and_then(|m| m.stats).map(|s| s.worst),
                "ms",
                Limit::AtMost(bound),
            ));
        }
        if let Some(bound) = self.memory_mb {
            checks.push(Check::new(
                "peak memory",
                memory.as_ref().and_then(|m| m.stats).map(|s| s.worst),
                "MB",
                Limit::AtMost(bound),
            ));
        }
        let judged = report.seconds >= self.judge_memory_from_secs;
        if let Some(bound) = self.memory_mb_per_min {
            let check = Check::new(
                "memory growth",
                memory.as_ref().and_then(|m| m.slope_per_min),
                "MB/min",
                Limit::AtMost(bound),
            );
            checks.push(if judged {
                check
            } else {
                check.not_judged(format!(
                    "not judged: run is {:.0} s, memory is judged from {:.0} s",
                    report.seconds, self.judge_memory_from_secs
                ))
            });
        }
        if let Some(bound) = self.entities_percent {
            // Growth over the whole run as a share of where the count stood
            // when the warm-up ended.
            let grew = entities.as_ref().and_then(|m| {
                let (start, per_min) = (m.start?, m.slope_per_min?);
                (start.abs() > f64::EPSILON).then_some(per_min * report.seconds / 60.0 / start * 100.0)
            });
            checks.push(Check::new("entity growth", grew, "%", Limit::AtMost(bound)));
        }
        if let Some(bound) = self.hangs {
            checks.push(Check::new("hangs", Some(report.hangs.len() as f64), "count", Limit::AtMost(f64::from(bound))));
        }
        if let Some(bound) = self.stutter_share_percent {
            checks.push(Check::new(
                "stuttering frames",
                report.stutters.map(|s| s.share_percent),
                "%",
                Limit::AtMost(bound),
            ));
        }
        report.checks = checks;
    }
}

/// Where reading the settings failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsError {
    /// The file that was read.
    pub path: PathBuf,
    /// Line, counted from one. Zero when the failure was not about the text.
    pub line: usize,
    /// Column, counted from one.
    pub column: usize,
    /// What went wrong, in the parser's words.
    pub message: String,
}

impl std::fmt::Display for SettingsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.line == 0 {
            write!(f, "{}: {}", self.path.display(), self.message)
        } else {
            write!(f, "{}:{}:{}: {}", self.path.display(), self.line, self.column, self.message)
        }
    }
}

impl std::error::Error for SettingsError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_may_name_only_what_it_changes() {
        let settings = MetricsSettings::parse("(recent_samples: 64, memory: false)", "x.ron").expect("valid");
        assert_eq!(settings.recent_samples, 64);
        assert!(!settings.memory);
        assert!(settings.enabled, "everything else keeps its default");
        assert_eq!(settings.budgets, Budgets::default());
    }

    #[test]
    fn an_empty_file_is_the_defaults() {
        assert_eq!(MetricsSettings::parse("()", "x.ron").expect("valid"), MetricsSettings::default());
    }

    #[test]
    fn a_typo_is_an_error_that_names_file_line_and_column() {
        let text = "(\n    recent_samples: 64,\n    memroy: false,\n)";
        let error = MetricsSettings::parse(text, "debug_utils.ron").expect_err("unknown field");
        assert_eq!(error.path, PathBuf::from("debug_utils.ron"));
        assert_eq!(error.line, 3, "{error}");
        assert!(error.message.contains("memroy"), "the message must name the typo: {error}");
        let shown = error.to_string();
        assert!(shown.starts_with("debug_utils.ron:3:"), "{shown}");
    }

    #[test]
    fn a_wrong_type_is_an_error_too() {
        let error =
            MetricsSettings::parse("(recent_samples: \"many\")", "x.ron").expect_err("a string is not a number");
        assert_eq!(error.line, 1);
        assert!(!error.message.is_empty());
    }

    #[test]
    fn nested_sections_are_checked_as_strictly() {
        let error = MetricsSettings::parse("(budgets: (frame_p99_ms: Some(25.0), oops: 1))", "x.ron")
            .expect_err("unknown nested field");
        assert!(error.message.contains("oops"), "{error}");
        let error = MetricsSettings::parse("(leak: (memory_mb_per_min: 1.0, oops: 1))", "x.ron")
            .expect_err("unknown nested field");
        assert!(error.message.contains("oops"), "{error}");
    }

    #[test]
    fn budgets_may_be_set_and_cleared() {
        let settings =
            MetricsSettings::parse("(budgets: (frame_p99_ms: Some(25.0), memory_mb_per_min: None))", "x.ron")
                .expect("valid");
        assert_eq!(settings.budgets.frame_p99_ms, Some(25.0));
        assert_eq!(settings.budgets.memory_mb_per_min, None);
    }

    #[test]
    fn what_is_written_can_be_read_back() {
        let mut settings = MetricsSettings::default();
        settings.budgets.frame_p99_ms = Some(25.0);
        settings.report_dir = PathBuf::from("target.noindex/debug");
        let text = settings.to_ron();
        assert_eq!(MetricsSettings::parse(&text, "x.ron").expect("valid"), settings);
    }

    #[test]
    fn a_missing_file_leaves_the_defaults_and_says_so() {
        let (settings, found) = MetricsSettings::load("/nonexistent/debug_utils.ron").expect("not an error");
        assert!(!found);
        assert_eq!(settings, MetricsSettings::default());
    }

    #[test]
    fn a_file_on_disk_is_read() {
        let dir = std::env::temp_dir().join("bevy_debug_utils_settings_test");
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("debug_utils.ron");
        std::fs::write(&path, "(refresh_every_frames: 5)").expect("write");
        let (settings, found) = MetricsSettings::load(&path).expect("valid");
        assert!(found);
        assert_eq!(settings.refresh_every_frames, 5);
        std::fs::remove_dir_all(&dir).ok();
    }
}
