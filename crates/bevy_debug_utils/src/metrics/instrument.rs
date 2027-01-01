//! The frame instrument: the last frames whole, stage by stage, with what
//! each one was doing, and a report a person can read afterwards.
//!
//! [`super::frame`] answers "how long were the frames". This answers "what was
//! *that* frame doing", which is the question a stutter actually poses. The
//! judging lives in [`bevy_debug_utils_core::frames`], engine-free and tested
//! on planted data; this module only fills it in and writes it out.
//!
//! # Measuring a starved frame without `unsafe`
//!
//! A thread's own processor clock would answer "did this thread run at all",
//! but reading it means a platform call this crate does not make: it forbids
//! `unsafe`, and a debug tool that needs it is a debug tool people will not
//! take. So the instrument keeps a heartbeat: a thread that sleeps a
//! millisecond at a time and records how late it woke. When the machine stops
//! handing out cores, the heartbeat is late by as much as the frame lost, and
//! that is a measurement rather than an inference. Without the heartbeat the
//! verdict is "unknown, not measured" and never a guess.
//!
//! # What it costs
//!
//! Six `Instant::now()` in the main world, four in the render world, one push
//! into a ring, and one sleeping thread. Off, none of it is added to any
//! schedule. The cost is measured, not asserted: see `docs/metrics.md`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use bevy::prelude::*;
use bevy::render::{Render, RenderApp, RenderSystems};
use bevy_debug_utils_core::frames::{self, Event, Frame, Frames, Lang, Outside, Rules, Stages};

/// The frames the instrument remembers, and the way in for a game that wants
/// to add its own stages and events.
///
/// ```no_run
/// # use bevy::prelude::*;
/// # use bevy_debug_utils::metrics::DebugFrames;
/// fn my_system(mut frames: ResMut<DebugFrames>) {
///     frames.mark("splats: cull", 1.2);
///     frames.event("shader compiled: terrain");
/// }
/// ```
#[derive(Resource)]
pub struct DebugFrames {
    ring: Frames,
    /// When the instrument started, so a game can stamp presentation times on
    /// the same clock the frames are on.
    started: Instant,
    /// Stages and events the game gave us for the frame being built.
    marks: Vec<(String, f32)>,
    events: Vec<Event>,
    /// False while the instrument is paused on a spike for a closer look.
    recording: bool,
    /// How to judge.
    rules: Rules,
    /// Which language the lines are written in.
    lang: Lang,
    /// Where reports go.
    folder: PathBuf,
    /// What the run is called in the file name.
    label: String,
}

impl Default for DebugFrames {
    fn default() -> Self {
        Self {
            ring: Frames::default(),
            started: Instant::now(),
            marks: Vec::new(),
            events: Vec::new(),
            recording: true,
            rules: Rules::default(),
            lang: Lang::default(),
            folder: PathBuf::from("target/debug-utils"),
            label: "frames".into(),
        }
    }
}

impl DebugFrames {
    /// Adds a stage of the game's own to the frame being built. Call it as
    /// often as there are stages; the name is what the report will say.
    pub fn mark(&mut self, name: impl Into<String>, ms: f32) {
        if self.recording {
            self.marks.push((name.into(), ms));
        }
    }

    /// Records something that happened in this frame: a shader built, an asset
    /// loaded, a level swapped. One line, whatever the game wants to say.
    pub fn event(&mut self, what: impl Into<String>) {
        if self.recording {
            self.events.push(Event::new(what));
        }
    }

    /// The same, when the game knows what it cost.
    pub fn event_costing(&mut self, what: impl Into<String>, ms: f32) {
        if self.recording {
            self.events.push(Event::costing(what, ms));
        }
    }

    /// The frames it holds.
    pub fn frames(&self) -> &Frames {
        &self.ring
    }

    /// Says when a frame really reached the screen, seconds on the same clock
    /// the instrument uses. A game that can ask the system -- on macOS by the
    /// drawable's presentation time -- should: with it, pacing is measured
    /// rather than inferred from how long frames took. The asking itself needs
    /// platform calls this crate does not make, so it stays on the game's
    /// side of the door.
    pub fn presented(&mut self, index: u64, at_secs: f64) {
        self.ring.presented(index, at_secs);
    }

