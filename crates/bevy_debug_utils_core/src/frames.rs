//! The last frames, stage by stage, and what they say about a stutter.
//!
//! Percentiles tell you that a run stutters. They never tell you *which*
//! frame, *what* it was doing, or whether the picture even stuttered: a run
//! whose frames are all 16 ms can still look broken, and a run with one 80 ms
//! frame can look fine. So this keeps the last frames whole -- every stage,
//! every event that landed in them -- and names three different faults apart.
//!
//! - **Spike** (hitch): one frame far longer than its neighbours. The culprit
//!   is the stage that grew most over its own usual value, in milliseconds,
//!   and the events recorded in that frame say what it was doing.
//! - **Stutter** (bad frame pacing): frames that reach the screen after a
//!   different number of display steps -- one, then two, then one. The eye
//!   reads that as a jerk though no frame need be slow, and an instrument that
//!   watches only frame times will swear everything is fine. Thirty frames a
//!   second look smooth when every frame takes one step; two hundred look torn
//!   when they do not.
//! - **Time the game did not spend**, of which there are two kinds and the
//!   instrument reports the one it measured, never the one it likes:
//!   *the machine was late handing out cores* -- a heartbeat thread that
//!   sleeps a millisecond at a time woke that late, so the scheduler was busy
//!   elsewhere; or *our own thread waited* -- its own processor clock shows it
//!   spent almost nothing on a core while the machine was handing them out, so
//!   it sat on a lock, a read or something nobody timed. Neither is ever
//!   inferred from "no stage grew": an unmeasured stage looks the same from
//!   the outside, and guessing between them is how an instrument sends someone
//!   after the wrong bug. With no reading the verdict is "unknown, not
//!   measured".
//!
//! Every spike is kept whole for the whole run, never averaged away and never
//! lost when the ring wraps: it is the one per cent of frames that ruins a
//! run. Alongside them the instrument reports `1% low` and `0.1% low`, the two
//! numbers players use for exactly this.
//!
//! Load from other programs is recorded beside a spike, never as its cause: an
//! indexer taking 92 % of the machine is a fact worth knowing and not a
//! verdict.
//!
//! # Two threads, not one
//!
//! With pipelined rendering the main world and the render world run at the
//! same time. Adding their stages together would say a 16 ms frame spent 24 ms
//! working, so they are judged apart: each side has its own total, and a frame
//! is as long as its slower side.

use crate::json::Json;

/// Which language the instrument speaks to a person. The code, the field names
/// and the JSON stay English whatever this says; only the lines a person reads
/// change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lang {
    /// English.
    #[default]
    En,
    /// Russian.
    Ru,
}

/// Stages of one frame, milliseconds, split by the thread that runs them.
///
/// These do not add up to [`Frame::total`] and are not meant to: the two sides
/// run at once. See [`Stages::main_side`] and [`Stages::render_side`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stages {
    /// Main thread: the main world's schedules, `First` to `Last`.
    pub main: f32,
    /// Main thread: waiting for the render world to take the frame before
    /// this one. A frame held up by the renderer or by the screen spends its
    /// time here, seen from the main thread -- and the render stages of the
    /// *previous* frame say what held it up.
    pub wait_render: f32,
    /// Main thread: handing the frame over, once the render world is free.
    pub extract: f32,
    /// Render thread: preparing and queueing the render commands.
    pub prepare: f32,
    /// Render thread: recording and submitting them.
    pub render: f32,
    /// Render thread: waiting for the screen's next texture, and presenting.
    pub present: f32,
    /// What the device itself reported, when it can be asked.
    pub gpu: f32,
}

/// How many stages a frame has.
pub const STAGES: usize = 7;

impl Stages {
    /// Name and value of each stage, in the order they happen.
    pub fn named(&self) -> [(&'static str, f32); STAGES] {
        [
            ("main", self.main),
            ("wait for render", self.wait_render),
            ("extract", self.extract),
            ("prepare", self.prepare),
            ("render", self.render),
            ("present", self.present),
            ("gpu", self.gpu),
        ]
    }

    /// The same names in the language a person reads. The English ones stay
    /// in the JSON and in the code whatever this says, so one script reads
    /// every report.
    pub fn say(name: &str, lang: Lang) -> &str {
        match (name, lang) {
            (_, Lang::En) => name,
            ("main", Lang::Ru) => "логика",
            ("wait for render", Lang::Ru) => "ждём рисование",
            ("extract", Lang::Ru) => "передача",
            ("prepare", Lang::Ru) => "подготовка",
            ("render", Lang::Ru) => "рисование",
            ("present", Lang::Ru) => "ждём экран",
            ("gpu", Lang::Ru) => "видеокарта",
            (other, Lang::Ru) => other,
        }
    }

    /// Everything the main thread spent on this frame, waiting included.
    pub fn main_side(&self) -> f32 {
        self.main + self.wait_render + self.extract
    }

    /// Work on the render thread, the wait for the screen included: from that
    /// thread's point of view the wait is time it cannot use.
    pub fn render_side(&self) -> f32 {
        self.prepare + self.render + self.present
    }

    /// The longer of the two sides: what a frame of this shape costs.
    pub fn accounted(&self) -> f32 {
        self.main_side().max(self.render_side())
    }
}

/// What the machine around the game was doing while a frame was made. `None`
/// where nobody measured; a missing reading is never read as zero.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Outside {
    /// How late a one-millisecond heartbeat woke while this frame was made,
    /// milliseconds past its due time. Large means the machine was not giving
    /// *any* thread a core when it asked -- which is close to, but not the
    /// same as, our own thread being held up.
    pub scheduler_late: Option<f32>,
    /// Processor time the main thread itself got this frame, milliseconds,
    /// from its own clock.
    pub main_cpu: Option<f32>,
    /// The same for the render thread.
    pub render_cpu: Option<f32>,
}

impl Outside {
    /// Processor time both our threads got, when both were asked.
    pub fn cpu(&self) -> Option<f32> {
        match (self.main_cpu, self.render_cpu) {
            (Some(main), Some(render)) => Some(main.max(render)),
            (Some(one), None) | (None, Some(one)) => Some(one),
            (None, None) => None,
        }
    }
}

/// Something that happened inside one frame and may explain its length.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    /// What happened, in the game's own words: `shader compiled: terrain`.
    pub what: String,
    /// How long it took, when the caller knew. Milliseconds.
    pub cost: Option<f32>,
}

impl Event {
    /// An event nobody timed.
    pub fn new(what: impl Into<String>) -> Self {
        Self { what: what.into(), cost: None }
    }

    /// An event the caller timed, in milliseconds.
    pub fn costing(what: impl Into<String>, ms: f32) -> Self {
        Self { what: what.into(), cost: Some(ms) }
    }
}

/// One frame as it was.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame {
    /// The engine's frame count, so a report can be matched with a log.
    pub index: u64,
    /// Seconds since the instrument started.
    pub at: f64,
    /// Start to start, milliseconds. This is the frame time a player feels.
    pub total: f32,
    /// Where the time went inside the engine.
    pub stages: Stages,
    /// What the machine around the game was doing.
    pub outside: Outside,
    /// Stages the game timed itself: `("splats: cull", 1.2)`.
    pub marks: Vec<(String, f32)>,
    /// What else happened in this frame.
    pub events: Vec<Event>,
    /// How much of the machine other programs took while this frame was made,
    /// percent of one core, when the host knows. Never a cause, only a fact.
    pub outside_load: Option<f32>,
    /// When this frame actually reached the screen, seconds on the same clock
    /// as `at`, for a platform that will say. Nothing inside an engine knows
    /// this: the number has to come from the system, and without it pacing is
    /// judged from how long frames took, which is a proxy and says so.
    pub presented: Option<f64>,
}

/// A frame longer than a display step occupies the next one too, so the count
/// is a ceiling rather than a rounding. The slack lets a frame that misses the
/// deadline by a whisker still count as one step.
const STEP_SLACK: f32 = 0.05;

impl Frame {
    /// How many display steps this frame occupied, given the step length.
    /// Zero step length means the display is unknown and the answer is 0.
    pub fn steps(&self, display_ms: f32) -> u32 {
        if display_ms <= 0.0 {
            return 0;
        }
        ((self.total / display_ms) - STEP_SLACK).ceil().max(1.0) as u32
    }

    /// Frame time that no stage of either thread accounts for, milliseconds.
    pub fn unmeasured(&self) -> f32 {
        (self.total - self.stages.accounted()).max(0.0)
    }
}

/// How many frames the ring keeps by default: ten seconds at sixty, five at a
/// hundred and twenty. The ring is for the panel; spikes and frame lengths are
/// kept for the whole run regardless, so nothing is lost when it wraps.
pub const KEPT: usize = 600;

/// How often the median of the ring is recomputed, in frames.
const USUAL_EVERY: u32 = 15;

/// How many spikes are kept whole before the instrument starts counting rather
/// than keeping. Each costs a few hundred bytes.
pub const SPIKES_KEPT: usize = 256;

/// A spike and the frames on either side of it, saved when it happened.
#[derive(Clone, Debug)]
pub struct Saved {
    /// The frame itself.
    pub frame: Frame,
    /// Its neighbours, oldest first, without the frame itself.
    pub around: Vec<Frame>,
}

