//! Settings, read from `debug_utils.ron`.
//!
//! Every number you might want to tune lives here, not in the code. The file is
//! optional: without it you get the defaults below, which are what the examples
//! run on.
//!
//! The schema refuses unknown fields, and an error names the file, the line and
//! the column.

use crate::source::{Tint, Verdict};
use bevy::prelude::*;
pub use bevy_debug_utils_core::MetricsSettings;
use serde::Deserialize;
use std::path::Path;

/// Where the tool looks for its settings, relative to the working directory.
pub const CONFIG_PATH: &str = "debug_utils.ron";

/// All settings. Insert it yourself to skip the file:
/// `app.insert_resource(DebugConfig { .. })`.
#[derive(Resource, Deserialize, Clone, Debug, Default)]
#[serde(deny_unknown_fields, default)]
pub struct DebugConfig {
    /// Keys. Only `toggle` is read while the tool is off, so the rest cannot
    /// clash with your game.
    pub keys: Keys,
    /// Colours of verdicts, levels and the overlay furniture.
    pub colors: Colors,
    /// What the picture looks like.
    pub view: ViewSettings,
    /// What is already on when the game starts.
    pub start: StartSettings,
    /// How the observer flies.
    pub fly: FlySettings,
    /// What the metrics layer collects, its budgets and its report. Defined by
    /// `bevy_debug_utils_core`, so the report and the panel read one schema.
    pub metrics: MetricsSettings,
}

impl DebugConfig {
    /// Read `debug_utils.ron` from `dir`. Missing file is not an error: you get
    /// the defaults. A broken file *is* an error, and the message names the
    /// file, the line and the column.
    pub fn read_from(dir: &Path) -> Result<Self, String> {
        let path = dir.join(CONFIG_PATH);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        ron::from_str(&text).map_err(|e| format!("{}:{}: {}", path.display(), e.span.start, e.code))
    }

    /// Read `debug_utils.ron` from the working directory.
    pub fn read() -> Result<Self, String> {
        Self::read_from(Path::new("."))
    }

    /// The colour for one verdict.
    pub fn verdict_color(&self, verdict: Verdict) -> Color {
        let c = &self.colors;
        let rgb = match verdict {
            Verdict::Drawn => c.drawn,
            Verdict::OffScreen => c.off_screen,
            Verdict::Occluded => c.occluded,
            Verdict::TooFar => c.too_far,
            Verdict::Thinned => c.thinned,
            Verdict::Hidden => c.hidden,
            Verdict::Unknown => c.unknown,
        };
        srgb(rgb)
    }

    /// The colour for one level of detail. Levels past the list wrap round.
    pub fn lod_color(&self, level: u8) -> Color {
        let list = &self.colors.lods;
        if list.is_empty() {
            return Color::WHITE;
        }
        srgb(list[level as usize % list.len()])
    }

    /// A colour for a group name, stable between runs: the same name always
    /// gets the same hue.
    pub fn group_color(&self, group: &str) -> Color {
        // FNV-1a: tiny, stable, and we only need a hue out of it.
        let mut hash: u32 = 2166136261;
        for byte in group.as_bytes() {
            hash = (hash ^ *byte as u32).wrapping_mul(16777619);
        }
        Color::hsl((hash % 360) as f32, 0.65, 0.6)
    }
}

