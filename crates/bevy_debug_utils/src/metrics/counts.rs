//! Counters: entities in all and per component, assets per kind, lights,
//! meshes, triangles, and an estimate of what the GPU holds.
//!
//! These are what names a leak. "Memory is up 40 MB a minute" starts an
//! argument; "`entities.component.Mesh3d` is up 120 a minute" ends one.
//!
//! The sweep walks every archetype, so it runs once a second rather than once
//! a frame. It is an exclusive system because counting components means
//! reading the archetypes themselves, which no query can do.

use std::collections::HashMap;

use bevy::asset::{AssetId, Assets};
use bevy::ecs::component::ComponentId;
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use bevy_debug_utils_core::{Group, track};

use super::{DebugMetrics, DebugToolEntity};

/// The sentinel Bevy puts in place of a component name when it was compiled
/// without the `debug` feature. Showing it as a track name would be useless,
/// so those components are counted in the total only.
const NAME_STRIPPED: &str = "<Enable the debug feature to see the name>";

/// Takes every counter, on a cadence. Uses the metrics clock, not the wall
/// clock, so a test or a replay can walk a long run in moments.
pub(super) fn collect(world: &mut World, mut due: Local<Option<f32>>) {
    let Some((settings, now)) = world.get_resource::<DebugMetrics>().map(|m| (m.settings().clone(), m.elapsed_secs()))
    else {
        return;
    };
    let every = settings.counts_every_secs.max(0.0) as f32;
    match *due {
        Some(at) if now < at => return,
        _ => *due = Some(now + every),
    }

    // Live entities, from the archetypes. `Entities::len` counts every slot
    // ever declared, so after a scene is torn down it stays at the high-water
    // mark and reads as a plateau that never comes back down -- the opposite
    // of what a leak hunt needs. The archetype walk is also cheaper: it is
    // O(archetypes), not O(entities), and we are walking them anyway.
    let (entities, tool_entities) = live_entities(world);
    // `stripped` comes from the sweep itself rather than a probe: a build
    // without Bevy's `debug` feature replaces every component name with one
    // fixed sentence, and the sweep is where that is seen.
    let (components, stripped) = if settings.entities_by_component {
        per_component(world, settings.component_floor_entities)
    } else {
        (Vec::new(), false)
    };
    let assets = if settings.assets { per_asset_kind(world) } else { Vec::new() };
    let gpu_bytes = settings.gpu_memory_estimate.then(|| estimate_gpu_bytes(world)).flatten();
    let scene = scene_counts(world);

    let Some(mut metrics) = world.get_resource_mut::<DebugMetrics>() else {
        return;
    };
    metrics.push(track::ENTITIES, "count", Group::Counts, f64::from(entities));
    metrics.push(track::TOOL_ENTITIES, "count", Group::Counts, f64::from(tool_entities));

    let cap = settings.most_component_tracks;
    let mut capped = false;
    for (name, count) in components {
        let path = format!("{}{name}", track::ENTITIES_COMPONENT_PREFIX);
        if !metrics.has(&path) && metrics.count_with_prefix(track::ENTITIES_COMPONENT_PREFIX) >= cap {
            capped = true;
            continue;
        }
        metrics.push(&path, "count", Group::Counts, count);
    }
    if stripped {
        metrics.note(
            "entities.component.* is empty: this build strips component names. Add \"debug\" to the bevy features of bevy_debug_utils to get them back.",
        );
    }
    if capped {
        metrics.note(format!("per-component tracks capped at {cap}; raise most_component_tracks to see the rest"));
    }

    for (kind, count) in assets {
        metrics.push(&format!("{}{kind}", track::ASSETS_PREFIX), "count", Group::Counts, count);
    }

    match gpu_bytes {
        Some(bytes) => metrics.push(track::VRAM_ESTIMATE, "MB", Group::Memory, bytes as f64 / 1_048_576.0),
        None => metrics.mark_unknown(track::VRAM_ESTIMATE, "MB", Group::Memory),
    }
    if gpu_bytes.is_some() {
        metrics.note(
            "memory.gpu_estimate is texture and vertex bytes added up from the assets, not a figure from the driver: it misses render targets, buffers and padding",
        );
    }

    let (lights, meshes, triangles) = scene;
    metrics.push(track::LIGHTS, "count", Group::Counts, f64::from(lights));
    metrics.push(track::MESHES, "count", Group::Counts, f64::from(meshes));
    match triangles {
        Some(count) => metrics.push(track::TRIANGLES, "count", Group::Counts, count as f64),
        None => metrics.mark_unknown(track::TRIANGLES, "count", Group::Counts),
    }
}

/// Entities alive in the main world: the game's, then the tool's own.
///
/// Kept apart because the tool spawns panels and gizmo holders of its own, and
/// those grow with the panel. Counted together they would read as the game
/// leaking, which is the instrument reporting itself.
fn live_entities(world: &World) -> (u32, u32) {
    let ours = world.components().component_id::<DebugToolEntity>();
    let mut game = 0;
    let mut tool = 0;
    for archetype in world.archetypes().iter() {
        if ours.is_some_and(|id| archetype.contains(id)) {
            tool += archetype.len();
        } else {
            game += archetype.len();
        }
    }
    (game, tool)
}