/// The last frames, oldest first, plus everything worth keeping for the whole
/// run.
#[derive(Clone, Debug)]
pub struct Frames {
    ring: std::collections::VecDeque<Frame>,
    kept: usize,
    display_ms: Option<f32>,
    all_totals: Vec<f32>,
    /// When each of those frames happened, seconds. Four more bytes a frame,
    /// and without them the run's record cannot be cut at the settling time
    /// once the ring has forgotten its beginning.
    all_at: Vec<f32>,
    saved: Vec<Saved>,
    dropped: usize,
    rules: Rules,
    step_changes: usize,
    step_pairs: usize,
    about: Option<String>,
    /// The median frame, refreshed now and then rather than every frame:
    /// sorting the ring sixty times a second is a cost the game would pay for
    /// a number that moves by nothing in between.
    usual_cached: f32,
    usual_age: u32,
}

impl Default for Frames {
    fn default() -> Self {
        Self::with_capacity(KEPT)
    }
}

impl Frames {
    /// A ring that keeps this many frames for the panel.
    pub fn with_capacity(kept: usize) -> Self {
        Self {
            ring: std::collections::VecDeque::with_capacity(kept.max(1)),
            kept: kept.max(1),
            display_ms: None,
            all_totals: Vec::new(),
            all_at: Vec::new(),
            saved: Vec::new(),
            dropped: 0,
            rules: Rules::default(),
            step_changes: 0,
            step_pairs: 0,
            about: None,
            usual_cached: 0.0,
            usual_age: 0,
        }
    }

    /// Spot spikes by these rules instead of the default ones.
    pub fn with_rules(mut self, rules: Rules) -> Self {
        self.rules = rules;
        self
    }

    /// A line about the screen for the report: which monitor, how often it
    /// refreshes, how the game presents to it. Whoever knows it sets it; the
    /// report prints it as given.
    pub fn set_about(&mut self, about: Option<String>) {
        self.about = about;
    }

    /// That line, if anyone set it.
    pub fn about(&self) -> Option<&str> {
        self.about.as_deref()
    }

    /// Tell the instrument the display's step, when the platform gives it.
    /// Without it the step is estimated from the frames themselves and every
    /// verdict says which of the two it used.
    pub fn set_display_ms(&mut self, ms: Option<f32>) {
        self.display_ms = ms.filter(|ms| *ms > 0.0);
    }

    /// Says when a frame really reached the screen, seconds on the same clock
    /// as [`Frame::at`]. A game that can ask the system for this should; with
    /// it, pacing is measured instead of inferred.
    ///
    /// Arrives late by its nature, so it patches a frame already in the ring.
    pub fn presented(&mut self, index: u64, at_secs: f64) {
        if let Some(frame) = self.ring.iter_mut().rev().find(|frame| frame.index == index) {
            frame.presented = Some(at_secs);
        }
    }

    /// Remembers one frame. The ring forgets the oldest; the run's record of
    /// lengths, spikes and display steps does not.
    pub fn push(&mut self, frame: Frame) {
        self.all_totals.push(frame.total);
        self.all_at.push(frame.at as f32);
        let (display_ms, _) = self.display_ms();
        if let Some(last) = self.ring.back()
            && display_ms > 0.0
        {
            self.step_pairs += 1;
            if frame.steps(display_ms) != last.steps(display_ms) {
                self.step_changes += 1;
            }
        }
        if self.ring.len() == self.kept {
            self.ring.pop_front();
        }
        self.ring.push_back(frame);
        // Refresh the median now and then; a spike is judged against it, and
        // it moves by almost nothing between refreshes.
        self.usual_age += 1;
        if self.usual_age >= USUAL_EVERY || self.usual_cached == 0.0 {
            self.usual_cached = self.usual();
            self.usual_age = 0;
        }
        self.keep_spike();
    }

    /// Saves the frame one back from the newest when it is a spike, so it is
    /// kept with a neighbour on either side even after the ring wraps.
    fn keep_spike(&mut self) {
        let len = self.ring.len();
        if len < 3 {
            return;
        }
        let middle = len - 2;
        let usual = self.usual_cached;
        let frame = &self.ring[middle];
        let extra = frame.total - usual;
        if frame.total < usual * self.rules.spike_factor || extra < self.rules.spike_extra_ms {
            return;
        }
        if self.saved.last().is_some_and(|last| last.frame.index == frame.index) {
            return;
        }
        if self.saved.len() >= SPIKES_KEPT {
            // Keep the worst, not the first: a minute of loading would
            // otherwise fill the store and hide the stutter the person is
            // actually chasing.
            let weakest = self
                .saved
                .iter()
                .enumerate()
                .min_by(|a, b| a.1.frame.total.total_cmp(&b.1.frame.total))
                .map(|(at, saved)| (at, saved.frame.total));
            match weakest {
                Some((at, total)) if total < frame.total => {
                    self.saved.remove(at);
                }
                _ => {
                    self.dropped += 1;
                    return;
                }
            }
        }
        let frame = frame.clone();
        let around: Vec<Frame> = self
            .ring
            .iter()
            .skip(middle.saturating_sub(2))
            .take(5)
            .filter(|near| near.index != frame.index)
            .cloned()
            .collect();
        self.saved.push(Saved { frame, around });
    }

    /// The frames it holds for the panel, oldest first.
    pub fn frames(&self) -> &std::collections::VecDeque<Frame> {
        &self.ring
    }

    /// Spikes kept whole, whenever in the run they happened.
    pub fn saved(&self) -> &[Saved] {
        &self.saved
    }

    /// Every frame's length for the whole run, milliseconds.
    pub fn all_totals(&self) -> &[f32] {
        &self.all_totals
    }

    /// How many frames the ring holds.
    pub fn len(&self) -> usize {
        self.ring.len()
    }

    /// True while the ring holds nothing.
    pub fn is_empty(&self) -> bool {
        self.ring.is_empty()
    }

    /// Forgets everything and starts the run over: what loading did is not
    /// what playing does, and a spike store filled by a loading screen has no
    /// room left for the stutter somebody is chasing.
    pub fn restart(&mut self) {
        self.clear();
    }

    /// Forgets everything, ring and run alike.
    pub fn clear(&mut self) {
        self.ring.clear();
        self.all_totals.clear();
        self.all_at.clear();
        self.saved.clear();
        self.dropped = 0;
        self.step_changes = 0;
        self.step_pairs = 0;
    }

    /// The usual frame of the ring: the median total, milliseconds.
    ///
    /// Exact, and walks the ring every time. [`Frames::push`] uses the cached
    /// one instead; a verdict uses this.
    pub fn usual(&self) -> f32 {
        median(&mut self.ring.iter().map(|f| f.total).collect::<Vec<_>>())
    }

    /// The worst one per cent and one per mille of the run, milliseconds --
    /// what players call `1% low` and `0.1% low`, as a time rather than a
    /// rate. `None` while there are too few frames to mean anything.
    ///
    /// Frames from before `skip_secs` are left out: a loading screen is not
    /// how the game plays.
    pub fn lows_after(&self, skip_secs: f64) -> (Option<f32>, Option<f32>) {
        let mut from = self.settled_from(skip_secs);
        // A run shorter than the settling time would have nothing left to
        // judge, and "unknown" about a run that did happen is worse than a
        // number with loading in it. The report says what was skipped.
        if self.all_totals.len() - from.min(self.all_totals.len()) < 100 {
            from = 0;
        }
        let mut totals = self.all_totals[from.min(self.all_totals.len())..].to_vec();
        totals.sort_by(f32::total_cmp);
        let pick = |share: f32, least: usize| {
            (totals.len() >= least).then(|| {
                let k = ((totals.len() as f32) * (1.0 - share)).floor() as usize;
                totals[k.min(totals.len() - 1)]
            })
        };
        (pick(0.01, 100), pick(0.001, 1000))
    }

    /// The same over the whole run, loading included.
    pub fn lows(&self) -> (Option<f32>, Option<f32>) {
        self.lows_after(0.0)
    }

    /// Where in the run's record the settling time ends. Frames are pushed in
    /// order, so the times are sorted and the cut is found by halving.
    ///
    /// This has to come from the run's own record and not from the ring: by
    /// the time anybody asks, the ring has long forgotten the loading it is
    /// meant to cut off, and an answer read from the ring would quietly keep
    /// every loading frame in the worst one per cent.
    fn settled_from(&self, skip_secs: f64) -> usize {
        if skip_secs <= 0.0 {
            return 0;
        }
        self.all_at.partition_point(|at| f64::from(*at) < skip_secs)
    }

    /// The spikes of this run that happened after the settling time, oldest
    /// first: what a panel should be pointing at while somebody plays.
    pub fn spikes_after(&self, skip_secs: f64) -> impl Iterator<Item = &Saved> {
        self.saved.iter().filter(move |saved| saved.frame.at >= skip_secs)
    }