    /// Seconds since the instrument started, for a game that wants to stamp a
    /// presentation time on the same clock.
    pub fn now_secs(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    /// Start the run over: loading is not playing, and a spike store filled
    /// by a loading screen has no room for the stutter somebody is chasing.
    /// Call it when the game is ready to be played.
    ///
    /// ```no_run
    /// # use bevy::prelude::*;
    /// # use bevy_debug_utils::metrics::DebugFrames;
    /// fn when_the_level_is_ready(mut frames: ResMut<DebugFrames>) {
    ///     frames.restart();
    /// }
    /// ```
    pub fn restart(&mut self) {
        self.ring.restart();
        self.marks.clear();
        self.events.clear();
    }

    /// Stop remembering, to look at what is on the screen. The ring keeps
    /// whatever it holds.
    pub fn pause(&mut self) {
        self.recording = false;
    }

    /// Start again.
    pub fn resume(&mut self) {
        self.recording = true;
    }

    /// True while frames are being remembered.
    pub fn recording(&self) -> bool {
        self.recording
    }

    /// Judge what it holds.
    pub fn verdict(&self) -> frames::Verdict {
        frames::judge(&self.ring, &self.rules)
    }

    /// Where reports are written, and under what name.
    pub fn write_to(&mut self, folder: impl Into<PathBuf>, label: impl Into<String>) {
        self.folder = folder.into();
        self.label = label.into();
    }

    /// A line about the screen for the report: which monitor, how often it
    /// refreshes, how the game presents to it.
    pub fn set_about(&mut self, about: Option<String>) {
        self.ring.set_about(about);
    }

    /// How often the screen refreshes, hertz, when the platform says. `None`
    /// puts the instrument back to guessing the step from the frames.
    pub fn set_display_hz(&mut self, hz: Option<f32>) {
        self.ring.set_display_ms(hz.map(|hz| 1000.0 / hz));
    }

    /// Which language the report and the panel speak.
    pub fn speak(&mut self, lang: Lang) {
        self.lang = lang;
    }

    /// Writes the report: JSON for a script, Markdown for a person, and a
    /// trace an ordinary viewer opens. Returns the paths written.
    ///
    /// This does the work here and now, which costs a few milliseconds of the
    /// frame that calls it -- fine at the end of a run, not fine while
    /// somebody is playing. For that, [`DebugFrames::write_report_detached`].
    pub fn write_report(&self) -> Result<Vec<PathBuf>, std::io::Error> {
        let verdict = self.verdict();
        write_frames_report(&self.folder, &self.label, &self.ring, &verdict, self.lang)
    }

    /// The same, on a thread of its own.
    ///
    /// A tool that stutters while telling you about stutters is worse than no
    /// tool: writing a report of six hundred frames took about seven
    /// milliseconds of the frame that asked for it. The ring is copied here --
    /// a few hundred kilobytes -- and everything else happens elsewhere.
    pub fn write_report_detached(&self) {
        let (ring, lang) = (self.ring.clone(), self.lang);
        let (folder, label) = (self.folder.clone(), self.label.clone());
        let verdict = self.verdict();
        std::thread::Builder::new()
            .name("debug-utils frame report".into())
            .spawn(move || match write_frames_report(&folder, &label, &ring, &verdict, lang) {
                Ok(paths) => {
                    info!(
                        "frame instrument: {}",
                        paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ")
                    );
                }
                Err(e) => warn!("frame instrument: could not write the report: {e}"),
            })
            .ok();
    }
}

/// Writes the three files of a frame report.
pub fn write_frames_report(
    folder: &Path,
    label: &str,
    ring: &Frames,
    verdict: &frames::Verdict,
    lang: Lang,
) -> Result<Vec<PathBuf>, std::io::Error> {
    std::fs::create_dir_all(folder)?;
    let safe: String =
        label.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect();
    let stem = format!(
        "{safe}-{}",
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or_default()
    );
    let json = folder.join(format!("{stem}.json"));
    let markdown = folder.join(format!("{stem}.md"));
    let trace = folder.join(format!("{stem}.trace.json"));
    std::fs::write(&json, frames::to_json(ring, verdict, lang))?;
    std::fs::write(&markdown, frames::to_markdown(ring, verdict, lang))?;
    std::fs::write(&trace, frames::to_trace(ring))?;
    Ok(vec![json, markdown, trace])
}

/// What the main world has measured so far.
///
/// A frame is not whole at its own `Last`: the hand-over to the render world
/// and the wait for that world happen after it, and the render world's own
/// times arrive later still, because it runs a frame behind. So frames wait
/// here until their parts have all arrived, and only then enter the ring.
#[derive(Resource)]
struct MainMark {
    /// When the frame now being measured began, at `First`.
    frame_start: Instant,
    /// Start of the schedules of the frame being built.
    schedules_start: Instant,
    /// End of `Last` of the frame being built.
    last_end: Instant,
    cpu_start: Option<f64>,
    /// When the instrument started, for `Frame::at`.
    started: Instant,
    /// Frames whose length or render times are still missing, oldest first.
    pending: std::collections::VecDeque<Frame>,
    /// Render readings that arrived before the frame they belong to was
    /// closed.
    readings: Vec<RenderReading>,
}

/// How many frames a frame may wait for its render times before the
/// instrument gives up and writes it down as not measured. Pipelined
/// rendering is one frame behind; three is room to spare.
const LAG: usize = 3;

/// Processor time this very thread has had, seconds. `None` where the platform
/// will not say, and then the instrument reports "not measured" rather than
/// guessing that a quiet frame was held up.
///
/// The clock belongs to the thread that asks, so both ends of a measurement
/// have to run on the same one. Bevy's executor is free to put an ordinary
/// system on any worker thread, so the two ends are exclusive systems, which
/// always run on the main thread. When the pair does not match -- a build
/// where that changes, a platform that counts differently -- the difference
/// comes out negative, and a negative reading is thrown away rather than
/// reported: see [`cpu_span`].
pub fn thread_cpu_secs() -> Option<f64> {
    #[cfg(unix)]
    {
        let time = rustix::time::clock_gettime(rustix::time::ClockId::ThreadCPUTime);
        Some(time.tv_sec as f64 + time.tv_nsec as f64 / 1e9)
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// Processor time between two readings of a thread's own clock, milliseconds.
/// `None` when either end is missing or when the two ends were taken on
/// different threads, which shows up as a difference below zero.
fn cpu_span(was: Option<f64>, is: Option<f64>) -> Option<f32> {
    match (was, is) {
        (Some(was), Some(is)) if is >= was => Some(((is - was) * 1000.0) as f32),
        _ => None,
    }
}

/// How late a one-millisecond sleep has woken lately, microseconds. Written by
/// the heartbeat thread, read once a frame.
#[derive(Resource, Clone)]
struct Heartbeat(Arc<AtomicU64>);

/// How long the heartbeat means to sleep. Short enough to catch one late
/// frame, long enough to cost nothing.
const BEAT: std::time::Duration = std::time::Duration::from_millis(1);

impl Heartbeat {
    /// Starts the thread. It ends with the process; there is nothing to join.
    fn start() -> Self {
        let late = Arc::new(AtomicU64::new(0));
        let mine = Arc::clone(&late);
        std::thread::Builder::new()
            .name("debug-utils heartbeat".into())
            .spawn(move || {
                loop {
                    let due = Instant::now() + BEAT;
                    std::thread::sleep(BEAT);
                    let over = Instant::now().saturating_duration_since(due).as_micros() as u64;
                    // The worst since the last ask: a frame takes it and clears it.
                    mine.fetch_max(over, Ordering::Relaxed);
                }
            })
            .ok();
        Self(late)
    }

    /// The worst lateness since the last ask, milliseconds.
    fn take_late_ms(&self) -> f32 {
        self.0.swap(0, Ordering::Relaxed) as f32 / 1000.0
    }
}

/// One frame as the render world saw it, with the number of the frame it was
/// drawing. Without that number the readings would be attached to whatever
/// frame happened to be open, which is how an instrument blames the neighbour
/// of the frame that was actually slow.
#[derive(Clone, Copy)]
struct RenderReading {
    index: u64,
    prepare: f32,
    render: f32,
    present: f32,
    cpu_ms: Option<f32>,
    /// When this render frame finished, so the main thread can tell how long
    /// it waited for it.
    finished: Instant,
}

/// The render world's readings, handed over without a wait: the main thread
/// never blocks on this, and a reading that waits a frame is fine.
#[derive(Resource, Clone, Default)]
struct FromRender(Arc<std::sync::Mutex<Vec<RenderReading>>>);

/// Marks inside the render world.
#[derive(Resource)]
struct RenderMark {
    start: Instant,
    /// Around `PrepareViews`, where the swapchain texture is asked for.
    views_start: Instant,
    views_done: Instant,
    queue_done: Instant,
    render_done: Instant,
    cpu_start: Option<f64>,
}

/// Adds the instrument to both worlds.
pub(super) fn build(app: &mut App) {
    let mut frames = DebugFrames::default();
    if let Some(settings) = app.world().get_resource::<super::DebugMetricsSettings>() {
        // Off means absent: a switched-off instrument must not cost even the
        // branch of a system that still runs every frame.
        if !settings.0.frames {
            return;
        }
        frames.write_to(settings.0.report_dir.clone(), "frames");
        frames.ring = Frames::with_capacity(settings.0.frames_kept);
    }
    app.insert_resource(frames);
    let now = Instant::now();
    app.insert_resource(MainMark {
        frame_start: now,
        schedules_start: now,
        last_end: now,
        cpu_start: thread_cpu_secs(),
        started: now,
        pending: std::collections::VecDeque::new(),
        readings: Vec::new(),
    });
    app.insert_resource(Heartbeat::start());
    let shared = FromRender::default();
    app.insert_resource(shared.clone());
    app.add_systems(First, main_begin);
    app.add_systems(Last, (main_end, keys, report_on_exit, watch_the_monitor));

    let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
        return;
    };
    render_app.insert_resource(shared);
    render_app.insert_resource(RenderMark {
        start: now,
        views_start: now,
        views_done: now,
        queue_done: now,
        render_done: now,
        cpu_start: None,
    });
    render_app.add_systems(
        Render,
        (
            render_begin.before(RenderSystems::ExtractCommands),
            // Bevy's own order is Queue, PhaseSort, Prepare, PrepareResources,
            // PrepareBindGroups, Render. "Preparing" therefore ends where
            // drawing begins -- marking it right after `Queue` would put
            // Bevy's whole Prepare inside our `render` and name the wrong
            // stage, which is exactly what the first acceptance run showed.
            // `prepare_windows` asks the swapchain for the next texture and
            // blocks there under vsync, and it sits in `PrepareViews`. Left
            // inside `prepare`, a screen the game was waiting for would be
            // reported as preparation that grew. It is bracketed out instead,
            // and counted where it belongs: waiting for the screen.
            render_views_begin.before(RenderSystems::PrepareViews).after(RenderSystems::Specialize),
            render_views_end.after(RenderSystems::PrepareViews).before(RenderSystems::Queue),
            render_queued.after(RenderSystems::PrepareBindGroups).before(RenderSystems::Render),
            render_drawn.after(RenderSystems::Render).before(RenderSystems::Cleanup),
            render_end.after(RenderSystems::PostCleanup),
        ),
    );
}

/// Closes the frame before this one -- only now is its length known -- takes
/// whatever the render world has sent, and lets go of every frame that has all
/// its parts.
fn main_begin(world: &mut World) {
    let now = Instant::now();
    // Exclusive: an ordinary system may be run on any worker thread, and a
    // thread's processor clock only means something read twice on one thread.
    // A run in a real game showed what the other way gives: -248 ms for a 10 ms
    // frame, two threads' clocks subtracted from each other.
    let Some(from_render) = world.get_resource::<FromRender>().cloned() else { return };
    let cpu_now = thread_cpu_secs();
    let Some(mut mark) = world.remove_resource::<MainMark>() else { return };
    let Some(mut frames) = world.remove_resource::<DebugFrames>() else {
        world.insert_resource(mark);
        return;
    };
    main_begin_inner(&mut mark, &mut frames, &from_render, now, cpu_now);
    world.insert_resource(mark);
    world.insert_resource(frames);
}

fn main_begin_inner(
    mark: &mut MainMark,
    frames: &mut DebugFrames,
    from_render: &FromRender,
    now: Instant,
    cpu_now: Option<f64>,
) {
    let (frame_start, last_end) = (mark.frame_start, mark.last_end);
    if let Some(frame) = mark.pending.back_mut()
        && frame.total == 0.0
    {
        frame.total = now.duration_since(frame_start).as_secs_f32() * 1000.0;
        frame.stages.extract = now.duration_since(last_end).as_secs_f32() * 1000.0;
    }
    // Take the render world's readings without ever waiting for it.
    if let Ok(mut sent) = from_render.0.try_lock() {
        mark.readings.append(&mut sent);
    }
    // Attach each reading to the frame it was drawing, and work out how long
    // the main thread waited for the render world to be free: the renderer
    // finishing after our `Last` is exactly that wait.
    let readings = std::mem::take(&mut mark.readings);
    let mut unmatched = Vec::new();
    for reading in readings {
        let mut used = false;
        for frame in &mut mark.pending {
            if frame.index == reading.index {
                frame.stages.prepare = reading.prepare;
                frame.stages.render = reading.render;
                frame.stages.present = reading.present;
                frame.outside.render_cpu = reading.cpu_ms;
                used = true;
            }
            // The frame after it is the one that waited for this render frame.
            if frame.index == reading.index + 1 && frame.total > 0.0 {
                let waited = reading.finished.saturating_duration_since(last_end).as_secs_f32() * 1000.0;
                frame.stages.wait_render = waited.min(frame.stages.extract);
                frame.stages.extract -= frame.stages.wait_render;
                used = true;
            }
        }
        if !used {
            unmatched.push(reading);
        }
    }
    // Keep only readings that may still find their frame.
    let oldest = mark.pending.front().map_or(0, |frame| frame.index);
    unmatched.retain(|reading| reading.index + 1 >= oldest);
    mark.readings = unmatched;
    // Let go of every frame that is whole, and of any that has waited too long
    // -- its render stages stay at zero, which the verdict reads as "not
    // measured" rather than as "took no time".
    let newest = mark.pending.back().map_or(0, |frame| frame.index);
    while let Some(frame) = mark.pending.front() {
        let whole = frame.total > 0.0 && frame.stages.prepare > 0.0;
        let waited_too_long = frame.index + LAG as u64 <= newest;
        if !(whole || waited_too_long) {
            break;
        }
        if let Some(frame) = mark.pending.pop_front() {
            frames.ring.push(frame);
        }
    }
    mark.frame_start = now;
    mark.schedules_start = now;
    mark.cpu_start = cpu_now;
}

/// Takes the display's step from the monitor the window is actually on, and
/// keeps taking it: a window dragged to a 60 Hz screen from a 120 Hz one must
/// not be judged by the screen it left. With no window the step stays unknown,
/// and the picture is not judged at all.
fn watch_the_monitor(
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    monitors: Query<&bevy::window::Monitor>,
    mut frames: ResMut<DebugFrames>,
    time: Res<Time<Real>>,
    mut next_look: Local<f32>,
) {
    let now = time.elapsed_secs();
    if now < *next_look {
        return;
    }
    // Once a second: moving a window is a thing people do by hand, and a query
    // of every monitor is not a thing to do sixty times a second.
    *next_look = now + 1.0;
    let Ok(window) = windows.single() else { return };
    let middle = match window.position {
        bevy::window::WindowPosition::At(at) => {
            at + IVec2::new(window.physical_width() as i32 / 2, window.physical_height() as i32 / 2)
        }
        _ => IVec2::ZERO,
    };
    let on = monitors
        .iter()
        .find(|monitor| {
            let corner = monitor.physical_position;
            let far = corner + IVec2::new(monitor.physical_width as i32, monitor.physical_height as i32);
            middle.x >= corner.x && middle.y >= corner.y && middle.x < far.x && middle.y < far.y
        })
        .or_else(|| monitors.iter().next());
    let Some(monitor) = on else { return };
    let hz = monitor.refresh_rate_millihertz.map(|mhz| f64::from(mhz) / 1000.0).filter(|hz| *hz > 1.0);
    frames.set_display_hz(hz.map(|hz| hz as f32));
    frames.set_about(Some(format!(
        "{} at {}, {}",
        monitor.name.clone().unwrap_or_else(|| "unnamed monitor".into()),
        hz.map_or("an unknown rate".to_string(), |hz| format!("{hz:.2} Hz")),
        present_mode(window),
    )));
}

/// How the game hands frames to the screen, in the words a person would search
/// for. The mode decides whether a late frame waits a whole step or tears, so
/// a report without it cannot be read.
fn present_mode(window: &Window) -> &'static str {
    match window.present_mode {
        bevy::window::PresentMode::AutoVsync => "present mode AutoVsync (waits for the screen)",
        bevy::window::PresentMode::AutoNoVsync => "present mode AutoNoVsync (does not wait)",
        bevy::window::PresentMode::Fifo => "present mode Fifo (waits for the screen)",
        bevy::window::PresentMode::FifoRelaxed => "present mode FifoRelaxed (waits, tears when late)",
        bevy::window::PresentMode::Immediate => "present mode Immediate (does not wait, tears)",
        bevy::window::PresentMode::Mailbox => "present mode Mailbox (does not wait, no tearing)",
    }
}

/// The two keys of the instrument: stop on what is on the screen, and write
/// the report. Both work whether or not the observer is on, because a stutter
/// does not wait for the tool to be open.
fn keys(
    // With no window there may be neither keys nor settings; the instrument records all the same
    input: Option<Res<ButtonInput<KeyCode>>>,
    config: Option<Res<crate::config::DebugConfig>>,
    mut frames: ResMut<DebugFrames>,
    mut state: Option<ResMut<crate::state::DebugState>>,
) {
    let (Some(input), Some(config)) = (input, config) else { return };
    // The strip is shown by its own key, with or without the observer.
    if input.just_pressed(config.keys.frames_panel)
        && let Some(state) = state.as_mut()
    {
        state.frames = !state.frames;
    }
    if input.just_pressed(config.keys.frames_pause) {
        if frames.recording() {
            frames.pause();
            info!(
                "frame instrument: recording stopped on frame {}",
                frames.frames().frames().back().map_or(0, |f| f.index)
            );
        } else {
            frames.resume();
            info!("frame instrument: recording again");
        }
    }
    if input.just_pressed(config.keys.frames_report) {
        // On its own thread: the person pressing this is usually chasing a
        // stutter, and a tool that makes one while writing about one is a joke
        frames.write_report_detached();
    }
}

/// Writes the report and says where it went, or why it could not.
fn report_now(frames: &DebugFrames) {
    match frames.write_report() {
        Ok(paths) => {
            info!("frame instrument: {}", paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", "))
        }
        Err(e) => warn!("frame instrument: could not write the report: {e}"),
    }
}

