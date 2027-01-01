//! What you see on top of the picture: the player's frustum, a coloured box
//! round every object, the legend, the numbers line and the key menu.
//!
//! All of it is drawn on [`DEBUG_LAYER`](crate::cameras::DEBUG_LAYER), so none
//! of it ever lands inside the player's own frame.

use crate::cameras::{DEBUG_LAYER, DebugLeftColumn, DebugRightColumn, Parked};
use crate::config::key_name::name_of;
use crate::config::{DebugConfig, srgba};
use crate::source::{DebugFrame, DebugOverrides, DebugToolEntity, Tint, Verdict};
use crate::state::DebugState;
use bevy::camera::primitives::Frustum;
use bevy::prelude::*;

/// Solid lines: the frustum and everything the player really draws.
#[derive(Clone, Default, Reflect, GizmoConfigGroup)]
#[reflect(Clone, Default)]
pub struct DebugGizmos;

/// Dashed lines: the ghosts of what the player does *not* draw.
#[derive(Clone, Default, Reflect, GizmoConfigGroup)]
#[reflect(Clone, Default)]
pub struct GhostGizmos;

/// The numbers line.
#[derive(Component)]
pub struct StatsText;

/// The legend panel.
#[derive(Component)]
pub struct LegendPanel;

/// What the legend currently shows, so it is only rebuilt when it must be.
#[derive(Component, Default)]
pub struct LegendShows(String);

/// The key menu.
#[derive(Component)]
pub struct HelpPanel;

/// Draw the player's view frustum from the parked eye, with the near plane in
/// its own colour so you can see where culling starts.
pub fn draw_frustum(
    state: Res<DebugState>,
    config: Res<DebugConfig>,
    parked: Res<Parked>,
    frusta: Query<&Frustum>,
    mut gizmos: Gizmos<DebugGizmos>,
) {
    if !state.frustum {
        return;
    }
    let Some(player) = parked.player else { return };
    let Ok(frustum) = frusta.get(player) else { return };
    let Some([tln, trn, brn, bln, tlf, trf, brf, blf]) = frustum.corners() else {
        return;
    };
    let near = Color::srgb(config.colors.near_plane[0], config.colors.near_plane[1], config.colors.near_plane[2]);
    let far = Color::srgb(config.colors.far_plane[0], config.colors.far_plane[1], config.colors.far_plane[2]);
    // A frustum with no far plane comes back as NaN; drawing it would throw the
    // lines to infinity, so we keep the near plane and say nothing else.
    let finite = [tlf, trf, brf, blf].iter().all(|c| c.is_finite());
    gizmos.linestrip([tln, trn, brn, bln, tln], near);
    if finite {
        gizmos.linestrip([tlf, trf, brf, blf, tlf], far);
        for (a, b) in [(tln, tlf), (trn, trf), (brn, brf), (bln, blf)] {
            gizmos.line(a, b, far);
        }
    }
}

/// A box round every object the sources reported, coloured by what happened to
/// it. Objects the player cannot see get a dashed box, so "gone" and "there"
/// never look the same.
pub fn draw_boxes(
    mut state: ResMut<DebugState>,
    config: Res<DebugConfig>,
    frame: Res<DebugFrame>,
    overrides: Res<DebugOverrides>,
    mut solid: Gizmos<DebugGizmos>,
    mut ghost: Gizmos<GhostGizmos>,
) {
    if !state.bounds || state.tint == Tint::Off {
        state.dropped_boxes = 0;
        return;
    }
    let selected = Color::srgb(config.colors.selected[0], config.colors.selected[1], config.colors.selected[2]);
    let mut drawn = 0usize;
    let mut dropped = 0usize;
    for item in &frame.items {
        let Some(bounds) = item.bounds else { continue };
        let visible = item.verdict.visible() && overrides.allows(item.id);
        if !visible && !config.view.show_culled {
            continue;
        }
        if drawn >= config.view.max_boxes {
            dropped += 1;
            continue;
        }
        drawn += 1;
        let color = if state.selected == Some(item.id) {
            selected
        } else {
            match state.tint {
                Tint::Off => continue,
                Tint::Verdict => config.verdict_color(item.verdict),
                Tint::Lod => {
                    item.lod.map_or_else(|| config.verdict_color(Verdict::Unknown), |l| config.lod_color(l.level))
                }
                Tint::Group => config.group_color(&item.group),
            }
        };
        if visible {
            box_lines(&mut solid, &bounds, color);
        } else {
            box_lines(&mut ghost, &bounds, color);
        }
    }
    state.dropped_boxes = dropped;
}

