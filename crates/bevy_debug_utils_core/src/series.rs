//! Ring of `(seconds, value)` readings with constant memory, and the named
//! track a drawer reads.

use serde::{Deserialize, Serialize};

use crate::stats::{Stats, Stutters, slope_of, slope_per_sec, stutters, tail};

/// A ring of readings that never allocates after it is built. Pushing past the
/// end overwrites the oldest reading, so a run of any length costs the same
/// memory -- the tool must not leak while it hunts for leaks.
#[derive(Debug, Clone)]
pub struct Series {
    points: Vec<(f32, f64)>,
    /// Where the next push goes.
    next: usize,
    /// How many readings arrived in all, overwritten ones included.
    pushed: u64,
    /// Percentiles are stale until `refresh`; `None` means nothing to show yet.
    stats: Option<Stats>,
    dirty: bool,
}

impl Series {
    /// A ring for `capacity` readings. Capacity zero accepts pushes and keeps
    /// nothing, which is how a disabled metric costs nothing.
    pub fn new(capacity: usize) -> Self {
        Self { points: Vec::with_capacity(capacity), next: 0, pushed: 0, stats: None, dirty: false }
    }

    /// How many readings the ring holds at most.
    pub fn capacity(&self) -> usize {
        self.points.capacity()
    }

    /// How many readings it holds now.
    pub fn len(&self) -> usize {
        self.points.len()
    }

    /// No readings kept.
    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    /// How many readings arrived in all, including those overwritten.
    pub fn pushed(&self) -> u64 {
        self.pushed
    }

    /// Adds a reading. `at` is seconds since the run began; it must not go
    /// backwards, or the trend is read against the wrong span. Values that are
    /// not finite are dropped: one NaN would poison every percentile.
    pub fn push(&mut self, at: f32, value: f64) {
        if !at.is_finite() || !value.is_finite() || self.points.capacity() == 0 {
            return;
        }
        self.pushed += 1;
        self.dirty = true;
        if self.points.len() < self.points.capacity() {
            self.points.push((at, value));
        } else {
            self.points[self.next] = (at, value);
        }
        self.next = (self.next + 1) % self.points.capacity();
    }

    /// Forgets every reading, keeping the memory.
    pub fn clear(&mut self) {
        self.points.clear();
        self.next = 0;
        self.pushed = 0;
        self.stats = None;
        self.dirty = false;
    }

    /// Readings from oldest to newest.
    pub fn iter(&self) -> impl Iterator<Item = (f32, f64)> + '_ {
        let full = self.points.len() == self.points.capacity() && !self.points.is_empty();
        let start = if full { self.next } else { 0 };
        (0..self.points.len()).map(move |k| self.points[(start + k) % self.points.len()])
    }

    /// The same readings as one slice, oldest first. Allocates: for a drawer
    /// that wants a slice once a frame, not for the hot path.
    pub fn to_vec(&self) -> Vec<(f32, f64)> {
        self.iter().collect()
    }

    /// The newest reading.
    pub fn latest(&self) -> Option<(f32, f64)> {
        if self.points.is_empty() {
            return None;
        }
        let last = (self.next + self.points.len() - 1) % self.points.len();
        self.points.get(last).copied()
    }

    /// Recomputes the percentiles if anything was pushed since the last call.
    /// Sorting is the only cost in the metrics layer that grows with capacity,
    /// so it happens on a cadence, not every frame.
    pub fn refresh(&mut self) -> Stats {
        if self.dirty || self.stats.is_none() {
            let mut values: Vec<f64> = self.points.iter().map(|p| p.1).collect();
            values.sort_by(f64::total_cmp);
            self.stats = Some(Stats::of_sorted(&values));
            self.dirty = false;
        }
        self.stats.unwrap_or(Stats::EMPTY)
    }

    /// The percentiles as of the last `refresh`. `None` until the first one.
    pub fn stats(&self) -> Option<Stats> {
        self.stats
    }

    /// Theil-Sen slope over the whole ring, units per minute.
    pub fn slope_per_min(&self) -> Option<f64> {
        slope_of(&self.to_vec()).map(|per_sec| per_sec * 60.0)
    }

    /// The same with the first `warmup_share` of the span cut away.
    pub fn slope_per_min_after_warmup(&self, warmup_share: f64) -> Option<f64> {
        slope_per_sec(&self.to_vec(), warmup_share).map(|per_sec| per_sec * 60.0)
    }

    /// Seconds between the oldest and the newest reading.
    pub fn span_secs(&self) -> f32 {
        match (self.iter().next(), self.latest()) {
            (Some(first), Some(last)) => last.0 - first.0,
            _ => 0.0,
        }
    }

    /// Readings after the warm-up, which is what a verdict rests on.
    pub fn after_warmup(&self, warmup_share: f64) -> Vec<(f32, f64)> {
        tail(&self.to_vec(), warmup_share)
    }

    /// Frames longer than `factor` medians, and their period.
    pub fn stutters(&self, factor: f64) -> Stutters {
        stutters(&self.to_vec(), factor)
    }
}