/// On the way out, write what the run saw: the point is that a person can
/// just play and read it afterwards.
fn report_on_exit(mut leaving: MessageReader<AppExit>, frames: Res<DebugFrames>, mut done: Local<bool>) {
    if *done || leaving.read().next().is_none() {
        return;
    }
    *done = true;
    report_now(&frames);
}

/// Opens a frame's record with everything the main thread knows. Its length,
/// its wait for the render world and the render world's own times are filled
/// in later, by [`main_begin`], when they exist.
fn main_end(world: &mut World) {
    let now = Instant::now();
    // Exclusive for the same reason as `main_begin`: one thread, one clock.
    let cpu_now = thread_cpu_secs();
    let late = world.get_resource::<Heartbeat>().map_or(0.0, Heartbeat::take_late_ms);
    let index = world.get_resource::<bevy::diagnostic::FrameCount>().map_or(0, |count| u64::from(count.0));
    let Some(mut mark) = world.remove_resource::<MainMark>() else { return };
    let Some(mut frames) = world.remove_resource::<DebugFrames>() else {
        world.insert_resource(mark);
        return;
    };
    main_end_inner(&mut mark, &mut frames, now, cpu_now, late, index);
    world.insert_resource(mark);
    world.insert_resource(frames);
}

fn main_end_inner(
    mark: &mut MainMark,
    frames: &mut DebugFrames,
    now: Instant,
    cpu_now: Option<f64>,
    late: f32,
    index: u64,
) {
    let main_ms = now.duration_since(mark.schedules_start).as_secs_f32() * 1000.0;
    mark.last_end = now;
    let main_cpu = cpu_span(mark.cpu_start, cpu_now);
    if !frames.recording {
        frames.marks.clear();
        frames.events.clear();
        return;
    }
    let frame = Frame {
        index,
        at: now.duration_since(mark.started).as_secs_f64(),
        // Length is not known until the next frame begins; nor is anything
        // that happens after this point.
        total: 0.0,
        stages: Stages { main: main_ms, ..Default::default() },
        outside: Outside { scheduler_late: Some(late), main_cpu, render_cpu: None },
        marks: std::mem::take(&mut frames.marks),
        events: std::mem::take(&mut frames.events),
        outside_load: None,
        // Only the system knows when a frame reached the screen; a game that
        // can ask for it tells us with `DebugFrames::presented`.
        presented: None,
    };
    mark.pending.push_back(frame);
    // A frame that never gets its parts must not pile up: the flush in
    // `main_begin` lets go of anything older than `LAG`, and this is the
    // belt for the case where `main_begin` stops running.
    while mark.pending.len() > LAG * 4 {
        mark.pending.pop_front();
    }
}