    /// The display step: the platform's answer when there is one, otherwise
    /// the shortest frames of the run, which is the closest thing to "one step
    /// and no waiting" a game can see from inside.
    pub fn display_ms(&self) -> (f32, bool) {
        if let Some(ms) = self.display_ms {
            return (ms, true);
        }
        let mut totals: Vec<f32> = self.ring.iter().map(|f| f.total).collect();
        if totals.is_empty() {
            return (0.0, false);
        }
        totals.sort_by(f32::total_cmp);
        // A tenth from the bottom: below the frames that waited, above the one
        // freak frame that arrived early because the one before it was late.
        let step = totals[totals.len() / 10];
        (step.clamp(1.0, 100.0), false)
    }
}

/// Why a frame took as long as it did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blame {
    /// The game was working: some stage really took that long.
    Counted,
    /// The frame waited at the end of the pipe, and the device's own time is
    /// known to be short, so it was the screen and not the device.
    WaitedForScreen,
    /// The frame waited at the end of the pipe and nobody timed the device:
    /// from here the screen and a slow device look the same.
    WaitedForScreenOrGpu,
    /// The device itself took that long, and said so.
    WaitedForGpu,
    /// Measured by the heartbeat: the machine was late handing out cores, so
    /// the time went to the machine and not to the game.
    MachineLate,
    /// Measured by the thread's own clock: it spent almost nothing on a core
    /// while the machine was handing them out, so it waited for something
    /// nobody timed -- a lock, a read, a driver.
    ThreadWaited,
    /// Time no stage accounts for, with no thread clock to say why.
    Unmeasured,
}

impl Blame {
    /// The verdict in a word or two, for a report or a panel.
    pub fn say(self, lang: Lang) -> &'static str {
        match (self, lang) {
            (Blame::Counted, Lang::En) => "computed",
            (Blame::Counted, Lang::Ru) => "считался",
            (Blame::WaitedForScreen, Lang::En) => "waited for the screen",
            (Blame::WaitedForScreen, Lang::Ru) => "ждал экран",
            (Blame::WaitedForScreenOrGpu, Lang::En) => "waited for the screen or the GPU, cannot tell apart",
            (Blame::WaitedForScreenOrGpu, Lang::Ru) => "ждал экран или видеокарту, не различить",
            (Blame::WaitedForGpu, Lang::En) => "waited for the GPU",
            (Blame::WaitedForGpu, Lang::Ru) => "ждал видеокарту",
            (Blame::MachineLate, Lang::En) => "the machine was late handing out cores",
            (Blame::MachineLate, Lang::Ru) => "машина опоздала раздать ядра",
            (Blame::ThreadWaited, Lang::En) => "our thread waited for something nobody timed",
            (Blame::ThreadWaited, Lang::Ru) => "наш поток ждал чего-то непомеренного",
            (Blame::Unmeasured, Lang::En) => "unknown, not measured",
            (Blame::Unmeasured, Lang::Ru) => "неизвестно, не измерено",
        }
    }
}

/// A frame that took far longer than its neighbours: a spike, or hitch.
#[derive(Clone, Debug, PartialEq)]
pub struct Spike {
    /// Which frame it was.
    pub index: u64,
    /// When, seconds since the instrument started.
    pub at: f64,
    /// How long the frame took, milliseconds.
    pub total: f32,
    /// How much longer than the usual frame, milliseconds.
    pub extra_ms: f32,
    /// Where the time went at all.
    pub blame: Blame,
    /// Frame time no stage accounts for, milliseconds.
    pub unmeasured_ms: f32,
    /// The stage that grew most, and by how much. `None` when no stage grew
    /// enough to explain the frame: then the instrument says it does not know
    /// rather than naming the likeliest-looking one.
    pub culprit: Option<(String, f32)>,
    /// When the time went to a frame we were waiting for rather than to this
    /// one, which frame that was. The stage named above is that frame's.
    pub culprit_frame: Option<u64>,
    /// What the frame was doing.
    pub events: Vec<Event>,
    /// What the frames on either side were doing, oldest first.
    pub around: Vec<String>,
    /// Load from other programs at that moment, percent of one core.
    pub outside_load: Option<f32>,
    /// The frame's own stages, so a report holds the raw numbers and not only
    /// the verdict drawn from them.
    pub stages: Stages,
    /// What the machine was doing, as measured.
    pub outside: Outside,
    /// The frames on either side, whole: a spike is read with its neighbours
    /// or not at all.
    pub neighbours: Vec<Frame>,
}

impl Spike {
    /// The spike in one line for a person.
    pub fn headline(&self, lang: Lang) -> String {
        let who = match (&self.culprit, lang) {
            (Some((stage, grew)), Lang::En) => format!("{stage} grew most, by {grew:.1} ms"),
            (Some((stage, grew)), Lang::Ru) => {
                format!("дольше всех вырос «{}», на {grew:.1} мс", Stages::say(stage, lang))
            }
            (None, Lang::En) => {
                format!("no stage grew; {} ({:.1} ms unaccounted)", self.blame.say(lang), self.unmeasured_ms)
            }
            (None, Lang::Ru) => {
                format!(
                    "ни одна часть не выросла; {} ({:.1} мс не объяснены)",
                    self.blame.say(lang),
                    self.unmeasured_ms
                )
            }
        };
        let doing = match (self.events.first(), lang) {
            (Some(event), Lang::En) => format!("; in this frame: {}", event.what),
            (Some(event), Lang::Ru) => format!("; в кадре: {}", event.what),
            (None, _) => String::new(),
        };
        let outside = match (self.outside_load, lang) {
            (Some(load), Lang::En) if load > 50.0 => {
                format!("; other programs took {load:.0} % alongside, link not proven")
            }
            (Some(load), Lang::Ru) if load > 50.0 => format!("; рядом чужая нагрузка {load:.0} %, связь не доказана"),
            _ => String::new(),
        };
        match lang {
            Lang::En => {
                format!(
                    "spike on frame {}: {:.1} ms too many out of {:.1}; {who}{doing}{outside}",
                    self.index, self.extra_ms, self.total
                )
            }
            Lang::Ru => {
                format!(
                    "спайк на кадре {}: лишние {:.1} мс из {:.1}; {who}{doing}{outside}",
                    self.index, self.extra_ms, self.total
                )
            }
        }
    }
}

/// How evenly the frames reached the screen: frame pacing.
#[derive(Clone, Debug, PartialEq)]
pub struct Pacing {
    /// Share of frames that took a different number of display steps than the
    /// frame before, over the whole run. Percent.
    pub share_percent: f32,
    /// How many such frames there were.
    pub count: usize,
    /// Of those in the ring, how many came with the game doing about the same
    /// work as the frame before: the engine was steady and the picture was
    /// not.
    pub same_work: usize,
    /// The display step used, milliseconds.
    pub display_ms: f32,
    /// True when the platform told us the step; false when it was guessed from
    /// the frames, and then the verdict is weaker and says so.
    pub display_known: bool,
    /// True when the steps were counted from real moments of presentation
    /// rather than from how long frames took. The second is a proxy: a frame
    /// can be short and still reach the screen late.
    pub from_presented: bool,
    /// Above this share the picture counts as uneven.
    pub limit_percent: f32,
}

impl Pacing {
    /// True when the picture is torn enough to call it a stutter. Never true
    /// while the display's step is only a guess: a run with no window sets
    /// its own pace, and calling that a stutter is an invention.
    pub fn uneven(&self) -> bool {
        self.display_known && self.share_percent > self.limit_percent
    }

    /// The pacing in one line for a person.
    pub fn headline(&self, lang: Lang) -> String {
        if !self.display_known {
            return match lang {
                Lang::En => "pacing not judged: nobody told us the display's step, and without it a frame's steps cannot be counted".into(),
                Lang::Ru => "показ не судим: шаг экрана системой не назван, а без него число шагов не посчитать".into(),
            };
        }
        let by = match (self.from_presented, lang) {
            (true, Lang::En) => ", counted from when frames reached the screen",
            (true, Lang::Ru) => ", считано по тому, когда кадры попадали на экран",
            (false, Lang::En) => ", counted from how long frames took, which is a proxy",
            (false, Lang::Ru) => ", считано по длине кадров, а это только признак",
        };
        match lang {
            Lang::En => {
                let how = "from the system";
                format!(
                    "stutter: {:.1} % of frames ({}) took a different number of display steps than the one before, {} of them with the same work; step {:.2} ms, {how}{by}",
                    self.share_percent, self.count, self.same_work, self.display_ms
                )
            }
            Lang::Ru => {
                let how = "шаг экрана от системы";
                format!(
                    "статтер: {:.1} % кадров ({}) встали на другое число шагов экрана, чем предыдущий, из них {} при той же работе; шаг {:.2} мс, {how}{by}",
                    self.share_percent, self.count, self.same_work, self.display_ms
                )
            }
        }
    }
}

/// What the instrument has to say about the run so far.
#[derive(Clone, Debug, PartialEq)]
pub struct Verdict {
    /// Spikes, worst first. At most [`Rules::name_at_most`] of them.
    pub spikes: Vec<Spike>,
    /// How many spikes there were in all, named or not.
    pub spikes_seen: usize,
    /// How many were not kept whole, because the store was full.
    pub spikes_dropped: usize,
    /// The evenness of the picture.
    pub pacing: Pacing,
    /// The usual frame of the ring, milliseconds.
    pub usual_ms: f32,
    /// The worst one per cent of frames after the settling time,
    /// milliseconds: players' `1% low`.
    pub low_1: Option<f32>,
    /// The worst one per mille, milliseconds: players' `0.1% low`.
    pub low_01: Option<f32>,
    /// How many frames the whole run drew.
    pub frames: usize,
}

