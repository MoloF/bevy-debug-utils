//! Two reports side by side: better, worse, or inside the noise.
//!
//! A single run catches randomness. The point of a noise threshold is to stop
//! a 2% wobble from being read as a win -- that is how the wrong cause gets
//! blamed. Anything inside the threshold is called noise and nothing else.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::report::{MetricSummary, Report};

/// How far two readings may differ before the difference means anything.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Noise {
    /// Percent of the earlier reading. Below this, noise.
    pub share_percent: f64,
    /// Floor under the percentage, in the metric's own unit: a 10% move on a
    /// 0.2 ms pass is 0.02 ms and tells nobody anything.
    pub floor_ms: f64,
    /// The same floor for memory tracks, megabytes.
    pub floor_mb: f64,
    /// The same floor for counters.
    pub floor_count: f64,
}

impl Default for Noise {
    fn default() -> Self {
        Self { share_percent: 5.0, floor_ms: 0.2, floor_mb: 20.0, floor_count: 8.0 }
    }
}

impl Noise {
    fn floor(&self, unit: &str) -> f64 {
        match unit {
            "ms" | "s" => self.floor_ms,
            "MB" | "MiB" | "KB" => self.floor_mb,
            _ => self.floor_count,
        }
    }
}

/// Which way a number went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Change {
    /// Moved the good way, past the noise threshold.
    Better,
    /// Moved the bad way, past the noise threshold.
    Worse,
    /// Moved less than the threshold; the two runs agree.
    Noise,
    /// One side or the other has no reading.
    Unknown,
}

impl Change {
    /// Word for the table.
    pub fn label(self) -> &'static str {
        match self {
            Self::Better => "better",
            Self::Worse => "WORSE",
            Self::Noise => "noise",
            Self::Unknown => "unknown",
        }
    }
}

/// One metric in both runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Row {
    /// Track name.
    pub name: String,
    /// What was compared: `p50`, `p99`, `worst` or `last`.
    pub field: String,
    /// Unit.
    pub unit: String,
    /// Reading in the earlier run.
    pub before: Option<f64>,
    /// Reading in the later run.
    pub after: Option<f64>,
    /// Change as a share of `before`, percent. `None` when either is missing
    /// or `before` is zero.
    pub change_percent: Option<f64>,
    /// The verdict.
    pub change: Change,
}

/// Two runs compared.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Comparison {
    /// Label of the earlier run.
    pub before_label: String,
    /// Label of the later run.
    pub after_label: String,
    /// Every metric both runs share, plus every one only one of them has.
    pub rows: Vec<Row>,
    /// Things that make the comparison shaky: a different build, a different
    /// surface size, a different machine. Read these before the table.
    pub warnings: Vec<String>,
}

impl Comparison {
    /// Rows that moved the bad way.
    pub fn regressions(&self) -> impl Iterator<Item = &Row> {
        self.rows.iter().filter(|r| r.change == Change::Worse)
    }

    /// Nothing got worse.
    pub fn clean(&self) -> bool {
        self.regressions().next().is_none()
    }

    /// 0 nothing worse, 1 something worse. Noise and unknowns do not fail a
    /// comparison: the run reports they came from already judged themselves.
    pub fn exit_code(&self) -> i32 {
        i32::from(!self.clean())
    }

    /// The table as Markdown, worst move first.
    pub fn to_markdown(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "# {} -> {}\n", self.before_label, self.after_label);
        for warning in &self.warnings {
            let _ = writeln!(out, "> {warning}");
        }
        if !self.warnings.is_empty() {
            out.push('\n');
        }
        let _ = writeln!(
            out,
            "**{}**\n",
            if self.clean() {
                "No regression outside the noise.".to_owned()
            } else {
                format!("{} regressions.", self.regressions().count())
            }
        );
        let _ = writeln!(out, "| metric | field | before | after | change | verdict |");
        let _ = writeln!(out, "|---|---|---:|---:|---:|---|");
        let show = |v: Option<f64>| v.map_or("unknown".to_owned(), |v| format!("{v:.2}"));
        for row in &self.rows {
            let _ = writeln!(
                out,
                "| {} | {} | {} | {} | {} | {} |",
                row.name,
                row.field,
                show(row.before),
                show(row.after),
                row.change_percent.map_or("--".to_owned(), |c| format!("{c:+.1}%")),
                row.change.label()
            );
        }
        out
    }
}

/// Which readings of a metric are worth comparing.
const FIELDS: [&str; 4] = ["p50", "p95", "p99", "worst"];

