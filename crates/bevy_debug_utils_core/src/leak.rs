//! Which series is growing, how fast, and what to blame.
//!
//! The question a leak hunt has to answer is not "is memory up" but "which
//! number is up and whose". So a finding carries the track's name, its unit,
//! the growth per minute and, when the collector knew one, the component path
//! or asset kind behind it.

use serde::{Deserialize, Serialize};

use crate::series::{Group, Track};

/// What a growing series means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// A series the tool owns and understands: memory, entities, assets.
    /// Growth here is a defect until proven otherwise.
    Leak,
    /// A series the game added. The tool has no idea what it counts: a score,
    /// a distance walked and a waypoint reached all climb forever and none of
    /// them is a bug. Reported as "rising", never as a leak, and never firm.
    Rising,
}

impl Kind {
    /// Verb for one line of text.
    pub fn verb(self) -> &'static str {
        match self {
            Self::Leak => "leaking",
            Self::Rising => "rising",
        }
    }
}

/// One growing series.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Leak {
    /// Whether this is a defect or just a number that climbs.
    pub kind: Kind,
    /// Track that grows, for example `entities.component` or `memory.process`.
    pub series: String,
    /// Unit of the growth: `MB`, `count`, whatever the track carries.
    pub unit: String,
    /// Growth, units per minute. Theil-Sen over the run after the warm-up.
    pub per_min: f64,
    /// The same as a share of the first reading after the warm-up, percent per
    /// minute. `None` when the run started at zero and a share means nothing.
    pub share_per_min: Option<f64>,
    /// Reading at the end of the run.
    pub latest: Option<f64>,
    /// What to blame: a component path, an asset kind, a render pass.
    pub detail: Option<String>,
    /// How much the finding is worth.
    pub confidence: Confidence,
    /// Seconds the verdict rests on, warm-up already cut away.
    pub judged_secs: f64,
}

impl Leak {
    /// One line for a log or a panel.
    ///
    /// The verb follows the confidence, not the growth. A reader takes in one
    /// word and stops, so "leaking" is reserved for a verdict the run can
    /// actually support; anything short of that says it is not sure, in the
    /// same breath as the number.
    pub fn summary(&self) -> String {
        let who = self.detail.as_deref().map_or(String::new(), |d| format!(" ({d})"));
        let share = self.share_per_min.map_or(String::new(), |s| format!(", {s:+.1}%/min"));
        format!(
            "{}{who} {}: {:+.2} {}/min{share} over {:.0}s",
            self.series,
            self.verb(),
            self.per_min,
            self.unit,
            self.judged_secs,
        )
    }

    /// What this finding may be called out loud.
    pub fn verb(&self) -> String {
        match self.confidence {
            Confidence::Firm => self.kind.verb().to_owned(),
            Confidence::Weak => format!("may be {}, run longer", self.kind.verb()),
        }
    }
}

/// How much a finding is worth, given how long the run was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Confidence {
    /// The run was long enough and the growth is far above the threshold.
    Firm,
    /// Growth is there but close to the threshold, or the run is short of the
    /// length the settings ask for. Worth another run, not a bug report yet.
    Weak,
}

impl Confidence {
    /// Word for the report.
    pub fn label(self) -> &'static str {
        match self {
            Self::Firm => "firm",
            Self::Weak => "weak, run longer",
        }
    }
}

/// When a track counts as leaking.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct LeakRules {
    /// Megabytes a minute above which a memory track is a finding.
    pub memory_mb_per_min: f64,
    /// Items a minute above which a counter is a finding.
    pub count_per_min: f64,
    /// Percent of the starting value a minute. A track must cross this *and*
    /// the absolute threshold above: a handful of entities on a scene of ten is
    /// a big share and no leak, and 0.3% of a million is no leak either.
    pub share_percent_per_min: f64,
    /// A run shorter than this is judged, but every finding is weak. Loading
    /// can creep past the warm-up, and a short run reads it as a leak. This is
    /// the length of the whole run, not of the part left after the warm-up.
    pub firm_from_secs: f64,
    /// Share of the run cut off the front before judging.
    pub warmup_share: f64,
    /// A run with less than this much left after the warm-up gets no findings
    /// at all.
    ///
    /// Six readings are enough for a slope and nowhere near enough for a
    /// verdict: twenty seconds into a run the readings are the scene loading,
    /// and the honest trend through them is hundreds of megabytes a minute. A
    /// panel that prints that has told the reader a lie in the only word they
    /// will remember. Below this the answer is "still warming up".
    pub judge_from_secs: f64,
    /// At most this many findings, the fastest growth first. Keeps a panel
    /// readable when a whole archetype family grows at once.
    pub most: usize,
    /// Also report the game's own metrics when they climb.
    ///
    /// Off by default, and that is not timidity. The tool knows what
    /// `entities` and `memory.process` mean; it has no idea what a metric
    /// called `score` means. A score, a distance walked, a waypoint count and
    /// a frame counter all climb for ever and none of them is a bug, so
    /// reporting them would fill the list with noise and teach a reader to
    /// stop looking at it. Switched on, they are reported as "rising" and
    /// never as firm.
    pub watch_custom: bool,
}

