//! Engine-free core of `bevy_debug_utils`: rings of readings, order
//! statistics, a robust trend, leak detection, run reports and the comparison
//! of two runs.
//!
//! Nothing here knows about Bevy, wgpu or a window, so all of it is testable
//! without a GPU and reusable outside a game. The engine layer feeds it
//! readings and asks it for verdicts.
//!
//! # What it is for
//!
//! A profiler answers "how fast". This answers three harder questions:
//!
//! - **Is it getting worse?** [`stats::slope_per_sec`] is a Theil-Sen slope --
//!   the median of the slopes of every pair of readings -- over the last part
//!   of a run. One dropped reading, one 100 MB dip, one spike: none of them
//!   move it. A least-squares line moves on all three, which is how the same
//!   build gets two different verdicts on two runs.
//! - **What is getting worse?** [`leak::scan`] names the series and, when the
//!   collector knew one, the component or asset kind behind it.
//! - **Did my change help?** [`compare::compare`] puts two reports side by
//!   side and refuses to call anything inside the noise a win.
//!
//! # Honest numbers
//!
//! What cannot be measured is `None`, shown as `unknown`, and -- when a budget
//! asked for it -- counted as a failed run. Never a zero: a zero reads as good
//! news, and a measurement that silently failed is how a leak ships.
//!
//! # Example
//!
//! ```
//! use bevy_debug_utils_core::{Group, LeakRules, Track, scan};
//!
//! let mut memory = Track::new("memory.process", "MB", Group::Memory, 512, 1800);
//! for second in 0..400 {
//!     memory.push(second as f32, 500.0 + 0.2 * f64::from(second));
//! }
//! memory.flush();
//!
//! let leaks = scan([&memory], &LeakRules::default());
//! assert_eq!(leaks.len(), 1);
//! assert!((leaks[0].per_min - 12.0).abs() < 0.5); // 0.2 MB/s is 12 MB/min
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod compare;
pub mod config;
pub mod frames;
pub mod json;
pub mod leak;
pub mod report;
pub mod series;
pub mod stats;

pub use compare::{Change, Comparison, Noise, compare};
pub use config::{Budgets, MetricsSettings, SettingsError};
pub use frames::{
    Blame, Event, Frame, Frames, Lang, Outside, Pacing, Rules as FrameRules, Saved, Spike, Stages, Verdict, judge,
};
pub use json::Json;
pub use leak::{Confidence, Kind, Leak, LeakRules, scan};
pub use report::{Build, Check, Environment, Hang, Limit, MetricSummary, Outcome, Report, track};
pub use series::{Group, Series, Track};
pub use stats::{Stats, Stutters, median, percentile, slope_per_sec, stutters};

/// Version of this crate, for the report's environment block.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
