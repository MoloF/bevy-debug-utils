//! Frame watchdog: a thread that notices when no frame has finished.
//!
//! A hang cannot be seen from inside the loop that hung, so a separate thread
//! watches a timestamp the main thread writes each frame. When nothing has
//! been written for long enough it logs once and takes a stack of the process
//! (`sample <pid>` on macOS), which is the one piece of evidence that says
//! where the loop stopped.
//!
//! **Before the first frame the patience is different and so are the words.**
//! A cold start loads a scene and builds shader pipelines, and on a slow
//! machine that honestly takes half a minute. Judged by the running threshold
//! it would be called a hang on every first run, and `sample` -- which itself
//! slows the process down -- would be launched into the middle of the loading
//! it was supposed to be watching. So `watchdog_first_frame_secs` is its own,
//! longer setting, and the finding reads "the first frame had not arrived".
//!
//! It fires once per hang, not once per check. If the watchdog itself was not
//! woken for longer than the threshold the machine was asleep, which is a
//! reset, not a finding -- those cannot be told apart from the inside, and
//! calling a closed lid a hang would be worse than missing one.
//!
//! Switched on by `watchdog_secs` in the settings; zero starts no thread.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bevy::prelude::*;
use bevy_debug_utils_core::Hang;

/// How long to wait for a stack to be taken when the app is closing. Longer
/// than this and the file may be short; saying so beats hanging on exit.
const SNAPSHOT_WAIT_ON_EXIT: Duration = Duration::from_secs(3);

/// Checks happen this often, a quarter of the threshold, kept in reach.
fn poll_interval(threshold: Duration) -> Duration {
    (threshold / 4).clamp(Duration::from_millis(50), Duration::from_secs(1))
}

/// Takes a stack of the process: how long it had been stalled, and whether
/// this was before the first frame. Returns where the stack was written.
/// Injectable so tests do not launch `sample` on themselves.
pub type TakeStack = Box<dyn Fn(Duration, bool) -> Option<PathBuf> + Send + 'static>;

/// The watchdog thread and what it has found.
#[derive(Resource)]
pub struct DebugWatchdog {
    epoch: Instant,
    last_frame_nanos: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    busy: Arc<AtomicBool>,
    found: Arc<Mutex<Vec<Hang>>>,
    handle: Option<std::thread::JoinHandle<()>>,
    threshold: Duration,
}

impl DebugWatchdog {
    /// Starts watching. `threshold` is how long a frame may take before the
    /// watchdog calls it a hang; `first_frame` is the same for the stretch
    /// before any frame has finished, which is loading and is slower.
    pub fn start(threshold: Duration, first_frame: Duration) -> Self {
        Self::start_with(threshold, first_frame, Box::new(take_stack))
    }

    /// The same, with the stack taken by a function of the caller's choosing.
    pub fn start_with(threshold: Duration, first_frame: Duration, take: TakeStack) -> Self {
        let epoch = Instant::now();
        let last_frame_nanos = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let busy = Arc::new(AtomicBool::new(false));
        let found: Arc<Mutex<Vec<Hang>>> = Arc::default();
        // Checks follow the shorter of the two, so a hang after loading is
        // noticed as promptly as the setting asks.
        let poll = poll_interval(threshold.min(first_frame));
        let handle = {
            let (last, stop, busy, found) = (last_frame_nanos.clone(), stop.clone(), busy.clone(), found.clone());
            std::thread::Builder::new()
                .name("debug-utils-watchdog".into())
                .spawn(move || {
                    let mut fired = false;
                    let mut last_check = epoch;
                    let mut baseline = Duration::ZERO;
                    loop {
                        std::thread::sleep(poll);
                        if stop.load(Ordering::Acquire) {
                            return;
                        }
                        let now = epoch.elapsed();
                        let marked = last.load(Ordering::Acquire);
                        let started = marked > 0;
                        let patience = if started { threshold } else { first_frame };
                        // Our own idleness means the machine slept: reset.
                        if last_check.elapsed() >= patience {
                            last_check = Instant::now();
                            baseline = now;
                            fired = false;
                            continue;
                        }
                        last_check = Instant::now();
                        let since = Duration::from_nanos(marked).max(baseline);
                        let stalled = now.saturating_sub(since);
                        if stalled < patience {
                            fired = false;
                            continue;
                        }
                        if fired {
                            continue;
                        }
                        fired = true;
                        if started {
                            error!(
                                "frame watchdog: no frame finished for {:.1} s",
                                stalled.as_secs_f64()
                            );
                        } else {
                            error!(
                                "frame watchdog: the first frame has not arrived after {:.1} s -- still loading, or stuck in it",
                                stalled.as_secs_f64()
                            );
                        }
                        // Recorded before the stack is taken, not after:
                        // `sample` runs for seconds, and a process killed
                        // during it would otherwise lose the finding -- which
                        // is the one thing worth keeping.
                        let at = found.lock().map(|mut found| {
                            found.push(Hang {
                                at_secs: now.as_secs_f64(),
                                stalled_secs: stalled.as_secs_f64(),
                                stack_path: None,
                                before_first_frame: !started,
                            });
                            found.len() - 1
                        });
                        busy.store(true, Ordering::Release);
                        let stack = take(stalled, !started);
                        busy.store(false, Ordering::Release);
                        // Time spent taking the stack is not idleness.
                        last_check = Instant::now();
                        if let (Ok(at), Some(stack)) = (at, stack)
                            && let Ok(mut found) = found.lock()
                            && let Some(hang) = found.get_mut(at)
                        {
                            hang.stack_path = Some(stack.display().to_string());
                        }
                    }
                })
                .ok()
        };
        Self { epoch, last_frame_nanos, stop, busy, found, handle, threshold }
    }