/// Keys for every mode.
///
/// Written as strings: `"Backquote"`, `"C"`, `"Tab"`, `"1"`, `"LeftShift"`. See
/// [`key_name::name_of`] for the full spelling of any key.
#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields, default)]
pub struct Keys {
    /// Park the player's eye and hand input to the observer. **The only key
    /// read while the tool is off.**
    #[serde(with = "key_name")]
    pub toggle: KeyCode,
    /// Swap the big picture and the inset.
    #[serde(with = "key_name")]
    pub swap: KeyCode,
    /// Cycle the tint: off, verdict, level, group.
    #[serde(with = "key_name")]
    pub tint: KeyCode,
    /// Legend on and off.
    #[serde(with = "key_name")]
    pub legend: KeyCode,
    /// The player's view frustum on and off.
    #[serde(with = "key_name")]
    pub frustum: KeyCode,
    /// The numbers line on and off.
    #[serde(with = "key_name")]
    pub stats: KeyCode,
    /// The key menu on and off.
    #[serde(with = "key_name")]
    pub help: KeyCode,
    /// Pause and resume game time. The observer keeps flying either way.
    #[serde(with = "key_name")]
    pub pause: KeyCode,
    /// Box gizmos around every item, on and off.
    #[serde(with = "key_name")]
    pub bounds: KeyCode,
    /// Hide the selected item.
    #[serde(with = "key_name")]
    pub hide: KeyCode,
    /// Draw only the selected item.
    #[serde(with = "key_name")]
    pub solo: KeyCode,
    /// Undo every hide, solo and hold.
    #[serde(with = "key_name")]
    pub show_all: KeyCode,
    /// Pick whatever the crosshair is on.
    #[serde(with = "key_name")]
    pub select: KeyCode,
    /// Wireframe: off, the selected object, everything.
    #[serde(with = "key_name")]
    pub wireframe: KeyCode,
    /// Bones: off, the selected object, everything.
    #[serde(with = "key_name")]
    pub skeleton: KeyCode,
    /// Where the player may walk, on and off.
    #[serde(with = "key_name")]
    pub zones: KeyCode,
    /// The metrics panel: times, memory, counts, what is growing.
    #[serde(with = "key_name")]
    pub metrics: KeyCode,
    /// Show and hide the strip of frames. Its own key, and it works with the
    /// observer off: a person hunting a stutter is playing the game, not
    /// flying around it.
    #[serde(with = "key_name")]
    pub frames_panel: KeyCode,
    /// Stop and start the frame instrument's recording, to look at a spike.
    #[serde(with = "key_name")]
    pub frames_pause: KeyCode,
    /// Write the frame report: JSON, Markdown and a trace.
    #[serde(with = "key_name")]
    pub frames_report: KeyCode,
    /// Fly faster while held.
    #[serde(with = "key_name")]
    pub fast: KeyCode,
    /// Fly down.
    #[serde(with = "key_name")]
    pub down: KeyCode,
    /// Fly up.
    #[serde(with = "key_name")]
    pub up: KeyCode,
}

impl Default for Keys {
    fn default() -> Self {
        // F1 and F2 belong to Bevy's own dev tools; games own WASD, Shift, Esc
        // and the digits. Backquote is free in both, and unlike F3 it reaches
        // the window on every desktop: macOS gives F3 to Mission Control and
        // F4 to Spotlight, so a press there only makes the screen slide away.
        // While the default stands, the key left of `1` is also read as
        // `IntlBackslash`: that is what an ISO keyboard sends from that place.
        Self {
            toggle: KeyCode::Backquote,
            swap: KeyCode::Tab,
            tint: KeyCode::KeyC,
            legend: KeyCode::KeyL,
            frustum: KeyCode::KeyV,
            stats: KeyCode::KeyG,
            help: KeyCode::KeyH,
            pause: KeyCode::KeyP,
            bounds: KeyCode::KeyB,
            hide: KeyCode::KeyX,
            solo: KeyCode::KeyO,
            show_all: KeyCode::KeyZ,
            select: KeyCode::Space,
            wireframe: KeyCode::KeyM,
            skeleton: KeyCode::KeyN,
            zones: KeyCode::KeyK,
            metrics: KeyCode::KeyF,
            // T for the timeline, Y beside it to stop it, R to write it down.
            // L and O are taken by the legend and by solo: two things on one
            // key is a tool that surprises people.
            frames_panel: KeyCode::KeyT,
            frames_pause: KeyCode::KeyY,
            frames_report: KeyCode::KeyR,
            fast: KeyCode::ShiftLeft,
            down: KeyCode::KeyQ,
            up: KeyCode::KeyE,
        }
    }
}