impl Default for LeakRules {
    fn default() -> Self {
        Self {
            memory_mb_per_min: 2.0,
            count_per_min: 30.0,
            share_percent_per_min: 0.5,
            firm_from_secs: 300.0,
            warmup_share: 1.0 / 3.0,
            judge_from_secs: 60.0,
            most: 12,
            watch_custom: false,
        }
    }
}

impl LeakRules {
    /// Absolute threshold for a track's group, in the track's own unit.
    /// `None` where the tool does not know the unit and so cannot have one.
    fn threshold(&self, group: Group) -> Option<f64> {
        match group {
            Group::Memory => Some(self.memory_mb_per_min),
            Group::Counts => Some(self.count_per_min),
            Group::Time | Group::Custom => None,
        }
    }

    /// Whether a track of this group is judged at all.
    fn judges(&self, group: Group) -> bool {
        match group {
            // A frame that slowly lengthens is worth knowing and is reported
            // as a budget check; calling it a leak would be the wrong word.
            Group::Time => false,
            Group::Custom => self.watch_custom,
            Group::Memory | Group::Counts => true,
        }
    }
}

/// Picks the growing tracks out of a run, fastest growth first.
pub fn scan<'a>(tracks: impl IntoIterator<Item = &'a Track>, rules: &LeakRules) -> Vec<Leak> {
    let mut found: Vec<Leak> = tracks
        .into_iter()
        .filter(|track| track.known() && rules.judges(track.group()))
        .filter_map(|track| judge(track, rules))
        .collect();
    found.sort_by(|a, b| b.per_min.total_cmp(&a.per_min));
    found.truncate(rules.most);
    found
}