fn render_begin(world: &mut World) {
    // Exclusive, so both ends of the clock are read on one thread.
    let (now, cpu) = (Instant::now(), thread_cpu_secs());
    if let Some(mut mark) = world.get_resource_mut::<RenderMark>() {
        mark.start = now;
        mark.cpu_start = cpu;
    }
}

fn render_views_begin(mut mark: ResMut<RenderMark>) {
    mark.views_start = Instant::now();
}

fn render_views_end(mut mark: ResMut<RenderMark>) {
    mark.views_done = Instant::now();
}

fn render_queued(mut mark: ResMut<RenderMark>) {
    mark.queue_done = Instant::now();
}

fn render_drawn(mut mark: ResMut<RenderMark>) {
    mark.render_done = Instant::now();
}

/// Sends this render frame's times to the main thread, stamped with the frame
/// it was drawing. `FrameCount` reaches the render world with every frame, so
/// the stamp costs nothing.
fn render_end(world: &mut World) {
    let (now, cpu_now) = (Instant::now(), thread_cpu_secs());
    let ms = |from: Instant, to: Instant| to.duration_since(from).as_secs_f32() * 1000.0;
    let Some(count) = world.get_resource::<bevy::diagnostic::FrameCount>().copied() else { return };
    let Some(mark) = world.get_resource::<RenderMark>() else { return };
    let Some(out) = world.get_resource::<FromRender>() else { return };
    // Waiting for the screen happens inside preparing, so it is taken out of
    // it and added to the waiting it is.
    let screen = ms(mark.views_start, mark.views_done);
    let reading = RenderReading {
        index: u64::from(count.0),
        prepare: (ms(mark.start, mark.queue_done) - screen).max(0.0),
        render: ms(mark.queue_done, mark.render_done),
        present: ms(mark.render_done, now) + screen,
        cpu_ms: cpu_span(mark.cpu_start, cpu_now),
        finished: now,
    };
    if let Ok(mut sent) = out.0.try_lock() {
        sent.push(reading);
        // The main thread drains this every frame; a cap keeps a stalled main
        // thread from growing it without end.
        if sent.len() > 256 {
            sent.drain(..128);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two heartbeat tests must not run at once: one of them deliberately
    /// buries the machine, which is exactly what the other one is checking
    /// does not happen.
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// The heartbeat must be quiet on an idle machine: a reading that is
    /// always late would call every long frame starved.
    #[test]
    fn the_heartbeat_is_quiet_when_nothing_is_wrong() {
        let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let beat = Heartbeat::start();
        std::thread::sleep(std::time::Duration::from_millis(120));
        let late = beat.take_late_ms();
        assert!(late < 8.0, "an idle machine should wake it on time, it was {late} ms late");
    }

    /// ...and it must notice when the machine stops handing out cores. Every
    /// core busy with a spinning thread is as close to that as a test can get
    /// without root.
    #[test]
    fn the_heartbeat_notices_a_busy_machine() {
        let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let beat = Heartbeat::start();
        std::thread::sleep(std::time::Duration::from_millis(50));
        beat.take_late_ms();
        let stop = Arc::new(AtomicU64::new(0));
        let hands: Vec<_> = (0..std::thread::available_parallelism().map_or(4, |n| n.get()) * 4)
            .map(|_| {
                let stop = Arc::clone(&stop);
                std::thread::spawn(move || {
                    let mut sum = 0u64;
                    while stop.load(Ordering::Relaxed) == 0 {
                        for k in 0..100_000u64 {
                            sum = sum.wrapping_add(k);
                        }
                    }
                    sum
                })
            })
            .collect();
        std::thread::sleep(std::time::Duration::from_millis(250));
        let late = beat.take_late_ms();
        stop.store(1, Ordering::Relaxed);
        for hand in hands {
            hand.join().ok();
        }
        assert!(late > 0.0, "the heartbeat read nothing at all while every core was busy");
    }

    /// Drives a real `App` with the instrument in it, so the measuring is
    /// tested and not only the judging. Planted data in the core proves the
    /// verdict; this proves the numbers that reach it.
    fn driven(stall: std::time::Duration, where_to: Stall) -> Vec<Frame> {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        build(&mut app);
        app.insert_resource(Plant { stall, where_to });
        app.add_systems(Update, plant_in_update);
        // After `main_end`: this time goes where a real game's wait for the
        // render world goes
        app.add_systems(Last, plant_after_last.after(main_end));
        for _ in 0..12 {
            app.update();
        }
        let frames = app.world().resource::<DebugFrames>();
        frames.frames().frames().iter().cloned().collect()
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Stall {
        InUpdate,
        AfterLast,
    }

    #[derive(Resource)]
    struct Plant {
        stall: std::time::Duration,
        where_to: Stall,
    }

    fn plant_in_update(plant: Res<Plant>, count: Res<bevy::diagnostic::FrameCount>) {
        if plant.where_to == Stall::InUpdate && count.0 == 6 {
            std::thread::sleep(plant.stall);
        }
    }

    fn plant_after_last(plant: Res<Plant>, count: Res<bevy::diagnostic::FrameCount>) {
        if plant.where_to == Stall::AfterLast && count.0 == 6 {
            std::thread::sleep(plant.stall);
        }
    }

    /// A frame held up inside the main world must come back that long, and the
    /// holding must be charged to `main`.
    #[test]
    fn a_stall_in_the_main_world_is_measured_and_named() {
        let stall = std::time::Duration::from_millis(40);
        let frames = driven(stall, Stall::InUpdate);
        let worst = frames.iter().max_by(|a, b| a.total.total_cmp(&b.total)).expect("frames were recorded");
        assert!(worst.total > 30.0, "the frame came back {} ms, the stall was 40", worst.total);
        assert!(worst.stages.main > 30.0, "main says {} ms", worst.stages.main);
        assert!(
            worst.stages.extract < worst.stages.main / 2.0,
            "the hand-over must not be blamed: {} ms of {}",
            worst.stages.extract,
            worst.stages.main
        );
    }

    /// The one the old code could not see: time spent after `Last`, where the
    /// hand-over to the render world and the wait for the screen live. A frame
    /// measured to its own `Last` would call this a 0.1 ms frame.
    #[test]
    fn a_stall_after_last_lands_in_the_frame_and_in_the_handover() {
        let stall = std::time::Duration::from_millis(40);
        let frames = driven(stall, Stall::AfterLast);
        let worst = frames.iter().max_by(|a, b| a.total.total_cmp(&b.total)).expect("frames were recorded");
        assert!(worst.total > 30.0, "the frame came back {} ms, the stall was 40", worst.total);
        let after_last = worst.stages.wait_render + worst.stages.extract;
        assert!(after_last > 30.0, "the time after Last says {after_last} ms");
        // Relative, not absolute: these tests run beside each other on a
        // machine that may be busy, and an absolute limit on the main world
        // fails for reasons that have nothing to do with what is measured.
        assert!(
            worst.stages.main < after_last / 2.0,
            "the main world must not be blamed: {} ms of {after_last}",
            worst.stages.main
        );
    }

    /// Frames must tile the run: add them up and you get the span they cover,
    /// or the instrument is losing time somewhere. Lengths are measured from
    /// one `First` to the next and `at` at `Last`, so the two spans differ by
    /// one main schedule -- hence a few per cent of slack and no more.
    #[test]
    fn the_frames_add_up_to_the_time_they_cover() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        build(&mut app);
        app.insert_resource(Plant { stall: std::time::Duration::from_millis(3), where_to: Stall::InUpdate });
        app.add_systems(Update, |plant: Res<Plant>| std::thread::sleep(plant.stall));
        for _ in 0..30 {
            app.update();
        }
        let frames = app.world().resource::<DebugFrames>();
        let ring: Vec<_> = frames.frames().frames().iter().collect();
        assert!(ring.len() > 20, "too few frames to judge: {}", ring.len());
        // The first frame of a run covers the time before the instrument
        // started counting, so the sum starts after it.
        let summed: f32 = ring[1..].iter().map(|f| f.total).sum();
        let span = (ring[ring.len() - 1].at - ring[0].at) as f32 * 1000.0;
        let off = (summed - span).abs() / span * 100.0;
        assert!(off < 5.0, "frames add up to {summed} ms over a {span} ms span: {off:.1} % adrift");
    }

    /// A run in a real game came back with -248 ms of processor time on a 10 ms
    /// frame: two threads' clocks subtracted from one another. No reading may
    /// ever be negative, and none may be wilder than the frame it belongs to
    /// by a whole order.
    #[test]
    fn thread_times_are_never_negative_and_never_wild() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        build(&mut app);
        app.insert_resource(Plant { stall: std::time::Duration::from_millis(2), where_to: Stall::InUpdate });
        app.add_systems(Update, |plant: Res<Plant>| std::thread::sleep(plant.stall));
        for _ in 0..40 {
            app.update();
        }
        let frames = app.world().resource::<DebugFrames>();
        let mut seen = 0;
        for frame in frames.frames().frames() {
            for (who, cpu) in [("main", frame.outside.main_cpu), ("render", frame.outside.render_cpu)] {
                let Some(cpu) = cpu else { continue };
                seen += 1;
                assert!(cpu >= 0.0, "{who} spent {cpu} ms of processor time on frame {}", frame.index);
                assert!(
                    cpu <= frame.total * 4.0 + 5.0,
                    "{who} spent {cpu} ms of processor time on a {} ms frame {}",
                    frame.total,
                    frame.index
                );
            }
        }
        assert!(seen > 10, "no thread times were recorded at all: {seen}");
    }

    #[test]
    fn a_report_writes_three_files() {
        let folder = std::env::temp_dir().join(format!("bdu-frames-{}", std::process::id()));
        let mut ring = Frames::default();
        ring.set_display_ms(Some(8.33));
        for index in 0..20u64 {
            ring.push(Frame { index, at: f64::from(index as u32) * 0.008, total: 8.3, ..Default::default() });
        }
        let verdict = frames::judge(&ring, &Rules::default());
        let written = write_frames_report(&folder, "test run", &ring, &verdict, Lang::En).expect("written");
        assert_eq!(written.len(), 3);
        for path in &written {
            assert!(path.exists(), "{path:?} was not written");
            assert!(std::fs::metadata(path).expect("size").len() > 0);
        }
        std::fs::remove_dir_all(&folder).ok();
    }
}
