//! Where the player may walk, drawn in the world.
//!
//! The tool knows nothing about your walking rules — collision, a navmesh, a
//! height field, a hand-placed list of rooms. You push zones; it draws them in
//! both frames, green for allowed and red with a cross-hatch for refused, and
//! says in words why a refused one is refused.
//!
//! ```ignore
//! fn my_zones(mut zones: ResMut<DebugZones>, ground: Res<MyGround>) {
//!     let mut z = zones.source("ground");
//!     for cell in ground.cells() {
//!         z.zone(DebugZone {
//!             name: "cell".into(),
//!             shape: ZoneShape::Cell { center: cell.centre, size: Vec2::splat(ground.step) },
//!             walkable: if cell.slope > 0.7 { Walkable::no("too steep") } else { Walkable::Yes },
//!         });
//!     }
//! }
//!
//! app.add_debug_zones("ground", my_zones);
//! ```
//!
//! Rules of this contract, the same three as for a source:
//!
//! * **Honest.** A place your rules cannot answer for is [`Walkable::Unknown`],
//!   not "allowed". An unknown zone is drawn grey and counted separately.
//! * **A refusal has a reason.** `Walkable::no("wall")`, `no("too steep")`,
//!   `no("outside the level")`. The reason is read off the screen, so keep it to
//!   two or three words.
//! * **Cheap when off.** The system only runs while the zones layer is on, and a
//!   grid of cells is built into one drawing that is rebuilt only when the set
//!   of cells changes — twenty thousand cells cost one draw, not twenty
//!   thousand.

use crate::config::DebugConfig;
use crate::source::{Bounds, DebugToolEntity};
use crate::state::DebugState;
use bevy::gizmos::GizmoAsset;
use bevy::gizmos::config::GizmoLineStyle;
use bevy::gizmos::retained::Gizmo;
use bevy::prelude::*;
use std::borrow::Cow;

/// May the player stand here?
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Walkable {
    /// Yes.
    Yes,
    /// No, and here is why, in two or three words.
    No {
        /// Shown next to the zone and in the numbers line.
        why: Cow<'static, str>,
    },
    /// Your rules could not say. Drawn grey, counted apart: a place nobody
    /// vouched for is not the same as a place that is fine.
    #[default]
    Unknown,
}

impl Walkable {
    /// A refusal with its reason.
    pub fn no(why: impl Into<Cow<'static, str>>) -> Self {
        Walkable::No { why: why.into() }
    }

    /// Short name for the legend and the counters.
    pub const fn key(&self) -> &'static str {
        match self {
            Walkable::Yes => "walkable",
            Walkable::No { .. } => "blocked",
            Walkable::Unknown => "unknown",
        }
    }

    /// The reason, when there is one.
    pub fn why(&self) -> Option<&str> {
        match self {
            Walkable::No { why } => Some(why),
            _ => None,
        }
    }
}

/// The shape of one zone.
///
/// Pick the cheapest one that tells the truth: a corridor is one `Box`, a room
/// with a bent wall is a `Floor`, a height field is `Cell`s.
#[derive(Clone, Debug)]
pub enum ZoneShape {
    /// A box in world space: a corridor, a room, a doorway, a trigger.
    Box(Bounds),
    /// A polygon on the ground, given its corners in order, lifted to `y` and
    /// raised by `height`. Corners in world units; the polygon may be concave.
    Floor {
        /// Corners in order, as `(x, z)`.
        points: Vec<Vec2>,
        /// Height of the floor.
        y: f32,
        /// How tall to draw it. Zero draws the outline flat on the floor.
        height: f32,
    },
    /// One cell of a grid. Many thousands of these are expected and are built
    /// into one drawing, so a height field costs one draw.
    Cell {
        /// Centre of the cell, at floor height.
        center: Vec3,
        /// Size of the cell on the ground.
        size: Vec2,
    },
}

/// One place, and what your rules say about it.
#[derive(Clone, Debug)]
pub struct DebugZone {
    /// What to call it on screen. Cells need no name; `""` is fine.
    pub name: Cow<'static, str>,
    /// Where and what shape.
    pub shape: ZoneShape,
    /// May the player stand here.
    pub walkable: Walkable,
}

impl Default for DebugZone {
    fn default() -> Self {
        Self { name: Cow::Borrowed(""), shape: ZoneShape::Box(Bounds::point(Vec3::ZERO)), walkable: Walkable::Unknown }
    }
}

