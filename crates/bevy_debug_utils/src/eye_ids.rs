//! Keeps the sun's shadows in the parked frame.
//!
//! Bevy picks the level of detail a *directional* light's shadow is cast
//! from by looking the camera up in the render world — with the camera's
//! **main-world** entity (`bevy_render/src/view/mod.rs`, `prepare_view_uniforms`:
//! `views.get(*retained_view_entity.auxiliary_entity?)`; 0.19 spelled it
//! `.entity()`, 0.20.1 made the field an `Option` and changed nothing else).
//! The two worlds
//! number their entities separately, so that lookup normally finds nothing and
//! falls back to the eye marked `ShadowLodOrigin`, which is right. But when a
//! render-world *view* happens to carry the same number, its position is used
//! instead, and every object with a `VisibilityRange` loses its shadow.
//!
//! One camera rarely runs into it. A second camera brings its own views — the
//! observer alone adds one per shadow cascade — and in the `forest` example the
//! observer's second cascade was given exactly the number of the player's
//! camera.
//!
//! We cannot choose the numbers Bevy hands out, but we can make sure this one is
//! never handed to a view: an empty entity of ours sits on it. An empty entity
//! is not a view, the lookup misses, and the fallback is the right answer.
//!
//! The seat is taken as soon as the player's camera is known, **before** the
//! tool is switched on, because afterwards the number may already be in use. It
//! costs one empty entity per eye.

use bevy::ecs::entity::Entities;
use bevy::prelude::*;
use bevy::render::{Extract, ExtractSchedule, RenderApp};

use crate::cameras::Parked;

/// Bevy keeps up to this many entities it was given back in a buffer of its own
/// and does not hand them out until the buffer fills up
/// (`bevy_ecs/src/entity/remote_allocator.rs`, `local_free`). Giving back more
/// than this many pushes the buffer out, so the next round finds them.
const HELD_BACK: usize = 128;

/// One round to push the buffer out, one to find the number, one to spare.
const ROUNDS: usize = 3;

/// The numbers we sit on, in the render world.
#[derive(Resource, Default, Debug)]
struct Seats(Vec<Seat>);

#[derive(Debug)]
struct Seat {
    /// The camera, by its main-world entity.
    eye: Entity,
    /// Our empty entity with the same index, once we have it.
    sitter: Option<Entity>,
    /// The allocator could not give us the index; asking again every frame
    /// would only burn time.
    gave_up: bool,
}

pub(crate) fn plugin(app: &mut App) {
    // No renderer, no shadows, nothing to protect.
    let Some(render_app) = app.get_sub_app_mut(RenderApp) else { return };
    render_app.init_resource::<Seats>().add_systems(ExtractSchedule, keep_seats);
}

/// Every frame, cheaply: one or two cameras to look at, and real work only when
/// one of them is new.
fn keep_seats(
    mut commands: Commands,
    parked: Extract<Option<Res<Parked>>>,
    entities: &Entities,
    mut seats: ResMut<Seats>,
) {
    let eyes: [Option<Entity>; 2] = match parked.as_ref() {
        Some(parked) => [parked.player, parked.observer],
        None => [None, None],
    };

    // A camera that is gone gives its number back.
    seats.0.retain(|seat| {
        let wanted = eyes.contains(&Some(seat.eye));
        if !wanted && let Some(sitter) = seat.sitter {
            commands.entity(sitter).try_despawn();
        }
        wanted
    });

    for eye in eyes.into_iter().flatten() {
        let known = seats.0.iter().find(|seat| seat.eye == eye);
        if known.is_some_and(|seat| seat.sitter.is_some() || seat.gave_up) {
            continue;
        }
        if known.is_none() {
            seats.0.push(Seat { eye, sitter: None, gave_up: false });
        }
        // Somebody lives there. Not ours to move; we take the number when it
        // is free again.
        if entities.is_index_spawned(eye.index()) {
            continue;
        }
        commands.queue(move |world: &mut World| take_seat(world, eye));
    }
}

