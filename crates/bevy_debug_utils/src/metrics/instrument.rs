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
    pub fn write_report(&self) -> Result<Vec<PathBuf>, std::io::Error> {
        let verdict = self.verdict();
        write_frames_report(&self.folder, &self.label, &self.ring, &verdict, self.lang)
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

/// What the main world has measured so far. A frame is only whole once the
/// next one begins: the hand-over to the render world and the wait for it
/// happen after `Last`, and a frame that reads to its own `Last` would call a
/// 50 ms wait for the screen a 3 ms frame.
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
    /// The frame being built, complete but for its length.
    pending: Option<Frame>,
}

/// Processor time this very thread has had, seconds. `None` where the platform
/// will not say, and then the instrument reports "not measured" rather than
/// guessing that a quiet frame was held up.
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
                    // Худшее за промежуток: кадр спросит и обнулит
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

/// What the render thread measured, handed over without a wait. A reading a
/// frame late is fine; a frame that waits on the renderer is not.
#[derive(Resource, Clone, Default)]
struct FromRender(Arc<RenderTimes>);

#[derive(Default)]
struct RenderTimes {
    prepare_us: AtomicU64,
    render_us: AtomicU64,
    present_us: AtomicU64,
    cpu_us: AtomicU64,
    /// 1 once the render thread has written at least one reading.
    any: AtomicU64,
}

/// Marks inside the render world.
#[derive(Resource)]
struct RenderMark {
    start: Instant,
    queue_done: Instant,
    render_done: Instant,
    cpu_start: Option<f64>,
}