impl Verdict {
    /// One line for a person: what is wrong, or that nothing is.
    pub fn headline(&self, lang: Lang) -> String {
        match (self.spikes.first(), self.pacing.uneven(), lang) {
            (Some(worst), _, _) => worst.headline(lang),
            (None, true, _) => self.pacing.headline(lang),
            (None, false, Lang::En) => {
                format!("frames are even: usual {:.1} ms, not one of {} stood out", self.usual_ms, self.frames)
            }
            (None, false, Lang::Ru) => {
                format!("кадры ровные: обычный {:.1} мс, ни один из {} не выбился", self.usual_ms, self.frames)
            }
        }
    }
}

/// How the judging is tuned.
#[derive(Clone, Copy, Debug)]
pub struct Rules {
    /// A frame is a spike when it is this many times the usual frame...
    pub spike_factor: f32,
    /// ...and at least this many milliseconds longer, so a 2 ms frame among
    /// 1 ms frames is not news.
    pub spike_extra_ms: f32,
    /// At most this many spikes are named in a verdict. The rest are counted.
    pub name_at_most: usize,
    /// Two frames count as "the same work" while the time the engine spent on
    /// them differs by less than this share of the display step.
    pub same_work: f32,
    /// Above this share of frames the picture counts as uneven, percent.
    pub uneven_percent: f32,
    /// A wait this large a share of the frame is what the frame was doing.
    pub idle_share: f32,
    /// A heartbeat this late, or a thread clock this far below the frame time
    /// nothing accounts for, is what names where the lost time went.
    pub starved_share: f32,
    /// Seconds at the start of a run that are left out of the worst one per
    /// cent and out of what the panel shows. Loading a scene honestly takes
    /// seconds, and one such frame makes `0.1 % low` read 2000 ms -- true of
    /// the run and useless as an answer to "how is it playing". Nothing is
    /// hidden: the spikes are all still in the report.
    pub settle_secs: f64,
}

impl Default for Rules {
    fn default() -> Self {
        // Two and a half: a frame that took twice its neighbour is ordinary in
        // a game that loads as it goes; one that took two and a half is not.
        Self {
            spike_factor: 2.5,
            spike_extra_ms: 8.0,
            name_at_most: 8,
            same_work: 0.35,
            uneven_percent: 5.0,
            idle_share: 0.5,
            starved_share: 0.5,
            settle_secs: 5.0,
        }
    }
}

/// Where the time of one frame went, measured rather than guessed.
pub fn blame(frame: &Frame, rules: &Rules) -> Blame {
    let total = frame.total.max(f32::EPSILON);
    let measured = frame.stages.named().iter().any(|(_, value)| *value > 0.0);
    if !measured {
        return Blame::Unmeasured;
    }
    if frame.stages.gpu > total * rules.idle_share {
        return Blame::WaitedForGpu;
    }
    if frame.stages.present > total * rules.idle_share {
        // Without the device's own time, waiting for the screen and a slow
        // device look the same from here, and saying "screen" would be a
        // guess.
        return if frame.stages.gpu > 0.0 { Blame::WaitedForScreen } else { Blame::WaitedForScreenOrGpu };
    }
    if frame.stages.accounted() >= total * rules.idle_share {
        return Blame::Counted;
    }
    // Only from a measurement: "no stage grew" looks the same for an
    // unmeasured stage, a lock, a disk read and a slow device.
    let lost = frame.unmeasured();
    if frame.outside.scheduler_late.is_some_and(|late| late >= lost * rules.starved_share) {
        // The heartbeat woke that late, so the machine was busy elsewhere.
        return Blame::MachineLate;
    }
    match frame.outside.cpu() {
        // Our own clock: the thread was handed a core and barely used it, so
        // it was waiting for something this instrument does not time.
        Some(cpu) if cpu < lost * rules.starved_share => Blame::ThreadWaited,
        _ => Blame::Unmeasured,
    }
}

/// Judges the run: spikes, their culprits, and the evenness of the picture.
pub fn judge(frames: &Frames, rules: &Rules) -> Verdict {
    let usual = frames.usual();
    let (display_ms, display_known) = frames.display_ms();
    let usual_stage: Vec<(String, f32)> = (0..STAGES)
        .map(|k| {
            let name = Stages::default().named()[k].0.to_string();
            let mut all: Vec<f32> = frames.ring.iter().map(|f| f.stages.named()[k].1).collect();
            (name, median(&mut all))
        })
        .collect();
    let usual_mark = |name: &str| -> f32 {
        // A frame without that mark counts as zero: otherwise a rare stage is
        // compared with itself and its growth always comes out nil.
        let mut all: Vec<f32> =
            frames.ring.iter().map(|f| f.marks.iter().find(|(m, _)| m == name).map_or(0.0, |(_, v)| *v)).collect();
        median(&mut all)
    };

    let mut spikes: Vec<Spike> = frames
        .saved()
        .iter()
        .map(|saved| {
            let frame = &saved.frame;
            let extra = frame.total - usual;
            let grown = |pairs: Vec<(String, f32)>| {
                pairs.into_iter().filter(|(_, grew)| *grew > extra * 0.25).max_by(|a, b| a.1.total_cmp(&b.1))
            };
            let stage = grown(
                frame
                    .stages
                    .named()
                    .iter()
                    .enumerate()
                    .map(|(s, (name, value))| ((*name).to_string(), value - usual_stage[s].1))
                    .collect(),
            );
            let mark =
                grown(frame.marks.iter().map(|(name, value)| (name.clone(), *value - usual_mark(name))).collect());
            // A stage the game timed itself is the better answer: "bake
            // chunks" says what to do, "main" only says where to look.
            let mut waited_for = None;
            let mut culprit = match (stage, mark) {
                (Some(stage), Some(mark)) if mark.1 >= stage.1 * 0.8 => Some(mark),
                (stage, mark) => stage.or(mark),
            };
            // "We waited for the render world" is where the time went, not
            // what took it: the frame that held us up is the one before, and
            // its own render stages say which part of it.
            if culprit.as_ref().is_some_and(|(name, _)| name == "wait for render")
                && let Some(before) = saved.around.iter().rfind(|near| near.index < frame.index)
                && let Some((what, took)) = [
                    ("prepare", before.stages.prepare),
                    ("render", before.stages.render),
                    ("present", before.stages.present),
                    ("gpu", before.stages.gpu),
                ]
                .into_iter()
                .max_by(|a, b| a.1.total_cmp(&b.1))
                && took > 0.0
            {
                culprit = Some((what.to_string(), took));
                waited_for = Some(before.index);
            }
            Spike {
                index: frame.index,
                at: frame.at,
                total: frame.total,
                extra_ms: extra,
                blame: blame(frame, rules),
                unmeasured_ms: frame.unmeasured(),
                culprit,
                culprit_frame: waited_for,
                events: frame.events.clone(),
                stages: frame.stages,
                outside: frame.outside,
                neighbours: saved.around.clone(),
                around: saved
                    .around
                    .iter()
                    .flat_map(|near| near.events.iter().map(move |e| format!("frame {}: {}", near.index, e.what)))
                    .collect(),
                outside_load: frame.outside_load,
            }
        })
        .collect();
    let seen = spikes.len() + frames.dropped;
    spikes.sort_by(|a, b| b.extra_ms.total_cmp(&a.extra_ms));
    spikes.truncate(rules.name_at_most);

    // Pacing counts every pair of frames, whatever the game was doing: a
    // picture that changes its step is torn even when the work behind it
    // changed too. *Why* it changed is reported beside it.
    //
    // Steps come from real moments of presentation whenever a game can get
    // them -- a frame can be short and still reach the screen a step late, and
    // only the screen knows which. Both the count of changes and "was the work
    // the same" are then read off the *same* sequence: counting changes one
    // way and work another gave 3 where it should have given 69.
    let ring: Vec<&Frame> = frames.ring.iter().collect();
    let shown: Vec<&Frame> = ring.iter().copied().filter(|frame| frame.presented.is_some()).collect();
    let from_presented = display_ms > 0.0 && shown.len() > 2 && shown.len() * 5 >= ring.len() * 4;
    let walked: &[&Frame] = if from_presented { &shown } else { &ring };
    let steps: Vec<u32> = if from_presented {
        std::iter::once(1)
            .chain(walked.windows(2).map(|pair| {
                let gap = (pair[1].presented.unwrap_or(0.0) - pair[0].presented.unwrap_or(0.0)) * 1000.0;
                ((gap as f32 / display_ms) - STEP_SLACK).ceil().max(1.0) as u32
            }))
            .collect()
    } else {
        walked.iter().map(|frame| frame.steps(display_ms)).collect()
    };
    let (mut changed, mut same_work) = (0usize, 0usize);
    for (k, pair) in walked.windows(2).enumerate() {
        if display_ms <= 0.0 || steps[k] == steps[k + 1] {
            continue;
        }
        changed += 1;
        if (pair[1].stages.accounted() - pair[0].stages.accounted()).abs() < display_ms * rules.same_work {
            same_work += 1;
        }
    }
    // Over the whole run when nobody timed the screen: the ring is five
    // seconds and a run is minutes, and a count of the ring alone would call
    // a long smooth run torn because its last five seconds were.
    let (changes, pairs) = if from_presented {
        (changed, walked.len().saturating_sub(1))
    } else {
        (frames.step_changes, frames.step_pairs)
    };
    let share = if pairs == 0 { 0.0 } else { changes as f32 * 100.0 / pairs as f32 };
    let (low_1, low_01) = frames.lows_after(rules.settle_secs);
    Verdict {
        spikes,
        spikes_seen: seen,
        spikes_dropped: frames.dropped,
        pacing: Pacing {
            share_percent: share,
            count: changes,
            same_work,
            display_ms,
            display_known,
            from_presented,
            limit_percent: rules.uneven_percent,
        },
        usual_ms: usual,
        low_1,
        low_01,
        frames: frames.all_totals.len(),
    }
}

