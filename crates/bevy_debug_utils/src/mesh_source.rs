//! The source that ships with the tool: ordinary Bevy meshes.
//!
//! It answers from what Bevy already decided, so the verdicts are the engine's
//! own, not a second guess:
//!
//! * **drawn** — the entity is in the parked eye's `VisibleEntities`.
//! * **too far** — it has a `VisibilityRange` and the parked eye is outside it.
//! * **off screen** — its `Aabb` misses the parked eye's `Frustum`.
//! * **hidden** — `Visibility::Hidden`, an inherited hide, or our own button.
//! * **unknown** — it opted out of CPU culling, or it is on a render layer the
//!   parked eye does not watch, so the answer is not ours to give.
//!
//! `Occluded` never appears here: Bevy's CPU culling has no occlusion step.
//! A renderer that does have one reports it through its own source.
//!
//! The level of detail comes from `VisibilityRange`; see [`LodIndex`] for how
//! the levels of one object are told apart from the levels of its neighbour.

use crate::source::{Bounds, DebugCameras, DebugFrame, DebugItem, DebugOverrides, ItemId, Lod, SourceCaps, Verdict};
use bevy::camera::primitives::{Aabb, Frustum};
use bevy::camera::visibility::{
    NoCpuCulling, NoFrustumCulling, RenderLayers, SetViewVisibility, ViewVisibility, VisibilityRange, VisibleEntities,
    VisibleEntityRanges,
};
use bevy::math::Vec3A;
use bevy::mesh::{Mesh3d, PrimitiveTopology};
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use std::any::TypeId;

/// Put this on an entity to give it a group in the panel and the legend.
/// Without it the group is the entity's `Name`, up to the first space.
#[derive(Component, Debug, Clone)]
pub struct DebugGroup(pub String);

/// Tell the tool to leave an entity alone: no verdict, no box, no list entry.
/// Useful for the thousands of props you are not looking at.
#[derive(Component, Debug, Default)]
pub struct DebugIgnore;

/// Query for one mesh. Named so the source below stays readable.
type MeshBits<'a> = (
    Entity,
    &'a GlobalTransform,
    Option<&'a Aabb>,
    Option<&'a Mesh3d>,
    Option<&'a Name>,
    Option<&'a DebugGroup>,
    Option<&'a InheritedVisibility>,
    Option<&'a RenderLayers>,
    Has<NoCpuCulling>,
    Has<NoFrustumCulling>,
);

