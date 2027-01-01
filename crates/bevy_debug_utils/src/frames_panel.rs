//! The frame instrument on screen: a strip of the last frames, stage by
//! stage, with spikes framed, frames that reached the screen late marked, and
//! a line saying what the worst one was.
//!
//! The strip is drawn into one image rather than into a node per bar: two
//! hundred frames of six stages is more than a thousand nodes, and a panel
//! that costs a millisecond to show changes the thing it is measuring.
//! Writing the pixels takes tens of microseconds, and only while the panel is
//! open.
//!
//! What it says matches the written report word for word, so a screenshot and
//! a file can be read against each other.

use bevy::asset::RenderAssetUsages;
use bevy::image::Image;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy_debug_utils_core::frames::{Frame, Frames, Lang, Stages, Verdict};

use crate::config::{DebugConfig, srgba};
use crate::metrics::DebugFrames;
use crate::source::DebugToolEntity;
use crate::state::DebugState;

/// The strip's size in pixels, drawn at half that on screen.
const WIDE: u32 = 960;
const HIGH: u32 = 160;
/// Redrawn every this many frames: the eye cannot read it faster, and the
/// game should not pay for what nobody sees.
const REDRAW_EVERY: u32 = 4;
/// Above this many display steps a bar is cut off, so one spike cannot
/// flatten every other frame into a line.
const CEILING_STEPS: f32 = 3.0;

/// Colour of a spike's frame, and of a frame that took more than one display
/// step -- the same yellow the stutter line is written in, because they are
/// the same fault seen two ways.
const SPIKE: [u8; 3] = [235, 86, 86];
const LATE: [u8; 3] = [240, 200, 120];
const WHOLE: [u8; 3] = [244, 246, 250];
const RULE: [u8; 3] = [80, 88, 104];

/// The strip's image.
#[derive(Component)]
pub struct FramesStrip;

/// The words under the strip.
#[derive(Component)]
pub struct FramesWords;

/// Which frame the left-right keys are standing on. `None` is the newest.
#[derive(Resource, Default)]
pub struct Cursor(pub Option<u64>);

/// Builds the panel once, under the others.
pub fn build(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    config: Res<DebugConfig>,
    left: Query<Entity, With<crate::cameras::DebugLeftColumn>>,
    made: Query<(), With<FramesStrip>>,
) {
    let Ok(left) = left.single() else { return };
    if !made.is_empty() {
        return;
    }
    let image = images.add(Image::new_fill(
        Extent3d { width: WIDE, height: HIGH, depth_or_array_layers: 1 },
        TextureDimension::D2,
        &[0, 0, 0, 0],
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::all(),
    ));
    let text = Color::srgb(config.colors.text[0], config.colors.text[1], config.colors.text[2]);
    commands.entity(left).with_children(|parent| {
        parent.spawn((
            DebugToolEntity,
            Node {
                padding: UiRect::axes(Val::Px(8.0), Val::Px(6.0)),
                display: Display::None,
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(4.0),
                ..default()
            },
            BackgroundColor(srgba(config.colors.panel)),
            children![
                (
                    DebugToolEntity,
                    FramesStrip,
                    ImageNode::new(image),
                    Node { width: Val::Px(WIDE as f32 / 2.0), height: Val::Px(HIGH as f32 / 2.0), ..default() },
                ),
                (
                    DebugToolEntity,
                    FramesWords,
                    Text::new(""),
                    TextFont { font_size: FontSize::Px(config.view.font_size), ..default() },
                    TextColor(text),
                )
            ],
        ));
    });
}

/// Draws the strip and writes the words under it.
#[allow(clippy::too_many_arguments)]
pub fn update(
    state: Res<DebugState>,
    frames: Option<Res<DebugFrames>>,
    cursor: Res<Cursor>,
    config: Res<DebugConfig>,
    mut images: ResMut<Assets<Image>>,
    strips: Query<(&ImageNode, &ChildOf), With<FramesStrip>>,
    mut words: Query<&mut Text, With<FramesWords>>,
    mut nodes: Query<&mut Node, Without<FramesStrip>>,
    mut age: Local<u32>,
) {
    let Some(frames) = frames else { return };
    let show = state.on && state.metrics;
    for (_, parent) in &strips {
        if let Ok(mut node) = nodes.get_mut(parent.parent()) {
            let want = if show { Display::Flex } else { Display::None };
            if node.display != want {
                node.display = want;
            }
        }
    }
    if !show {
        return;
    }
    *age += 1;
    if *age < REDRAW_EVERY {
        return;
    }
    *age = 0;
    let verdict = frames.verdict();
    let lang = config.view.lang();
    for (node, _) in &strips {
        if let Some(mut image) = images.get_mut(&node.image) {
            paint(&mut image, frames.frames(), &verdict, cursor.0);
        }
    }
    for mut text in &mut words {
        text.0 = say(frames.frames(), &verdict, cursor.0, lang, frames.recording());
    }
}