/// Twelve lines round a box. Written out rather than taken from a primitive so
/// that a source needs nothing but a centre and a half-size.
fn box_lines<T: GizmoConfigGroup>(gizmos: &mut Gizmos<T>, bounds: &crate::source::Bounds, color: Color) {
    let c = bounds.corners();
    // corners(): 0..3 are the near face in -z, 4..7 the far face in +z.
    gizmos.linestrip([c[0], c[1], c[3], c[2], c[0]], color);
    gizmos.linestrip([c[4], c[5], c[7], c[6], c[4]], color);
    for k in 0..4 {
        gizmos.line(c[k], c[k + 4], color);
    }
}

/// Keep the gizmo groups on the debug layer and in the right line style. Done
/// once, and again whenever the settings change.
pub fn setup_gizmos(mut store: ResMut<GizmoConfigStore>) {
    use bevy::camera::visibility::RenderLayers;
    let layer = RenderLayers::layer(DEBUG_LAYER);
    let (solid, _) = store.config_mut::<DebugGizmos>();
    solid.render_layers = layer.clone();
    solid.line.width = 1.5;
    // Lines on top of the geometry they describe, or they flicker against it.
    solid.depth_bias = -0.05;
    let (ghost, _) = store.config_mut::<GhostGizmos>();
    ghost.render_layers = layer;
    ghost.line.width = 1.0;
    ghost.line.style = GizmoLineStyle::Dashed { gap_scale: 3.0, line_scale: 3.0 };
    ghost.depth_bias = -0.05;
}

/// Build the panels once the UI root exists.
pub fn build_panels(
    mut commands: Commands,
    config: Res<DebugConfig>,
    left: Query<Entity, With<DebugLeftColumn>>,
    right: Query<Entity, With<DebugRightColumn>>,
    stats: Query<(), With<StatsText>>,
) {
    let (Ok(left), Ok(right)) = (left.single(), right.single()) else { return };
    if !stats.is_empty() {
        return;
    }
    let font = TextFont { font_size: FontSize::Px(config.view.font_size), ..default() };
    let text = Color::srgb(config.colors.text[0], config.colors.text[1], config.colors.text[2]);
    let panel = srgba(config.colors.panel);

    // Left column, in reading order: the legend says what the colours mean, the
    // numbers say how many of each. Both are stacked, never placed by hand.
    commands.entity(left).with_children(|parent| {
        parent.spawn((
            DebugToolEntity,
            LegendPanel,
            LegendShows::default(),
            Node {
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(2.0),
                padding: UiRect::axes(Val::Px(8.0), Val::Px(6.0)),
                ..default()
            },
            BackgroundColor(panel),
        ));
        parent.spawn((
            Node { padding: UiRect::axes(Val::Px(8.0), Val::Px(4.0)), ..default() },
            BackgroundColor(panel),
            children![(DebugToolEntity, StatsText, Text::new(""), font.clone(), TextColor(text))],
        ));
    });
    // Right column: the key menu above the player's frame.
    commands.entity(right).with_children(|parent| {
        parent.spawn((
            DebugToolEntity,
            HelpPanel,
            Node { padding: UiRect::axes(Val::Px(8.0), Val::Px(6.0)), display: Display::None, ..default() },
            BackgroundColor(panel),
            children![(DebugToolEntity, Text::new(help_text(&config)), font, TextColor(text))],
        ));
    });
}