/// Entities per component, those above the floor only, biggest first, and
/// whether this build strips component names.
fn per_component(world: &World, floor: usize) -> (Vec<(String, f64)>, bool) {
    let ours = world.components().component_id::<DebugToolEntity>();
    let mut totals: HashMap<ComponentId, u32> = HashMap::new();
    for archetype in world.archetypes().iter() {
        let alive = archetype.len();
        // The tool's own entities are counted in `tool.entities` and nowhere
        // else: its panel text must not take the rows the game needs.
        if alive == 0 || ours.is_some_and(|id| archetype.contains(id)) {
            continue;
        }
        for &id in archetype.components() {
            *totals.entry(id).or_default() += alive;
        }
    }
    let mut stripped = false;
    let mut named: Vec<(String, f64)> = totals
        .into_iter()
        .filter(|&(_, count)| count as usize >= floor)
        .filter_map(|(id, count)| {
            let info = world.components().get_info(id)?;
            let name = info.name().shortname().to_string();
            // One fixed sentence in place of every name: the build has no
            // names at all. A track called that would be unreadable, and the
            // caller owes the reader a note instead.
            if name == NAME_STRIPPED {
                stripped = true;
                return None;
            }
            Some((name, f64::from(count)))
        })
        .collect();
    named.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    (named, stripped)
}

/// How many assets of each kind are loaded. Only the kinds this crate's Bevy
/// features guarantee; a game adds its own with `add_debug_asset_metric`.
fn per_asset_kind(world: &World) -> Vec<(&'static str, f64)> {
    let mut found = Vec::new();
    let mut count = |name: &'static str, n: Option<usize>| {
        if let Some(n) = n {
            found.push((name, n as f64));
        }
    };
    count("mesh", world.get_resource::<Assets<Mesh>>().map(Assets::len));
    count("image", world.get_resource::<Assets<Image>>().map(Assets::len));
    count("material", world.get_resource::<Assets<StandardMaterial>>().map(Assets::len));
    found
}

/// Texture and geometry bytes added up from the assets. An estimate, and
/// labelled as one: the driver's real figure is not reachable from here.
fn estimate_gpu_bytes(world: &World) -> Option<u64> {
    let images = world.get_resource::<Assets<Image>>();
    let meshes = world.get_resource::<Assets<Mesh>>();
    if images.is_none() && meshes.is_none() {
        return None;
    }
    let texture_bytes: u64 = images.into_iter().flat_map(Assets::iter).map(|(_, image)| texture_bytes(image)).sum();
    let geometry_bytes: u64 = meshes
        .into_iter()
        .flat_map(Assets::iter)
        .map(|(_, mesh)| {
            mesh.get_vertex_buffer_size() as u64 + mesh.get_index_buffer_bytes().map_or(0, |b| b.len() as u64)
        })
        .sum();
    Some(texture_bytes + geometry_bytes)
}

/// Bytes one texture takes on the GPU, mip chain included.
fn texture_bytes(image: &Image) -> u64 {
    let descriptor = &image.texture_descriptor;
    let format: TextureFormat = descriptor.format;
    let (block_width, block_height) = format.block_dimensions();
    let Some(block_bytes) = format.block_copy_size(None) else {
        return 0;
    };
    let blocks = u64::from(descriptor.size.width.div_ceil(block_width))
        * u64::from(descriptor.size.height.div_ceil(block_height))
        * u64::from(descriptor.size.depth_or_array_layers);
    let base = blocks * u64::from(block_bytes);
    // A full mip chain adds about a third; close enough for an estimate that
    // says it is one.
    if descriptor.mip_level_count > 1 { base * 4 / 3 } else { base }
}

/// Lights, drawn meshes and the triangles in them.
fn scene_counts(world: &mut World) -> (u32, u32, Option<u64>) {
    let lights = world
        .query_filtered::<(), Or<(With<PointLight>, With<SpotLight>, With<DirectionalLight>)>>()
        .iter(world)
        .count() as u32;
    let handles: Vec<AssetId<Mesh>> = world.query::<&Mesh3d>().iter(world).map(|mesh| mesh.0.id()).collect();
    let meshes = handles.len() as u32;
    let triangles = world.get_resource::<Assets<Mesh>>().map(|assets| {
        let mut per_asset: HashMap<AssetId<Mesh>, u64> = HashMap::new();
        handles
            .iter()
            .map(|id| {
                *per_asset.entry(*id).or_insert_with(|| {
                    assets.get(*id).map_or(0, |mesh| {
                        let vertices = mesh.indices().map_or_else(|| mesh.count_vertices(), bevy::mesh::Indices::len);
                        vertices as u64 / 3
                    })
                })
            })
            .sum()
    });
    (lights, meshes, triangles)
}
