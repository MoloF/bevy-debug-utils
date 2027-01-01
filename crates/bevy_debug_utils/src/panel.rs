//! The metrics panel: the numbers the metrics layer collected, on screen.
//!
//! The collecting lives in [`metrics`](crate::metrics) and the maths in
//! `bevy_debug_utils_core`; this only reads and draws. A row whose reading this
//! machine cannot take says `unknown`, never a zero — the whole point of the
//! panel is to be trusted.

use crate::config::{DebugConfig, srgba};
use crate::metrics::DebugMetrics;
use crate::source::DebugToolEntity;
use crate::state::DebugState;
use bevy::prelude::*;
use bevy_debug_utils_core::{Group, Kind};

/// The panel's text.
#[derive(Component)]
pub struct MetricsText;

/// Build it once, next to the other panels.
pub fn build(
    mut commands: Commands,
    config: Res<DebugConfig>,
    left: Query<Entity, With<crate::cameras::DebugLeftColumn>>,
    made: Query<(), With<MetricsText>>,
) {
    let Ok(left) = left.single() else { return };
    if !made.is_empty() {
        return;
    }
    let text = Color::srgb(config.colors.text[0], config.colors.text[1], config.colors.text[2]);
    commands.entity(left).with_children(|parent| {
        parent.spawn((
            DebugToolEntity,
            Node { padding: UiRect::axes(Val::Px(8.0), Val::Px(4.0)), display: Display::None, ..default() },
            BackgroundColor(srgba(config.colors.panel)),
            children![(
                DebugToolEntity,
                MetricsText,
                Text::new(""),
                TextFont { font_size: FontSize::Px(config.view.font_size), ..default() },
                TextColor(text),
            )],
        ));
    });
}

/// Fill it in. Its own key, so the numbers line and the run's numbers are
/// shown and hidden apart.
pub fn update(
    state: Res<DebugState>,
    metrics: Option<Res<DebugMetrics>>,
    mut texts: Query<(&mut Text, &ChildOf), With<MetricsText>>,
    mut nodes: Query<&mut Node, Without<MetricsText>>,
) {
    for (mut text, parent) in texts.iter_mut() {
        let show = state.metrics && metrics.is_some();
        if let Ok(mut node) = nodes.get_mut(parent.parent()) {
            let want = if show { Display::Flex } else { Display::None };
            if node.display != want {
                node.display = want;
            }
        }
        let Some(metrics) = metrics.as_deref() else { continue };
        if !show {
            continue;
        }
        let line = describe(metrics);
        if text.0 != line {
            text.0 = line;
        }
    }
}

/// How many rows of one group the panel prints. A hundred rows of component
/// counts push everything else off the screen; the report has them all.
const ROWS: usize = 8;

/// The panel's text: times, memory, counts, then what is growing.
fn describe(metrics: &DebugMetrics) -> String {
    let mut out = format!("metrics  {:.0} s  {} frames\n", metrics.elapsed_secs(), metrics.frames());
    for group in [Group::Time, Group::Memory, Group::Counts, Group::Custom] {
        let mut wrote_heading = false;
        let total = metrics.group(group).count();
        for (row, track) in metrics.group(group).enumerate() {
            if !wrote_heading {
                out += &format!("\n{}\n", group.label());
                wrote_heading = true;
            }
            if row == ROWS {
                out += &format!("  and {} more, all of them in the report\n", total - ROWS);
                break;
            }
            if !track.known() {
                out += &format!("  {:<20} unknown\n", track.name());
                continue;
            }
            let latest = track.latest().unwrap_or(f64::NAN);
            let worst = match track.startup_worst() {
                // The frame that built every shader is not how the game runs,
                // but it is not nothing either: named, beside the rest.
                Some(worst) => format!("  start {worst:.0}"),
                None => String::new(),
            };
            let Some(stats) = track.stats() else {
                // Known but not enough readings yet to put a figure on it.
                out += &format!("  {:<20} {latest:>8.1} {}\n", track.name(), track.unit());
                continue;
            };
            match group {
                // Times and memory are worth percentiles; a count is not.
                Group::Time | Group::Memory => {
                    out += &format!(
                        "  {:<20} {latest:>8.1}  p50 {:>6.1}  p95 {:>6.1}  p99 {:>6.1} {}{worst}\n",
                        track.name(),
                        stats.p50,
                        stats.p95,
                        stats.p99,
                        track.unit(),
                    );
                }
                _ => out += &format!("  {:<20} {latest:>8.0} {}\n", track.name(), track.unit()),
            }
        }
    }
    if metrics.warming_up() {
        // Six readings are enough for a slope and nowhere near enough for a
        // verdict. Saying so is better than saying nothing and better still
        // than crying leak.
        out += "\ngrowing\n  warming up\n";
        return out;
    }
    let leaks = metrics.leaks();
    if !leaks.is_empty() {
        out += "\ngrowing\n";
        // Real leaks first. A game's own counter climbing for ever -- a score, a
        // distance walked -- is not a defect, and must not push one off the
        // panel. `summary()` already says "leaking" or "rising" in words.
        let mut sorted: Vec<_> = leaks.iter().collect();
        sorted.sort_by_key(|leak| u8::from(leak.kind == Kind::Rising));
        for leak in sorted.iter().take(6) {
            out += &format!("  {}\n", leak.summary());
        }
    }
    for note in metrics.notes().iter().take(4) {
        out += &format!("\n{note}\n");
    }
    out
}
