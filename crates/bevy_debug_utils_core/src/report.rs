//! The run report: what was measured, what it was measured on, which budgets
//! it met, and the exit code that says so.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::json::{Json, JsonError};
use crate::leak::Leak;
use crate::series::{Group, Track};
use crate::stats::{Stats, Stutters};

/// Stable names of the tracks the tool collects itself. A game's own metrics
/// get whatever name it passes; these are the ones budgets and comparisons
/// know by sight.
pub mod track {
    /// Whole frame, wall clock, milliseconds.
    pub const FRAME: &str = "frame";
    /// Main world schedule, milliseconds.
    pub const CPU_MAIN: &str = "cpu.main";
    /// Render world schedule, milliseconds.
    pub const CPU_RENDER: &str = "cpu.render";
    /// Every measured GPU pass added up, milliseconds.
    pub const GPU_TOTAL: &str = "gpu.total";
    /// One GPU pass; the pass name follows the dot.
    pub const GPU_PASS_PREFIX: &str = "gpu.pass.";
    /// Process memory including what the GPU holds, megabytes.
    pub const MEMORY: &str = "memory.process";
    /// Textures and meshes on the GPU, estimated, megabytes.
    pub const VRAM_ESTIMATE: &str = "memory.gpu_estimate";
    /// Entities alive, the tool's own excluded.
    pub const ENTITIES: &str = "entities";
    /// Entities the tool itself spawned: panels, gizmo holders, its camera.
    /// Kept apart so growth from the tool never reads as the game's leak.
    pub const TOOL_ENTITIES: &str = "tool.entities";
    /// Entities carrying one component; the component follows the dot.
    pub const ENTITIES_COMPONENT_PREFIX: &str = "entities.component.";
    /// Assets of one kind; the kind follows the dot.
    pub const ASSETS_PREFIX: &str = "assets.";
    /// Lights in the scene.
    pub const LIGHTS: &str = "lights";
    /// Meshes drawn.
    pub const MESHES: &str = "meshes";
    /// Triangles in the drawn meshes.
    pub const TRIANGLES: &str = "triangles";
}

/// Which build the numbers came from. A debug build is several times slower,
/// so a report that does not say which is worthless.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Build {
    /// `debug_assertions` on.
    Debug,
    /// `debug_assertions` off.
    Release,
}

impl Build {
    /// Word for the report.
    pub fn label(self) -> &'static str {
        match self {
            Self::Debug => "debug",
            Self::Release => "release",
        }
    }

    /// The build this crate was compiled in.
    pub fn current() -> Self {
        if cfg!(debug_assertions) { Self::Debug } else { Self::Release }
    }
}

/// The machine and the build. Everything optional is `None` when it could not
/// be found out, never a placeholder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Environment {
    /// `macos`, `linux`, `windows`.
    pub os: String,
    /// `aarch64`, `x86_64`.
    pub arch: String,
    /// Debug or release.
    pub build: Build,
    /// Version of the tool that wrote the report.
    pub tool_version: String,
    /// Version of the engine it was built against.
    pub engine_version: Option<String>,
    /// Render surface in physical pixels. Culling and level choice depend on
    /// it, so a comparison across two sizes is not a comparison.
    pub surface: Option<(u32, u32)>,
    /// What the adapter calls itself.
    pub gpu: Option<String>,
    /// Graphics backend: `metal`, `vulkan`, `dx12`.
    pub backend: Option<String>,
    /// Whether the adapter can time GPU work at all.
    pub gpu_timestamps: bool,
    /// Whether it can write timestamps *inside* a render pass. Without this
    /// the engine's main passes are skipped in silence, so no sum over the
    /// passes that remain is a frame's GPU time -- which is why `gpu.total` is
    /// unknown there while the individual rows stay.
    pub gpu_timestamps_inside_passes: bool,
    /// Hardware threads.
    pub cpu_threads: Option<usize>,
}

impl Environment {
    /// What this crate can tell on its own: operating system, architecture and
    /// build. The engine layer fills the rest in.
    pub fn here(tool_version: impl Into<String>) -> Self {
        Self {
            os: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
            build: Build::current(),
            tool_version: tool_version.into(),
            engine_version: None,
            surface: None,
            gpu: None,
            backend: None,
            gpu_timestamps: false,
            gpu_timestamps_inside_passes: false,
            cpu_threads: std::thread::available_parallelism().ok().map(|n| n.get()),
        }
    }