/// What one zone source reported this frame.
#[derive(Clone, Debug, Default)]
pub struct ZoneSourceInfo {
    /// The name given to `add_debug_zones`.
    pub name: Cow<'static, str>,
    /// Zones pushed, by answer: walkable, blocked, unknown.
    pub counts: [usize; 3],
    /// A line for the panel: a limitation, or why something is unknown.
    pub note: Option<Cow<'static, str>>,
}

/// Every zone the sources reported this frame.
///
/// Cleared in [`DebugSystems::Prepare`](crate::source::DebugSystems), filled in
/// `Collect`, drawn in `Draw`.
#[derive(Resource, Default, Debug)]
pub struct DebugZones {
    /// Every zone, from every source.
    pub zones: Vec<DebugZone>,
    /// One entry per source that spoke.
    pub sources: Vec<ZoneSourceInfo>,
    /// How many zones were dropped to stay under the cap. Shown on screen,
    /// because a layer that quietly hides half the level is worse than none.
    pub dropped: usize,
    /// Whether the layer is on at all. The systems are already gated on this.
    pub wanted: bool,
}

impl DebugZones {
    /// Start reporting as `name`.
    pub fn source(&mut self, name: impl Into<Cow<'static, str>>) -> ZoneReport<'_> {
        let name = name.into();
        let at = match self.sources.iter().position(|s| s.name == name) {
            Some(at) => at,
            None => {
                self.sources.push(ZoneSourceInfo { name, ..default() });
                self.sources.len() - 1
            }
        };
        ZoneReport { zones: self, at }
    }

    /// How many zones got each answer: walkable, blocked, unknown.
    pub fn tally(&self) -> [usize; 3] {
        let mut out = [0usize; 3];
        for zone in &self.zones {
            out[match zone.walkable {
                Walkable::Yes => 0,
                Walkable::No { .. } => 1,
                Walkable::Unknown => 2,
            }] += 1;
        }
        out
    }

    /// Every distinct reason a zone was refused, with how many zones gave it,
    /// the commonest first. This is what the numbers line prints, so a refusal
    /// is read in words and not only as a colour.
    pub fn reasons(&self) -> Vec<(&str, usize)> {
        let mut out: Vec<(&str, usize)> = Vec::new();
        for zone in &self.zones {
            let Some(why) = zone.walkable.why() else { continue };
            match out.iter_mut().find(|(known, _)| *known == why) {
                Some((_, count)) => *count += 1,
                None => out.push((why, 1)),
            }
        }
        out.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        out
    }

    /// Empty, keeping the allocations.
    pub fn clear(&mut self) {
        self.zones.clear();
        self.sources.clear();
        self.dropped = 0;
    }
}

/// A zone source's handle on the frame. Get it from [`DebugZones::source`].
pub struct ZoneReport<'a> {
    zones: &'a mut DebugZones,
    at: usize,
}

impl ZoneReport<'_> {
    /// Push one zone.
    pub fn zone(&mut self, zone: DebugZone) {
        let slot = match zone.walkable {
            Walkable::Yes => 0,
            Walkable::No { .. } => 1,
            Walkable::Unknown => 2,
        };
        self.zones.sources[self.at].counts[slot] += 1;
        self.zones.zones.push(zone);
    }

    /// Push many at once.
    pub fn zones(&mut self, zones: impl IntoIterator<Item = DebugZone>) {
        for zone in zones {
            self.zone(zone);
        }
    }

    /// A box the player may stand in.
    pub fn walkable_box(&mut self, name: impl Into<Cow<'static, str>>, bounds: Bounds) {
        self.zone(DebugZone { name: name.into(), shape: ZoneShape::Box(bounds), walkable: Walkable::Yes });
    }

    /// A box the player may not stand in, and why.
    pub fn blocked_box(
        &mut self,
        name: impl Into<Cow<'static, str>>,
        bounds: Bounds,
        why: impl Into<Cow<'static, str>>,
    ) {
        self.zone(DebugZone { name: name.into(), shape: ZoneShape::Box(bounds), walkable: Walkable::no(why) });
    }

    /// A line for the panel.
    pub fn note(&mut self, note: impl Into<Cow<'static, str>>) {
        self.zones.sources[self.at].note = Some(note.into());
    }
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

