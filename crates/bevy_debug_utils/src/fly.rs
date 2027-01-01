//! Flying the observer: mouse to look, WASD to move, Q and E for down and up,
//! the wheel for speed, the fast key for a sprint.
//!
//! While this runs, the game gets no input at all: see
//! [`game_has_input`](crate::state::game_has_input).

use crate::config::{DebugConfig, FlySettings};
use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll};
use bevy::prelude::*;

/// Flight state of the observer camera.
#[derive(Component, Debug)]
pub struct Fly {
    /// Metres a second, before the fast key.
    pub speed: f32,
    /// Turn left and right, in radians.
    pub yaw: f32,
    /// Look up and down, in radians.
    pub pitch: f32,
}

impl Fly {
    /// Start at the configured speed, facing wherever the camera already faces.
    pub fn new(settings: &FlySettings) -> Self {
        Self { speed: settings.speed, yaw: f32::NAN, pitch: f32::NAN }
    }
}

/// Move and turn the observer.
pub fn fly(
    time: Res<Time<Real>>,
    key: Res<ButtonInput<KeyCode>>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    config: Res<DebugConfig>,
    mut observers: Query<(&mut Transform, &mut Fly)>,
) {
    let settings = &config.fly;
    let keys = &config.keys;
    for (mut transform, mut state) in observers.iter_mut() {
        // The camera was spawned looking wherever the player looked: take that
        // as the starting angles instead of snapping to the horizon.
        if state.yaw.is_nan() || state.pitch.is_nan() {
            let (yaw, pitch, _) = transform.rotation.to_euler(EulerRot::YXZ);
            (state.yaw, state.pitch) = (yaw, pitch);
        }

        if scroll.delta.y != 0.0 {
            let factor = settings.wheel_step.max(1.000_1).powf(scroll.delta.y);
            state.speed = (state.speed * factor).clamp(settings.min_speed, settings.max_speed);
        }

        let turn = motion.delta * settings.sensitivity;
        if turn != Vec2::ZERO {
            let limit = std::f32::consts::FRAC_PI_2 - settings.pitch_limit.max(0.0);
            state.yaw -= turn.x;
            state.pitch = (state.pitch - turn.y).clamp(-limit, limit);
        }
        transform.rotation = Quat::from_euler(EulerRot::YXZ, state.yaw, state.pitch, 0.0);

        let mut step = Vec3::ZERO;
        if key.pressed(KeyCode::KeyW) {
            step += *transform.forward();
        }
        if key.pressed(KeyCode::KeyS) {
            step += *transform.back();
        }
        if key.pressed(KeyCode::KeyA) {
            step += *transform.left();
        }
        if key.pressed(KeyCode::KeyD) {
            step += *transform.right();
        }
        if key.pressed(keys.up) {
            step += Vec3::Y;
        }
        if key.pressed(keys.down) {
            step -= Vec3::Y;
        }
        if step != Vec3::ZERO {
            let fast = if key.pressed(keys.fast) { settings.fast } else { 1.0 };
            // Real time, not game time: the observer keeps flying while paused.
            transform.translation += step.normalize() * state.speed * fast * time.delta_secs();
        }
    }
}