/// What kind of number a track carries, so a drawer can group the panel
/// without matching on names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Group {
    /// Milliseconds: frame, CPU, GPU passes.
    Time,
    /// Megabytes.
    Memory,
    /// Entities, assets, lights, triangles, draw calls.
    Counts,
    /// Added by the game through `add_debug_metric`.
    Custom,
}

impl Group {
    /// Name for the report and the panel heading.
    pub fn label(self) -> &'static str {
        match self {
            Self::Time => "time",
            Self::Memory => "memory",
            Self::Counts => "counts",
            Self::Custom => "custom",
        }
    }
}

/// One named metric: a fine ring of recent readings for percentiles and a
/// coarse one, a reading a second, for the trend over the whole run.
///
/// Two rings rather than one because the questions differ. "How is the frame
/// doing now" wants every frame of the last few seconds; "is memory climbing"
/// wants the whole run, and keeping every frame of a five-minute run only to
/// sort it would cost more than the leak.
#[derive(Debug, Clone)]
pub struct Track {
    name: String,
    unit: String,
    group: Group,
    /// What the number is about when the name alone will not say: a component
    /// path, an asset kind, a render pass.
    detail: Option<String>,
    /// False when this machine cannot measure it. Then the rings stay empty
    /// and a drawer shows a dash, never a zero.
    known: bool,
    /// Lower is better for a frame time, higher for frames per second.
    lower_is_better: bool,
    recent: Series,
    history: Series,
    /// Seconds of the reading that opened the second being averaged.
    bucket_at: f32,
    bucket_sum: f64,
    bucket_count: u32,
    /// Worst reading taken before the run settled. Kept apart from the
    /// percentiles so loading can be shown rather than hidden.
    startup_worst: Option<f64>,
}

impl Track {
    /// A track that can be measured.
    pub fn new(name: impl Into<String>, unit: impl Into<String>, group: Group, recent: usize, history: usize) -> Self {
        Self {
            name: name.into(),
            unit: unit.into(),
            group,
            detail: None,
            known: true,
            lower_is_better: true,
            recent: Series::new(recent),
            history: Series::new(history),
            bucket_at: f32::NAN,
            bucket_sum: 0.0,
            bucket_count: 0,
            startup_worst: None,
        }
    }

    /// A track this machine cannot measure. It keeps its name and unit so the
    /// panel and the report can say "unknown" in the right row.
    pub fn unknown(name: impl Into<String>, unit: impl Into<String>, group: Group) -> Self {
        Self { known: false, ..Self::new(name, unit, group, 0, 0) }
    }

    /// Marks the track as higher-is-better, for frames per second and the like.
    pub fn higher_is_better(mut self) -> Self {
        self.lower_is_better = false;
        self
    }

    /// Attaches the detail shown next to the name.
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// Stable identifier, for example `frame` or `memory.footprint`.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Unit of every reading: `ms`, `MB`, `count`, or whatever the game gave.
    pub fn unit(&self) -> &str {
        &self.unit
    }