    /// One line for a log header.
    pub fn summary(&self) -> String {
        let surface = self.surface.map_or("?".to_owned(), |(w, h)| format!("{w}x{h}"));
        format!(
            "{} {} {} build, {surface}, gpu {} ({}, timestamps {})",
            self.os,
            self.arch,
            self.build.label(),
            self.gpu.as_deref().unwrap_or("unknown"),
            self.backend.as_deref().unwrap_or("unknown"),
            match (self.gpu_timestamps, self.gpu_timestamps_inside_passes) {
                (true, true) => "yes",
                (true, false) => "outside render passes only",
                (false, _) => "no",
            }
        )
    }

    fn to_json(&self) -> Json {
        Json::object([
            ("os", Json::String(self.os.clone())),
            ("arch", Json::String(self.arch.clone())),
            ("build", Json::String(self.build.label().to_owned())),
            ("tool_version", Json::String(self.tool_version.clone())),
            ("engine_version", Json::maybe_text(self.engine_version.as_deref())),
            (
                "surface",
                self.surface.map_or(Json::Null, |(w, h)| {
                    Json::Array(vec![Json::Number(f64::from(w)), Json::Number(f64::from(h))])
                }),
            ),
            ("gpu", Json::maybe_text(self.gpu.as_deref())),
            ("backend", Json::maybe_text(self.backend.as_deref())),
            ("gpu_timestamps", Json::Bool(self.gpu_timestamps)),
            ("gpu_timestamps_inside_passes", Json::Bool(self.gpu_timestamps_inside_passes)),
            ("cpu_threads", Json::maybe(self.cpu_threads.map(|n| n as f64))),
        ])
    }

    fn from_json(value: &Json) -> Self {
        let text = |key: &str| value.get(key).and_then(Json::as_str).map(str::to_owned);
        Self {
            os: text("os").unwrap_or_default(),
            arch: text("arch").unwrap_or_default(),
            build: match value.get("build").and_then(Json::as_str) {
                Some("release") => Build::Release,
                _ => Build::Debug,
            },
            tool_version: text("tool_version").unwrap_or_default(),
            engine_version: text("engine_version"),
            surface: value
                .get("surface")
                .and_then(Json::as_array)
                .and_then(|a| Some((a.first()?.as_number()? as u32, a.get(1)?.as_number()? as u32))),
            gpu: text("gpu"),
            backend: text("backend"),
            gpu_timestamps: value.get("gpu_timestamps").and_then(Json::as_bool).unwrap_or(false),
            gpu_timestamps_inside_passes: value
                .get("gpu_timestamps_inside_passes")
                .and_then(Json::as_bool)
                .unwrap_or(false),
            cpu_threads: value.get("cpu_threads").and_then(Json::as_number).map(|n| n as usize),
        }
    }
}

/// What a number must stay inside.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Limit {
    /// The reading must not exceed this.
    AtMost(f64),
    /// The reading must not fall below this.
    AtLeast(f64),
}

impl Limit {
    /// Whether a reading meets the limit.
    pub fn met(self, value: f64) -> bool {
        match self {
            Self::AtMost(bound) => value <= bound,
            Self::AtLeast(bound) => value >= bound,
        }
    }

    /// The bound itself.
    pub fn bound(self) -> f64 {
        match self {
            Self::AtMost(bound) | Self::AtLeast(bound) => bound,
        }
    }

    /// `<= 16.7` or `>= 30`.
    pub fn label(self) -> String {
        match self {
            Self::AtMost(bound) => format!("<= {bound}"),
            Self::AtLeast(bound) => format!(">= {bound}"),
        }
    }
}

/// How one check came out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    /// Measured and inside the limit.
    Pass,
    /// Measured and outside it.
    Fail,
    /// Could not be measured on this machine, and a limit was asked for. This
    /// is a failure of the run, not a pass: a silent reading hides a leak.
    Unmeasured,
    /// Deliberately not judged -- the run was too short for this one. The
    /// reason travels with it.
    NotJudged(String),
}

impl Outcome {
    /// Word for the report.
    pub fn label(&self) -> &str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "FAIL",
            Self::Unmeasured => "UNMEASURED",
            Self::NotJudged(why) => why,
        }
    }
}