/// Colours, as sRGB triples in `0..1`.
///
/// The five verdict colours are picked to stay apart under both common kinds of
/// colour blindness: they differ in lightness as well as hue, so a greyscale
/// print of a screenshot still reads.
#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields, default)]
pub struct Colors {
    /// [`Verdict::Drawn`] — light blue, the calm one.
    pub drawn: [f32; 3],
    /// [`Verdict::OffScreen`] — dark violet.
    pub off_screen: [f32; 3],
    /// [`Verdict::Occluded`] — orange.
    pub occluded: [f32; 3],
    /// [`Verdict::TooFar`] — deep red.
    pub too_far: [f32; 3],
    /// [`Verdict::Thinned`] — yellow.
    pub thinned: [f32; 3],
    /// [`Verdict::Hidden`] — grey.
    pub hidden: [f32; 3],
    /// [`Verdict::Unknown`] — white, so it stands out as "we do not know".
    pub unknown: [f32; 3],
    /// One colour per level of detail, finest first. Wraps round.
    pub lods: Vec<[f32; 3]>,
    /// The player's frustum: near plane.
    pub near_plane: [f32; 3],
    /// The player's frustum: far plane and side edges.
    pub far_plane: [f32; 3],
    /// Text in the HUD, the legend and the key menu.
    pub text: [f32; 3],
    /// Panel background. The fourth number is opacity.
    pub panel: [f32; 4],
    /// Border around the inset frame.
    pub inset_border: [f32; 3],
    /// The selected item's box.
    pub selected: [f32; 3],
    /// A place the player may walk.
    pub walkable: [f32; 3],
    /// A place the player may not walk. Drawn with a cross as well, so it reads
    /// without colour.
    pub blocked: [f32; 3],
    /// A place the game's rules could not answer for.
    pub zone_unknown: [f32; 3],
}

impl Default for Colors {
    fn default() -> Self {
        Self {
            drawn: [0.35, 0.70, 1.00],
            off_screen: [0.45, 0.25, 0.70],
            occluded: [1.00, 0.55, 0.10],
            too_far: [0.80, 0.15, 0.25],
            thinned: [0.95, 0.90, 0.25],
            hidden: [0.50, 0.50, 0.52],
            unknown: [1.00, 1.00, 1.00],
            lods: vec![
                [0.20, 0.85, 0.45],
                [0.30, 0.65, 1.00],
                [0.95, 0.80, 0.20],
                [0.95, 0.45, 0.15],
                [0.85, 0.20, 0.35],
                [0.60, 0.35, 0.85],
            ],
            near_plane: [0.30, 1.00, 0.70],
            far_plane: [0.25, 0.55, 0.85],
            text: [0.88, 0.91, 0.95],
            panel: [0.04, 0.05, 0.07, 0.72],
            inset_border: [0.35, 0.70, 1.00],
            selected: [1.00, 0.30, 0.85],
            walkable: [0.25, 0.85, 0.40],
            blocked: [0.90, 0.20, 0.20],
            zone_unknown: [0.60, 0.60, 0.62],
        }
    }
}

/// What the picture looks like.
#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields, default)]
pub struct ViewSettings {
    /// Width of the inset frame as a share of the window, `0.1..0.6`.
    pub inset_share: f32,
    /// Gap between the inset and the window edge, in logical points.
    pub inset_margin: f32,
    /// Thickness of the inset border, in logical points.
    pub inset_border: f32,
    /// Text size in the HUD, in logical points.
    pub font_size: f32,
    /// How many items the gizmo pass draws boxes for before giving up. Keeps a
    /// scene of a hundred thousand props from turning the tool into the
    /// bottleneck; the HUD says when it bites.
    pub max_boxes: usize,
    /// Draw boxes for items the player cannot see, so you can tell *why* they
    /// are gone. Off means only drawn items get a box.
    pub show_culled: bool,
    /// How many walkable zones and grid cells to draw before giving up. Cells
    /// go into one drawing, so this can be large; the numbers line says when it
    /// bites.
    pub max_zone_cells: usize,
    /// Which language the panel and the written report speak: `"en"` or
    /// `"ru"`. Field names, the JSON and the code stay English whatever this
    /// says, so one script reads every report.
    pub language: String,
    /// A font file for the panel, by path. The font Bevy ships has Latin and
    /// nothing else, so a panel set to a language written in another alphabet
    /// shows boxes until this points at a font that has it. Empty means the
    /// built-in one.
    pub font: String,
}

impl ViewSettings {
    /// The language as the instrument understands it. Anything unknown is
    /// English, which is what a tool in a language nobody set should speak.
    pub fn lang(&self) -> bevy_debug_utils_core::frames::Lang {
        match self.language.as_str() {
            "ru" | "RU" | "ru-RU" => bevy_debug_utils_core::frames::Lang::Ru,
            _ => bevy_debug_utils_core::frames::Lang::En,
        }
    }
}