/// Compares two reports. `before` is the earlier run.
pub fn compare(before: &Report, after: &Report, noise: &Noise) -> Comparison {
    let mut warnings = Vec::new();
    if before.environment.build != after.environment.build {
        warnings.push(format!(
            "different builds: {} then {} -- a debug build is several times slower, so this table means nothing",
            before.environment.build.label(),
            after.environment.build.label()
        ));
    }
    if before.environment.surface != after.environment.surface {
        warnings.push(
            "different surface sizes: culling and level of detail depend on pixels, so the two runs are not the same test".to_owned(),
        );
    }
    if before.environment.gpu != after.environment.gpu {
        warnings.push("different GPUs".to_owned());
    }
    let short = before.seconds.min(after.seconds);
    if (before.seconds - after.seconds).abs() > short * 0.25 {
        warnings.push(format!(
            "run lengths differ a lot: {:.0} s then {:.0} s -- a trend over a short run is weak",
            before.seconds, after.seconds
        ));
    }

    let mut rows = Vec::new();
    let names: Vec<&str> =
        before.metrics.iter().chain(after.metrics.iter()).map(|m| m.name.as_str()).fold(Vec::new(), |mut all, name| {
            if !all.contains(&name) {
                all.push(name);
            }
            all
        });
    for name in names {
        let (old, new) = (before.metric(name), after.metric(name));
        let unit = old.or(new).map_or("", |m| m.unit.as_str()).to_owned();
        let lower_is_better = old.or(new).is_none_or(|m| m.lower_is_better);
        for field in FIELDS {
            let read = |m: Option<&MetricSummary>| {
                m.and_then(|m| m.stats).map(|s| match field {
                    "p50" => s.p50,
                    "p95" => s.p95,
                    "p99" => s.p99,
                    _ => s.worst,
                })
            };
            let row = row(name, field, &unit, read(old), read(new), lower_is_better, noise);
            // A metric nobody could measure in either run says nothing.
            if !(row.change == Change::Unknown && row.before.is_none() && row.after.is_none()) {
                rows.push(row);
            }
        }
        // A trend is the leak answer; compare it too, in units per minute.
        let slope = |m: Option<&MetricSummary>| m.and_then(|m| m.slope_per_min);
        if slope(old).is_some() || slope(new).is_some() {
            rows.push(row(name, "per min", &unit, slope(old), slope(new), lower_is_better, noise));
        }
    }
    rows.sort_by_key(|r| match r.change {
        Change::Worse => 0,
        Change::Better => 1,
        Change::Noise => 2,
        Change::Unknown => 3,
    });
    Comparison { before_label: before.label.clone(), after_label: after.label.clone(), rows, warnings }
}

