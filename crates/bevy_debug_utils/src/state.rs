//! What is switched on, who holds the input, and what is selected.

use crate::config::DebugConfig;
use crate::source::{DebugFrame, DebugOverrides, ItemId, Tint};
use bevy::prelude::*;

/// Which objects a mode covers.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Reach {
    /// Nobody: the mode is off.
    #[default]
    Off,
    /// Only the object under the crosshair.
    Selected,
    /// Everything the sources reported.
    All,
}

impl Reach {
    /// Off, selected, all, off again.
    pub fn next(self) -> Self {
        match self {
            Reach::Off => Reach::Selected,
            Reach::Selected => Reach::All,
            Reach::All => Reach::Off,
        }
    }

    /// Name for the numbers line and the key menu.
    pub const fn key(self) -> &'static str {
        match self {
            Reach::Off => "off",
            Reach::Selected => "selected",
            Reach::All => "all",
        }
    }
}

/// Which modes are on and what is selected.
///
/// Flip `on` from your own code to drive the tool without the keyboard — a
/// screenshot run does exactly that.
#[derive(Resource, Debug)]
pub struct DebugState {
    /// The tool is on: the player's eye is parked and the observer flies.
    pub on: bool,
    /// The player's frame is the big one, the observer sits in the inset.
    pub swapped: bool,
    /// How the boxes are coloured.
    pub tint: Tint,
    /// Draw a box around every item.
    pub bounds: bool,
    /// Draw the legend.
    pub legend: bool,
    /// Draw the player's view frustum.
    pub frustum: bool,
    /// Draw the numbers line.
    pub stats: bool,
    /// Draw the key menu.
    pub help: bool,
    /// Wireframe over the mesh: nobody, the selected one, or everything.
    pub wireframe: Reach,
    /// Bones of every skinned mesh, or of the selected one.
    pub skeleton: Reach,
    /// Where the player may walk.
    pub zones: bool,
    /// The metrics panel. Its own key, because the numbers line is about the
    /// frame and this is about the run.
    pub metrics: bool,
    /// The strip of frames. Its own key as well, and it does not need the
    /// observer: a stutter is hunted while playing, and a second camera
    /// changes the very frame you came to look at.
    pub frames: bool,
    /// Game time is paused *by us*. The observer keeps flying.
    pub paused: bool,
    /// Whether the game had already paused its own time before we touched it,
    /// so leaving the tool does not start a game the player had stopped.
    paused_before: Option<bool>,
    /// The item you clicked, if any.
    pub selected: Option<ItemId>,
    /// How many boxes the last gizmo pass had to drop to stay under
    /// `view.max_boxes`. Shown in the numbers line, because a tool that quietly
    /// hides half the scene is worse than no tool.
    pub dropped_boxes: usize,
}

impl DebugState {
    /// The state a fresh config asks for.
    pub fn from_config(config: &DebugConfig) -> Self {
        let start = &config.start;
        Self {
            on: start.frozen,
            swapped: false,
            tint: start.tint.into(),
            bounds: start.bounds,
            legend: start.legend,
            frustum: start.frustum,
            stats: start.stats,
            help: start.help,
            wireframe: Reach::Off,
            skeleton: Reach::Off,
            zones: false,
            metrics: false,
            frames: start.frames,
            paused: false,
            paused_before: None,
            selected: None,
            dropped_boxes: 0,
        }
    }
}

impl Default for DebugState {
    fn default() -> Self {
        Self::from_config(&DebugConfig::default())
    }
}

/// Drawing layers a game added with
/// [`add_debug_layer`](crate::DebugUtilsApp::add_debug_layer): a name, a key and
/// whether it is on.
#[derive(Resource, Default, Debug)]
pub struct DebugLayers {
    /// Name, key, on.
    pub layers: Vec<(String, KeyCode, bool)>,
}

impl DebugLayers {
    /// Register a layer. Adding the same name twice keeps the first key.
    pub fn add(&mut self, name: &str, key: KeyCode) {
        if !self.layers.iter().any(|(known, ..)| known == name) {
            self.layers.push((name.to_owned(), key, false));
        }
    }

    /// Is this layer switched on?
    pub fn on(&self, name: &str) -> bool {
        self.layers.iter().any(|(known, _, on)| known == name && *on)
    }
}

/// Who holds the keyboard and the mouse.
///
/// Add [`game_has_input`] as a run condition to your own input systems and the
/// player will stand still while you fly:
///
/// ```ignore
/// app.add_systems(Update, player_input.run_if(game_has_input));
/// ```
#[derive(Resource, Default, Debug)]
pub struct DebugInput {
    /// True while the observer is being flown. Your game should ignore input.
    pub observer_has_input: bool,
}

/// Run condition: true while the game, not the observer, owns the input.
///
/// True when the tool is absent, so adding it costs a game nothing.
pub fn game_has_input(input: Option<Res<DebugInput>>) -> bool {
    !input.is_some_and(|i| i.observer_has_input)
}

/// Run condition: true while the observer owns the input.
pub fn observer_has_input(input: Option<Res<DebugInput>>) -> bool {
    input.is_some_and(|i| i.observer_has_input)
}