/// One frame as JSON, the same shape wherever it appears.
fn frame_json(frame: &Frame) -> Json {
    Json::object([
        ("frame", Json::Number(frame.index as f64)),
        ("at_secs", Json::Number(frame.at)),
        ("total_ms", Json::Number(f64::from(frame.total))),
        (
            "stages",
            Json::object(
                frame
                    .stages
                    .named()
                    .iter()
                    .map(|(name, value)| ((*name).to_string(), Json::Number(f64::from(*value))))
                    .collect::<Vec<_>>(),
            ),
        ),
        ("scheduler_late_ms", Json::maybe(frame.outside.scheduler_late.map(f64::from))),
        ("main_cpu_ms", Json::maybe(frame.outside.main_cpu.map(f64::from))),
        ("render_cpu_ms", Json::maybe(frame.outside.render_cpu.map(f64::from))),
        (
            "marks",
            Json::object(
                frame
                    .marks
                    .iter()
                    .map(|(name, value)| (name.clone(), Json::Number(f64::from(*value))))
                    .collect::<Vec<_>>(),
            ),
        ),
        ("events", Json::Array(frame.events.iter().map(|e| Json::String(e.what.clone())).collect())),
    ])
}

/// The verdict and the frames behind it, as JSON. Field names are English
/// whatever language the lines are in, so one script reads every report.
pub fn to_json(frames: &Frames, verdict: &Verdict, lang: Lang) -> String {
    let spikes: Vec<Json> = verdict
        .spikes
        .iter()
        .map(|one| {
            Json::object([
                ("frame", Json::Number(one.index as f64)),
                ("at_secs", Json::Number(one.at)),
                ("total_ms", Json::Number(f64::from(one.total))),
                ("extra_ms", Json::Number(f64::from(one.extra_ms))),
                ("where_the_time_went", Json::String(one.blame.say(Lang::En).into())),
                ("unmeasured_ms", Json::Number(f64::from(one.unmeasured_ms))),
                ("culprit", Json::maybe_text(one.culprit.as_ref().map(|(name, _)| name.as_str()))),
                ("culprit_grew_ms", Json::maybe(one.culprit.as_ref().map(|(_, grew)| f64::from(*grew)))),
                ("events", Json::Array(one.events.iter().map(|e| Json::String(e.what.clone())).collect())),
                ("around", Json::Array(one.around.iter().map(|e| Json::String(e.clone())).collect())),
                ("outside_load_percent", Json::maybe(one.outside_load.map(f64::from))),
                (
                    "stages",
                    Json::object(
                        one.stages
                            .named()
                            .iter()
                            .map(|(name, value)| ((*name).to_string(), Json::Number(f64::from(*value))))
                            .collect::<Vec<_>>(),
                    ),
                ),
                ("scheduler_late_ms", Json::maybe(one.outside.scheduler_late.map(f64::from))),
                ("main_cpu_ms", Json::maybe(one.outside.main_cpu.map(f64::from))),
                ("render_cpu_ms", Json::maybe(one.outside.render_cpu.map(f64::from))),
                ("neighbours", Json::Array(one.neighbours.iter().map(frame_json).collect())),
            ])
        })
        .collect();
    let rows: Vec<Json> = frames
        .frames()
        .iter()
        .map(|frame| {
            let mut row = frame_json(frame);
            if let Json::Object(fields) = &mut row {
                fields.insert("steps".into(), Json::Number(f64::from(frame.steps(verdict.pacing.display_ms))));
            }
            row
        })
        .collect();
    Json::object([
        ("headline", Json::String(verdict.headline(lang))),
        ("usual_ms", Json::Number(f64::from(verdict.usual_ms))),
        ("low_1_percent_ms", Json::maybe(verdict.low_1.map(f64::from))),
        ("low_0_1_percent_ms", Json::maybe(verdict.low_01.map(f64::from))),
        ("frames", Json::Number(verdict.frames as f64)),
        ("display_ms", Json::Number(f64::from(verdict.pacing.display_ms))),
        ("display_known", Json::Bool(verdict.pacing.display_known)),
        ("display", Json::maybe_text(frames.about())),
        ("stutter_percent", Json::Number(f64::from(verdict.pacing.share_percent))),
        ("stutter_frames", Json::Number(verdict.pacing.count as f64)),
        ("stutter_frames_same_work", Json::Number(verdict.pacing.same_work as f64)),
        ("stutter_from_presented", Json::Bool(verdict.pacing.from_presented)),
        ("spikes_seen", Json::Number(verdict.spikes_seen as f64)),
        ("spikes_dropped", Json::Number(verdict.spikes_dropped as f64)),
        ("spikes", Json::Array(spikes)),
        ("frame_ms", Json::Array(frames.all_totals().iter().map(|ms| Json::Number(f64::from(*ms))).collect())),
        ("ring", Json::Array(rows)),
    ])
    .to_pretty()
}

/// The same, as Markdown for a person.
pub fn to_markdown(frames: &Frames, verdict: &Verdict, lang: Lang) -> String {
    let ru = lang == Lang::Ru;
    let mut out = String::new();
    out.push_str(if ru { "# Прибор кадра\n\n" } else { "# Frame instrument\n\n" });
    out.push_str(&format!("{}\n\n", verdict.headline(lang)));
    let low = |value: Option<f32>| value.map_or("—".to_string(), |ms| format!("{ms:.1} ms ({:.0} fps)", 1000.0 / ms));
    let from = match (verdict.pacing.display_known, ru) {
        (true, true) => "от системы",
        (false, true) => "по кадрам",
        (true, false) => "from the system",
        (false, false) => "guessed",
    };
    out.push_str(&if ru {
        format!(
            "Кадров за запуск {}, обычный кадр {:.2} мс, худший процент {}, худшая тысячная {}, шаг экрана {:.2} мс ({from}).\n\n",
            verdict.frames,
            verdict.usual_ms,
            low(verdict.low_1),
            low(verdict.low_01),
            verdict.pacing.display_ms
        )
    } else {
        format!(
            "Frames in the run {}, usual frame {:.2} ms, worst 1 % {}, worst 0.1 % {}, display step {:.2} ms ({from}).\n\n",
            verdict.frames,
            verdict.usual_ms,
            low(verdict.low_1),
            low(verdict.low_01),
            verdict.pacing.display_ms
        )
    });
    if let Some(about) = frames.about() {
        out.push_str(&format!("{}{about}\n\n", if ru { "Экран: " } else { "Display: " }));
    }
    if verdict.spikes.is_empty() {
        out.push_str(if ru { "Спайков нет.\n\n" } else { "No spikes.\n\n" });
    } else {
        out.push_str(&if ru {
            format!("## Спайки\n\nВсего {}, показаны {}", verdict.spikes_seen, verdict.spikes.len())
        } else {
            format!("## Spikes\n\n{} in all, {} shown", verdict.spikes_seen, verdict.spikes.len())
        });
        if verdict.spikes_dropped > 0 {
            out.push_str(&if ru {
                format!(", ещё {} не сохранены целиком: хранилище полно", verdict.spikes_dropped)
            } else {
                format!(", {} more were not kept whole: the store was full", verdict.spikes_dropped)
            });
        }
        out.push_str(".\n\n");
        out.push_str(if ru {
            "| кадр | когда, с | длина, мс | лишние, мс | где время | кто вырос | на сколько, мс | что было в кадре | рядом снаружи |\n|---|---|---|---|---|---|---|---|---|\n"
        } else {
            "| frame | at, s | length, ms | extra, ms | where the time went | what grew | by, ms | in this frame | outside |\n|---|---|---|---|---|---|---|---|---|\n"
        });
        for one in &verdict.spikes {
            let (who, grew) = match &one.culprit {
                Some((name, grew)) => (name.clone(), format!("{grew:.1}")),
                None => ((if ru { "не знаю" } else { "do not know" }).to_string(), "—".to_string()),
            };
            let what = if one.events.is_empty() {
                "—".to_string()
            } else {
                one.events.iter().map(|e| e.what.clone()).collect::<Vec<_>>().join("; ")
            };
            let outside = one.outside_load.map_or("—".to_string(), |load| format!("{load:.0} %"));
            out.push_str(&format!(
                "| {} | {:.1} | {:.1} | {:.1} | {} | {who} | {grew} | {what} | {outside} |\n",
                one.index,
                one.at,
                one.total,
                one.extra_ms,
                one.blame.say(lang)
            ));
        }
        out.push('\n');
        for one in &verdict.spikes {
            if one.around.is_empty() {
                continue;
            }
            out.push_str(&if ru {
                format!("Рядом с кадром {}: {}\n\n", one.index, one.around.join("; "))
            } else {
                format!("Around frame {}: {}\n\n", one.index, one.around.join("; "))
            });
        }
    }
    out.push_str(if ru { "## Показ\n\n" } else { "## Pacing\n\n" });
    out.push_str(&format!("{}\n", verdict.pacing.headline(lang)));
    out
}