    /// Which panel group it belongs to.
    pub fn group(&self) -> Group {
        self.group
    }

    /// Extra words about the number, if any.
    pub fn detail(&self) -> Option<&str> {
        self.detail.as_deref()
    }

    /// Replaces the detail at run time, as a leak hunter narrows its guess.
    pub fn set_detail(&mut self, detail: Option<String>) {
        self.detail = detail;
    }

    /// False when the machine cannot measure this at all.
    pub fn known(&self) -> bool {
        self.known
    }

    /// True when a smaller reading is the better one.
    pub fn lower_is_better(&self) -> bool {
        self.lower_is_better
    }

    /// Every recent reading, for the graph.
    pub fn recent(&self) -> &Series {
        &self.recent
    }

    /// One reading a second over the whole run, for the trend.
    pub fn history(&self) -> &Series {
        &self.history
    }

    /// Percentiles of the recent ring as of the last refresh.
    pub fn stats(&self) -> Option<Stats> {
        self.recent.stats()
    }

    /// The newest reading, or `None` while nothing is measured. Falls back to
    /// the trend while the run is still settling and the fine ring is empty,
    /// so a panel shows a number rather than a blank row at startup.
    pub fn latest(&self) -> Option<f64> {
        self.recent.latest().or_else(|| self.history.latest()).map(|p| p.1)
    }

    /// Trend over the run, units per minute, warm-up cut away.
    pub fn slope_per_min(&self, warmup_share: f64) -> Option<f64> {
        self.history.slope_per_min_after_warmup(warmup_share)
    }

    /// Adds a reading to the trend only, leaving the percentiles alone.
    ///
    /// For the stretch at the start of a run where a frame means loading
    /// rather than playing: building shader pipelines takes seconds, and one
    /// 32-second frame in a 5-second run makes p99 read 32 000 ms, which is
    /// true of the window and useless as an answer to "how is it running". The
    /// trend still sees it, so nothing is hidden from the report.
    pub fn push_history_only(&mut self, at: f32, value: f64) {
        if value.is_finite() {
            self.startup_worst = Some(self.startup_worst.map_or(value, |worst| worst.max(value)));
        }
        self.push_inner(at, value, false);
    }

    /// Worst reading of the stretch before the run settled -- the loading
    /// spike, shown on its own rather than buried in a percentile or dropped.
    /// `None` when the run had no settle window or took no readings in it.
    pub fn startup_worst(&self) -> Option<f64> {
        self.startup_worst
    }

    /// Adds a reading. Fills the fine ring every time and the coarse one once a
    /// second, with the mean of that second: a single long frame must not look
    /// like a step in the trend.
    pub fn push(&mut self, at: f32, value: f64) {
        self.push_inner(at, value, true);
    }

    fn push_inner(&mut self, at: f32, value: f64, to_recent: bool) {
        if !self.known {
            return;
        }
        if to_recent {
            self.recent.push(at, value);
        }
        if !at.is_finite() || !value.is_finite() {
            return;
        }
        if !self.bucket_at.is_finite() {
            self.bucket_at = at;
        }
        // Close the second before taking the reading in, or the reading that
        // opens the next second gets averaged into the one that just ended.
        if at - self.bucket_at >= 1.0 {
            if self.bucket_count > 0 {
                self.history.push(self.bucket_at, self.bucket_sum / f64::from(self.bucket_count));
            }
            self.bucket_at = at;
            self.bucket_sum = 0.0;
            self.bucket_count = 0;
        }
        self.bucket_sum += value;
        self.bucket_count += 1;
    }

    /// Closes the running second, so the last partial one reaches the trend.
    /// Called once when a run ends, never mid-run.
    pub fn flush(&mut self) {
        if self.bucket_count > 0 && self.bucket_at.is_finite() {
            self.history.push(self.bucket_at, self.bucket_sum / f64::from(self.bucket_count));
            self.bucket_sum = 0.0;
            self.bucket_count = 0;
        }
    }