/// One budget and how the run met it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Check {
    /// What was checked, for example `frame p99`.
    pub name: String,
    /// The reading, `None` when there was none.
    pub value: Option<f64>,
    /// Unit of the reading.
    pub unit: String,
    /// What it had to meet.
    pub limit: Limit,
    /// The verdict.
    pub outcome: Outcome,
}

impl Check {
    /// Builds a check, turning a missing reading into `Unmeasured`.
    pub fn new(name: impl Into<String>, value: Option<f64>, unit: impl Into<String>, limit: Limit) -> Self {
        let outcome = match value {
            Some(v) if limit.met(v) => Outcome::Pass,
            Some(_) => Outcome::Fail,
            None => Outcome::Unmeasured,
        };
        Self { name: name.into(), value, unit: unit.into(), limit, outcome }
    }

    /// Marks the check as deliberately not judged.
    pub fn not_judged(mut self, why: impl Into<String>) -> Self {
        self.outcome = Outcome::NotJudged(why.into());
        self
    }

    fn to_json(&self) -> Json {
        Json::object([
            ("name", Json::String(self.name.clone())),
            ("value", Json::maybe(self.value)),
            ("unit", Json::String(self.unit.clone())),
            ("limit", Json::String(self.limit.label())),
            ("outcome", Json::String(self.outcome.label().to_owned())),
        ])
    }
}

/// What one track came to over the run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetricSummary {
    /// Track name.
    pub name: String,
    /// Unit of every number here.
    pub unit: String,
    /// Panel group.
    pub group: Group,
    /// Component path, asset kind or pass name, when there is one.
    pub detail: Option<String>,
    /// False when the machine cannot measure it. Then every number is `None`.
    pub known: bool,
    /// True when a smaller reading is the better one.
    pub lower_is_better: bool,
    /// Percentiles over the recent window at the end of the run.
    pub stats: Option<Stats>,
    /// Last reading.
    pub latest: Option<f64>,
    /// First reading the trend rests on, warm-up already cut away. Growth as a
    /// share of the start is read against this, not against the very first
    /// frame of the process.
    pub start: Option<f64>,
    /// Trend over the run, units per minute, warm-up cut away.
    pub slope_per_min: Option<f64>,
    /// Worst reading before the run settled: the loading spike, kept out of
    /// the percentiles and shown here instead of dropped.
    pub startup_worst: Option<f64>,
    /// The coarse history, a reading a second, when the settings ask for it.
    /// Off by default: a report stays small enough to read.
    pub history: Option<Vec<(f32, f64)>>,
}

impl MetricSummary {
    /// Reads a track at the end of a run.
    pub fn of(track: &Track, warmup_share: f64, with_history: bool) -> Self {
        Self {
            name: track.name().to_owned(),
            unit: track.unit().to_owned(),
            group: track.group(),
            detail: track.detail().map(str::to_owned),
            known: track.known(),
            lower_is_better: track.lower_is_better(),
            stats: track.stats().filter(|s| s.count > 0),
            latest: track.latest(),
            start: track.history().after_warmup(warmup_share).first().map(|p| p.1),
            slope_per_min: track.slope_per_min(warmup_share),
            startup_worst: track.startup_worst(),
            history: with_history.then(|| track.history().to_vec()),
        }
    }

    fn to_json(&self) -> Json {
        let stats = self.stats.map_or(Json::Null, |s| {
            Json::object([
                ("p50", Json::Number(s.p50)),
                ("p95", Json::Number(s.p95)),
                ("p99", Json::Number(s.p99)),
                ("worst", Json::Number(s.worst)),
                ("best", Json::Number(s.best)),
                ("mean", Json::Number(s.mean)),
                ("count", Json::Number(s.count as f64)),
            ])
        });
        let mut pairs = vec![
            ("name", Json::String(self.name.clone())),
            ("unit", Json::String(self.unit.clone())),
            ("group", Json::String(self.group.label().to_owned())),
            ("detail", Json::maybe_text(self.detail.as_deref())),
            ("known", Json::Bool(self.known)),
            ("lower_is_better", Json::Bool(self.lower_is_better)),
            ("stats", stats),
            ("latest", Json::maybe(self.latest)),
            ("start", Json::maybe(self.start)),
            ("slope_per_min", Json::maybe(self.slope_per_min)),
            ("startup_worst", Json::maybe(self.startup_worst)),
        ];
        if let Some(history) = &self.history {
            pairs.push((
                "history",
                Json::Array(
                    history
                        .iter()
                        .map(|(t, v)| Json::Array(vec![Json::Number(f64::from(*t)), Json::Number(*v)]))
                        .collect(),
                ),
            ));
        }
        Json::object(pairs)
    }

