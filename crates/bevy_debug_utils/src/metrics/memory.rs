//! Process memory, asked of the operating system with no extra crates.
//!
//! What counts as "memory used" differs per system, and pretending otherwise
//! is how a leak hides. What each system is asked:
//!
//! - **macOS**: `footprint <pid>`, whose total includes what the GPU holds --
//!   the number Activity Monitor shows. The free pool the allocator keeps for
//!   the process is subtracted, because it moves in steps of its own and masks
//!   real growth.
//! - **Linux**: `/proc/self/smaps_rollup`, field `Pss`, which charges shared
//!   pages once; if the kernel has no rollup, `VmRSS` from
//!   `/proc/self/status`. Both are already in kilobytes -- `statm` is in
//!   pages, and a page is not always 4 KB (16 or 64 KB on some ARM), so it is
//!   not used. Neither includes GPU memory; the report says so.
//! - **Windows**: `tasklist`, working set. It is the only figure reachable
//!   without a crate or raw system calls.
//!
//! Anywhere else: unknown. Never a guess, never a zero.
//!
//! The probe runs on its own thread, because `footprint` and `tasklist` are
//! subprocesses that take tens of milliseconds -- far too long for a frame.
//! The frame only reads the last answer.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use bevy::prelude::*;
use bevy_debug_utils_core::{Group, track};

use super::DebugMetrics;

/// Megabytes times this, kept as an integer so one atomic carries it.
const SCALE: f64 = 1024.0;

/// Megabytes times [`SCALE`]; zero means "no answer yet, or none ever".
static PROBE: OnceLock<Arc<AtomicU64>> = OnceLock::new();

/// Starts the probe thread once per process and returns the last reading.
/// `None` means this machine cannot be asked, or has not answered yet.
fn reading(every: Duration) -> Option<f64> {
    let cell = PROBE.get_or_init(|| {
        let cell = Arc::new(AtomicU64::new(0));
        if supported() {
            spawn(cell.clone(), every);
        }
        cell
    });
    match cell.load(Ordering::Relaxed) {
        0 => None,
        scaled => Some(scaled as f64 / SCALE),
    }
}

/// The thread outlives the app on purpose. A tool that is switched on and off
/// a hundred times must not start a hundred threads, and one thread that wakes
/// once a second and sleeps again costs nothing worth stopping.
fn spawn(cell: Arc<AtomicU64>, every: Duration) {
    let every = every.max(Duration::from_millis(100));
    std::thread::Builder::new()
        .name("debug-utils-memory".into())
        .spawn(move || {
            loop {
                if let Some(mb) = measure() {
                    cell.store((mb * SCALE) as u64, Ordering::Relaxed);
                }
                std::thread::sleep(every);
            }
        })
        .ok();
}

/// Whether this system can be asked at all.
pub fn supported() -> bool {
    cfg!(any(target_os = "macos", target_os = "linux", target_os = "windows"))
}

/// What the figure does and does not contain on this system, for the report.
pub fn what_it_measures() -> &'static str {
    if cfg!(target_os = "macos") {
        "macOS footprint: physical footprint including GPU memory, less the allocator's free pool"
    } else if cfg!(target_os = "linux") {
        "Linux Pss from smaps_rollup (VmRSS from status as a fallback); GPU memory is NOT included"
    } else if cfg!(target_os = "windows") {
        "Windows working set from tasklist; GPU memory is NOT included"
    } else {
        "unknown: this system cannot be asked without an extra crate"
    }
}

/// One reading, in megabytes. Runs on the probe thread, never on a frame.
fn measure() -> Option<f64> {
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("footprint").arg(std::process::id().to_string()).output().ok()?;
        return footprint_total(&String::from_utf8_lossy(&out.stdout));
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(text) = std::fs::read_to_string("/proc/self/smaps_rollup")
            && let Some(kb) = proc_field(&text, "Pss:")
        {
            return Some(kb / 1024.0);
        }
        // VmRSS is in kilobytes already. statm would be in pages, and a page
        // is 4, 16 or 64 KB depending on the machine.
        let text = std::fs::read_to_string("/proc/self/status").ok()?;
        return proc_field(&text, "VmRSS:").map(|kb| kb / 1024.0);
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        // Without this a game that has no console of its own flashes one up
        // for every reading, which is once a second.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let out = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {}", std::process::id()), "/FO", "CSV", "/NH"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()?;
        return tasklist_working_set(&String::from_utf8_lossy(&out.stdout));
    }
    #[allow(unreachable_code)]
    None
}