/// Every key, in one block, built from the settings so it never lies.
fn help_text(config: &DebugConfig) -> String {
    let k = &config.keys;
    let line = |key: KeyCode, what: &str| format!("{:>12}  {what}\n", name_of(key));
    let mut out = String::from("bevy_debug_utils\n\n");
    out += &line(k.toggle, "observer on / off");
    out += &line(k.swap, "swap the two frames");
    out += &line(k.tint, "tint: off, verdict, lod, group");
    out += &line(k.bounds, "boxes on / off");
    out += &line(k.frustum, "player frustum");
    out += &line(k.legend, "legend");
    out += &line(k.stats, "numbers");
    out += &line(k.pause, "pause game time");
    out += &line(k.hide, "hide the selected object");
    out += &line(k.solo, "only the selected object");
    out += &line(k.select, "pick what the crosshair is on");
    out += &line(k.wireframe, "wireframe: off, selected, all");
    out += &line(k.skeleton, "bones: off, selected, all");
    out += &line(k.zones, "where the player may walk");
    out += &line(k.metrics, "metrics: times, memory, counts, leaks");
    out += &line(k.show_all, "show everything again");
    out += &format!("{:>12}  hold the selected object's level\n", "1 .. 9");
    out += &format!("{:>12}  let it float again\n", "0");
    out += "\n";
    out += &format!("{:>12}  move\n", "W A S D");
    out += &line(k.up, "up");
    out += &line(k.down, "down");
    out += &format!("{:>12}  speed\n", "wheel");
    out += &line(k.fast, "faster while held");
    out += &line(k.help, "this menu");
    out
}

/// The numbers line: what the sources said, and what the tool itself is doing.
#[expect(clippy::too_many_arguments, reason = "the line reports on each of these")]
pub fn update_stats(
    state: Res<DebugState>,
    frame: Res<DebugFrame>,
    zones: Res<crate::zones::DebugZones>,
    overrides: Res<DebugOverrides>,
    cams: Res<crate::source::DebugCameras>,
    flies: Query<&crate::fly::Fly>,
    mut texts: Query<(&mut Text, &ChildOf), With<StatsText>>,
    mut nodes: Query<&mut Node>,
) {
    for (mut text, parent) in texts.iter_mut() {
        if let Ok(mut node) = nodes.get_mut(parent.parent()) {
            let want = if state.stats { Display::Flex } else { Display::None };
            if node.display != want {
                node.display = want;
            }
        }
        if !state.stats {
            continue;
        }
        let tally = frame.tally();
        let names = Verdict::ALL.map(|v| v.key());
        let mut line = String::new();
        let speed = flies.iter().next().map(|f| f.speed).unwrap_or(0.0);
        line += &format!("observer {speed:.1} m/s");
        if let Some(eye) = cams.judging() {
            line += &format!("  eye {:.0} {:.0} {:.0}", eye.translation.x, eye.translation.y, eye.translation.z);
            line += &format!("  frame {}x{}", eye.pixels.x, eye.pixels.y);
        }
        line += &format!("  items {}", frame.items.len());
        line.push('\n');
        for (name, count) in names.iter().zip(tally) {
            if count > 0 {
                line += &format!("{name} {count}  ");
            }
        }
        line.push('\n');
        line += &format!("tint {}", state.tint.key());
        if state.wireframe != crate::state::Reach::Off {
            line += &format!("  wireframe {}", state.wireframe.key());
        }
        if state.skeleton != crate::state::Reach::Off {
            line += &format!("  bones {}", state.skeleton.key());
        }
        // Two eyes, two passes: the frame time you see here is not the game's.
        line += "  (two views: frame time is higher than the game's)";
        if state.paused {
            line += "  PAUSED";
        }
        if !overrides.is_clear() {
            line += &format!(
                "  hidden {}{}{}",
                overrides.hidden.len(),
                if overrides.solo.is_some() { " solo" } else { "" },
                if overrides.hold.is_empty() && overrides.hold_all.is_none() { "" } else { " held" },
            );
        }
        if state.dropped_boxes > 0 {
            line += &format!("  {} boxes not drawn (max_boxes)", state.dropped_boxes);
        }
        // On a line of its own: with a refusal or two it is as long as the panel.
        if state.zones {
            let [walkable, blocked, unsure] = zones.tally();
            line += &format!("\nzones: walkable {walkable}  blocked {blocked}  unknown {unsure}");
            for (why, count) in zones.reasons().iter().take(6) {
                line += &format!("  {why} {count}");
            }
            if zones.dropped > 0 {
                line += &format!("  {} zones not drawn (max_zone_cells)", zones.dropped);
            }
        }
        for source in &frame.sources {
            line += &format!("\n{}: {} items", source.name, source.items);
            for stage in &source.stages {
                match stage.passed {
                    Some(passed) => line += &format!("  {} {}/{}", stage.name, passed, stage.considered),
                    None => line += &format!("  {} ?/{}", stage.name, stage.considered),
                }
            }
            if let Some(note) = &source.note {
                // A line of its own: a note is a sentence, and the panel is narrow.
                line += &format!("\n  {note}");
            }
        }
        if text.0 != line {
            text.0 = line;
        }
    }
}

