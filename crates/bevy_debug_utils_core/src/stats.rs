//! Order statistics, robust trend and stutter analysis. No engine, no I/O.

use serde::{Deserialize, Serialize};

/// Theil-Sen never looks at more points than this. All pairs of 4000 samples
/// is eight million divisions, which would cost more than the frame it
/// measures; an evenly spaced subset is just as robust.
const SLOPE_POINTS: usize = 192;

/// Below this a slope is a guess, not a measurement.
const SLOPE_MIN_POINTS: usize = 6;

/// Order statistics of one sample, in the sample's own unit.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Stats {
    /// Median.
    pub p50: f64,
    /// 95th percentile.
    pub p95: f64,
    /// 99th percentile.
    pub p99: f64,
    /// Largest value seen in the window.
    pub worst: f64,
    /// Smallest value seen in the window.
    pub best: f64,
    /// Arithmetic mean.
    pub mean: f64,
    /// How many values the window held.
    pub count: usize,
}

impl Stats {
    /// Statistics of an empty window: every number zero, `count` zero. Tell it
    /// apart from a real measurement by `count`, not by the values.
    pub const EMPTY: Self = Self { p50: 0.0, p95: 0.0, p99: 0.0, worst: 0.0, best: 0.0, mean: 0.0, count: 0 };

    /// Sorts a copy of `values` and reads the percentiles off it.
    pub fn of(values: &[f64]) -> Self {
        let mut sorted: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
        sorted.sort_by(f64::total_cmp);
        Self::of_sorted(&sorted)
    }

    /// Same, when the caller already keeps the values sorted ascending.
    pub fn of_sorted(sorted: &[f64]) -> Self {
        if sorted.is_empty() {
            return Self::EMPTY;
        }
        Self {
            p50: percentile(sorted, 0.50),
            p95: percentile(sorted, 0.95),
            p99: percentile(sorted, 0.99),
            worst: sorted[sorted.len() - 1],
            best: sorted[0],
            mean: sorted.iter().sum::<f64>() / sorted.len() as f64,
            count: sorted.len(),
        }
    }
}

/// Value at `share` of a slice sorted ascending, nearest rank. `share` 1.0 is
/// the largest value, 0.0 the smallest. An empty slice gives zero.
pub fn percentile(sorted: &[f64], share: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = (sorted.len() as f64 * share.clamp(0.0, 1.0)) as usize;
    sorted[rank.min(sorted.len() - 1)]
}

/// Median of a slice that need not be sorted. Copies it.
pub fn median(values: &[f64]) -> f64 {
    let mut sorted: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    sorted.sort_by(f64::total_cmp);
    percentile(&sorted, 0.5)
}

/// Theil-Sen slope of `samples`, units per second: the median of the slopes of
/// all pairs. A single dropped or doubled reading moves a least-squares line
/// and leaves this alone, which is the whole reason it is here.
///
/// `warmup_share` of the time span is cut from the front: loading and the first
/// frames climb steeply and would be read as a leak. 1/3 keeps the last two
/// thirds of the run. `None` when too few readings survive the cut to mean
/// anything -- an honest unknown, never a comfortable zero.
pub fn slope_per_sec(samples: &[(f32, f64)], warmup_share: f64) -> Option<f64> {
    slope_of(&tail(samples, warmup_share))
}

/// The part of `samples` after the warm-up, sorted by time. Public because the
/// report shows which readings the verdict rests on.
pub fn tail(samples: &[(f32, f64)], warmup_share: f64) -> Vec<(f32, f64)> {
    let clean: Vec<(f32, f64)> = samples.iter().copied().filter(|s| s.0.is_finite() && s.1.is_finite()).collect();
    let (Some(first), Some(last)) = (
        clean.iter().map(|s| s.0).fold(None, |a: Option<f32>, t| Some(a.map_or(t, |a| a.min(t)))),
        clean.iter().map(|s| s.0).fold(None, |a: Option<f32>, t| Some(a.map_or(t, |a| a.max(t)))),
    ) else {
        return Vec::new();
    };
    let from = first + (last - first) * warmup_share.clamp(0.0, 1.0) as f32;
    let mut kept: Vec<(f32, f64)> = clean.into_iter().filter(|s| s.0 >= from).collect();
    kept.sort_by(|a, b| a.0.total_cmp(&b.0));
    kept
}