    /// Turns an unknown track into a measurable one.
    ///
    /// A reading that arrives after the row was marked unknown means the
    /// machine can measure it after all, and that is the normal case, not an
    /// odd one: the first GPU pass times and the first memory probe both
    /// arrive a few frames into a run. Without this a row marked unknown on
    /// frame one would read "unknown" for the rest of the run however well the
    /// measurement worked -- the exact silent failure the whole crate is
    /// written to avoid.
    pub fn becomes_known(&mut self, recent: usize, history: usize) {
        if self.known {
            return;
        }
        self.known = true;
        self.recent = Series::new(recent);
        self.history = Series::new(history);
        self.bucket_at = f32::NAN;
        self.bucket_sum = 0.0;
        self.bucket_count = 0;
    }

    /// Recomputes the percentiles of the recent ring.
    pub fn refresh(&mut self) -> Stats {
        self.recent.refresh()
    }

    /// Forgets every reading of both rings.
    pub fn clear(&mut self) {
        self.recent.clear();
        self.history.clear();
        self.bucket_at = f32::NAN;
        self.bucket_sum = 0.0;
        self.bucket_count = 0;
        self.startup_worst = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_keeps_the_newest_and_never_grows() {
        let mut series = Series::new(4);
        for k in 0..100 {
            series.push(k as f32, f64::from(k));
        }
        assert_eq!(series.len(), 4);
        assert_eq!(series.capacity(), 4);
        assert_eq!(series.to_vec(), vec![(96.0, 96.0), (97.0, 97.0), (98.0, 98.0), (99.0, 99.0)]);
        assert_eq!(series.latest(), Some((99.0, 99.0)));
        assert_eq!(series.pushed(), 100);
    }

    #[test]
    fn a_long_run_costs_the_same_memory_as_a_short_one() {
        let mut series = Series::new(256);
        series.push(0.0, 0.0);
        let before = series.capacity();
        for k in 0..1_000_000u32 {
            series.push(k as f32, f64::from(k % 97));
        }
        assert_eq!(series.capacity(), before, "the ring must not reallocate");
        assert_eq!(series.len(), 256);
    }

    #[test]
    fn capacity_zero_keeps_nothing_and_does_not_panic() {
        let mut series = Series::new(0);
        series.push(1.0, 2.0);
        assert!(series.is_empty());
        assert_eq!(series.latest(), None);
        assert_eq!(series.refresh().count, 0);
        assert_eq!(series.slope_per_min(), None);
    }

    #[test]
    fn a_nan_reading_is_dropped_whole() {
        let mut series = Series::new(8);
        series.push(0.0, 1.0);
        series.push(1.0, f64::NAN);
        series.push(f32::INFINITY, 2.0);
        series.push(2.0, 3.0);
        assert_eq!(series.to_vec(), vec![(0.0, 1.0), (2.0, 3.0)]);
        assert_eq!(series.refresh().count, 2);
    }

    #[test]
    fn stats_are_cached_until_the_next_push() {
        let mut series = Series::new(8);
        assert_eq!(series.stats(), None, "nothing measured yet");
        for k in 0..8 {
            series.push(k as f32, f64::from(k));
        }
        let fresh = series.refresh();
        assert_eq!(series.stats(), Some(fresh));
        assert_eq!(series.refresh(), fresh);
        series.push(9.0, 100.0);
        assert_eq!(series.stats(), Some(fresh), "stale until refresh, by design");
        assert_eq!(series.refresh().worst, 100.0);
    }

    #[test]
    fn track_averages_each_second_into_the_history() {
        let mut track = Track::new("frame", "ms", Group::Time, 512, 64);
        // Ten readings a second for five seconds, value equal to the second.
        for k in 0..50 {
            let at = k as f32 * 0.1;
            track.push(at, f64::from(k / 10));
        }
        track.flush();
        let history = track.history().to_vec();
        assert_eq!(history.len(), 5, "a reading a second: {history:?}");
        assert!((history[0].1 - 0.0).abs() < 1e-9);
        assert!((history[4].1 - 4.0).abs() < 1e-9);
        assert_eq!(track.recent().len(), 50);
    }

    #[test]
    fn an_unknown_track_stays_empty() {
        let mut track = Track::unknown("gpu.pass", "ms", Group::Time);
        track.push(1.0, 5.0);
        assert!(!track.known());
        assert_eq!(track.latest(), None);
        assert_eq!(track.slope_per_min(1.0 / 3.0), None);
    }

    /// The first GPU pass times and the first memory probe arrive a few frames
    /// late. A row marked unknown on frame one must be able to recover, or it
    /// reads "unknown" for the rest of the run while the measurement works.
    #[test]
    fn an_unknown_track_recovers_when_a_reading_finally_arrives() {
        let mut track = Track::unknown("memory.process", "MB", Group::Memory);
        track.push(1.0, 500.0);
        assert_eq!(track.latest(), None, "still unknown, nothing kept");

        track.becomes_known(512, 1800);
        assert!(track.known());
        for second in 0..10 {
            track.push(f64::from(second) as f32, 500.0);
        }
        assert_eq!(track.latest(), Some(500.0));
        assert_eq!(track.recent().len(), 10);
    }

    #[test]
    fn becoming_known_twice_does_not_lose_the_readings() {
        let mut track = Track::unknown("x", "MB", Group::Memory);
        track.becomes_known(8, 8);
        track.push(0.0, 1.0);
        track.becomes_known(8, 8);
        assert_eq!(track.latest(), Some(1.0), "a second call must be a no-op");
    }

    #[test]
    fn track_slope_reads_in_units_per_minute() {
        let mut track = Track::new("memory", "MB", Group::Memory, 16, 600);
        // Two megabytes a second for five minutes: 120 MB a minute.
        for k in 0..300 {
            track.push(k as f32, 100.0 + 2.0 * f64::from(k));
        }
        track.flush();
        let per_min = track.slope_per_min(1.0 / 3.0).expect("enough history");
        assert!((per_min - 120.0).abs() < 1.0, "{per_min}");
    }

    /// One 32-second frame while shaders compile would make p99 read 32 000 ms
    /// on a short run: true of the window, useless as an answer.
    #[test]
    fn loading_frames_reach_the_trend_but_not_the_percentiles() {
        let mut track = Track::new("cpu.render", "ms", Group::Time, 512, 64);
        track.push_history_only(0.0, 32_000.0);
        track.push_history_only(1.0, 2500.0);
        for second in 2..40 {
            track.push(f64::from(second) as f32, 16.0);
        }
        track.flush();
        let stats = track.refresh();
        assert_eq!(stats.worst, 16.0, "the loading frames must stay out of the percentiles");
        assert_eq!(stats.p99, 16.0);
        assert_eq!(stats.count, 38);
        // Loading is shown on its own rather than hidden.
        assert_eq!(track.startup_worst(), Some(32_000.0));
        // The trend keeps every reading, so the report hides nothing.
        let trend = track.history().to_vec();
        assert!(trend.iter().any(|p| p.1 > 30_000.0), "{trend:?}");
    }

    #[test]
    fn the_latest_reading_falls_back_to_the_trend_while_settling() {
        let mut track = Track::new("frame", "ms", Group::Time, 512, 64);
        track.push_history_only(0.0, 900.0);
        track.push_history_only(1.5, 20.0);
        assert_eq!(track.recent().len(), 0, "nothing in the percentile window yet");
        assert_eq!(track.latest(), Some(900.0), "a panel needs a number, not a blank");
    }

    #[test]
    fn clearing_a_track_leaves_it_as_new() {
        let mut track = Track::new("x", "count", Group::Counts, 8, 8);
        for k in 0..20 {
            track.push(k as f32, f64::from(k));
        }
        track.clear();
        assert_eq!(track.latest(), None);
        assert!(track.history().is_empty());
        track.push(0.0, 7.0);
        assert_eq!(track.latest(), Some(7.0));
    }
}