#[allow(clippy::too_many_arguments)]
fn row(
    name: &str,
    field: &str,
    unit: &str,
    before: Option<f64>,
    after: Option<f64>,
    lower_is_better: bool,
    noise: &Noise,
) -> Row {
    let (change_percent, change) = match (before, after) {
        (Some(old), Some(new)) => {
            let moved = new - old;
            let share = (old.abs() > f64::EPSILON).then(|| moved / old.abs() * 100.0);
            let big_enough = moved.abs() >= noise.floor(unit) && share.is_none_or(|s| s.abs() >= noise.share_percent);
            let verdict = if !big_enough {
                Change::Noise
            } else if (moved < 0.0) == lower_is_better {
                Change::Better
            } else {
                Change::Worse
            };
            (share, verdict)
        }
        _ => (None, Change::Unknown),
    };
    Row { name: name.to_owned(), field: field.to_owned(), unit: unit.to_owned(), before, after, change_percent, change }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::{Environment, track};
    use crate::series::Group;
    use crate::stats::Stats;

    fn report(label: &str, frame_p50: f64, memory: Option<f64>) -> Report {
        let mut report = Report::new(label, Environment::here("0.1.0"));
        report.seconds = 300.0;
        report.environment.surface = Some((1920, 1080));
        report.metrics.push(MetricSummary {
            name: track::FRAME.into(),
            unit: "ms".into(),
            group: Group::Time,
            detail: None,
            known: true,
            lower_is_better: true,
            stats: Some(Stats {
                p50: frame_p50,
                p95: frame_p50 * 1.1,
                p99: frame_p50 * 1.3,
                worst: frame_p50 * 2.0,
                best: frame_p50 * 0.9,
                mean: frame_p50,
                count: 512,
            }),
            latest: Some(frame_p50),
            start: Some(frame_p50),
            slope_per_min: Some(0.0),
            startup_worst: None,
            history: None,
        });
        report.metrics.push(MetricSummary {
            name: track::MEMORY.into(),
            unit: "MB".into(),
            group: Group::Memory,
            detail: None,
            known: memory.is_some(),
            lower_is_better: true,
            stats: memory.map(|m| Stats { p50: m, p95: m, p99: m, worst: m, best: m, mean: m, count: 300 }),
            latest: memory,
            start: memory,
            slope_per_min: memory.map(|_| 0.1),
            startup_worst: None,
            history: None,
        });
        report
    }

    fn find<'a>(c: &'a Comparison, name: &str, field: &str) -> &'a Row {
        c.rows.iter().find(|r| r.name == name && r.field == field).expect("row")
    }

    #[test]
    fn a_clear_win_reads_as_better() {
        let found = compare(&report("a", 20.0, Some(500.0)), &report("b", 14.0, Some(500.0)), &Noise::default());
        let row = find(&found, track::FRAME, "p50");
        assert_eq!(row.change, Change::Better);
        assert!((row.change_percent.unwrap() + 30.0).abs() < 0.1);
        assert!(found.clean());
        assert_eq!(found.exit_code(), 0);
    }

    #[test]
    fn a_clear_loss_reads_as_worse_and_fails() {
        let found = compare(&report("a", 14.0, Some(500.0)), &report("b", 20.0, Some(500.0)), &Noise::default());
        assert_eq!(find(&found, track::FRAME, "p50").change, Change::Worse);
        assert!(!found.clean());
        assert_eq!(found.exit_code(), 1);
        assert_eq!(found.rows[0].change, Change::Worse, "the worst move comes first");
    }

    #[test]
    fn a_small_wobble_is_noise_not_a_win() {
        // 2% on a 16 ms frame: under both the share and the 0.2 ms floor.
        let found = compare(&report("a", 16.0, Some(500.0)), &report("b", 15.84, Some(500.0)), &Noise::default());
        assert_eq!(find(&found, track::FRAME, "p50").change, Change::Noise);
        assert!(found.clean());
    }

    #[test]
    fn a_big_share_of_a_tiny_number_is_still_noise() {
        let mut before = report("a", 16.0, Some(500.0));
        let mut after = report("b", 16.0, Some(500.0));
        for (report, value) in [(&mut before, 0.10), (&mut after, 0.18)] {
            report.metrics.push(MetricSummary {
                name: "gpu.pass.shadow".into(),
                unit: "ms".into(),
                group: Group::Time,
                detail: None,
                known: true,
                lower_is_better: true,
                stats: Some(Stats {
                    p50: value,
                    p95: value,
                    p99: value,
                    worst: value,
                    best: value,
                    mean: value,
                    count: 100,
                }),
                latest: Some(value),
                start: Some(value),
                slope_per_min: None,
                startup_worst: None,
                history: None,
            });
        }
        let found = compare(&before, &after, &Noise::default());
        let row = find(&found, "gpu.pass.shadow", "p50");
        assert!(row.change_percent.unwrap() > 50.0, "the share is large");
        assert_eq!(row.change, Change::Noise, "0.08 ms is under the floor");
    }

    #[test]
    fn a_missing_reading_on_one_side_is_unknown() {
        let found = compare(&report("a", 16.0, Some(500.0)), &report("b", 16.0, None), &Noise::default());
        assert_eq!(find(&found, track::MEMORY, "p50").change, Change::Unknown);
        assert!(found.clean(), "an unknown must not be called a regression");
    }

    #[test]
    fn a_different_build_is_warned_about_loudly() {
        let before = report("a", 16.0, Some(500.0));
        let mut after = report("b", 48.0, Some(500.0));
        after.environment.build = match before.environment.build {
            crate::report::Build::Debug => crate::report::Build::Release,
            crate::report::Build::Release => crate::report::Build::Debug,
        };
        let found = compare(&before, &after, &Noise::default());
        assert!(found.warnings.iter().any(|w| w.contains("different builds")), "{:?}", found.warnings);
        assert!(found.to_markdown().contains("> different builds"));
    }

    #[test]
    fn a_different_surface_size_is_warned_about() {
        let before = report("a", 16.0, Some(500.0));
        let mut after = report("b", 16.0, Some(500.0));
        after.environment.surface = Some((3840, 2160));
        let found = compare(&before, &after, &Noise::default());
        assert!(found.warnings.iter().any(|w| w.contains("surface")), "{:?}", found.warnings);
    }

    #[test]
    fn higher_is_better_metrics_read_the_other_way() {
        let mut before = report("a", 16.0, Some(500.0));
        let mut after = report("b", 16.0, Some(500.0));
        for (report, value) in [(&mut before, 60.0), (&mut after, 90.0)] {
            report.metrics.push(MetricSummary {
                name: "fps".into(),
                unit: "count".into(),
                group: Group::Custom,
                detail: None,
                known: true,
                lower_is_better: false,
                stats: Some(Stats {
                    p50: value,
                    p95: value,
                    p99: value,
                    worst: value,
                    best: value,
                    mean: value,
                    count: 100,
                }),
                latest: Some(value),
                start: Some(value),
                slope_per_min: None,
                startup_worst: None,
                history: None,
            });
        }
        assert_eq!(find(&compare(&before, &after, &Noise::default()), "fps", "p50").change, Change::Better);
    }

    #[test]
    fn a_comparison_reads_reports_off_their_json() {
        let before = report("a", 16.0, Some(500.0));
        let after = report("b", 26.0, Some(500.0));
        let (before, after) =
            (Report::from_json(&before.to_json()).expect("valid"), Report::from_json(&after.to_json()).expect("valid"));
        assert_eq!(compare(&before, &after, &Noise::default()).exit_code(), 1);
    }
}
