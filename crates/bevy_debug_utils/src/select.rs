//! Choosing one object: aim the observer at it and press the select key.
//!
//! A ray from the middle of the observer's view against the boxes the sources
//! reported — so it works for a mesh, a cluster, a chunk or a splat alike, and
//! needs no picking backend and no extra dependency.
//!
//! Aiming beats clicking here: the observer is a flying camera with the cursor
//! locked, so there is no cursor to click with.

use crate::cameras::{DebugLeftColumn, DebugUiRoot, Parked};
use crate::config::DebugConfig;
use crate::source::{Bounds, DebugFrame, DebugItem, DebugOverrides, DebugToolEntity, ItemId};
use crate::state::DebugState;
use bevy::prelude::*;

/// The crosshair in the middle of the observer's view.
#[derive(Component)]
pub struct Crosshair;

/// The line about the selected object.
#[derive(Component)]
pub struct SelectedText;

/// Pick whatever the observer is looking at.
pub fn select(
    key: Res<ButtonInput<KeyCode>>,
    config: Res<DebugConfig>,
    parked: Res<Parked>,
    frame: Res<DebugFrame>,
    mut state: ResMut<DebugState>,
    eyes: Query<&GlobalTransform>,
) {
    if !key.just_pressed(config.keys.select) {
        return;
    }
    let Some(observer) = parked.observer else { return };
    let Ok(eye) = eyes.get(observer) else { return };
    let (from, along) = (eye.translation(), eye.forward().as_vec3());

    let mut nearest: Option<(f32, ItemId)> = None;
    for item in &frame.items {
        let Some(bounds) = item.bounds else { continue };
        let Some(distance) = hit(from, along, &bounds) else { continue };
        if nearest.is_none_or(|(best, _)| distance < best) {
            nearest = Some((distance, item.id));
        }
    }
    // Nothing under the crosshair clears the selection: a stale selection that
    // silently points at something else is worse than none.
    state.selected = nearest.map(|(_, id)| id);
}

/// Where a ray enters a box, or `None` when it misses or the box is behind.
///
/// The slab method: clip the ray against each pair of parallel faces and see
/// whether anything is left.
fn hit(from: Vec3, along: Vec3, bounds: &Bounds) -> Option<f32> {
    let (mut near, mut far) = (0.0f32, f32::INFINITY);
    for axis in 0..3 {
        let (origin, direction) = (from[axis], along[axis]);
        let (low, high) = (bounds.center[axis] - bounds.half[axis], bounds.center[axis] + bounds.half[axis]);
        if direction.abs() < 1e-6 {
            // Parallel to this pair of faces: either inside them or nowhere.
            if origin < low || origin > high {
                return None;
            }
            continue;
        }
        let (mut first, mut second) = ((low - origin) / direction, (high - origin) / direction);
        if first > second {
            std::mem::swap(&mut first, &mut second);
        }
        near = near.max(first);
        far = far.min(second);
        if near > far {
            return None;
        }
    }
    Some(near)
}

/// Build the crosshair and the selected-object line.
pub fn build(
    mut commands: Commands,
    config: Res<DebugConfig>,
    roots: Query<Entity, With<DebugUiRoot>>,
    left: Query<Entity, With<DebugLeftColumn>>,
    made: Query<(), With<Crosshair>>,
) {
    let (Ok(root), Ok(left)) = (roots.single(), left.single()) else { return };
    if !made.is_empty() {
        return;
    }
    let text = Color::srgb(config.colors.text[0], config.colors.text[1], config.colors.text[2]);
    let aim = Color::srgb(config.colors.selected[0], config.colors.selected[1], config.colors.selected[2]);
    commands.entity(root).with_children(|parent| {
        parent.spawn((
            DebugToolEntity,
            Crosshair,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Percent(50.0),
                top: Val::Percent(50.0),
                width: Val::Px(6.0),
                height: Val::Px(6.0),
                margin: UiRect::all(Val::Px(-3.0)),
                ..default()
            },
            BackgroundColor(aim),
        ));
    });
    commands.entity(left).with_children(|parent| {
        parent.spawn((
            DebugToolEntity,
            Node { padding: UiRect::axes(Val::Px(8.0), Val::Px(4.0)), display: Display::None, ..default() },
            BackgroundColor(crate::config::srgba(config.colors.panel)),
            children![(
                DebugToolEntity,
                SelectedText,
                Text::new(""),
                TextFont { font_size: FontSize::Px(config.view.font_size), ..default() },
                TextColor(text),
            )],
        ));
    });
}