/// Report every mesh the parked eye had an opinion about.
#[expect(clippy::too_many_arguments, reason = "one pass over the scene, and each argument is one question it answers")]
pub fn mesh_source(
    mut frame: ResMut<DebugFrame>,
    cams: Res<DebugCameras>,
    overrides: Res<DebugOverrides>,
    lods: Res<LodIndex>,
    meshes: Query<MeshBits, (With<Mesh3d>, Without<DebugIgnore>)>,
    assets: Res<Assets<Mesh>>,
    views: Query<(&VisibleEntities, &Frustum, Option<&RenderLayers>)>,
    ranges: Res<VisibleEntityRanges>,
    has_range: Query<(), With<VisibilityRange>>,
) {
    let Some(eye) = cams.judging() else { return };
    let Ok((visible, frustum, eye_layers)) = views.get(eye.entity) else { return };
    let eye_layers = eye_layers.cloned().unwrap_or_default();
    let drawn: HashSet<Entity> = visible.get(TypeId::of::<Mesh3d>()).iter().copied().collect();

    let mut s = frame.source(
        "bevy meshes",
        SourceCaps { verdict: true, lod: true, screen_size: true, geometry: true, overrides: true, ..default() },
    );

    let (mut total, mut shown, mut in_range, mut in_frustum, mut submitted) = (0u64, 0u64, 0u64, 0u64, 0u64);
    let mut blind = 0u64;
    for (entity, global, aabb, mesh, name, group, inherited, layers, no_cpu, no_frustum) in meshes.iter() {
        total += 1;
        let id = ItemId::Entity(entity);
        let bounds = aabb.map(|aabb| world_bounds(aabb, global));
        let visible_by_hand = inherited.is_none_or(|v| v.get());
        if visible_by_hand {
            shown += 1;
        }
        let has_range = has_range.contains(entity);
        let ranged = has_range && ranges.entity_is_in_range_of_view(entity, eye.entity);
        let seen = aabb.is_none_or(|aabb| no_frustum || frustum.intersects_obb(aabb, &global.affine(), true, true));
        // A chain, so each step counts only what the step before passed on: a
        // step that let through more than it was handed is a lie about the
        // order the renderer works in.
        let passed_range = visible_by_hand && (!has_range || ranged);
        let passed_frustum = passed_range && seen;
        if passed_range {
            in_range += 1;
        }
        if passed_frustum {
            in_frustum += 1;
        }
        // A mesh on a layer the parked eye does not watch was never that eye's
        // to judge. Saying "off screen" would be a lie about the wrong frame.
        let watched = layers.is_none_or(|layers| layers.intersects(&eye_layers));

        let verdict = if !visible_by_hand || !overrides.allows(id) {
            Verdict::Hidden
        } else if drawn.contains(&entity) {
            Verdict::Drawn
        } else if has_range && !ranged {
            Verdict::TooFar
        } else if !watched || no_cpu {
            // Another layer, or the GPU threw it out and did not say why. A
            // guess here would be the one number in the panel nobody can check.
            blind += 1;
            Verdict::Unknown
        } else if !seen {
            Verdict::OffScreen
        } else {
            // In the frustum, in range, visible, culled on the CPU -- and yet
            // not in the list. Its mesh has not loaded, or its visibility class
            // is not the one the list is keyed by. Either way, not a verdict we
            // can state.
            Verdict::Unknown
        };
        if verdict == Verdict::Drawn {
            submitted += 1;
        }

        let (triangles, vertices) = counts(mesh.and_then(|m| assets.get(&m.0)));

        s.item(DebugItem {
            id,
            name: name.map(|n| n.as_str().to_owned().into()).unwrap_or_else(|| format!("{entity}").into()),
            group: group
                .map(|g| g.0.clone().into())
                .unwrap_or_else(|| name.map_or_else(|| "mesh".into(), |n| first_word(n.as_str()).into())),
            bounds,
            verdict,
            lod: lods.of(entity),
            distance: bounds.map(|b| eye.translation.distance(b.center)),
            screen_points: bounds.as_ref().and_then(|b| eye.screen_points(b)),
            triangles,
            vertices,
            bytes: None,
        });
    }

    s.stage("entities", total, shown);
    s.stage("range", shown, in_range);
    s.stage("frustum", in_range, in_frustum);
    // Counted from the verdicts, not from the view's list: the list can hold an
    // entity this source skipped, and a step may not report more than it got.
    s.stage("drawn", in_frustum, submitted);
    if blind > 0 {
        s.note("some meshes are culled on the GPU or sit on another layer: their verdict is not ours to give");
    }
}

/// Triangles and vertices of a mesh, or `None`.
///
/// A mesh whose data has already gone to the GPU cannot be read from here, and
/// asking anyway is a panic inside Bevy — so we ask the fallible way. A
/// non-triangle topology has no triangle count at all.
fn counts(mesh: Option<&Mesh>) -> (Option<u32>, Option<u32>) {
    let Some(mesh) = mesh else { return (None, None) };
    let vertices = mesh.try_attribute_option(Mesh::ATTRIBUTE_POSITION).ok().flatten().map(|values| values.len() as u32);
    let triangles = match mesh.primitive_topology() {
        PrimitiveTopology::TriangleList => mesh
            .try_indices_option()
            .ok()
            .flatten()
            .map(|indices| (indices.len() / 3) as u32)
            .or_else(|| vertices.map(|count| count / 3)),
        _ => None,
    };
    (triangles, vertices)
}