    fn from_json(value: &Json) -> Option<Self> {
        let number = |parent: &Json, key: &str| parent.get(key).and_then(Json::as_number);
        Some(Self {
            name: value.get("name")?.as_str()?.to_owned(),
            unit: value.get("unit").and_then(Json::as_str).unwrap_or_default().to_owned(),
            group: match value.get("group").and_then(Json::as_str) {
                Some("time") => Group::Time,
                Some("memory") => Group::Memory,
                Some("counts") => Group::Counts,
                _ => Group::Custom,
            },
            detail: value.get("detail").and_then(Json::as_str).map(str::to_owned),
            known: value.get("known").and_then(Json::as_bool).unwrap_or(true),
            lower_is_better: value.get("lower_is_better").and_then(Json::as_bool).unwrap_or(true),
            stats: value.get("stats").filter(|s| !matches!(s, Json::Null)).map(|s| Stats {
                p50: number(s, "p50").unwrap_or(0.0),
                p95: number(s, "p95").unwrap_or(0.0),
                p99: number(s, "p99").unwrap_or(0.0),
                worst: number(s, "worst").unwrap_or(0.0),
                best: number(s, "best").unwrap_or(0.0),
                mean: number(s, "mean").unwrap_or(0.0),
                count: number(s, "count").unwrap_or(0.0) as usize,
            }),
            latest: number(value, "latest"),
            start: number(value, "start"),
            slope_per_min: number(value, "slope_per_min"),
            startup_worst: number(value, "startup_worst"),
            history: value.get("history").and_then(Json::as_array).map(|items| {
                items
                    .iter()
                    .filter_map(|p| {
                        let pair = p.as_array()?;
                        Some((pair.first()?.as_number()? as f32, pair.get(1)?.as_number()?))
                    })
                    .collect()
            }),
        })
    }
}

/// A frame that never finished within the watchdog's patience.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hang {
    /// Seconds into the run.
    pub at_secs: f64,
    /// How long no frame completed.
    pub stalled_secs: f64,
    /// Where the process stack was written, when it could be taken.
    pub stack_path: Option<String>,
    /// True when not one frame had finished yet. Loading a scene and building
    /// shader pipelines can take a long time on a cold start, so this gets its
    /// own, longer patience and its own words; reading it as a hang would fail
    /// every first run on a slow machine.
    pub before_first_frame: bool,
}

impl Hang {
    /// One line for a log or a report.
    pub fn summary(&self) -> String {
        let where_ = self.stack_path.as_deref().unwrap_or("not taken");
        if self.before_first_frame {
            format!("the first frame had not arrived after {:.1} s, stack: {where_}", self.stalled_secs)
        } else {
            format!("{:.1} s in, no frame finished for {:.1} s, stack: {where_}", self.at_secs, self.stalled_secs)
        }
    }
}

/// Everything one run came to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    /// What the run was called: a scene, a branch, whatever the caller passed.
    pub label: String,
    /// Unix seconds the run started, for sorting files.
    pub started_unix: u64,
    /// How long it ran.
    pub seconds: f64,
    /// How many frames it drew.
    pub frames: u64,
    /// Machine and build.
    pub environment: Environment,
    /// Every track.
    pub metrics: Vec<MetricSummary>,
    /// Budgets and verdicts.
    pub checks: Vec<Check>,
    /// Long frames and their period.
    pub stutters: Option<Stutters>,
    /// Growing series.
    pub leaks: Vec<Leak>,
    /// Watchdog firings.
    pub hangs: Vec<Hang>,
    /// Anything the run wants on the record: a skipped measurement, a missing
    /// feature, a warning.
    pub notes: Vec<String>,
}