/// Boxes and floor polygons, drawn straight away. No layer filter, so they show
/// in the player's frame as well as the observer's.
#[derive(Clone, Default, Reflect, GizmoConfigGroup)]
#[reflect(Clone, Default)]
pub struct ZoneGizmos;

/// The one entity that carries every grid cell as a single drawing.
#[derive(Component)]
pub struct ZoneCells;

/// What the cells looked like when the drawing was last built.
#[derive(Resource, Default)]
pub struct CellsBuilt {
    signature: u64,
    entity: Option<Entity>,
    /// Cells left out of the drawing by the cap. Remembered, because the
    /// drawing is only rebuilt on a change and the count must still be true on
    /// every other frame.
    dropped: usize,
}

/// Empty last frame's zones and say whether the layer wants any.
pub fn clear_zones(state: Res<DebugState>, mut zones: ResMut<DebugZones>) {
    zones.clear();
    zones.wanted = state.on && state.zones;
}

/// Run condition for a game's zone system.
pub fn zones_wanted(zones: Option<Res<DebugZones>>) -> bool {
    zones.is_some_and(|z| z.wanted)
}

/// Draw the boxes and the floor polygons.
pub fn draw_zones(
    state: Res<DebugState>,
    config: Res<DebugConfig>,
    mut zones: ResMut<DebugZones>,
    mut gizmos: Gizmos<ZoneGizmos>,
) {
    if !state.zones {
        return;
    }
    let max = config.view.max_zone_cells;
    let mut drawn = 0usize;
    let mut dropped = 0usize;
    // Collected first so the loop can count without borrowing `zones` twice.
    for zone in &zones.zones {
        let colour = zone_color(&config, &zone.walkable);
        match &zone.shape {
            ZoneShape::Box(bounds) => {
                if drawn >= max {
                    dropped += 1;
                    continue;
                }
                drawn += 1;
                box_outline(&mut gizmos, bounds, colour);
                if zone.walkable.why().is_some() {
                    // The hatch: a cross on the top face, so a refusal is
                    // obvious in a greyscale screenshot too.
                    let top = bounds.center + Vec3::Y * bounds.half.y;
                    let (x, z) = (Vec3::X * bounds.half.x, Vec3::Z * bounds.half.z);
                    gizmos.line(top - x - z, top + x + z, colour);
                    gizmos.line(top - x + z, top + x - z, colour);
                }
            }
            ZoneShape::Floor { points, y, height } => {
                if points.len() < 2 || drawn >= max {
                    dropped += usize::from(drawn >= max);
                    continue;
                }
                drawn += 1;
                let at = |p: &Vec2, lift: f32| Vec3::new(p.x, y + lift, p.y);
                for pair in 0..points.len() {
                    let (a, b) = (&points[pair], &points[(pair + 1) % points.len()]);
                    gizmos.line(at(a, 0.0), at(b, 0.0), colour);
                    if *height > 0.0 {
                        gizmos.line(at(a, *height), at(b, *height), colour);
                        gizmos.line(at(a, 0.0), at(a, *height), colour);
                    }
                }
            }
            // Cells go into the retained drawing below.
            ZoneShape::Cell { .. } => {}
        }
    }
    zones.dropped = dropped;
}