/// What the panel says: the run's numbers, the frame the keys stand on, the
/// worst spike and the state of the picture.
fn say(frames: &Frames, verdict: &Verdict, cursor: Option<u64>, lang: Lang, recording: bool) -> String {
    let ru = lang == Lang::Ru;
    // Not an em dash: the font Bevy ships has no glyph for it, and the panel
    // would show a box where the answer should be.
    let nothing = if ru { "нет" } else { "none yet" };
    let low = |ms: Option<f32>| ms.map_or(nothing.to_string(), |ms| format!("{ms:.1} ({:.0} fps)", 1000.0 / ms));
    let stopped = match (recording, ru) {
        (true, _) => "",
        (false, true) => " · ЗАПИСЬ ОСТАНОВЛЕНА",
        (false, false) => " · RECORDING STOPPED",
    };
    let mut out = if ru {
        format!(
            "обычный {:.1} мс | худший 1 % {} | худшая 0.1 % {}{stopped}\n",
            verdict.usual_ms,
            low(verdict.low_1),
            low(verdict.low_01)
        )
    } else {
        format!(
            "usual {:.1} ms | worst 1 % {} | worst 0.1 % {}{stopped}\n",
            verdict.usual_ms,
            low(verdict.low_1),
            low(verdict.low_01)
        )
    };
    if let Some(at) = cursor
        && let Some(frame) = frames.frames().iter().find(|frame| frame.index == at)
    {
        let parts = frame
            .stages
            .named()
            .iter()
            .filter(|(_, ms)| *ms > 0.0)
            .map(|(name, ms)| format!("{} {ms:.1}", Stages::say(name, lang)))
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&if ru {
            format!("кадр {}: {:.1} мс | {parts}\n", frame.index, frame.total)
        } else {
            format!("frame {}: {:.1} ms | {parts}\n", frame.index, frame.total)
        });
        if let Some(event) = frame.events.first() {
            out.push_str(&format!("    {}\n", event.what));
        }
    }
    out.push_str(&verdict.headline(lang));
    out.push('\n');
    out.push_str(&verdict.pacing.headline(lang));
    out
}

/// A stage to draw: how to read it off a frame, and in what colour.
type Band = (fn(&Stages) -> f32, [u8; 3]);

/// The stages of the main thread, drawn upwards from the middle.
const UP: [Band; 3] = [
    (|stages| stages.main, [86, 152, 236]),
    (|stages| stages.wait_render, [120, 200, 180]),
    (|stages| stages.extract, [150, 170, 190]),
];
/// The render thread's, drawn downwards. The two run at once, so stacking
/// them into one bar would draw a frame longer than it was.
const DOWN: [Band; 3] = [
    (|stages| stages.prepare, [230, 190, 90]),
    (|stages| stages.render, [226, 126, 86]),
    (|stages| stages.present, [150, 130, 200]),
];

/// Paints the strip: a column a frame, the two threads apart, the frame's
/// whole length as a line over both.
fn paint(image: &mut Image, frames: &Frames, verdict: &Verdict, cursor: Option<u64>) {
    let Some(pixels) = image.data.as_mut() else { return };
    // A backing of its own: drawn straight over the scene, a strip of thin
    // bars on grass or snow cannot be read at all.
    for pixel in pixels.chunks_mut(4) {
        pixel.copy_from_slice(&[14, 16, 21, 215]);
    }
    let ring: Vec<&Frame> = frames.frames().iter().collect();
    if ring.is_empty() {
        return;
    }
    let step = verdict.pacing.display_ms.max(0.1);
    let ceiling = step * CEILING_STEPS;
    let half = HIGH as f32 / 2.0;
    let scale = half / ceiling;
    let shown = ring.len().min(WIDE as usize);
    let wide = (WIDE as f32 / shown as f32).max(1.0);
    let mut put = |x: u32, y: u32, colour: [u8; 3], strength: u8| {
        if x >= WIDE || y >= HIGH {
            return;
        }
        let at = ((y * WIDE + x) * 4) as usize;
        if at + 3 < pixels.len() {
            pixels[at..at + 3].copy_from_slice(&colour);
            pixels[at + 3] = strength;
        }
    };
    // One display step and two: the lines a player feels.
    for steps in 1..=2 {
        let away = step * steps as f32 * scale;
        for x in 0..WIDE {
            put(x, (half - away) as u32, RULE, 170);
            put(x, (half + away) as u32, RULE, 170);
        }
    }
    let spiked: Vec<u64> = verdict.spikes.iter().map(|spike| spike.index).collect();
    for (k, frame) in ring.iter().skip(ring.len() - shown).enumerate() {
        let from = (k as f32 * wide) as u32;
        let to = (((k + 1) as f32 * wide) as u32).max(from + 1);
        let mut up = half;
        for (take, colour) in UP {
            let tall = (take(&frame.stages).min(ceiling) * scale).max(0.0);
            for y in (up - tall) as u32..up as u32 {
                for x in from..to {
                    put(x, y, colour, 235);
                }
            }
            up -= tall;
        }
        let mut down = half;
        for (take, colour) in DOWN {
            let tall = (take(&frame.stages).min(ceiling) * scale).max(0.0);
            for y in down as u32..(down + tall) as u32 {
                for x in from..to {
                    put(x, y, colour, 235);
                }
            }
            down += tall;
        }
        for x in from..to {
            put(x, (half - frame.total.min(ceiling) * scale) as u32, WHOLE, 255);
        }
        // A frame that stood on the screen for more than one step: the fault
        // the eye sees even when no frame was slow. Same yellow as its line.
        if verdict.pacing.display_known && frame.steps(step) > 1 {
            for x in from..to {
                put(x, 0, LATE, 255);
                put(x, 1, LATE, 255);
                put(x, HIGH - 1, LATE, 255);
                put(x, HIGH - 2, LATE, 255);
            }
        }
        // A spike keeps the colours of its parts and is framed instead:
        // filling it red would hide the one thing worth looking at.
        if spiked.contains(&frame.index) {
            for y in 0..HIGH {
                put(from, y, SPIKE, 255);
                put(to.saturating_sub(1), y, SPIKE, 255);
            }
        }
        if cursor == Some(frame.index) {
            for y in 0..HIGH {
                put(from, y, [250, 250, 120], 255);
            }
        }
    }
}