/// The legend: one row per colour that is actually in use.
pub fn update_legend(
    mut commands: Commands,
    state: Res<DebugState>,
    config: Res<DebugConfig>,
    frame: Res<DebugFrame>,
    mut panels: Query<(Entity, &mut LegendShows, &mut Node), With<LegendPanel>>,
) {
    let Ok((entity, mut shows, mut node)) = panels.single_mut() else { return };
    let want = if state.legend && state.tint != Tint::Off { Display::Flex } else { Display::None };
    if node.display != want {
        node.display = want;
    }
    if want == Display::None {
        return;
    }

    let rows: Vec<(String, Color)> = match state.tint {
        Tint::Off => Vec::new(),
        Tint::Verdict => {
            let tally = frame.tally();
            Verdict::ALL
                .iter()
                .zip(tally)
                .map(|(v, n)| (format!("{} {n}", v.key()), config.verdict_color(*v)))
                .collect()
        }
        Tint::Lod => {
            let mut counts: Vec<(u8, usize)> = Vec::new();
            for item in &frame.items {
                if let Some(lod) = item.lod {
                    match counts.iter_mut().find(|(level, _)| *level == lod.level) {
                        Some((_, n)) => *n += 1,
                        None => counts.push((lod.level, 1)),
                    }
                }
            }
            counts.sort_by_key(|(level, _)| *level);
            let of = frame.items.iter().filter_map(|i| i.lod).map(|l| l.of).max().unwrap_or(0);
            counts.iter().map(|(level, n)| (format!("level {level} of {of}: {n}"), config.lod_color(*level))).collect()
        }
        Tint::Group => {
            let mut counts: Vec<(&str, usize)> = Vec::new();
            for item in &frame.items {
                match counts.iter_mut().find(|(group, _)| *group == item.group.as_ref()) {
                    Some((_, n)) => *n += 1,
                    None => counts.push((item.group.as_ref(), 1)),
                }
            }
            counts.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
            counts
                .iter()
                .take(10)
                .map(|(group, n)| {
                    let name = if group.is_empty() { "(ungrouped)" } else { group };
                    (format!("{name} {n}"), config.group_color(group))
                })
                .collect()
        }
    };

    // Rebuilding every frame would churn entities; only the counts change
    // often, so the signature keeps the labels and the colours in one string.
    let signature = rows.iter().map(|(label, _)| label.as_str()).collect::<Vec<_>>().join("|");
    if shows.0 == signature {
        return;
    }
    shows.0 = signature;
    let font = TextFont { font_size: FontSize::Px(config.view.font_size), ..default() };
    let text = Color::srgb(config.colors.text[0], config.colors.text[1], config.colors.text[2]);
    commands.entity(entity).despawn_related::<Children>();
    commands.entity(entity).with_children(|parent| {
        for (label, color) in rows {
            parent.spawn((
                DebugToolEntity,
                Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: Val::Px(6.0),
                    ..default()
                },
                children![
                    (
                        DebugToolEntity,
                        Node { width: Val::Px(12.0), height: Val::Px(12.0), ..default() },
                        BackgroundColor(color)
                    ),
                    (DebugToolEntity, Text::new(label), font.clone(), TextColor(text)),
                ],
            ));
        }
    });
}

/// Show and hide the key menu.
pub fn update_help(state: Res<DebugState>, mut panels: Query<&mut Node, With<HelpPanel>>) {
    for mut node in panels.iter_mut() {
        let want = if state.help { Display::Flex } else { Display::None };
        if node.display != want {
            node.display = want;
        }
    }
}