/// Run condition: true while the tool is on.
pub fn debug_on(state: Option<Res<DebugState>>) -> bool {
    state.is_some_and(|s| s.on)
}

/// Read the keys. Only `toggle` is read while the tool is off, so no other key
/// of ours can ever clash with the game's.
pub fn keys(
    key: Res<ButtonInput<KeyCode>>,
    config: Res<DebugConfig>,
    mut state: ResMut<DebugState>,
    mut overrides: ResMut<DebugOverrides>,
    mut time: ResMut<Time<Virtual>>,
    mut layers: Option<ResMut<DebugLayers>>,
) {
    let k = &config.keys;
    if key.just_pressed(k.toggle) || (k.toggle == KeyCode::Backquote && key.just_pressed(KeyCode::IntlBackslash)) {
        state.on = !state.on;
        if !state.on {
            // Leaving the tool must leave the game exactly as it was -- the
            // game's own pause included: a game paused by its menu must not
            // start running because we let go of ours.
            state.swapped = false;
            state.paused = false;
            state.selected = None;
            state.wireframe = Reach::Off;
            state.skeleton = Reach::Off;
            state.zones = false;
            state.metrics = false;
            overrides.clear();
            match state.paused_before.take() {
                Some(true) => time.pause(),
                Some(false) => time.unpause(),
                None => {}
            }
        }
        info!("bevy_debug_utils: {}", if state.on { "observer" } else { "game" });
    }
    if !state.on {
        return;
    }
    if key.just_pressed(k.swap) {
        state.swapped = !state.swapped;
    }
    if key.just_pressed(k.tint) {
        state.tint = state.tint.next();
    }
    if key.just_pressed(k.bounds) {
        state.bounds = !state.bounds;
    }
    if key.just_pressed(k.legend) {
        state.legend = !state.legend;
    }
    if key.just_pressed(k.frustum) {
        state.frustum = !state.frustum;
    }
    if key.just_pressed(k.stats) {
        state.stats = !state.stats;
    }
    if key.just_pressed(k.help) {
        state.help = !state.help;
    }
    if key.just_pressed(k.wireframe) {
        state.wireframe = state.wireframe.next();
    }
    if key.just_pressed(k.skeleton) {
        state.skeleton = state.skeleton.next();
    }
    if key.just_pressed(k.zones) {
        state.zones = !state.zones;
    }
    if key.just_pressed(k.metrics) {
        state.metrics = !state.metrics;
    }
    if key.just_pressed(k.pause) {
        state.paused = !state.paused;
        if state.paused {
            state.paused_before.get_or_insert(time.is_paused());
            time.pause();
        } else {
            match state.paused_before {
                Some(true) => time.pause(),
                _ => time.unpause(),
            }
        }
    }
    if key.just_pressed(k.show_all) {
        overrides.clear();
    }
    if let Some(layers) = layers.as_mut() {
        for (_, layer_key, on) in layers.layers.iter_mut() {
            if key.just_pressed(*layer_key) {
                *on = !*on;
            }
        }
    }
    if let Some(id) = state.selected {
        // One key both hides and un-hides: pressed twice, nothing happened.
        if key.just_pressed(k.hide) && !overrides.hidden.remove(&id) {
            overrides.hidden.insert(id);
        }
        if key.just_pressed(k.solo) {
            overrides.solo = if overrides.solo == Some(id) { None } else { Some(id) };
        }
        // Digits 1..9 pin the selected item to a level; 0 lets it float again.
        for (digit, level) in [
            (KeyCode::Digit1, 0u8),
            (KeyCode::Digit2, 1),
            (KeyCode::Digit3, 2),
            (KeyCode::Digit4, 3),
            (KeyCode::Digit5, 4),
            (KeyCode::Digit6, 5),
            (KeyCode::Digit7, 6),
            (KeyCode::Digit8, 7),
            (KeyCode::Digit9, 8),
        ] {
            if key.just_pressed(digit) {
                overrides.hold.insert(id, level);
            }
        }
        if key.just_pressed(KeyCode::Digit0) {
            overrides.hold.remove(&id);
        }
    }
}

/// Keep [`DebugInput`] and [`DebugFrame::wanted`] in step with the state, so a
/// game can read one resource and the sources can skip their work.
pub fn follow_state(state: Res<DebugState>, mut input: ResMut<DebugInput>, mut frame: ResMut<DebugFrame>) {
    let wanted = state.on;
    if input.observer_has_input != wanted {
        input.observer_has_input = wanted;
    }
    if frame.wanted != wanted {
        frame.wanted = wanted;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce as _;

    #[test]
    fn a_game_without_the_tool_keeps_its_input() {
        let mut world = World::new();
        assert!(world.run_system_once(game_has_input).unwrap());
    }

    #[test]
    fn the_observer_takes_the_input() {
        let mut world = World::new();
        world.insert_resource(DebugInput { observer_has_input: true });
        assert!(!world.run_system_once(game_has_input).unwrap());
        assert!(world.run_system_once(observer_has_input).unwrap());
    }
}