/// Adds the instrument to both worlds.
pub(super) fn build(app: &mut App) {
    let mut frames = DebugFrames::default();
    if let Some(settings) = app.world().get_resource::<super::DebugMetricsSettings>() {
        frames.write_to(settings.0.report_dir.clone(), "frames");
    }
    app.insert_resource(frames);
    let now = Instant::now();
    app.insert_resource(MainMark {
        frame_start: now,
        schedules_start: now,
        last_end: now,
        cpu_start: thread_cpu_secs(),
        started: now,
        pending: None,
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
    render_app.insert_resource(RenderMark { start: now, queue_done: now, render_done: now, cpu_start: None });
    render_app.add_systems(
        Render,
        (
            render_begin.before(RenderSystems::ExtractCommands),
            render_queued.after(RenderSystems::Queue).before(RenderSystems::Render),
            render_drawn.after(RenderSystems::Render).before(RenderSystems::Cleanup),
            render_end.after(RenderSystems::PostCleanup),
        ),
    );
}

/// Takes the display's step from the monitor itself while there is one. With
/// no window the step stays guessed from the frames, and every verdict says
/// which of the two it used.
fn watch_the_monitor(
    monitors: Query<&bevy::window::Monitor, With<bevy::window::PrimaryMonitor>>,
    mut frames: ResMut<DebugFrames>,
    mut asked: Local<bool>,
) {
    if *asked {
        return;
    }
    let Some(monitor) = monitors.iter().next() else { return };
    *asked = true;
    let hz = monitor.refresh_rate_millihertz.map(|mhz| f64::from(mhz) / 1000.0).filter(|hz| *hz > 1.0);
    frames.set_display_hz(hz.map(|hz| hz as f32));
}

/// The two keys of the instrument: stop on what is on the screen, and write
/// the report. Both work whether or not the observer is on, because a stutter
/// does not wait for the tool to be open.
fn keys(
    // Без окна ни клавиш, ни настроек может не быть: прибор всё равно пишет
    input: Option<Res<ButtonInput<KeyCode>>>,
    config: Option<Res<crate::config::DebugConfig>>,
    mut frames: ResMut<DebugFrames>,
) {
    let (Some(input), Some(config)) = (input, config) else { return };
    if input.just_pressed(config.keys.frames_pause) {
        if frames.recording() {
            frames.pause();
            info!("frame instrument: recording stopped on frame {}", frames.frames().frames().back().map_or(0, |f| f.index));
        } else {
            frames.resume();
            info!("frame instrument: recording again");
        }
    }
    if input.just_pressed(config.keys.frames_report) {
        report_now(&frames);
    }
}

/// Writes the report and says where it went, or why it could not.
fn report_now(frames: &DebugFrames) {
    match frames.write_report() {
        Ok(paths) => info!("frame instrument: {}", paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ")),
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

/// Closes the frame before this one -- only now is its length known -- and
/// opens the next.
fn main_begin(mut mark: ResMut<MainMark>, mut frames: ResMut<DebugFrames>) {
    let now = Instant::now();
    if let Some(mut frame) = mark.pending.take() {
        frame.total = now.duration_since(mark.frame_start).as_secs_f32() * 1000.0;
        // Передача в мир рисования и ожидание его идут после `Last` и до сюда:
        // на них и уходит время долгого кадра, которого никто не видел
        frame.stages.handover = now.duration_since(mark.last_end).as_secs_f32() * 1000.0;
        frames.ring.push(frame);
    }
    mark.frame_start = now;
    mark.schedules_start = now;
    mark.cpu_start = thread_cpu_secs();
}

fn main_end(
    mut mark: ResMut<MainMark>,
    mut frames: ResMut<DebugFrames>,
    from_render: Res<FromRender>,
    beat: Res<Heartbeat>,
    count: Res<bevy::diagnostic::FrameCount>,
) {
    let now = Instant::now();
    let main_ms = now.duration_since(mark.schedules_start).as_secs_f32() * 1000.0;
    mark.last_end = now;
    let late = beat.take_late_ms();
    let main_cpu = match (mark.cpu_start, thread_cpu_secs()) {
        (Some(was), Some(is)) => Some(((is - was) * 1000.0) as f32),
        _ => None,
    };
    if !frames.recording {
        frames.marks.clear();
        frames.events.clear();
        return;
    }
    let render = &from_render.0;
    let measured = render.any.load(Ordering::Relaxed) == 1;
    let us = |value: &AtomicU64| value.load(Ordering::Relaxed) as f32 / 1000.0;
    // Длина кадра станет известна только в начале следующего: дописывается там
    let frame = Frame {
        index: u64::from(count.0),
        at: now.duration_since(mark.started).as_secs_f64(),
        total: 0.0,
        stages: Stages {
            main: main_ms,
            handover: 0.0,
            prepare: if measured { us(&render.prepare_us) } else { 0.0 },
            render: if measured { us(&render.render_us) } else { 0.0 },
            present: if measured { us(&render.present_us) } else { 0.0 },
            gpu: 0.0,
        },
        outside: Outside {
            scheduler_late: Some(late),
            main_cpu,
            render_cpu: (measured && render.cpu_us.load(Ordering::Relaxed) > 0).then(|| us(&render.cpu_us)),
        },
        marks: std::mem::take(&mut frames.marks),
        events: std::mem::take(&mut frames.events),
        outside_load: None,
    };
    mark.pending = Some(frame);
}

fn render_begin(mut mark: ResMut<RenderMark>) {
    mark.start = Instant::now();
    mark.cpu_start = thread_cpu_secs();
}

fn render_queued(mut mark: ResMut<RenderMark>) {
    mark.queue_done = Instant::now();
}

fn render_drawn(mut mark: ResMut<RenderMark>) {
    mark.render_done = Instant::now();
}

fn render_end(mark: Res<RenderMark>, out: Res<FromRender>) {
    let now = Instant::now();
    let us = |from: Instant, to: Instant| to.duration_since(from).as_micros() as u64;
    out.0.prepare_us.store(us(mark.start, mark.queue_done), Ordering::Relaxed);
    out.0.render_us.store(us(mark.queue_done, mark.render_done), Ordering::Relaxed);
    out.0.present_us.store(us(mark.render_done, now), Ordering::Relaxed);
    let cpu = match (mark.cpu_start, thread_cpu_secs()) {
        (Some(was), Some(is)) => ((is - was) * 1_000_000.0) as u64,
        _ => 0,
    };
    out.0.cpu_us.store(cpu, Ordering::Relaxed);
    out.0.any.store(1, Ordering::Relaxed);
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
        // После `main_end`: это время уходит в передачу, как у настоящей игры
        // уходит ожидание мира рисования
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
        assert!(worst.total > 38.0, "the frame came back {} ms, the stall was 40", worst.total);
        assert!(worst.stages.main > 38.0, "main says {} ms", worst.stages.main);
        assert!(worst.stages.handover < 10.0, "the hand-over must not be blamed: {}", worst.stages.handover);
    }

    /// The one the old code could not see: time spent after `Last`, where the
    /// hand-over to the render world and the wait for the screen live. A frame
    /// measured to its own `Last` would call this a 0.1 ms frame.
    #[test]
    fn a_stall_after_last_lands_in_the_frame_and_in_the_handover() {
        let stall = std::time::Duration::from_millis(40);
        let frames = driven(stall, Stall::AfterLast);
        let worst = frames.iter().max_by(|a, b| a.total.total_cmp(&b.total)).expect("frames were recorded");
        assert!(worst.total > 38.0, "the frame came back {} ms, the stall was 40", worst.total);
        assert!(worst.stages.handover > 38.0, "the hand-over says {} ms", worst.stages.handover);
        assert!(worst.stages.main < 10.0, "the main world must not be blamed: {}", worst.stages.main);
    }

    /// Frames must tile the run: add them up and you get the time that passed,
    /// or the instrument is losing some of it somewhere.
    #[test]
    fn the_frames_add_up_to_the_time_that_passed() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        build(&mut app);
        app.insert_resource(Plant { stall: std::time::Duration::from_millis(3), where_to: Stall::InUpdate });
        app.add_systems(Update, |plant: Res<Plant>| std::thread::sleep(plant.stall));
        let wall = Instant::now();
        for _ in 0..24 {
            app.update();
        }
        let whole = wall.elapsed().as_secs_f32() * 1000.0;
        let frames = app.world().resource::<DebugFrames>();
        let summed: f32 = frames.frames().frames().iter().map(|f| f.total).sum();
        // Первый и последний кадры кольца неполны: один начался до замера,
        // другой не закрыт. Поэтому сходимость, а не равенство.
        assert!(summed > whole * 0.8, "frames add up to {summed} ms of {whole} ms: time is being lost");
        assert!(summed <= whole + 1.0, "frames add up to {summed} ms, more than the {whole} ms that passed");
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