impl Report {
    /// An empty report for `label` on this machine.
    pub fn new(label: impl Into<String>, environment: Environment) -> Self {
        Self {
            label: label.into(),
            started_unix: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()),
            seconds: 0.0,
            frames: 0,
            environment,
            metrics: Vec::new(),
            checks: Vec::new(),
            stutters: None,
            leaks: Vec::new(),
            hangs: Vec::new(),
            notes: Vec::new(),
        }
    }

    /// One track's summary, by name.
    pub fn metric(&self, name: &str) -> Option<&MetricSummary> {
        self.metrics.iter().find(|m| m.name == name)
    }

    /// Did everything that was judged come out inside its limit?
    pub fn passed(&self) -> bool {
        !self.checks.iter().any(|c| matches!(c.outcome, Outcome::Fail | Outcome::Unmeasured))
    }

    /// 0 everything met its budget; 1 a budget was breached; 2 nothing was
    /// breached but something could not be measured, so the run cannot vouch
    /// for itself. A caller that only wants pass or fail treats both as fail.
    pub fn exit_code(&self) -> i32 {
        if self.checks.iter().any(|c| c.outcome == Outcome::Fail) {
            1
        } else if self.checks.iter().any(|c| c.outcome == Outcome::Unmeasured) {
            2
        } else {
            0
        }
    }

    /// One line: the verdict and why.
    pub fn verdict(&self) -> String {
        match self.exit_code() {
            0 => format!("PASS: {} checks met", self.checks.len()),
            1 => {
                let failed: Vec<&str> =
                    self.checks.iter().filter(|c| c.outcome == Outcome::Fail).map(|c| c.name.as_str()).collect();
                format!("FAIL: {}", failed.join(", "))
            }
            _ => {
                let missing: Vec<&str> =
                    self.checks.iter().filter(|c| c.outcome == Outcome::Unmeasured).map(|c| c.name.as_str()).collect();
                format!("CANNOT JUDGE: no reading for {}", missing.join(", "))
            }
        }
    }

    /// The whole report as JSON.
    pub fn to_json(&self) -> String {
        Json::object([
            ("label", Json::String(self.label.clone())),
            ("started_unix", Json::Number(self.started_unix as f64)),
            ("seconds", Json::Number(self.seconds)),
            ("frames", Json::Number(self.frames as f64)),
            ("environment", self.environment.to_json()),
            ("metrics", Json::Array(self.metrics.iter().map(MetricSummary::to_json).collect())),
            ("checks", Json::Array(self.checks.iter().map(Check::to_json).collect())),
            (
                "stutters",
                self.stutters.map_or(Json::Null, |s| {
                    Json::object([
                        ("count", Json::Number(s.count as f64)),
                        ("longest", Json::Number(s.longest)),
                        ("threshold", Json::Number(s.threshold)),
                        ("share_percent", Json::Number(s.share_percent)),
                        ("period_secs", Json::maybe(s.period_secs)),
                        ("regular", Json::Bool(s.regular)),
                    ])
                }),
            ),
            (
                "leaks",
                Json::Array(
                    self.leaks
                        .iter()
                        .map(|l| {
                            Json::object([
                                ("kind", Json::String(l.kind.verb().to_owned())),
                                ("series", Json::String(l.series.clone())),
                                ("unit", Json::String(l.unit.clone())),
                                ("per_min", Json::Number(l.per_min)),
                                ("share_per_min", Json::maybe(l.share_per_min)),
                                ("latest", Json::maybe(l.latest)),
                                ("detail", Json::maybe_text(l.detail.as_deref())),
                                ("confidence", Json::String(l.confidence.label().to_owned())),
                                ("judged_secs", Json::Number(l.judged_secs)),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "hangs",
                Json::Array(
                    self.hangs
                        .iter()
                        .map(|h| {
                            Json::object([
                                ("at_secs", Json::Number(h.at_secs)),
                                ("stalled_secs", Json::Number(h.stalled_secs)),
                                ("stack_path", Json::maybe_text(h.stack_path.as_deref())),
                                ("before_first_frame", Json::Bool(h.before_first_frame)),
                            ])
                        })
                        .collect(),
                ),
            ),
            ("notes", Json::Array(self.notes.iter().cloned().map(Json::String).collect())),
            ("exit_code", Json::Number(f64::from(self.exit_code()))),
            ("verdict", Json::String(self.verdict())),
        ])
        .to_pretty()
    }

    /// Reads back what `to_json` wrote. Only the fields a comparison needs are
    /// restored in full; `checks` keep their reading, limit and verdict.
    pub fn from_json(text: &str) -> Result<Self, JsonError> {
        let value = Json::parse(text)?;
        let number = |key: &str| value.get(key).and_then(Json::as_number).unwrap_or(0.0);
        let list = |key: &str| value.get(key).and_then(Json::as_array).unwrap_or(&[]).to_vec();
        Ok(Self {
            label: value.get("label").and_then(Json::as_str).unwrap_or("").to_owned(),
            started_unix: number("started_unix") as u64,
            seconds: number("seconds"),
            frames: number("frames") as u64,
            environment: value.get("environment").map_or_else(|| Environment::here(""), Environment::from_json),
            metrics: list("metrics").iter().filter_map(MetricSummary::from_json).collect(),
            checks: list("checks")
                .iter()
                .filter_map(|c| {
                    let limit = c.get("limit")?.as_str()?;
                    let bound: f64 = limit.trim_start_matches(['<', '>', '=', ' ']).parse().ok()?;
                    Some(Check {
                        name: c.get("name")?.as_str()?.to_owned(),
                        value: c.get("value").and_then(Json::as_number),
                        unit: c.get("unit").and_then(Json::as_str).unwrap_or("").to_owned(),
                        limit: if limit.starts_with(">=") { Limit::AtLeast(bound) } else { Limit::AtMost(bound) },
                        outcome: match c.get("outcome").and_then(Json::as_str) {
                            Some("pass") => Outcome::Pass,
                            Some("FAIL") => Outcome::Fail,
                            Some("UNMEASURED") => Outcome::Unmeasured,
                            other => Outcome::NotJudged(other.unwrap_or("?").to_owned()),
                        },
                    })
                })
                .collect(),
            stutters: value.get("stutters").filter(|s| !matches!(s, Json::Null)).map(|s| {
                let n = |key: &str| s.get(key).and_then(Json::as_number).unwrap_or(0.0);
                Stutters {
                    count: n("count") as usize,
                    longest: n("longest"),
                    threshold: n("threshold"),
                    share_percent: n("share_percent"),
                    period_secs: s.get("period_secs").and_then(Json::as_number),
                    regular: s.get("regular").and_then(Json::as_bool).unwrap_or(false),
                }
            }),
            leaks: list("leaks")
                .iter()
                .filter_map(|l| {
                    Some(Leak {
                        kind: match l.get("kind").and_then(Json::as_str) {
                            Some("rising") => crate::leak::Kind::Rising,
                            _ => crate::leak::Kind::Leak,
                        },
                        series: l.get("series")?.as_str()?.to_owned(),
                        unit: l.get("unit").and_then(Json::as_str).unwrap_or("").to_owned(),
                        per_min: l.get("per_min").and_then(Json::as_number).unwrap_or(0.0),
                        share_per_min: l.get("share_per_min").and_then(Json::as_number),
                        latest: l.get("latest").and_then(Json::as_number),
                        detail: l.get("detail").and_then(Json::as_str).map(str::to_owned),
                        confidence: match l.get("confidence").and_then(Json::as_str) {
                            Some("firm") => crate::leak::Confidence::Firm,
                            _ => crate::leak::Confidence::Weak,
                        },
                        judged_secs: l.get("judged_secs").and_then(Json::as_number).unwrap_or(0.0),
                    })
                })
                .collect(),
            hangs: list("hangs")
                .iter()
                .map(|h| Hang {
                    at_secs: h.get("at_secs").and_then(Json::as_number).unwrap_or(0.0),
                    stalled_secs: h.get("stalled_secs").and_then(Json::as_number).unwrap_or(0.0),
                    stack_path: h.get("stack_path").and_then(Json::as_str).map(str::to_owned),
                    before_first_frame: h.get("before_first_frame").and_then(Json::as_bool).unwrap_or(false),
                })
                .collect(),
            notes: list("notes").iter().filter_map(Json::as_str).map(str::to_owned).collect(),
        })
    }

    /// The report as Markdown, for a person and for a pull request.
    pub fn to_markdown(&self) -> String {
        let mut out = String::new();
        let show = |value: Option<f64>| value.map_or("unknown".to_owned(), |v| format!("{v:.2}"));
        let _ = writeln!(out, "# Debug run: {}\n", self.label);
        let _ = writeln!(out, "**{}**\n", self.verdict());
        let _ = writeln!(
            out,
            "{:.0} s, {} frames, {:.1} fps average\n",
            self.seconds,
            self.frames,
            if self.seconds > 0.0 { self.frames as f64 / self.seconds } else { 0.0 }
        );
        let _ = writeln!(out, "## Environment\n\n{}\n", self.environment.summary());

        if !self.checks.is_empty() {
            let _ = writeln!(out, "## Budgets\n");
            let _ = writeln!(out, "| check | value | limit | verdict |");
            let _ = writeln!(out, "|---|---:|---:|---|");
            for check in &self.checks {
                let _ = writeln!(
                    out,
                    "| {} | {} {} | {} | {} |",
                    check.name,
                    show(check.value),
                    check.unit,
                    check.limit.label(),
                    check.outcome.label()
                );
            }
            out.push('\n');
        }

        let _ = writeln!(out, "## Metrics\n");
        let _ = writeln!(out, "| metric | unit | last | p50 | p95 | p99 | worst | per min | startup worst |");
        let _ = writeln!(out, "|---|---|---:|---:|---:|---:|---:|---:|---:|");
        for metric in &self.metrics {
            let name = match &metric.detail {
                Some(detail) => format!("{} ({detail})", metric.name),
                None => metric.name.clone(),
            };
            if !metric.known {
                let _ = writeln!(out, "| {name} | {} | unknown | | | | | | |", metric.unit);
                continue;
            }
            let stats = metric.stats.unwrap_or(Stats::EMPTY);
            let _ = writeln!(
                out,
                "| {name} | {} | {} | {:.2} | {:.2} | {:.2} | {:.2} | {} | {} |",
                metric.unit,
                show(metric.latest),
                stats.p50,
                stats.p95,
                stats.p99,
                stats.worst,
                metric.slope_per_min.map_or("unknown".to_owned(), |s| format!("{s:+.2}")),
                metric.startup_worst.map_or("--".to_owned(), |w| format!("{w:.2}"))
            );
        }
        out.push('\n');

        if let Some(stutters) = self.stutters {
            let _ = writeln!(out, "## Stutters\n");
            let _ = writeln!(
                out,
                "{} frames over {:.1} ms ({:.2}% of frames), longest {:.1} ms{}\n",
                stutters.count,
                stutters.threshold,
                stutters.share_percent,
                stutters.longest,
                match (stutters.period_secs, stutters.regular) {
                    (Some(period), true) => format!(", every {period:.2} s -- something on a timer"),
                    (Some(period), false) => format!(", {period:.2} s apart on average, in clumps"),
                    (None, _) => String::new(),
                }
            );
        }

        let _ = writeln!(out, "## Growing series\n");
        if self.leaks.is_empty() {
            let _ = writeln!(out, "None found.\n");
        } else {
            for leak in &self.leaks {
                let _ = writeln!(out, "- {}", leak.summary());
            }
            out.push('\n');
        }

        if !self.hangs.is_empty() {
            let _ = writeln!(out, "## Hangs\n");
            for hang in &self.hangs {
                let _ = writeln!(out, "- {}", hang.summary());
            }
            out.push('\n');
        }

        if !self.notes.is_empty() {
            let _ = writeln!(out, "## Notes\n");
            for note in &self.notes {
                let _ = writeln!(out, "- {note}");
            }
            out.push('\n');
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::leak::Confidence;

    fn sample() -> Report {
        let mut report = Report::new("forest", Environment::here("0.1.0"));
        report.seconds = 300.0;
        report.frames = 18_000;
        report.environment.gpu = Some("Apple M3 Max".into());
        report.environment.backend = Some("metal".into());
        report.environment.gpu_timestamps = true;
        report.environment.gpu_timestamps_inside_passes = true;
        report.environment.surface = Some((2560, 1440));
        report.metrics = vec![
            MetricSummary {
                name: track::FRAME.into(),
                unit: "ms".into(),
                group: Group::Time,
                detail: None,
                known: true,
                lower_is_better: true,
                stats: Some(Stats { p50: 16.4, p95: 18.2, p99: 21.5, worst: 44.0, best: 15.0, mean: 16.8, count: 512 }),
                latest: Some(16.3),
                start: Some(16.3),
                slope_per_min: Some(0.01),
                startup_worst: None,
                history: None,
            },
            MetricSummary {
                name: track::GPU_TOTAL.into(),
                unit: "ms".into(),
                group: Group::Time,
                detail: None,
                known: false,
                lower_is_better: true,
                stats: None,
                latest: None,
                start: None,
                slope_per_min: None,
                startup_worst: None,
                history: None,
            },
        ];
        report.checks = vec![
            Check::new("frame p99", Some(21.5), "ms", Limit::AtMost(25.0)),
            Check::new("memory growth", Some(0.4), "MB/min", Limit::AtMost(2.0)),
        ];
        report.stutters = Some(Stutters {
            count: 7,
            longest: 44.0,
            threshold: 32.8,
            share_percent: 0.04,
            period_secs: Some(42.0),
            regular: true,
        });
        report.leaks = vec![Leak {
            kind: crate::leak::Kind::Leak,
            series: "entities.component.Mesh3d".into(),
            unit: "count".into(),
            per_min: 120.0,
            share_per_min: Some(12.0),
            latest: Some(9000.0),
            detail: Some("bevy_render::mesh::Mesh3d".into()),
            confidence: Confidence::Firm,
            judged_secs: 200.0,
        }];
        report.hangs = vec![Hang {
            at_secs: 12.5,
            stalled_secs: 4.1,
            stack_path: Some("/tmp/stack-1.txt".into()),
            before_first_frame: false,
        }];
        report.notes = vec!["gpu pass timing off: adapter has no TIMESTAMP_QUERY".into()];
        report
    }

    #[test]
    fn a_report_survives_a_round_trip_through_json() {
        let before = sample();
        let after = Report::from_json(&before.to_json()).expect("valid json");
        assert_eq!(after.label, before.label);
        assert_eq!(after.seconds, before.seconds);
        assert_eq!(after.frames, before.frames);
        assert_eq!(after.environment, before.environment);
        assert_eq!(after.metrics, before.metrics);
        assert_eq!(after.checks, before.checks);
        assert_eq!(after.stutters, before.stutters);
        assert_eq!(after.leaks, before.leaks);
        assert_eq!(after.hangs, before.hangs);
        assert_eq!(after.notes, before.notes);
    }

    #[test]
    fn a_met_budget_exits_zero() {
        let report = sample();
        assert!(report.passed());
        assert_eq!(report.exit_code(), 0);
        assert!(report.verdict().starts_with("PASS"), "{}", report.verdict());
    }

    #[test]
    fn a_breached_budget_exits_one_and_is_named() {
        let mut report = sample();
        report.checks.push(Check::new("worst frame", Some(900.0), "ms", Limit::AtMost(120.0)));
        assert!(!report.passed());
        assert_eq!(report.exit_code(), 1);
        assert!(report.verdict().contains("worst frame"), "{}", report.verdict());
    }

    #[test]
    fn a_reading_that_never_came_exits_two_not_zero() {
        let mut report = sample();
        report.checks.push(Check::new("memory peak", None, "MB", Limit::AtMost(4000.0)));
        assert!(!report.passed(), "a silent reading must not pass as a success");
        assert_eq!(report.exit_code(), 2);
        assert!(report.verdict().contains("memory peak"));
    }

    #[test]
    fn a_check_can_be_left_unjudged_without_failing_the_run() {
        let mut report = sample();
        report
            .checks
            .push(Check::new("memory growth", None, "MB/min", Limit::AtMost(2.0)).not_judged("run shorter than 300 s"));
        assert_eq!(report.exit_code(), 0);
    }

    #[test]
    fn markdown_says_unknown_where_nothing_was_measured() {
        let text = sample().to_markdown();
        assert!(text.contains("# Debug run: forest"));
        assert!(text.contains("| gpu.total | ms | unknown"), "{text}");
        assert!(text.contains("Apple M3 Max"));
        assert!(text.contains("bevy_render::mesh::Mesh3d"));
        assert!(text.contains("something on a timer"));
        assert!(text.contains("no frame finished for 4.1 s"));
        assert!(!text.contains("| gpu.total | ms | 0.00"), "a zero would be a lie");
    }

    #[test]
    fn an_empty_report_is_still_valid_json() {
        let empty = Report::new("empty", Environment::here("0.1.0"));
        let text = empty.to_json();
        assert_eq!(Report::from_json(&text).expect("valid").label, "empty");
        assert_eq!(empty.exit_code(), 0, "no checks is not a failure");
        assert!(empty.to_markdown().contains("None found."));
    }
}