/// Theil-Sen over exactly the samples given, without any warm-up cut.
pub fn slope_of(samples: &[(f32, f64)]) -> Option<f64> {
    let points = thin(samples, SLOPE_POINTS);
    if points.len() < SLOPE_MIN_POINTS {
        return None;
    }
    let mut slopes: Vec<f64> = Vec::with_capacity(points.len() * (points.len() - 1) / 2);
    for i in 1..points.len() {
        for j in 0..i {
            let span = (points[i].0 - points[j].0) as f64;
            // Two readings of the same instant say nothing about a trend.
            if span.abs() > f64::EPSILON {
                slopes.push((points[i].1 - points[j].1) / span);
            }
        }
    }
    if slopes.len() < SLOPE_MIN_POINTS {
        return None;
    }
    slopes.sort_by(f64::total_cmp);
    Some(percentile(&slopes, 0.5))
}

/// At most `cap` evenly spaced samples, first and last always kept.
fn thin(samples: &[(f32, f64)], cap: usize) -> Vec<(f32, f64)> {
    if samples.len() <= cap || cap < 2 {
        return samples.to_vec();
    }
    let step = (samples.len() - 1) as f64 / (cap - 1) as f64;
    (0..cap).map(|k| samples[((k as f64 * step) as usize).min(samples.len() - 1)]).collect()
}

/// Frames that took far longer than the usual one, and how regularly they come.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Stutters {
    /// How many frames crossed the threshold.
    pub count: usize,
    /// The longest of them, same unit as the input.
    pub longest: f64,
    /// Above this a frame counts as a stutter: `factor` times the median frame.
    pub threshold: f64,
    /// Share of all frames that stuttered, percent.
    pub share_percent: f64,
    /// Mean seconds between stutters. `None` with fewer than two of them.
    pub period_secs: Option<f64>,
    /// True when the gaps between stutters are even enough to call a period:
    /// something on a timer, not chance. False means they came in a clump.
    pub regular: bool,
}

impl Stutters {
    /// Nothing measured.
    pub const NONE: Self =
        Self { count: 0, longest: 0.0, threshold: 0.0, share_percent: 0.0, period_secs: None, regular: false };
}

/// Gaps are called even when every one of them sits within this share of the
/// median gap. A timer jitters a little; a clump does not come close.
const REGULAR_SPREAD: f64 = 0.35;