/// Build the one drawing that holds every grid cell, and only when the cells
/// have changed. Twenty thousand cells then cost one draw a frame instead of
/// eighty thousand lines.
pub fn draw_cells(
    mut commands: Commands,
    state: Res<DebugState>,
    config: Res<DebugConfig>,
    mut zones: ResMut<DebugZones>,
    mut assets: ResMut<Assets<GizmoAsset>>,
    mut built: ResMut<CellsBuilt>,
) {
    let live = state.on && state.zones;
    if !live {
        if let Some(entity) = built.entity.take()
            && let Ok(mut entity) = commands.get_entity(entity)
        {
            entity.despawn();
        }
        (built.signature, built.dropped) = (0, 0);
        return;
    }

    // A cheap stable fingerprint of the cells: FNV-1a over their bits.
    let mut signature: u64 = 0xcbf2_9ce4_8422_2325;
    let mut cells = 0usize;
    for zone in &zones.zones {
        if let ZoneShape::Cell { center, size } = &zone.shape {
            cells += 1;
            for bits in [center.x.to_bits(), center.y.to_bits(), center.z.to_bits(), size.x.to_bits(), size.y.to_bits()]
            {
                signature = (signature ^ u64::from(bits)).wrapping_mul(0x1000_0000_01b3);
            }
            let answer = match zone.walkable {
                Walkable::Yes => 1u64,
                Walkable::No { .. } => 2,
                Walkable::Unknown => 3,
            };
            signature = (signature ^ answer).wrapping_mul(0x1000_0000_01b3);
        }
    }
    if cells == 0 {
        if let Some(entity) = built.entity.take()
            && let Ok(mut entity) = commands.get_entity(entity)
        {
            entity.despawn();
        }
        (built.signature, built.dropped) = (0, 0);
        return;
    }
    zones.dropped += built.dropped;
    if built.signature == signature && built.entity.is_some() {
        return;
    }

    let max = config.view.max_zone_cells;
    let mut drawing = GizmoAsset::default();
    let mut drawn = 0usize;
    for zone in &zones.zones {
        let ZoneShape::Cell { center, size } = &zone.shape else { continue };
        if drawn >= max {
            continue;
        }
        drawn += 1;
        let colour = zone_color(&config, &zone.walkable);
        let (x, z) = (Vec3::X * size.x * 0.5, Vec3::Z * size.y * 0.5);
        let corners = [*center - x - z, *center + x - z, *center + x + z, *center - x + z, *center - x - z];
        drawing.linestrip(corners, colour);
        if zone.walkable.why().is_some() {
            // One diagonal: the hatch that survives a greyscale print.
            drawing.line(*center - x - z, *center + x + z, colour);
        }
    }
    built.dropped = cells.saturating_sub(drawn);
    zones.dropped += built.dropped;

    let handle = assets.add(drawing);
    if let Some(entity) = built.entity.take()
        && let Ok(mut entity) = commands.get_entity(entity)
    {
        entity.despawn();
    }
    built.entity = Some(
        commands
            .spawn((
                Name::new("debug zone cells"),
                DebugToolEntity,
                ZoneCells,
                Gizmo {
                    handle,
                    line_config: bevy::gizmos::config::GizmoLineConfig {
                        width: 1.5,
                        style: GizmoLineStyle::Solid,
                        ..default()
                    },
                    ..default()
                },
            ))
            .id(),
    );
    built.signature = signature;
}

/// The colour of one answer.
fn zone_color(config: &DebugConfig, walkable: &Walkable) -> Color {
    let c = &config.colors;
    crate::config::srgb(match walkable {
        Walkable::Yes => c.walkable,
        Walkable::No { .. } => c.blocked,
        Walkable::Unknown => c.zone_unknown,
    })
}

/// Twelve lines round a box.
fn box_outline(gizmos: &mut Gizmos<ZoneGizmos>, bounds: &Bounds, colour: Color) {
    let c = bounds.corners();
    gizmos.linestrip([c[0], c[1], c[3], c[2], c[0]], colour);
    gizmos.linestrip([c[4], c[5], c[7], c[6], c[4]], colour);
    for k in 0..4 {
        gizmos.line(c[k], c[k + 4], colour);
    }
}

/// Keep the zone gizmos thick enough to read and in front of the floor they
/// describe.
pub fn setup_gizmos(mut store: ResMut<GizmoConfigStore>) {
    let (config, _) = store.config_mut::<ZoneGizmos>();
    // An allowed zone's outline is the thicker one, as asked.
    config.line.width = 2.5;
    config.depth_bias = -0.1;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tally_counts_each_answer() {
        let mut zones = DebugZones::default();
        {
            let mut z = zones.source("ground");
            z.walkable_box("corridor", Bounds::new(Vec3::ZERO, Vec3::ONE));
            z.blocked_box("wall", Bounds::new(Vec3::X, Vec3::ONE), "wall");
            z.zone(DebugZone::default());
        }
        assert_eq!(zones.tally(), [1, 1, 1]);
        assert_eq!(zones.sources[0].counts, [1, 1, 1]);
    }

    #[test]
    fn a_refusal_carries_its_reason() {
        let no = Walkable::no("too steep");
        assert_eq!(no.why(), Some("too steep"));
        assert_eq!(Walkable::Yes.why(), None);
        assert_eq!(Walkable::Unknown.key(), "unknown");
    }
}