/// The ring as a trace an ordinary viewer opens (Chrome Trace Format, which
/// Perfetto reads): one row per thread, one slice per stage of every frame.
pub fn to_trace(frames: &Frames) -> String {
    let mut events: Vec<Json> = Vec::new();
    let slice = |name: String, cat: &str, ts: f64, ms: f32, tid: f64, index: u64| {
        Json::object([
            ("name", Json::String(name)),
            ("cat", Json::String(cat.into())),
            ("ph", Json::String("X".into())),
            ("ts", Json::Number(ts)),
            ("dur", Json::Number(f64::from(ms) * 1000.0)),
            ("pid", Json::Number(1.0)),
            ("tid", Json::Number(tid)),
            ("args", Json::object([("frame", Json::Number(index as f64))])),
        ])
    };
    for frame in frames.frames() {
        let at_us = frame.at * 1e6;
        // Two threads, two rows: piling them into one would draw a frame
        // longer than it was.
        let mut start = at_us;
        for (name, value) in [
            ("main", frame.stages.main),
            ("wait for render", frame.stages.wait_render),
            ("extract", frame.stages.extract),
        ] {
            if value > 0.0 {
                events.push(slice(name.to_string(), "main thread", start, value, 1.0, frame.index));
                start += f64::from(value) * 1000.0;
            }
        }
        let mut start = at_us;
        for (name, value) in
            [("prepare", frame.stages.prepare), ("render", frame.stages.render), ("present", frame.stages.present)]
        {
            if value > 0.0 {
                events.push(slice(name.to_string(), "render thread", start, value, 2.0, frame.index));
                start += f64::from(value) * 1000.0;
            }
        }
        if frame.stages.gpu > 0.0 {
            events.push(slice("gpu".into(), "device", at_us, frame.stages.gpu, 3.0, frame.index));
        }
        for (name, value) in &frame.marks {
            events.push(slice(name.clone(), "game", at_us, *value, 4.0, frame.index));
        }
        for event in &frame.events {
            events.push(slice(event.what.clone(), "event", at_us, event.cost.unwrap_or(0.05), 5.0, frame.index));
        }
    }
    Json::object([("traceEvents", Json::Array(events)), ("displayTimeUnit", Json::String("ms".into()))]).to_pretty()
}