/// Judges one track. `None` when it does not grow, or when there is too little
/// to judge -- silence is better than a guess.
pub fn judge(track: &Track, rules: &LeakRules) -> Option<Leak> {
    let kept = track.history().after_warmup(rules.warmup_share);
    let per_min = crate::stats::slope_of(&kept)? * 60.0;
    if per_min <= 0.0 {
        return None;
    }
    let first = kept.first().map(|p| p.1).unwrap_or(0.0);
    let share_per_min = (first.abs() > f64::EPSILON).then_some(per_min / first * 100.0);
    let judged_secs = f64::from(kept.last()?.0 - kept.first()?.0);
    // Still warming up: say nothing rather than something wrong.
    if judged_secs < rules.judge_from_secs {
        return None;
    }
    let over_share = share_per_min.map(|share| share >= rules.share_percent_per_min);
    let passes = match rules.threshold(track.group()) {
        // Both thresholds. A share without an absolute floor cries over three
        // entities; an absolute without a share cries over three in a million.
        Some(absolute) => per_min >= absolute && over_share.unwrap_or(true),
        // No absolute threshold to lean on, so the share has to exist and
        // clear its own. A series that starts at zero has no share at all,
        // and 1 a minute from zero is not news.
        None => over_share == Some(true),
    };
    if !passes {
        return None;
    }
    let kind = match track.group() {
        Group::Custom => Kind::Rising,
        _ => Kind::Leak,
    };
    let far_over = rules.threshold(track.group()).is_none_or(|absolute| per_min >= absolute * 3.0);
    Some(Leak {
        kind,
        series: track.name().to_owned(),
        unit: track.unit().to_owned(),
        per_min,
        share_per_min,
        latest: track.history().latest().map(|p| p.1),
        detail: track.detail().map(str::to_owned),
        // A metric the tool does not understand is never firm, however fast it
        // climbs: only the game knows whether climbing is what it is for.
        confidence: if kind == Kind::Leak && f64::from(track.history().span_secs()) >= rules.firm_from_secs && far_over
        {
            Confidence::Firm
        } else {
            Confidence::Weak
        },
        judged_secs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A track of `secs` readings a second, value `start + per_sec * t`.
    fn track(name: &str, unit: &str, group: Group, start: f64, per_sec: f64, secs: u32) -> Track {
        let mut track = Track::new(name, unit, group, 64, 4096);
        for k in 0..secs {
            track.push(k as f32, start + per_sec * f64::from(k));
        }
        track.flush();
        track
    }

    #[test]
    fn a_growing_entity_count_is_found_and_named() {
        let mut grows = track("entities.component", "count", Group::Counts, 1000.0, 2.0, 400);
        grows.set_detail(Some("bevy_render::mesh::Mesh3d".into()));
        let leaks = scan([&grows], &LeakRules::default());
        assert_eq!(leaks.len(), 1);
        assert_eq!(leaks[0].series, "entities.component");
        assert_eq!(leaks[0].detail.as_deref(), Some("bevy_render::mesh::Mesh3d"));
        assert!((leaks[0].per_min - 120.0).abs() < 1.0, "{:?}", leaks[0].per_min);
        assert_eq!(leaks[0].confidence, Confidence::Firm);
        assert!(leaks[0].summary().contains("Mesh3d"), "{}", leaks[0].summary());
    }

    #[test]
    fn a_growing_memory_track_is_found() {
        let leaks = scan([&track("memory.process", "MB", Group::Memory, 500.0, 0.2, 400)], &LeakRules::default());
        assert_eq!(leaks.len(), 1);
        assert!((leaks[0].per_min - 12.0).abs() < 0.5, "{}", leaks[0].per_min);
    }

    #[test]
    fn a_steady_run_raises_no_false_alarm() {
        let flat = track("memory.process", "MB", Group::Memory, 500.0, 0.0, 400);
        let counts = track("entities", "count", Group::Counts, 9000.0, 0.0, 400);
        assert!(scan([&flat, &counts], &LeakRules::default()).is_empty());
    }

    #[test]
    fn noise_without_a_trend_raises_no_alarm() {
        let mut jittery = Track::new("memory.process", "MB", Group::Memory, 64, 4096);
        for k in 0..400 {
            // Swings 80 MB with no direction; a slope must see through it.
            jittery.push(k as f32, 500.0 + f64::from(k % 7) * 12.0);
        }
        jittery.flush();
        assert!(scan([&jittery], &LeakRules::default()).is_empty());
    }

    #[test]
    fn warm_up_growth_alone_is_not_a_leak() {
        let mut warm = Track::new("memory.process", "MB", Group::Memory, 64, 4096);
        for k in 0..400 {
            warm.push(k as f32, if k < 120 { 200.0 + f64::from(k) * 3.0 } else { 560.0 });
        }
        warm.flush();
        assert!(scan([&warm], &LeakRules::default()).is_empty());
    }

    #[test]
    fn slow_growth_under_the_threshold_is_left_alone() {
        // 0.6 MB a minute, under the 2 MB rule.
        let slow = track("memory.process", "MB", Group::Memory, 500.0, 0.01, 400);
        assert!(scan([&slow], &LeakRules::default()).is_empty());
    }

    #[test]
    fn a_few_entities_on_a_tiny_scene_are_not_a_leak() {
        // 12 a minute is a big share of 10, and under the absolute rule.
        let tiny = track("entities", "count", Group::Counts, 10.0, 0.2, 400);
        assert!(scan([&tiny], &LeakRules::default()).is_empty());
    }

    #[test]
    fn a_short_run_gives_a_weak_finding_not_a_firm_one() {
        // 150 s run leaves 100 s after the warm-up: enough to judge, not
        // enough to be sure.
        let short = track("memory.process", "MB", Group::Memory, 500.0, 0.5, 150);
        let leaks = scan([&short], &LeakRules::default());
        assert_eq!(leaks.len(), 1);
        assert_eq!(leaks[0].confidence, Confidence::Weak);
        let words = leaks[0].summary();
        assert!(words.contains("may be leaking"), "{words}");
        assert!(!words.starts_with("memory.process leaking"), "{words}");
    }

    /// The failure this prevents: twenty seconds in, the readings are the
    /// scene loading, and the honest trend through them is a few thousand
    /// megabytes a minute. Printing "leaking" there is a lie in the one word
    /// the reader will remember.
    #[test]
    fn a_run_that_is_still_warming_up_says_nothing_at_all() {
        let mut loading = Track::new("memory.process", "MB", Group::Memory, 64, 4096);
        for second in 0..20 {
            loading.push(second as f32, 200.0 + f64::from(second) * 40.0);
        }
        loading.flush();
        assert!(
            scan([&loading], &LeakRules::default()).is_empty(),
            "a 20 s run must not accuse anything: {:#?}",
            scan([&loading], &LeakRules::default())
        );
        // The trend itself is there for anyone who asks for it directly.
        assert!(judge(&loading, &LeakRules { judge_from_secs: 0.0, ..LeakRules::default() }).is_some());
    }

    #[test]
    fn a_firm_finding_is_the_only_one_that_says_leaking_plainly() {
        let long = track("memory.process", "MB", Group::Memory, 500.0, 0.5, 500);
        let leaks = scan([&long], &LeakRules::default());
        assert_eq!(leaks[0].confidence, Confidence::Firm);
        assert_eq!(leaks[0].verb(), "leaking");
        assert!(leaks[0].summary().contains("memory.process leaking"), "{}", leaks[0].summary());
    }

    /// A score, a distance walked, a waypoint count: all climb for ever, none
    /// is a bug. Left out by default, and never firm even when asked for.
    #[test]
    fn a_games_own_counter_climbing_from_zero_is_not_a_leak() {
        // One a minute from zero -- the shape of a score.
        let score = track("score", "points", Group::Custom, 0.0, 1.0 / 60.0, 400);
        assert!(scan([&score], &LeakRules::default()).is_empty(), "off by default");

        let watched = LeakRules { watch_custom: true, ..LeakRules::default() };
        let found = scan([&score], &watched);
        assert_eq!(found.len(), 1, "asked for, so reported");
        assert_eq!(found[0].kind, Kind::Rising, "not a leak: the tool cannot know");
        assert_eq!(found[0].confidence, Confidence::Weak, "never firm");
        assert!(found[0].summary().contains("rising"), "{}", found[0].summary());
        assert!(!found[0].summary().contains("leak"), "{}", found[0].summary());
    }

    #[test]
    fn a_games_own_counter_that_races_is_still_only_rising() {
        let fast = track("distance", "m", Group::Custom, 10.0, 100.0, 600);
        let watched = LeakRules { watch_custom: true, ..LeakRules::default() };
        let found = scan([&fast], &watched);
        assert_eq!(found[0].confidence, Confidence::Weak);
        assert_eq!(found[0].kind, Kind::Rising);
    }

    #[test]
    fn a_counter_starting_at_zero_still_needs_an_absolute_threshold() {
        // Counts group: from zero, so there is no share; the absolute rule
        // must still hold. 6 a minute is under the 30 a minute rule.
        let slow = track("entities", "count", Group::Counts, 0.0, 0.1, 400);
        assert!(scan([&slow], &LeakRules::default()).is_empty());
        let fast = track("entities", "count", Group::Counts, 0.0, 2.0, 400);
        assert_eq!(scan([&fast], &LeakRules::default()).len(), 1);
    }

    #[test]
    fn frame_time_is_never_called_a_leak() {
        let slower = track("frame", "ms", Group::Time, 16.0, 0.05, 400);
        assert!(scan([&slower], &LeakRules::default()).is_empty());
    }

    #[test]
    fn the_fastest_growth_comes_first_and_the_list_is_capped() {
        let tracks: Vec<Track> = (1..=20)
            .map(|k| track(&format!("entities.c{k}"), "count", Group::Counts, 1000.0, f64::from(k), 400))
            .collect();
        let leaks = scan(tracks.iter(), &LeakRules::default());
        assert_eq!(leaks.len(), LeakRules::default().most);
        assert_eq!(leaks[0].series, "entities.c20");
        assert!(leaks[0].per_min > leaks[1].per_min);
    }
}