/// World-space box round a mesh's local `Aabb`.
fn world_bounds(aabb: &Aabb, global: &GlobalTransform) -> Bounds {
    let affine = global.affine();
    let center = affine.transform_point3a(aabb.center);
    // The box is axis-aligned in world space, so a rotated or unevenly scaled
    // mesh needs the extent of its rotated box along each world axis: that is a
    // row of the matrix against the half extents, not a column.
    let m = affine.matrix3;
    let row = |k: usize| Vec3A::new(m.x_axis[k], m.y_axis[k], m.z_axis[k]).abs();
    let half = Vec3A::new(aabb.half_extents.dot(row(0)), aabb.half_extents.dot(row(1)), aabb.half_extents.dot(row(2)));
    Bounds::new(center.into(), half.into())
}

/// The first word of a name, which is how most scenes spell a kind: `"tree 42"`
/// and `"tree 43"` are both `tree`.
fn first_word(name: &str) -> String {
    name.split([' ', '.', '#', ':']).next().unwrap_or(name).to_owned()
}

/// How far apart two levels of the same object may stand, in metres.
///
/// Levels of one tree sit on one spot; two neighbouring trees do not.
const SAME_SPOT: f32 = 2.0;

/// Which HLOD group each mesh belongs to, and where in it.
///
/// Bevy has no "this is one object with three levels" marker, so the tool works
/// it out and says so plainly. Two meshes are levels of **one** object when all
/// three hold:
///
/// 1. the same parent (or both have none);
/// 2. the same spot, within [`SAME_SPOT`] metres horizontally;
/// 3. abutting distances: where one level ends, the next begins.
///
/// Parent alone is not enough — a whole forest under one `forest` entity would
/// come out as a single object with hundreds of levels, and "hold level 2"
/// would hide every tree but one.
#[derive(Resource, Default, Debug)]
pub struct LodIndex {
    level: HashMap<Entity, Lod>,
    /// Members of each group, finest level first.
    groups: Vec<Vec<Entity>>,
    /// Which group an entity is in.
    group_of: HashMap<Entity, usize>,
    /// Scratch, kept between frames so the index allocates nothing per frame.
    scratch: Vec<Member>,
}

/// One candidate level, before the groups are cut.
#[derive(Clone, Copy, Debug)]
struct Member {
    entity: Entity,
    parent: Option<Entity>,
    /// Horizontal position: levels of one object share it, neighbours do not.
    place: Vec2,
    start: f32,
    end: f32,
}

impl LodIndex {
    /// The level this entity sits at, when it is part of a group at all.
    pub fn of(&self, entity: Entity) -> Option<Lod> {
        self.level.get(&entity).copied()
    }

    /// Every level of the object this entity belongs to, finest first.
    pub fn group(&self, entity: Entity) -> &[Entity] {
        match self.group_of.get(&entity) {
            Some(&at) => &self.groups[at],
            None => &[],
        }
    }

    /// Every group, for the systems that walk all of them.
    pub fn groups(&self) -> &[Vec<Entity>] {
        &self.groups
    }

    /// Rebuild from the scene. Sorting makes levels of one object adjacent, so
    /// the cut is one linear pass rather than a square of distance checks.
    fn rebuild(&mut self, ranged: &Query<(Entity, &VisibilityRange, &GlobalTransform, Option<&ChildOf>)>) {
        self.level.clear();
        self.group_of.clear();
        self.groups.clear();
        self.scratch.clear();
        for (entity, range, global, parent) in ranged.iter() {
            let at = global.translation();
            self.scratch.push(Member {
                entity,
                parent: parent.map(|p| p.parent()),
                place: Vec2::new(at.x, at.z),
                start: range.start_margin.start,
                end: range.end_margin.start,
            });
        }
        if self.scratch.is_empty() {
            return;
        }
        self.scratch.sort_by(|a, b| {
            a.parent
                .cmp(&b.parent)
                .then(a.place.x.total_cmp(&b.place.x))
                .then(a.place.y.total_cmp(&b.place.y))
                .then(a.start.total_cmp(&b.start))
        });

        let mut group: Vec<Entity> = Vec::new();
        let mut anchor = self.scratch[0];
        let mut previous_end = self.scratch[0].end;
        // Taken out so `close` can borrow self, and given back below: the field
        // exists to keep its allocation between frames.
        let members = std::mem::take(&mut self.scratch);
        for member in members.iter().copied() {
            let same_object = !group.is_empty()
                && member.parent == anchor.parent
                && member.place.distance(anchor.place) <= SAME_SPOT
                // Where one level ends the next begins, give or take a metre
                // and a percent: a gap means two objects, not two levels.
                && (member.start - previous_end).abs() <= (1.0 + 0.01 * previous_end.abs());
            if !same_object {
                self.close(std::mem::take(&mut group));
                anchor = member;
            }
            previous_end = member.end;
            group.push(member.entity);
        }
        self.close(group);
        self.scratch = members;
        self.scratch.clear();
    }