impl Default for ViewSettings {
    fn default() -> Self {
        Self {
            inset_share: 0.28,
            inset_margin: 12.0,
            inset_border: 2.0,
            font_size: 13.0,
            max_boxes: 4096,
            show_culled: true,
            max_zone_cells: 40_000,
            language: "en".into(),
            font: String::new(),
        }
    }
}

/// What is already on when the game starts.
#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields, default)]
pub struct StartSettings {
    /// Park the player's eye the moment the game opens. Handy for a screenshot
    /// run; a nuisance otherwise.
    pub frozen: bool,
    /// Show the strip of frames from the first moment. For a game whose
    /// stutters are being hunted, this is the one thing worth having open.
    pub frames: bool,
    /// Which tint is selected at the start.
    pub tint: TintName,
    /// Legend on at the start.
    pub legend: bool,
    /// Frustum on at the start.
    pub frustum: bool,
    /// Numbers line on at the start.
    pub stats: bool,
    /// Key menu on at the start.
    pub help: bool,
    /// Box gizmos on at the start.
    pub bounds: bool,
    /// Grab and hide the mouse pointer while the observer has input.
    pub grab_cursor: bool,
}

impl Default for StartSettings {
    fn default() -> Self {
        Self {
            frozen: false,
            frames: false,
            tint: TintName::Verdict,
            legend: true,
            frustum: true,
            stats: true,
            help: false,
            bounds: true,
            grab_cursor: true,
        }
    }
}

/// [`Tint`] as it is spelled in the file.
#[derive(Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TintName {
    /// No tint.
    Off,
    /// By verdict.
    #[default]
    Verdict,
    /// By level of detail.
    Lod,
    /// By group.
    Group,
}

impl From<TintName> for Tint {
    fn from(name: TintName) -> Self {
        match name {
            TintName::Off => Tint::Off,
            TintName::Verdict => Tint::Verdict,
            TintName::Lod => Tint::Lod,
            TintName::Group => Tint::Group,
        }
    }
}

/// How the observer flies.
#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields, default)]
pub struct FlySettings {
    /// Metres a second at the start. The wheel changes it.
    pub speed: f32,
    /// What the fast key multiplies the speed by.
    pub fast: f32,
    /// What one wheel notch multiplies the speed by.
    pub wheel_step: f32,
    /// Speed never goes below this.
    pub min_speed: f32,
    /// Speed never goes above this.
    pub max_speed: f32,
    /// Radians of turn per logical point of mouse movement.
    pub sensitivity: f32,
    /// Stop the pitch this many radians short of straight up, so the view never
    /// flips over.
    pub pitch_limit: f32,
}

impl Default for FlySettings {
    fn default() -> Self {
        Self {
            speed: 12.0,
            fast: 6.0,
            wheel_step: 1.25,
            min_speed: 0.1,
            max_speed: 4000.0,
            sensitivity: 0.003,
            pitch_limit: 0.02,
        }
    }
}

/// Key names, so the settings file does not need Bevy's `serialize` feature —
/// turning it on would rebuild the whole engine for one `KeyCode`.
pub mod key_name {
    use bevy::prelude::KeyCode;
    use serde::{Deserialize, Deserializer, Serializer};

