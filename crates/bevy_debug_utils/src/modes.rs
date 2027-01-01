//! Wireframe and skeleton: the two views that show how a mesh is built rather
//! than what happened to it.
//!
//! Both answer "all of them, or only the one I picked?", because a wireframe
//! over a whole forest tells you nothing and a wireframe over one tree tells
//! you everything.
//!
//! Both appear in **both** frames — the observer's and the player's. The
//! wireframe is part of the mesh's own pipeline, so it is in every view by
//! construction; the bones are drawn on a gizmo group with no layer filter, for
//! the same reason.

use crate::config::DebugConfig;
use crate::source::ItemId;
use crate::state::{DebugState, Reach};
use bevy::mesh::skinning::SkinnedMesh;
use bevy::pbr::wireframe::{NoWireframe, Wireframe, WireframeConfig};
use bevy::prelude::*;

/// Gizmos drawn in every view, the player's frame included: bones belong in
/// both, because a bone out of place is a bone out of place in the game too.
#[derive(Clone, Default, Reflect, GizmoConfigGroup)]
#[reflect(Clone, Default)]
pub struct BoneGizmos;

/// Entities whose wireframe we switched on, so we can switch it off again
/// without touching anything the game set itself.
#[derive(Resource, Default, Debug)]
pub struct OurWireframes(Vec<Entity>);

/// Turn the wireframe on and off for the chosen reach.
///
/// `Wireframe` is a component on the mesh, so the frame is drawn in every view
/// and in the inset at once. Entities the game marked `NoWireframe` are left
/// alone: that marker is the game saying no.
pub fn wireframe(
    mut commands: Commands,
    state: Res<DebugState>,
    mut config: ResMut<WireframeConfig>,
    settings: Res<DebugConfig>,
    mut ours: ResMut<OurWireframes>,
    meshes: Query<Entity, (With<Mesh3d>, Without<NoWireframe>)>,
) {
    let colour = settings.colors.selected;
    // Off and nothing of ours left on the scene: the common case, and it costs
    // one comparison. It must still run with the tool off, or the wireframe we
    // put on a mesh would stay there for the rest of the game.
    if state.wireframe == Reach::Off && ours.0.is_empty() {
        return;
    }
    let wanted: Vec<Entity> = match state.wireframe {
        Reach::Off => Vec::new(),
        Reach::All => meshes.iter().collect(),
        Reach::Selected => {
            state.selected.and_then(ItemId::entity).filter(|entity| meshes.contains(*entity)).into_iter().collect()
        }
    };
    if wanted == ours.0 {
        return;
    }
    for entity in ours.0.iter() {
        if !wanted.contains(entity)
            && let Ok(mut entity) = commands.get_entity(*entity)
        {
            entity.remove::<Wireframe>();
        }
    }
    for entity in wanted.iter() {
        if !ours.0.contains(entity)
            && let Ok(mut entity) = commands.get_entity(*entity)
        {
            entity.insert(Wireframe);
        }
    }
    ours.0 = wanted;
    config.default_color = Color::srgb(colour[0], colour[1], colour[2]);
}

/// Draw the bones of every skinned mesh, or of the one that is selected.
///
/// A bone is the line from a joint to its parent joint. Joints that are not
/// each other's parents get a cross instead of a line, so a flat hierarchy
/// still shows where the joints are rather than drawing nothing.
pub fn skeleton(
    state: Res<DebugState>,
    config: Res<DebugConfig>,
    skinned: Query<(Entity, &SkinnedMesh)>,
    joints: Query<(&GlobalTransform, Option<&ChildOf>)>,
    mut gizmos: Gizmos<BoneGizmos>,
) {
    if state.skeleton == Reach::Off {
        return;
    }
    let chosen = state.selected.and_then(ItemId::entity);
    let bone = Color::srgb(config.colors.near_plane[0], config.colors.near_plane[1], config.colors.near_plane[2]);
    let joint = Color::srgb(config.colors.selected[0], config.colors.selected[1], config.colors.selected[2]);

    for (entity, mesh) in skinned.iter() {
        if state.skeleton == Reach::Selected && Some(entity) != chosen {
            continue;
        }
        // Which of this mesh's joints are joints of the same mesh, so a line
        // between them really is a bone and not a coincidence.
        for index in 0..mesh.joints.len() {
            let child = mesh.joints[index];
            let Ok((at, parent)) = joints.get(child) else { continue };
            let from = at.translation();
            let parent = parent.map(|p| p.parent()).filter(|p| mesh.joints.contains(p));
            match parent.and_then(|p| joints.get(p).ok()) {
                Some((up, _)) => gizmos.line(up.translation(), from, bone),
                // A root joint, or one whose parent is outside this mesh.
                None => gizmos.cross(Isometry3d::from_translation(from), 0.08, joint),
            }
        }
    }
}

/// Keep the bone gizmos visible in every view, however the game has laid out
/// its render layers.
pub fn setup_gizmos(mut store: ResMut<GizmoConfigStore>) {
    let (config, _) = store.config_mut::<BoneGizmos>();
    config.line.width = 2.0;
    // Bones are inside the body they belong to; without this they never show.
    config.depth_bias = -1.0;
}