    /// Tells the watchdog a frame finished. Called once a frame.
    pub fn mark_frame(&self) {
        let nanos = self.epoch.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
        self.last_frame_nanos.store(nanos, Ordering::Release);
    }

    /// Every hang found so far.
    pub fn hangs(&self) -> Vec<Hang> {
        self.found.lock().map(|found| found.clone()).unwrap_or_default()
    }

    /// How long a frame may take before it counts as a hang.
    pub fn threshold(&self) -> Duration {
        self.threshold
    }
}

impl Drop for DebugWatchdog {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let Some(handle) = self.handle.take() else {
            return;
        };
        if !self.busy.load(Ordering::Acquire) {
            return;
        }
        let deadline = Instant::now() + SNAPSHOT_WAIT_ON_EXIT;
        while !handle.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        if handle.is_finished() {
            let _ = handle.join();
        } else {
            warn!("frame watchdog: the stack was still being taken at exit; the file may be short");
        }
    }
}

/// Writes a stack of this process to a temporary file and returns its path.
/// Only macOS has a tool for this that is always installed; elsewhere the log
/// line stands alone, which the report states.
fn take_stack(stalled: Duration, _before_first_frame: bool) -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let path = std::env::temp_dir().join(format!(
        "bevy-debug-utils-hang-{}-{:.0}s.txt",
        std::process::id(),
        stalled.as_secs_f64()
    ));
    // `-file`, not the printed copy: without it `sample` also leaves a file of
    // its own in /tmp, one more for every hang, that nobody is told about.
    let status = std::process::Command::new("sample")
        .args([std::process::id().to_string(), "2".into(), "-file".into()])
        .arg(&path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .ok()?;
    status.success().then(|| {
        error!("frame watchdog: stack written to {}", path.display());
        path
    })
}

/// Starts the watchdog if the settings ask for one.
pub(super) fn build(app: &mut App) {
    let Some(settings) = app.world().get_resource::<super::DebugMetricsSettings>() else {
        return;
    };
    let (seconds, first) = (settings.watchdog_secs, settings.watchdog_first_frame_secs);
    if seconds <= 0.0 {
        return;
    }
    app.insert_resource(DebugWatchdog::start(
        Duration::from_secs_f64(seconds),
        Duration::from_secs_f64(first.max(seconds)),
    ));
    app.add_systems(Last, mark.after(super::DebugMetricsSystems::Digest));
}

fn mark(watchdog: Res<DebugWatchdog>) {
    watchdog.mark_frame();
}

/// Hangs found so far, for a report.
pub(super) fn hangs(world: &World) -> Vec<Hang> {
    world.get_resource::<DebugWatchdog>().map(DebugWatchdog::hangs).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_poll_step_stays_in_reach() {
        assert_eq!(poll_interval(Duration::from_secs(4)), Duration::from_secs(1));
        assert_eq!(poll_interval(Duration::from_millis(100)), Duration::from_millis(50));
        assert_eq!(poll_interval(Duration::from_secs(60)), Duration::from_secs(1));
    }

    /// Tests never launch `sample` on the test process: it runs for seconds
    /// and would make every watchdog test slow and flaky.
    fn no_stack() -> TakeStack {
        Box::new(|_, _| None)
    }

    #[test]
    fn a_watchdog_that_sees_frames_finds_nothing() {
        let watchdog = DebugWatchdog::start_with(Duration::from_millis(200), Duration::from_secs(30), no_stack());
        for _ in 0..12 {
            watchdog.mark_frame();
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(watchdog.hangs().is_empty());
    }

    #[test]
    fn a_stalled_frame_is_found_once() {
        let watchdog = DebugWatchdog::start_with(Duration::from_millis(150), Duration::from_millis(150), no_stack());
        watchdog.mark_frame();
        // Never mark again: the thread must notice, and notice only once.
        std::thread::sleep(Duration::from_millis(900));
        let hangs = watchdog.hangs();
        assert_eq!(hangs.len(), 1, "one hang, one finding: {hangs:?}");
        assert!(hangs[0].stalled_secs >= 0.15, "{:?}", hangs[0]);
        assert!(!hangs[0].before_first_frame, "a frame had already finished");
        assert!(hangs[0].summary().contains("no frame finished"), "{}", hangs[0].summary());
    }

    /// Loading is slow and honest. Judged by the running threshold a cold
    /// start would be called a hang on every first run.
    #[test]
    fn loading_is_judged_by_its_own_longer_patience() {
        let watchdog = DebugWatchdog::start_with(Duration::from_millis(100), Duration::from_millis(900), no_stack());
        // No frame ever: the running threshold would have fired long ago.
        std::thread::sleep(Duration::from_millis(500));
        assert!(
            watchdog.hangs().is_empty(),
            "half a second of loading is not a hang when loading is given 0.9 s: {:?}",
            watchdog.hangs()
        );
    }

    #[test]
    fn a_first_frame_that_never_arrives_is_found_and_worded_differently() {
        let watchdog = DebugWatchdog::start_with(Duration::from_secs(30), Duration::from_millis(150), no_stack());
        std::thread::sleep(Duration::from_millis(900));
        let hangs = watchdog.hangs();
        assert_eq!(hangs.len(), 1, "one finding, once: {hangs:?}");
        assert!(hangs[0].before_first_frame);
        let words = hangs[0].summary();
        assert!(words.contains("first frame"), "{words}");
        assert!(!words.contains("no frame finished"), "{words}");
    }
}