    macro_rules! table {
        ($($name:literal => $code:ident),* $(,)?) => {
            /// The `KeyCode` a name stands for, or `None`.
            pub fn parse(name: &str) -> Option<KeyCode> {
                Some(match name { $($name => KeyCode::$code,)* _ => return None })
            }
            /// What to call a key in the menu and in the settings file.
            pub fn name_of(code: KeyCode) -> &'static str {
                match code { $(KeyCode::$code => $name,)* _ => "?" }
            }
            /// Every name the settings file accepts.
            pub const NAMES: &[&str] = &[$($name),*];
        };
    }

    table! {
        "A" => KeyA, "B" => KeyB, "C" => KeyC, "D" => KeyD, "E" => KeyE, "F" => KeyF,
        "G" => KeyG, "H" => KeyH, "I" => KeyI, "J" => KeyJ, "K" => KeyK, "L" => KeyL,
        "M" => KeyM, "N" => KeyN, "O" => KeyO, "P" => KeyP, "Q" => KeyQ, "R" => KeyR,
        "S" => KeyS, "T" => KeyT, "U" => KeyU, "V" => KeyV, "W" => KeyW, "X" => KeyX,
        "Y" => KeyY, "Z" => KeyZ,
        "0" => Digit0, "1" => Digit1, "2" => Digit2, "3" => Digit3, "4" => Digit4,
        "5" => Digit5, "6" => Digit6, "7" => Digit7, "8" => Digit8, "9" => Digit9,
        "F1" => F1, "F2" => F2, "F3" => F3, "F4" => F4, "F5" => F5, "F6" => F6,
        "F7" => F7, "F8" => F8, "F9" => F9, "F10" => F10, "F11" => F11, "F12" => F12,
        "Tab" => Tab, "Space" => Space, "Enter" => Enter, "Escape" => Escape,
        "Backspace" => Backspace, "Delete" => Delete, "Insert" => Insert,
        "Home" => Home, "End" => End, "PageUp" => PageUp, "PageDown" => PageDown,
        "Left" => ArrowLeft, "Right" => ArrowRight, "Up" => ArrowUp, "Down" => ArrowDown,
        "LeftShift" => ShiftLeft, "RightShift" => ShiftRight,
        "LeftControl" => ControlLeft, "RightControl" => ControlRight,
        "LeftAlt" => AltLeft, "RightAlt" => AltRight,
        "LeftSuper" => SuperLeft, "RightSuper" => SuperRight,
        "Minus" => Minus, "Equal" => Equal, "LeftBracket" => BracketLeft,
        "RightBracket" => BracketRight, "Backslash" => Backslash,
        "Semicolon" => Semicolon, "Quote" => Quote, "Comma" => Comma,
        "Period" => Period, "Slash" => Slash, "Backquote" => Backquote,
        "IntlBackslash" => IntlBackslash,
        "CapsLock" => CapsLock,
        "Numpad0" => Numpad0, "Numpad1" => Numpad1, "Numpad2" => Numpad2,
        "Numpad3" => Numpad3, "Numpad4" => Numpad4, "Numpad5" => Numpad5,
        "Numpad6" => Numpad6, "Numpad7" => Numpad7, "Numpad8" => Numpad8,
        "Numpad9" => Numpad9,
    }

    /// Read a key from its name.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<KeyCode, D::Error> {
        let name = String::deserialize(d)?;
        parse(&name).ok_or_else(|| serde::de::Error::custom(format!("unknown key \"{name}\"; see key_name::NAMES")))
    }

    /// Write a key as its name.
    pub fn serialize<S: Serializer>(code: &KeyCode, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(name_of(*code))
    }
}

/// An sRGB triple as a Bevy colour.
pub(crate) fn srgb(c: [f32; 3]) -> Color {
    Color::srgb(c[0], c[1], c[2])
}

/// An sRGBA quad as a Bevy colour. Only the panels have a background to paint.
#[cfg(feature = "overlays")]
pub(crate) fn srgba(c: [f32; 4]) -> Color {
    Color::srgba(c[0], c[1], c[2], c[3])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_need_no_file() {
        let config = DebugConfig::read_from(Path::new("/nonexistent-on-purpose")).unwrap();
        assert_eq!(config.keys.toggle, KeyCode::Backquote);
    }

    #[test]
    fn an_unknown_field_names_the_place() {
        let dir = std::env::temp_dir().join("bevy_debug_utils_test_config");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(CONFIG_PATH), "(\n  keys: (\n    toggle: \"F4\",\n    nonsense: 1,\n  ),\n)\n")
            .unwrap();
        let err = DebugConfig::read_from(&dir).unwrap_err();
        assert!(err.contains(CONFIG_PATH), "{err}");
        assert!(err.contains("4:"), "the error must name the line: {err}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_key_can_be_changed() {
        let dir = std::env::temp_dir().join("bevy_debug_utils_test_key");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(CONFIG_PATH), "(keys: (toggle: \"F7\"))\n").unwrap();
        let config = DebugConfig::read_from(&dir).unwrap();
        assert_eq!(config.keys.toggle, KeyCode::F7);
        assert_eq!(config.keys.swap, KeyCode::Tab, "the rest keep their defaults");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn groups_keep_their_colour() {
        let config = DebugConfig::default();
        assert_eq!(config.group_color("tree"), config.group_color("tree"));
        assert_ne!(config.group_color("tree"), config.group_color("rock"));
    }
}