/// Keep the selected-object line in step with the selection.
pub fn update(
    state: Res<DebugState>,
    frame: Res<DebugFrame>,
    overrides: Res<DebugOverrides>,
    mut texts: Query<(&mut Text, &ChildOf), With<SelectedText>>,
    // The two must be disjoint, or Bevy refuses the system: both ask for
    // `&mut Node` and the archetypes would overlap.
    mut nodes: Query<&mut Node, Without<Crosshair>>,
    mut crosshairs: Query<&mut Node, With<Crosshair>>,
) {
    for mut node in crosshairs.iter_mut() {
        let want = if state.on { Display::Flex } else { Display::None };
        if node.display != want {
            node.display = want;
        }
    }
    let chosen = state.selected.and_then(|id| frame.find(id));
    for (mut text, parent) in texts.iter_mut() {
        if let Ok(mut node) = nodes.get_mut(parent.parent()) {
            let want = if chosen.is_some() { Display::Flex } else { Display::None };
            if node.display != want {
                node.display = want;
            }
        }
        let Some(item) = chosen else { continue };
        let line = describe(item, &overrides);
        if text.0 != line {
            text.0 = line;
        }
    }
}

/// Everything known about one object, with `unknown` where nothing is known.
fn describe(item: &DebugItem, overrides: &DebugOverrides) -> String {
    let number = |value: Option<u32>| match value {
        Some(value) => value.to_string(),
        None => "unknown".to_owned(),
    };
    let metres = |value: Option<f32>| match value {
        Some(value) => format!("{value:.1} m"),
        None => "unknown".to_owned(),
    };
    let mut out = format!("{}\n", item.name);
    if !item.group.is_empty() {
        out += &format!("group {}\n", item.group);
    }
    out += &format!("verdict {}\n", item.verdict.key());
    out += &format!("distance {}\n", metres(item.distance));
    out += &match item.lod {
        Some(lod) => format!("level {} of {}\n", lod.level, lod.of),
        None => "level unknown\n".to_owned(),
    };
    out += &match item.screen_points {
        Some(points) => format!("on screen {points:.0} pt\n"),
        None => "on screen unknown\n".to_owned(),
    };
    out += &format!("triangles {}\n", number(item.triangles));
    out += &format!("vertices {}\n", number(item.vertices));
    if !overrides.allows(item.id) {
        out += "hidden by you\n";
    }
    if let Some(level) = overrides.held(item.id) {
        out += &format!("held at level {level}\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ray_down_the_axis_finds_the_box() {
        let bounds = Bounds::new(Vec3::new(0.0, 0.0, -10.0), Vec3::splat(1.0));
        let distance = hit(Vec3::ZERO, Vec3::NEG_Z, &bounds).expect("the ray should hit");
        assert!((distance - 9.0).abs() < 1e-3, "entered at {distance}, expected 9");
    }

    #[test]
    fn a_box_behind_the_eye_is_not_a_hit() {
        let bounds = Bounds::new(Vec3::new(0.0, 0.0, 10.0), Vec3::splat(1.0));
        assert_eq!(hit(Vec3::ZERO, Vec3::NEG_Z, &bounds), None);
    }

    #[test]
    fn a_ray_beside_the_box_misses() {
        let bounds = Bounds::new(Vec3::new(5.0, 0.0, -10.0), Vec3::splat(1.0));
        assert_eq!(hit(Vec3::ZERO, Vec3::NEG_Z, &bounds), None);
    }

    /// A ray parallel to a pair of faces, outside them, must not count as a hit:
    /// the division would be an infinity and the slab test would pass.
    #[test]
    fn a_ray_parallel_and_outside_misses() {
        let bounds = Bounds::new(Vec3::new(0.0, 50.0, -10.0), Vec3::new(1.0, 1.0, 1.0));
        assert_eq!(hit(Vec3::ZERO, Vec3::NEG_Z, &bounds), None);
    }
}