/// Picks the stutters out of `(seconds, duration)` frame samples. `factor` is
/// how many times the median frame a frame must take -- 2.0 by default.
pub fn stutters(frames: &[(f32, f64)], factor: f64) -> Stutters {
    let durations: Vec<f64> = frames.iter().map(|f| f.1).filter(|v| v.is_finite()).collect();
    if durations.is_empty() {
        return Stutters::NONE;
    }
    let threshold = median(&durations) * factor;
    let mut times: Vec<f32> = frames.iter().filter(|f| f.1 > threshold).map(|f| f.0).collect();
    times.sort_by(f32::total_cmp);
    let longest = durations.iter().copied().fold(0.0, f64::max);
    let gaps: Vec<f64> = times.windows(2).map(|w| (w[1] - w[0]) as f64).collect();
    let middle = median(&gaps);
    Stutters {
        count: times.len(),
        longest,
        threshold,
        share_percent: times.len() as f64 / durations.len() as f64 * 100.0,
        period_secs: (!gaps.is_empty()).then_some(middle),
        regular: gaps.len() >= 2 && middle > 0.0 && gaps.iter().all(|g| (g - middle).abs() <= middle * REGULAR_SPREAD),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(points: usize, per_sec: f64) -> Vec<(f32, f64)> {
        (0..points).map(|k| (k as f32, 100.0 + per_sec * k as f64)).collect()
    }

    #[test]
    fn percentiles_read_off_a_known_slice() {
        let values: Vec<f64> = (1..=100).map(f64::from).collect();
        let stats = Stats::of(&values);
        assert_eq!(stats.p50, 51.0);
        assert_eq!(stats.p95, 96.0);
        assert_eq!(stats.p99, 100.0);
        assert_eq!(stats.worst, 100.0);
        assert_eq!(stats.best, 1.0);
        assert_eq!(stats.count, 100);
        assert!((stats.mean - 50.5).abs() < 1e-9);
    }

    #[test]
    fn empty_sample_is_marked_by_count_not_by_zeroes() {
        assert_eq!(Stats::of(&[]).count, 0);
        assert_eq!(Stats::of(&[]), Stats::EMPTY);
    }

    #[test]
    fn slope_finds_a_steady_climb() {
        let slope = slope_per_sec(&ramp(120, 2.0), 1.0 / 3.0).expect("enough points");
        assert!((slope - 2.0).abs() < 1e-6, "{slope}");
    }

    #[test]
    fn slope_is_flat_on_flat_data() {
        let flat: Vec<(f32, f64)> = (0..120).map(|k| (k as f32, 500.0)).collect();
        assert_eq!(slope_per_sec(&flat, 1.0 / 3.0), Some(0.0));
    }

    /// Why the slope is Theil-Sen and not least squares: one transient 100 MB
    /// dip is enough to flip a least-squares verdict between two runs of the
    /// same build, and that is a real afternoon spent blaming the wrong cause.
    #[test]
    fn one_hundred_megabyte_dip_does_not_move_the_slope() {
        let mut samples = ramp(300, 0.1);
        let clean = slope_per_sec(&samples, 1.0 / 3.0).expect("enough points");
        samples[240].1 -= 100.0;
        let dipped = slope_per_sec(&samples, 1.0 / 3.0).expect("enough points");
        assert!((clean - dipped).abs() < 1e-6, "clean {clean}, dipped {dipped}");

        // The same dip does move a least-squares line, which is why it is out.
        let least_squares = |s: &[(f32, f64)]| {
            let n = s.len() as f64;
            let (mt, mv) = (s.iter().map(|p| p.0 as f64).sum::<f64>() / n, s.iter().map(|p| p.1).sum::<f64>() / n);
            let top: f64 = s.iter().map(|p| (p.0 as f64 - mt) * (p.1 - mv)).sum();
            let bottom: f64 = s.iter().map(|p| (p.0 as f64 - mt).powi(2)).sum();
            top / bottom
        };
        let moved = (least_squares(&ramp(300, 0.1)) - least_squares(&samples)).abs();
        assert!(moved > 1e-4, "the dip should disturb least squares, moved {moved}");
    }

    #[test]
    fn a_spike_does_not_move_the_slope_either() {
        let mut samples = ramp(300, 0.1);
        let clean = slope_per_sec(&samples, 1.0 / 3.0).expect("enough points");
        samples[250].1 += 400.0;
        samples[251].1 += 400.0;
        assert!((clean - slope_per_sec(&samples, 1.0 / 3.0).unwrap()).abs() < 1e-6);
    }

    #[test]
    fn warmup_is_cut_off_the_front() {
        // Climbs hard for the first third, then holds: the verdict is "flat".
        let samples: Vec<(f32, f64)> =
            (0..300).map(|k| (k as f32, if k < 100 { 100.0 + k as f64 * 10.0 } else { 1100.0 })).collect();
        assert_eq!(slope_per_sec(&samples, 1.0 / 3.0), Some(0.0));
        let whole = slope_per_sec(&samples, 0.0).expect("enough points");
        assert!(whole > 0.0, "without the cut the warm-up reads as a leak: {whole}");
    }

    #[test]
    fn too_few_readings_give_unknown_not_zero() {
        assert_eq!(slope_per_sec(&[(0.0, 1.0), (1.0, 2.0)], 0.0), None);
        assert_eq!(slope_per_sec(&[], 0.0), None);
    }

    #[test]
    fn slope_survives_thinning_a_long_run() {
        // 18000 readings is five minutes at 60 Hz; the answer must not change.
        let slope = slope_per_sec(&ramp(18_000, 0.01), 1.0 / 3.0).expect("enough points");
        assert!((slope - 0.01).abs() < 1e-6, "{slope}");
    }

    #[test]
    fn stutters_are_counted_with_their_period() {
        // 16 ms frames, every twentieth takes 50 ms.
        let frames: Vec<(f32, f64)> =
            (0..200).map(|k| (k as f32 * 0.016, if k % 20 == 0 { 50.0 } else { 16.0 })).collect();
        let found = stutters(&frames, 2.0);
        assert_eq!(found.count, 10);
        assert_eq!(found.longest, 50.0);
        assert!((found.threshold - 32.0).abs() < 1e-9);
        assert!(found.regular, "an even period must read as regular");
        let period = found.period_secs.expect("two or more stutters");
        assert!((period - 0.32).abs() < 1e-3, "{period}");
    }

    #[test]
    fn a_clump_of_stutters_is_not_a_period() {
        let mut frames: Vec<(f32, f64)> = (0..200).map(|k| (k as f32 * 0.016, 16.0)).collect();
        for k in [40, 41, 42, 150] {
            frames[k].1 = 90.0;
        }
        let found = stutters(&frames, 2.0);
        assert_eq!(found.count, 4);
        assert!(!found.regular);
    }

    #[test]
    fn a_smooth_run_reports_no_stutters() {
        let frames: Vec<(f32, f64)> = (0..600).map(|k| (k as f32 * 0.016, 16.0 + (k % 3) as f64 * 0.2)).collect();
        assert_eq!(stutters(&frames, 2.0).count, 0);
    }
}