/// Ask the allocator for entities until it hands out the wanted index, keep that
/// one and give the rest back.
fn take_seat(world: &mut World, eye: Entity) {
    let index = eye.index();
    if world.entities().is_index_spawned(index) {
        return;
    }
    let mut sitter = None;
    for _ in 0..ROUNDS {
        // Every answer is a different index: either one somebody gave back, or
        // the next new one. So the wanted index turns up within this many --
        // unless it is among the last few given back, see `HELD_BACK`.
        let limit = world.entities().len() as usize + index.index() as usize + HELD_BACK + 2;
        let mut spare = Vec::new();
        while spare.len() < limit {
            let entity = world.spawn_empty().id();
            if entity.index() == index {
                sitter = Some(entity);
                break;
            }
            spare.push(entity);
        }
        for entity in spare {
            world.despawn(entity);
        }
        if sitter.is_some() {
            break;
        }
    }
    if sitter.is_none() {
        // Reserved by somebody and not spawned yet. Say so rather than let a
        // missing shadow look like a fact about the game.
        warn!("bevy_debug_utils: could not hold render entity {index:?}; shadows in the parked frame may be wrong");
    }
    if let Some(seat) = world
        .get_resource_mut::<Seats>()
        .and_then(|seats| seats.filter_map_unchanged(|seats| seats.0.iter_mut().find(|seat| seat.eye == eye)))
    {
        let seat = seat.into_inner();
        seat.sitter = sitter;
        seat.gave_up = sitter.is_none();
    } else if let Some(sitter) = sitter {
        world.despawn(sitter);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A main-world entity with a chosen index, the way a game's camera gets
    /// one: by being spawned after a lot of other things.
    fn eye_with_index(index: usize) -> Entity {
        let mut main = World::new();
        let mut last = main.spawn_empty().id();
        while (last.index().index() as usize) < index {
            last = main.spawn_empty().id();
        }
        last
    }

    fn render_world(seats: &[Entity]) -> World {
        let mut world = World::new();
        world
            .insert_resource(Seats(seats.iter().map(|eye| Seat { eye: *eye, sitter: None, gave_up: false }).collect()));
        world
    }

    fn sitter(world: &World, eye: Entity) -> Option<Entity> {
        world.resource::<Seats>().0.iter().find(|seat| seat.eye == eye).and_then(|seat| seat.sitter)
    }

    #[test]
    fn without_a_seat_the_number_goes_to_somebody_else() {
        // The very trap: nothing stops a render entity from getting the
        // camera's number. If this ever fails, Bevy changed how it numbers
        // entities and this whole module may be unnecessary.
        let eye = eye_with_index(50);
        let mut world = render_world(&[eye]);
        let taken = (0..200).map(|_| world.spawn_empty().id()).any(|entity| entity == eye);
        assert!(taken);
    }

    #[test]
    fn a_seat_keeps_the_number_from_everybody() {
        let eye = eye_with_index(50);
        let mut world = render_world(&[eye]);
        take_seat(&mut world, eye);
        assert_eq!(sitter(&world, eye).map(|e| e.index()), Some(eye.index()));

        // However the render world churns, nobody else gets it.
        for _ in 0..20 {
            let batch: Vec<Entity> = (0..200).map(|_| world.spawn_empty().id()).collect();
            assert!(batch.iter().all(|entity| entity.index() != eye.index()));
            for entity in batch {
                world.despawn(entity);
            }
        }
        // What Bevy asks: is there a view under this number?
        assert!(world.get::<bevy::render::view::ExtractedView>(eye).is_none());
    }

    #[test]
    fn only_the_seat_is_left_behind() {
        let eye = eye_with_index(300);
        let mut world = render_world(&[eye]);
        let before = world.entities().count_spawned();
        take_seat(&mut world, eye);
        assert_eq!(world.entities().count_spawned(), before + 1);
    }

    #[test]
    fn a_number_given_back_earlier_is_found_too() {
        let eye = eye_with_index(50);
        let mut world = render_world(&[eye]);
        let old: Vec<Entity> = (0..120).map(|_| world.spawn_empty().id()).collect();
        for entity in old {
            world.despawn(entity);
        }
        take_seat(&mut world, eye);
        assert_eq!(sitter(&world, eye).map(|e| e.index()), Some(eye.index()));
    }

    #[test]
    fn a_number_in_use_is_left_alone() {
        let eye = eye_with_index(50);
        let mut world = render_world(&[eye]);
        let living: Vec<Entity> = (0..120).map(|_| world.spawn_empty().id()).collect();
        take_seat(&mut world, eye);
        assert_eq!(sitter(&world, eye), None);
        assert!(living.iter().all(|entity| world.entities().contains_spawned(*entity)));
    }

    #[test]
    fn two_eyes_get_two_seats() {
        let (player, observer) = (eye_with_index(40), eye_with_index(90));
        let mut world = render_world(&[player, observer]);
        take_seat(&mut world, player);
        take_seat(&mut world, observer);
        assert!(sitter(&world, player).is_some() && sitter(&world, observer).is_some());
        assert_ne!(sitter(&world, player), sitter(&world, observer));
    }
}