    /// Store one finished group.
    fn close(&mut self, group: Vec<Entity>) {
        if group.is_empty() {
            return;
        }
        let at = self.groups.len();
        let of = group.len().min(u8::MAX as usize) as u8;
        for (level, entity) in group.iter().enumerate() {
            self.level.insert(*entity, Lod::new(level.min(u8::MAX as usize) as u8, of));
            self.group_of.insert(*entity, at);
        }
        self.groups.push(group);
    }
}

/// Keep [`LodIndex`] up to date. Runs before anything reads it.
pub fn index_lods(
    mut index: ResMut<LodIndex>,
    ranged: Query<(Entity, &VisibilityRange, &GlobalTransform, Option<&ChildOf>)>,
) {
    index.rebuild(&ranged);
}

/// Make "hide", "solo" and "hold level N" bite.
///
/// It works on the lists the renderer will draw, never on the game's own
/// components: nothing to restore, nothing left behind when the tool goes off.
/// Runs between `CheckVisibility` and `MarkNewlyHiddenEntitiesInvisible`.
pub fn apply_overrides(
    overrides: Res<DebugOverrides>,
    parked: Res<crate::cameras::Parked>,
    index: Res<LodIndex>,
    mut views: Query<&mut VisibleEntities>,
    mut visibility: Query<&mut ViewVisibility>,
) {
    if overrides.is_clear() {
        return;
    }
    let mesh = TypeId::of::<Mesh3d>();

    // Which entity each hold wants drawn, and which levels of the same object
    // it displaces. Sets, not lists: a scene can hold tens of thousands.
    let mut force: HashSet<Entity> = HashSet::default();
    let mut drop: HashSet<Entity> = HashSet::default();
    if !overrides.hold.is_empty() || overrides.hold_all.is_some() {
        for group in index.groups() {
            let wanted = group.iter().find_map(|entity| overrides.held(ItemId::Entity(*entity))).map(usize::from);
            let Some(level) = wanted else { continue };
            for (at, entity) in group.iter().enumerate() {
                if at == level {
                    force.insert(*entity);
                } else {
                    drop.insert(*entity);
                }
            }
        }
    }

    for entity in &force {
        if let Ok(mut seen) = visibility.get_mut(*entity) {
            seen.set_visible();
        }
    }

    for camera in [parked.player, parked.observer].into_iter().flatten() {
        let Ok(mut visible) = views.get_mut(camera) else { continue };
        for list in visible.entities.values_mut() {
            list.retain(|entity| overrides.allows(ItemId::Entity(*entity)) && !drop.contains(entity));
        }
        let list = visible.get_mut(mesh);
        let already: HashSet<Entity> = list.iter().copied().collect();
        for entity in &force {
            if !already.contains(entity) {
                list.push(*entity);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rotated and unevenly scaled box must grow along the right world axis.
    #[test]
    fn a_turned_box_is_measured_along_the_world_axes() {
        let aabb = Aabb { center: Vec3A::ZERO, half_extents: Vec3A::new(1.0, 1.0, 4.0) };
        // Turn a quarter round Y: the long side was along z, now it is along x.
        let turned =
            GlobalTransform::from(Transform::from_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2)));
        let bounds = world_bounds(&aabb, &turned);
        assert!((bounds.half.x - 4.0).abs() < 1e-4, "half.x should be 4, is {}", bounds.half.x);
        assert!((bounds.half.z - 1.0).abs() < 1e-4, "half.z should be 1, is {}", bounds.half.z);
    }

    /// Scale and rotation together: scale 4 along z, then a quarter turn.
    #[test]
    fn scale_and_turn_together() {
        let aabb = Aabb { center: Vec3A::ZERO, half_extents: Vec3A::ONE };
        let transform = Transform::from_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2))
            .with_scale(Vec3::new(1.0, 1.0, 4.0));
        let bounds = world_bounds(&aabb, &GlobalTransform::from(transform));
        assert!((bounds.half.x - 4.0).abs() < 1e-4, "half.x should be 4, is {}", bounds.half.x);
        assert!((bounds.half.z - 1.0).abs() < 1e-4, "half.z should be 1, is {}", bounds.half.z);
    }

    /// A field of parentless trees is a field of objects, not one object with a
    /// level per tree.
    #[test]
    fn trees_standing_apart_are_not_levels_of_each_other() {
        let mut world = World::new();
        for k in 0..5 {
            // Two levels each, ten metres apart: well past `SAME_SPOT`.
            let at = Vec3::new(k as f32 * 10.0, 0.0, 0.0);
            world.spawn((GlobalTransform::from(Transform::from_translation(at)), VisibilityRange::abrupt(0.0, 50.0)));
            world.spawn((GlobalTransform::from(Transform::from_translation(at)), VisibilityRange::abrupt(50.0, 200.0)));
        }
        let mut index = LodIndex::default();
        let mut query = world.query::<(Entity, &VisibilityRange, &GlobalTransform, Option<&ChildOf>)>();
        let query = query.query(&world);
        index.rebuild(&query);
        assert_eq!(index.groups().len(), 5, "five trees, five objects");
        for group in index.groups() {
            assert_eq!(group.len(), 2, "each tree has two levels");
        }
    }

    /// Every tree under one `forest` parent is still one tree each.
    #[test]
    fn one_parent_over_the_whole_forest_is_not_one_object() {
        let mut world = World::new();
        let forest = world.spawn(Name::new("forest")).id();
        for k in 0..4 {
            let at = Vec3::new(k as f32 * 12.0, 0.0, 0.0);
            for range in [VisibilityRange::abrupt(0.0, 40.0), VisibilityRange::abrupt(40.0, 150.0)] {
                world.spawn((GlobalTransform::from(Transform::from_translation(at)), range, ChildOf(forest)));
            }
        }
        let mut index = LodIndex::default();
        let mut query = world.query::<(Entity, &VisibilityRange, &GlobalTransform, Option<&ChildOf>)>();
        let query = query.query(&world);
        index.rebuild(&query);
        assert_eq!(index.groups().len(), 4, "four trees under one parent");
        for group in index.groups() {
            assert_eq!(group.len(), 2);
        }
    }

    /// Two levels that do not abut belong to different objects.
    #[test]
    fn a_gap_in_the_distances_cuts_the_group() {
        let mut world = World::new();
        let at = GlobalTransform::default();
        world.spawn((at, VisibilityRange::abrupt(0.0, 40.0)));
        // Starts at 500, not at 40: a different object that happens to stand here.
        world.spawn((at, VisibilityRange::abrupt(500.0, 900.0)));
        let mut index = LodIndex::default();
        let mut query = world.query::<(Entity, &VisibilityRange, &GlobalTransform, Option<&ChildOf>)>();
        let query = query.query(&world);
        index.rebuild(&query);
        assert_eq!(index.groups().len(), 2, "a gap means two objects");
    }

    /// Counting a mesh that is no longer in the main world must say `unknown`,
    /// not panic and not zero.
    #[test]
    fn a_mesh_on_the_gpu_only_is_unknown() {
        use bevy::asset::RenderAssetUsages;
        let mut gone = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD)
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0f32; 3]; 9]);
        // This is what the render world does to it. Reading it the plain way
        // panics inside Bevy, which is what this guards against.
        gone.take_gpu_data().expect("first extraction");
        assert_eq!(counts(Some(&gone)), (None, None));

        let kept = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0f32; 3]; 9]);
        assert_eq!(counts(Some(&kept)), (Some(3), Some(9)));
    }
}