/// Total of `footprint`, megabytes, less the pool the allocator holds but does
/// not use. That pool jumps by hundreds of megabytes under load without
/// anything being allocated, and a jumping number cannot be judged.
// Every parser is exercised by the tests on every system, so the dead-code
// warning only fires in a non-test build -- `allow`, not `expect`, which would
// itself warn when the code is live.
#[allow(dead_code)]
fn footprint_total(text: &str) -> Option<f64> {
    let rows: Vec<(f64, &str)> = text
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let value: f64 = words.next()?.parse().ok()?;
            let scale = match words.next()? {
                "B" => 1.0 / 1_048_576.0,
                "KB" => 1.0 / 1024.0,
                "GB" => 1024.0,
                "MB" => 1.0,
                _ => return None,
            };
            Some((value * scale, line.trim_end()))
        })
        .collect();
    let find = |ending: &str| rows.iter().find(|r| r.1.ends_with(ending)).map(|r| r.0);
    let total = find("TOTAL")?;
    Some(total - find("Owned physical footprint (unmapped)").unwrap_or(0.0))
}

/// A `Key:  1234 kB` field of a `/proc` file, in kilobytes.
#[allow(dead_code)]
fn proc_field(text: &str, key: &str) -> Option<f64> {
    text.lines()
        .find(|line| line.starts_with(key))
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|value| value.parse().ok())
}

/// Working set out of one `tasklist /FO CSV /NH` row, megabytes. The field is
/// the last one and reads like `"123,456 K"`.
#[allow(dead_code)]
fn tasklist_working_set(text: &str) -> Option<f64> {
    let row = text.lines().find(|line| line.contains(','))?;
    let last = row.rsplit("\",\"").next()?.trim_matches(['"', ' ']);
    let kilobytes: f64 =
        last.trim_end_matches(['K', 'k', ' ']).trim().replace([',', ' ', '\u{a0}'], "").parse().ok()?;
    Some(kilobytes / 1024.0)
}

/// Reads the probe once a frame. The reading only changes once a second, and
/// pushing the same number again is what makes the trend evenly spaced.
pub(super) fn collect(mut metrics: ResMut<DebugMetrics>) {
    if !metrics.settings().memory {
        return;
    }
    let every = Duration::from_secs_f64(metrics.settings().memory_every_secs.max(0.1));
    match reading(every) {
        Some(mb) => metrics.push(track::MEMORY, "MB", Group::Memory, mb),
        // Only an unaskable system is marked unknown. Where the system can be
        // asked, the first answer is simply a second or two away, and marking
        // the row now would say "this machine cannot measure memory" about a
        // machine that is measuring it.
        None if !supported() => {
            metrics.mark_unknown(track::MEMORY, "MB", Group::Memory);
            metrics.note(format!("process memory: {}", what_it_measures()));
        }
        None => {}
    }
    if !cfg!(target_os = "macos") {
        metrics.note(format!("process memory: {}", what_it_measures()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn footprint_output_is_read_and_the_free_pool_subtracted() {
        // `footprint` puts the size first and the label after.
        let text = "\
          1.2 GB  Physical footprint
        400.0 MB  Malloc zone
        200.0 MB  Owned physical footprint (unmapped)
          1.4 GB  TOTAL
";
        let total = footprint_total(text).expect("a TOTAL row");
        assert!((total - (1.4 * 1024.0 - 200.0)).abs() < 0.1, "{total}");
    }

    #[test]
    fn footprint_without_a_total_is_unknown_not_zero() {
        assert_eq!(footprint_total("nothing useful here\n"), None);
    }

    #[test]
    fn a_proc_field_is_read_in_kilobytes() {
        let text = "Rss:   123456 kB\nPss:   65536 kB\n";
        assert_eq!(proc_field(text, "Pss:"), Some(65536.0));
        assert_eq!(proc_field(text, "Nope:"), None);
    }

    /// The fallback reads `/proc/self/status`, whose figure is already in
    /// kilobytes. `statm` would be in pages, and a page is 4, 16 or 64 KB.
    #[test]
    fn vm_rss_is_read_from_status_without_guessing_a_page_size() {
        let status = "Name:\tgame\nVmPeak:\t 2000000 kB\nVmRSS:\t 1048576 kB\n";
        assert_eq!(proc_field(status, "VmRSS:"), Some(1_048_576.0));
    }

    #[test]
    fn a_tasklist_row_gives_the_working_set() {
        let row = "\"game.exe\",\"4242\",\"Console\",\"1\",\"123,456 K\"\n";
        let mb = tasklist_working_set(row).expect("a row");
        assert!((mb - 123_456.0 / 1024.0).abs() < 0.01, "{mb}");
    }

    #[test]
    fn what_it_measures_is_never_silent_about_gpu_memory() {
        let words = what_it_measures();
        assert!(words.contains("GPU") || words.contains("extra crate"), "{words}");
    }
}