fn median(values: &mut [f32]) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f32::total_cmp);
    let half = values.len() / 2;
    if values.len().is_multiple_of(2) { (values[half - 1] + values[half]) * 0.5 } else { values[half] }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP_120: f32 = 8.33;

    fn even(count: u64, ms: f32) -> Frames {
        let mut frames = Frames::default();
        frames.set_display_ms(Some(ms));
        let mut at = 0.0;
        for index in 0..count {
            let total = ms + (index % 3) as f32 * 0.02;
            at += f64::from(total) / 1000.0;
            frames.push(Frame {
                index,
                at,
                total,
                stages: Stages {
                    main: ms * 0.4,
                    wait_render: 0.2,
                    extract: 0.1,
                    prepare: ms * 0.2,
                    render: ms * 0.2,
                    present: ms * 0.1,
                    gpu: ms * 0.3,
                },
                outside: Outside { scheduler_late: Some(0.05), main_cpu: Some(ms * 0.9), render_cpu: Some(ms * 0.9) },
                ..Default::default()
            });
        }
        frames
    }

    fn with_changed(frames: &Frames, at: usize, change: impl FnOnce(&mut Frame)) -> Frames {
        let mut out = Frames::default();
        out.set_display_ms(frames.display_ms);
        let mut change = Some(change);
        for (k, frame) in frames.frames().iter().enumerate() {
            let mut frame = frame.clone();
            if k == at
                && let Some(change) = change.take()
            {
                change(&mut frame);
            }
            out.push(frame);
        }
        out
    }

    /// An instrument that cries on a good run is worse than none.
    #[test]
    fn a_steady_run_is_called_steady() {
        let frames = even(300, STEP_120);
        let verdict = judge(&frames, &Rules::default());
        assert!(verdict.spikes.is_empty(), "an even run must not show spikes: {:?}", verdict.spikes);
        assert!(!verdict.pacing.uneven(), "an even run must not read as uneven: {}", verdict.pacing.share_percent);
        assert!(verdict.headline(Lang::En).contains("even"), "{}", verdict.headline(Lang::En));
        assert!(verdict.headline(Lang::Ru).contains("ровные"), "{}", verdict.headline(Lang::Ru));
    }

    #[test]
    fn one_planted_spike_is_found_and_its_stage_named() {
        let frames = with_changed(&even(300, STEP_120), 150, |frame| {
            frame.total = 95.0;
            frame.stages.prepare = 74.0;
            frame.outside.scheduler_late = Some(0.1);
            frame.events.push(Event::costing("shader compiled: terrain", 70.0));
        });
        let verdict = judge(&frames, &Rules::default());
        assert_eq!(verdict.spikes.len(), 1, "exactly one spike expected: {:?}", verdict.spikes);
        let worst = &verdict.spikes[0];
        assert_eq!(worst.index, 150);
        assert!(worst.extra_ms > 80.0, "extra ms: {}", worst.extra_ms);
        let (who, grew) = worst.culprit.clone().expect("a culprit is named");
        assert_eq!(who, "prepare");
        assert!(grew > 60.0, "grew by {grew}");
        assert_eq!(worst.blame, Blame::Counted);
        assert!(worst.headline(Lang::En).contains("shader"), "{}", worst.headline(Lang::En));
    }

    /// The game's own stage grew: name it, not the engine stage that holds it.
    #[test]
    fn a_stage_the_game_timed_itself_can_be_the_culprit() {
        let frames = with_changed(&even(300, STEP_120), 99, |frame| {
            frame.total = 70.0;
            frame.stages.main = 60.0;
            frame.outside.scheduler_late = Some(0.1);
            frame.marks.push(("splats: bake chunks".into(), 52.0));
        });
        let verdict = judge(&frames, &Rules::default());
        let (who, _) = verdict.spikes[0].culprit.clone().expect("a culprit is named");
        assert_eq!(who, "splats: bake chunks", "named {who}, but our own stage is what grew");
    }

    /// Starvation is measured by the heartbeat. The same frame without a
    /// heartbeat reading must come back "unknown", not "starved": an
    /// unmeasured stage looks exactly like a thread that got no core.
    #[test]
    fn starvation_is_measured_not_guessed() {
        let idle =
            Stages { main: 0.9, wait_render: 0.1, extract: 0.05, prepare: 0.4, render: 0.4, present: 0.3, gpu: 0.8 };
        let measured = with_changed(&even(300, STEP_120), 200, |frame| {
            frame.total = 60.0;
            frame.stages = idle;
            // The heartbeat woke almost a whole frame late: nobody got a core
            frame.outside = Outside { scheduler_late: Some(52.0), main_cpu: Some(1.2), render_cpu: Some(1.0) };
        });
        let worst = &judge(&measured, &Rules::default()).spikes[0];
        assert_eq!(worst.blame, Blame::MachineLate, "{worst:?}");
        assert!(worst.culprit.is_none(), "nothing grew, yet a culprit was named: {:?}", worst.culprit);
        assert!(worst.unmeasured_ms > 55.0, "unaccounted: {}", worst.unmeasured_ms);
        assert!(worst.headline(Lang::En).contains("late handing out cores"), "{}", worst.headline(Lang::En));

        let unmeasured = with_changed(&even(300, STEP_120), 200, |frame| {
            frame.total = 60.0;
            frame.stages = idle;
            frame.outside = Outside::default();
        });
        let worst = &judge(&unmeasured, &Rules::default()).spikes[0];
        assert_eq!(worst.blame, Blame::Unmeasured, "without a heartbeat reading nothing may be claimed");
        assert!(worst.headline(Lang::Ru).contains("не измерено"), "{}", worst.headline(Lang::Ru));
    }

    /// The machine was handing out cores on time and our thread still spent
    /// almost nothing on one: it waited for something nobody timed. Calling
    /// that "the machine was late" would send someone to the wrong place.
    #[test]
    fn a_thread_that_waited_is_not_called_a_late_machine() {
        let idle =
            Stages { main: 0.9, wait_render: 0.1, extract: 0.05, prepare: 0.4, render: 0.4, present: 0.3, gpu: 0.8 };
        let frames = with_changed(&even(300, STEP_120), 150, |frame| {
            frame.total = 60.0;
            frame.stages = idle;
            // The heartbeat woke on time; our own thread hardly saw a core
            frame.outside = Outside { scheduler_late: Some(0.2), main_cpu: Some(1.5), render_cpu: Some(1.0) };
        });
        let worst = &judge(&frames, &Rules::default()).spikes[0];
        assert_eq!(worst.blame, Blame::ThreadWaited, "{worst:?}");
        assert!(worst.headline(Lang::Ru).contains("непомеренного"), "{}", worst.headline(Lang::Ru));
    }

    /// A slow device looks like waiting at the end of the pipe. Say so while
    /// the device is not timed; name it once it is.
    #[test]
    fn the_screen_and_the_device_are_not_told_apart_without_a_device_clock() {
        let waiting =
            Stages { main: 1.0, wait_render: 0.1, extract: 0.05, prepare: 1.0, render: 1.0, present: 40.0, gpu: 0.0 };
        let frames = with_changed(&even(300, STEP_120), 201, |frame| {
            frame.total = 50.0;
            frame.stages = waiting;
            frame.outside = Outside { scheduler_late: Some(0.1), main_cpu: Some(1.1), render_cpu: Some(2.0) };
        });
        assert_eq!(judge(&frames, &Rules::default()).spikes[0].blame, Blame::WaitedForScreenOrGpu);

        let frames = with_changed(&even(300, STEP_120), 201, |frame| {
            frame.total = 50.0;
            frame.stages = Stages { gpu: 44.0, ..waiting };
            frame.outside = Outside { scheduler_late: Some(0.1), main_cpu: Some(1.1), render_cpu: Some(2.0) };
        });
        assert_eq!(judge(&frames, &Rules::default()).spikes[0].blame, Blame::WaitedForGpu);
    }

    /// 7, 12, 7, 12 ms on a 120 Hz screen: one step, two steps, one, two. No
    /// frame is slow, the work is not even the same, and the picture is torn.
    /// An instrument that only counted pairs of equal work would miss it.
    #[test]
    fn a_picture_that_changes_its_step_is_torn_even_when_the_work_changed_too() {
        let mut frames = Frames::default();
        frames.set_display_ms(Some(STEP_120));
        let mut at = 0.0;
        for index in 0..300u64 {
            let total = if index % 2 == 0 { 7.0 } else { 12.0 };
            at += f64::from(total) / 1000.0;
            frames.push(Frame {
                index,
                at,
                total,
                stages: Stages { main: total * 0.8, ..Default::default() },
                outside: Outside {
                    scheduler_late: Some(0.05),
                    main_cpu: Some(total * 0.8),
                    render_cpu: Some(total * 0.4),
                },
                ..Default::default()
            });
        }
        let verdict = judge(&frames, &Rules::default());
        assert!(verdict.spikes.is_empty(), "no frame here is a spike: {:?}", verdict.spikes);
        assert!(verdict.pacing.uneven(), "the picture must read as torn, share {}", verdict.pacing.share_percent);
        assert!(
            verdict.pacing.share_percent > 90.0,
            "nearly every pair changes step: {}",
            verdict.pacing.share_percent
        );
        assert!(verdict.pacing.same_work < verdict.pacing.count / 2, "the work changed too, and that must be said");
    }

    /// The same tear with the engine perfectly steady: then `same_work` says
    /// the engine is not the one to blame.
    #[test]
    fn a_steady_engine_with_a_torn_picture_is_reported_as_such() {
        let mut frames = Frames::default();
        frames.set_display_ms(Some(STEP_120));
        let mut at = 0.0;
        for index in 0..300u64 {
            let total = if index % 2 == 0 { STEP_120 } else { STEP_120 * 2.0 };
            at += f64::from(total) / 1000.0;
            frames.push(Frame {
                index,
                at,
                total,
                stages: Stages { main: 4.0, ..Default::default() },
                outside: Outside { scheduler_late: Some(0.05), main_cpu: Some(4.0), render_cpu: Some(1.0) },
                ..Default::default()
            });
        }
        let verdict = judge(&frames, &Rules::default());
        assert!(verdict.pacing.uneven(), "share {}", verdict.pacing.share_percent);
        assert!(verdict.pacing.same_work > verdict.pacing.count / 2, "the engine was steady and that must be said");
    }

    /// Two hundred frames a second, every frame inside one step: fast and
    /// even. The instrument must not call speed a fault.
    #[test]
    fn two_hundred_frames_a_second_are_not_a_fault_by_themselves() {
        let mut frames = Frames::default();
        frames.set_display_ms(Some(STEP_120));
        let mut at = 0.0;
        for index in 0..400u64 {
            let total = if index % 2 == 0 { 5.0 } else { 5.2 };
            at += f64::from(total) / 1000.0;
            frames.push(Frame {
                index,
                at,
                total,
                stages: Stages { main: 4.0, ..Default::default() },
                outside: Outside { scheduler_late: Some(0.05), main_cpu: Some(4.0), render_cpu: Some(1.0) },
                ..Default::default()
            });
        }
        let verdict = judge(&frames, &Rules::default());
        assert!(verdict.spikes.is_empty());
        assert!(!verdict.pacing.uneven(), "share {}", verdict.pacing.share_percent);
    }

    #[test]
    fn outside_load_is_reported_beside_the_spike_and_never_as_its_cause() {
        let frames = with_changed(&even(300, STEP_120), 10, |frame| {
            frame.total = 56.1;
            frame.stages.render = 48.0;
            frame.outside.scheduler_late = Some(0.2);
            frame.outside_load = Some(92.0);
        });
        let worst = &judge(&frames, &Rules::default()).spikes[0];
        assert_eq!(worst.outside_load, Some(92.0));
        assert_eq!(worst.culprit.clone().expect("a culprit").0, "render", "outside load must not replace the culprit");
        assert!(worst.headline(Lang::En).contains("not proven"), "{}", worst.headline(Lang::En));
    }

    /// A spike from the first seconds of a long run must still be in the
    /// report at the end of it, ring or no ring.
    #[test]
    fn a_spike_survives_the_ring_wrapping_many_times() {
        let mut frames = Frames::with_capacity(60);
        frames.set_display_ms(Some(STEP_120));
        let mut at = 0.0;
        for index in 0..5000u64 {
            let total = if index == 30 { 90.0 } else { STEP_120 };
            at += f64::from(total) / 1000.0;
            frames.push(Frame {
                index,
                at,
                total,
                stages: Stages { main: if index == 30 { 86.0 } else { 4.0 }, ..Default::default() },
                outside: Outside { scheduler_late: Some(0.05), main_cpu: Some(total * 0.9), render_cpu: Some(1.0) },
                ..Default::default()
            });
        }
        let verdict = judge(&frames, &Rules::default());
        assert_eq!(verdict.frames, 5000, "every frame of the run is counted");
        assert!(verdict.spikes.iter().any(|s| s.index == 30), "the early spike was lost: {:?}", verdict.spikes);
        assert_eq!(frames.all_totals().len(), 5000, "every frame's length is kept");
    }

    #[test]
    fn spikes_beyond_the_shown_few_are_counted_not_hidden() {
        let mut frames = Frames::default();
        frames.set_display_ms(Some(STEP_120));
        let mut at = 0.0;
        for index in 0..600u64 {
            let total = if index % 25 == 0 { 60.0 } else { STEP_120 };
            at += f64::from(total) / 1000.0;
            frames.push(Frame {
                index,
                at,
                total,
                stages: Stages { main: total * 0.9, ..Default::default() },
                outside: Outside { scheduler_late: Some(0.05), main_cpu: Some(total * 0.9), render_cpu: Some(1.0) },
                ..Default::default()
            });
        }
        let verdict = judge(&frames, &Rules::default());
        assert!(
            verdict.spikes_seen > verdict.spikes.len(),
            "seen {} shown {}",
            verdict.spikes_seen,
            verdict.spikes.len()
        );
        let text = to_markdown(&frames, &verdict, Lang::En);
        assert!(text.contains(&format!("{} in all", verdict.spikes_seen)), "{text}");
    }

    /// With nobody to ask, the step is estimated for the panel's lines -- and
    /// the picture is not judged at all. A run without a window keeps its own
    /// pace, and calling that a stutter is an invention, not a measurement.
    #[test]
    fn with_no_display_to_ask_the_picture_is_not_judged() {
        let mut frames = even(120, STEP_120);
        frames.set_display_ms(None);
        let (ms, known) = frames.display_ms();
        assert!(!known);
        assert!((ms - STEP_120).abs() < 1.0, "step from the frames: {ms}");
        let verdict = judge(&frames, &Rules::default());
        assert!(!verdict.pacing.uneven(), "a guessed step must never call a run torn");
        assert!(verdict.pacing.headline(Lang::En).contains("not judged"), "{}", verdict.pacing.headline(Lang::En));

        // ...and a run that really is torn, with a display to ask, still is.
        let mut torn = Frames::default();
        torn.set_display_ms(Some(STEP_120));
        let mut at = 0.0;
        for index in 0..200u64 {
            let total = if index % 2 == 0 { STEP_120 } else { STEP_120 * 2.0 };
            at += f64::from(total) / 1000.0;
            torn.push(Frame {
                index,
                at,
                total,
                stages: Stages { main: 4.0, ..Default::default() },
                ..Default::default()
            });
        }
        assert!(judge(&torn, &Rules::default()).pacing.uneven());
    }

    /// A frame can be short and still reach the screen late. Given real
    /// moments of presentation, the instrument must judge by them and say so;
    /// without them it falls back on frame lengths and says that instead.
    #[test]
    fn real_moments_of_presentation_beat_frame_lengths() {
        let mut frames = Frames::default();
        frames.set_display_ms(Some(STEP_120));
        let mut at = 0.0;
        for index in 0..200u64 {
            at += f64::from(STEP_120) / 1000.0;
            frames.push(Frame {
                index,
                at,
                total: STEP_120,
                stages: Stages { main: 4.0, ..Default::default() },
                ..Default::default()
            });
        }
        // По длине кадров ряд идеально ровный
        let by_length = judge(&frames, &Rules::default());
        assert!(!by_length.pacing.uneven(), "lengths say it is even: {}", by_length.pacing.share_percent);
        assert!(!by_length.pacing.from_presented);
        assert!(by_length.pacing.headline(Lang::En).contains("proxy"), "{}", by_length.pacing.headline(Lang::En));

        // А на экран кадры попадали то через шаг, то через два
        let mut shown = 0.0;
        let ring: Vec<u64> = frames.frames().iter().map(|frame| frame.index).collect();
        for (k, index) in ring.iter().enumerate() {
            shown += f64::from(if k.is_multiple_of(2) { STEP_120 } else { STEP_120 * 2.0 }) / 1000.0;
            frames.presented(*index, shown);
        }
        let by_screen = judge(&frames, &Rules::default());
        assert!(by_screen.pacing.from_presented, "the instrument ignored the screen's own times");
        assert!(by_screen.pacing.uneven(), "the screen says it is torn, share {}", by_screen.pacing.share_percent);
        assert!(
            by_screen.pacing.headline(Lang::Ru).contains("попадали на экран"),
            "{}",
            by_screen.pacing.headline(Lang::Ru)
        );
    }

    /// Frames of the same length and the same work, reaching the screen one
    /// step apart: the instrument must say that nearly every change came with
    /// the work unchanged. Counting the changes from the screen and the work
    /// from frame lengths gave 3 of 72, which reads as "the game's fault" and
    /// is the opposite of the truth.
    #[test]
    fn steady_work_behind_a_late_picture_is_counted_as_steady() {
        let mut frames = Frames::default();
        frames.set_display_ms(Some(STEP_120));
        let mut at = 0.0;
        for index in 0..80u64 {
            at += f64::from(STEP_120) / 1000.0;
            frames.push(Frame {
                index,
                at,
                total: 2.3,
                stages: Stages { main: 2.3, ..Default::default() },
                ..Default::default()
            });
        }
        let ring: Vec<u64> = frames.frames().iter().map(|frame| frame.index).collect();
        let mut shown = 0.0;
        for (k, index) in ring.iter().enumerate() {
            shown += f64::from(if k.is_multiple_of(2) { STEP_120 } else { STEP_120 * 2.0 }) / 1000.0;
            frames.presented(*index, shown);
        }
        let verdict = judge(&frames, &Rules::default());
        assert!(verdict.pacing.from_presented, "the screen's own times were ignored");
        assert!(verdict.pacing.share_percent > 90.0, "share {}", verdict.pacing.share_percent);
        assert!(
            verdict.pacing.same_work * 10 >= verdict.pacing.count * 9,
            "the work never changed, yet only {} of {} changes were called steady",
            verdict.pacing.same_work,
            verdict.pacing.count
        );
    }

    /// The run's record outlives the ring, and so must the cut that keeps
    /// loading out of the worst one per cent: by the time anybody asks, the
    /// ring holds only the last few seconds.
    #[test]
    fn loading_stays_out_of_the_lows_long_after_the_ring_forgot_it() {
        let mut frames = Frames::with_capacity(60);
        frames.set_display_ms(Some(STEP_120));
        let mut at = 0.0;
        for index in 0..25u64 {
            at += 0.08;
            frames.push(Frame { index, at, total: 80.0, ..Default::default() });
        }
        for index in 25..1525u64 {
            at += f64::from(STEP_120) / 1000.0;
            frames.push(Frame { index, at, total: STEP_120, ..Default::default() });
        }
        let low_1 = frames.lows_after(2.5).0.expect("enough frames to judge");
        assert!(low_1 < 20.0, "loading crept into the worst one per cent: {low_1} ms");
        let with_loading = frames.lows_after(0.0).0.expect("enough frames");
        assert!(with_loading > 50.0, "the loading frames are still in the record: {with_loading} ms");
    }

    /// Loading fills the spike store; the stutter people chase comes later.
    /// The store must keep the worst, and `restart` must empty it on demand.
    #[test]
    fn the_spike_store_keeps_the_worst_and_can_be_emptied() {
        let mut frames = Frames::default();
        frames.set_display_ms(Some(STEP_120));
        let mut at = 0.0;
        let push = |frames: &mut Frames, index: u64, total: f32, at: &mut f64| {
            *at += f64::from(total) / 1000.0;
            frames.push(Frame {
                index,
                at: *at,
                total,
                stages: Stages { main: total * 0.9, ..Default::default() },
                ..Default::default()
            });
        };
        // Сначала долгая загрузка: куча средних спайков, больше, чем влезает
        for index in 0..(SPIKES_KEPT as u64 * 3) {
            push(&mut frames, index, if index % 2 == 0 { 40.0 } else { STEP_120 }, &mut at);
        }
        // Потом тот единственный рывок, ради которого всё и затевалось
        let late = SPIKES_KEPT as u64 * 3 + 50;
        for index in SPIKES_KEPT as u64 * 3..late {
            push(&mut frames, index, STEP_120, &mut at);
        }
        push(&mut frames, late, 300.0, &mut at);
        push(&mut frames, late + 1, STEP_120, &mut at);
        push(&mut frames, late + 2, STEP_120, &mut at);
        let verdict = judge(&frames, &Rules::default());
        assert!(
            verdict.spikes.iter().any(|s| s.index == late),
            "the late spike was crowded out by loading: {:?}",
            verdict.spikes.first()
        );
        assert_eq!(verdict.spikes[0].index, late, "the worst spike must be first");

        frames.restart();
        assert_eq!(frames.len(), 0);
        assert!(frames.saved().is_empty(), "restart must empty the spike store");
        assert!(frames.all_totals().is_empty());
    }

    /// A report must carry the raw frames, not only the verdict: a person
    /// reading it later has no other way back to what happened.
    #[test]
    fn a_spike_carries_its_own_stages_and_its_neighbours() {
        let frames = with_changed(&even(300, STEP_120), 40, |frame| {
            frame.total = 60.0;
            frame.stages.render = 52.0;
        });
        let verdict = judge(&frames, &Rules::default());
        let worst = &verdict.spikes[0];
        assert!((worst.stages.render - 52.0).abs() < 0.01, "the spike lost its own stages");
        assert!(!worst.neighbours.is_empty(), "the spike lost its neighbours");
        let text = to_json(&frames, &verdict, Lang::En);
        let parsed = Json::parse(&text).expect("the report is JSON");
        let spike = &parsed.get("spikes").and_then(Json::as_array).expect("spikes")[0];
        assert!(spike.get("stages").is_some(), "no raw stages in the report");
        assert!(
            spike.get("neighbours").and_then(Json::as_array).is_some_and(|n| !n.is_empty()),
            "no neighbours in the report"
        );
    }

    #[test]
    fn the_trace_opens_as_json_and_keeps_the_threads_apart() {
        let frames = even(5, STEP_120);
        let text = to_trace(&frames);
        let parsed = Json::parse(&text).expect("a trace is JSON");
        let events = parsed.get("traceEvents").and_then(Json::as_array).expect("it has events");
        let rows: std::collections::BTreeSet<i64> =
            events.iter().filter_map(|e| e.get("tid").and_then(Json::as_number)).map(|n| n as i64).collect();
        assert!(rows.len() >= 3, "main, render and device want their own rows: {rows:?}");
    }

    #[test]
    fn the_report_holds_the_ring_and_reads_as_json() {
        let frames = even(10, STEP_120);
        let verdict = judge(&frames, &Rules::default());
        let text = to_json(&frames, &verdict, Lang::En);
        let parsed = Json::parse(&text).expect("the report is JSON");
        assert_eq!(parsed.get("ring").and_then(Json::as_array).map(<[Json]>::len), Some(10));
        assert_eq!(parsed.get("frame_ms").and_then(Json::as_array).map(<[Json]>::len), Some(10));
        assert!(to_markdown(&frames, &verdict, Lang::En).contains("Frame instrument"));
        assert!(to_markdown(&frames, &verdict, Lang::Ru).contains("Прибор кадра"));
    }

    #[test]
    fn the_ring_forgets_the_oldest_and_keeps_its_size() {
        let mut frames = Frames::with_capacity(8);
        for index in 0..40u64 {
            frames.push(Frame { index, total: 16.0, ..Default::default() });
        }
        assert_eq!(frames.len(), 8);
        assert_eq!(frames.frames().front().map(|f| f.index), Some(32));
    }
}