/// Walks the ring with the arrow keys while the recording is stopped.
pub fn walk(keys: Res<ButtonInput<KeyCode>>, frames: Option<Res<DebugFrames>>, mut cursor: ResMut<Cursor>) {
    let Some(frames) = frames else { return };
    if frames.recording() {
        // Standing on a frame of a ring that is still filling means standing
        // on a different frame every moment, which is no use to anybody.
        cursor.0 = None;
        return;
    }
    let ring = frames.frames().frames();
    let (Some(first), Some(last)) = (ring.front().map(|f| f.index), ring.back().map(|f| f.index)) else { return };
    let step = i64::from(keys.just_pressed(KeyCode::ArrowRight)) - i64::from(keys.just_pressed(KeyCode::ArrowLeft));
    if step == 0 && cursor.0.is_some() {
        return;
    }
    let was = cursor.0.unwrap_or(last) as i64;
    cursor.0 = Some((was + step).clamp(first as i64, last as i64) as u64);
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy_debug_utils_core::frames::{Rules, judge};

    fn ring(count: u64) -> Frames {
        let mut frames = Frames::default();
        frames.set_display_ms(Some(8.33));
        let mut at = 0.0;
        for index in 0..count {
            let total = if index == 40 { 60.0 } else { 8.3 };
            at += f64::from(total) / 1000.0;
            frames.push(Frame {
                index,
                at,
                total,
                stages: Stages { main: total * 0.5, prepare: 1.0, render: 1.5, present: 0.6, ..Default::default() },
                ..Default::default()
            });
        }
        frames
    }

    /// The strip must draw something for every frame it holds, and must not
    /// write outside its own image: a panel that scribbles over memory is a
    /// worse bug than the one it was opened to find.
    #[test]
    fn the_strip_paints_inside_its_own_image() {
        let mut image = Image::new_fill(
            Extent3d { width: WIDE, height: HIGH, depth_or_array_layers: 1 },
            TextureDimension::D2,
            &[0, 0, 0, 0],
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::all(),
        );
        let frames = ring(120);
        let verdict = judge(&frames, &Rules::default());
        paint(&mut image, &frames, &verdict, Some(40));
        let pixels = image.data.as_ref().expect("the image has pixels");
        assert_eq!(pixels.len(), (WIDE * HIGH * 4) as usize);
        let drawn = pixels.chunks(4).filter(|pixel| pixel[3] > 0).count();
        assert!(drawn > (WIDE * HIGH / 20) as usize, "the strip drew almost nothing: {drawn} pixels");
    }

    /// An empty ring is the state a panel opens in: backing and nothing else,
    /// and above all no panic.
    #[test]
    fn an_empty_ring_draws_only_its_backing() {
        let mut image = Image::new_fill(
            Extent3d { width: WIDE, height: HIGH, depth_or_array_layers: 1 },
            TextureDimension::D2,
            &[0, 0, 0, 0],
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::all(),
        );
        let frames = Frames::default();
        let verdict = judge(&frames, &Rules::default());
        paint(&mut image, &frames, &verdict, None);
        let pixels = image.data.as_ref().expect("pixels");
        assert!(pixels.chunks(4).all(|pixel| pixel == [14, 16, 21, 215]), "an empty ring drew more than its backing");
    }

    /// The words must name the frame the keys stand on, in the language the
    /// panel speaks, and must say when the recording is stopped.
    #[test]
    fn the_words_follow_the_cursor_and_speak_the_set_language() {
        let frames = ring(120);
        let verdict = judge(&frames, &Rules::default());
        let russian = say(&frames, &verdict, Some(40), Lang::Ru, false);
        assert!(russian.contains("кадр 40"), "{russian}");
        assert!(russian.contains("логика"), "stage names must be translated too: {russian}");
        assert!(russian.contains("ЗАПИСЬ ОСТАНОВЛЕНА"), "{russian}");
        let english = say(&frames, &verdict, Some(40), Lang::En, true);
        assert!(english.contains("frame 40") && english.contains("main"), "{english}");
        assert!(!english.contains("STOPPED"), "{english}");
    }
}
