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
use bevy::text::FontSource;
use bevy_debug_utils_core::frames::{Frame, Frames, Lang, Stages, Verdict};

use crate::config::{DebugConfig, srgba};
use crate::metrics::DebugFrames;
use crate::source::DebugToolEntity;
use crate::state::DebugState;

/// How many frames the strip shows. Fewer and wider beats more and thinner:
/// a column two pixels across says nothing about what the frame was doing.
const SHOWN: usize = 170;
/// How wide a frame's column is on screen, in logical points. Below this the
/// colours of the parts cannot be told apart.
const COLUMN: f32 = 9.0;
/// How tall the strip is, in logical points.
const TALL: f32 = 120.0;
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

/// The panel's root, so it can live at the bottom of the window without the
/// observer's columns.
#[derive(Component)]
pub struct FramesPanel;

/// The size the image was made at, so it can be remade when the window
/// changes: a strip stretched by the layout is a strip nobody can read.
#[derive(Resource, Default)]
pub struct StripSize(pub (u32, u32));

/// The font the panel writes in. Default is the one Bevy ships, which has
/// Latin and nothing else.
#[derive(Resource, Default)]
pub struct PanelFont(pub Handle<Font>);

/// Loads the font named in the settings, once, by reading the file itself:
/// the path is a path on disk, not a name inside the game's assets folder,
/// because the tool is a guest in somebody else's game.
pub fn load_font(
    config: Res<DebugConfig>,
    // A headless app has no text assets; the tool must live there too.
    fonts: Option<ResMut<Assets<Font>>>,
    mut letters: ResMut<PanelFont>,
    mut tried: Local<bool>,
) {
    let Some(mut fonts) = fonts else { return };
    if *tried || config.view.font.is_empty() {
        if !*tried && config.view.lang() != Lang::En {
            bevy::log::warn_once!(
                "bevy_debug_utils: the panel is set to a language the built-in font cannot write. \
                 Point view.font at a font file that has its letters, or the panel will show boxes."
            );
        }
        *tried = true;
        return;
    }
    *tried = true;
    match std::fs::read(&config.view.font) {
        Ok(bytes) => letters.0 = fonts.add(Font::from_bytes(bytes)),
        Err(e) => warn!("bevy_debug_utils: cannot read the font {}: {e}", config.view.font),
    }
}

/// The words under the strip.
#[derive(Component)]
pub struct FramesWords;

/// Which frame the left-right keys are standing on. `None` is the newest.
#[derive(Resource, Default)]
pub struct Cursor(pub Option<u64>);

/// Builds the panel once, along the bottom of the window, and rebuilds its
/// image when the window changes size.
#[allow(clippy::too_many_arguments)]
pub fn build(
    mut commands: Commands,
    // A headless app has neither images nor a window; the tool lives there
    // too, drawing nothing and costing nothing.
    images: Option<ResMut<Assets<Image>>>,
    config: Res<DebugConfig>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    cameras: Query<Entity, With<Camera>>,
    targets: Query<&bevy::camera::RenderTarget>,
    ui: Option<Res<bevy::ui::UiScale>>,
    letters: Res<PanelFont>,
    mut size: ResMut<StripSize>,
    made: Query<&ImageNode, With<FramesStrip>>,
    roots: Query<Entity, With<FramesPanel>>,
) {
    let Some(mut images) = images else { return };
    // Points for the layout, pixels for the image: on a retina screen the two
    // differ by the scale, and drawing at point size would halve the detail.
    // A run with no window still draws the strip into whatever it renders to,
    // which is how the pictures for the documentation are taken.
    let (points, scale) = match windows.single() {
        Ok(window) => ((window.width().max(320.0) - 24.0).min(COLUMN * SHOWN as f32), window.scale_factor().max(1.0)),
        // No window: the game draws into an image, and the strip takes the
        // width of that image -- its points and its pixels are the same thing.
        Err(_) => {
            let wide = targets.iter().filter_map(|target| match target {
                bevy::camera::RenderTarget::Image(image) => images.get(&image.handle).map(|made| made.width() as f32),
                _ => None,
            });
            // The interface is laid out in points and drawn at `UiScale`
            // times that, so the strip asks for as many points as will fit
            // and for an image of the pixels they become.
            let scale = ui.map_or(1.0, |ui| ui.0.max(0.1));
            ((wide.fold(0.0f32, f32::max).max(960.0) / scale) - 24.0, scale)
        }
    };
    let want = ((points * scale) as u32, (TALL * scale) as u32);
    if !roots.is_empty() {
        if size.0 == want {
            return;
        }
        // The window changed size: make the strip again at the new one rather
        // than let the layout stretch an old image. Everything goes, roots and
        // all -- a panel rebuilt beside the old one is two panels, and then a
        // hundred, which is how this went wrong the first time.
        for node in &made {
            images.remove(&node.image);
        }
        for root in &roots {
            commands.entity(root).despawn();
        }
    }
    let image = images.add(Image::new_fill(
        Extent3d { width: want.0.max(16), height: want.1.max(16), depth_or_array_layers: 1 },
        TextureDimension::D2,
        &[0, 0, 0, 0],
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::all(),
    ));
    size.0 = want;
    let text = Color::srgb(config.colors.text[0], config.colors.text[1], config.colors.text[2]);
    let lang = config.view.lang();
    let font = TextFont {
        font_size: FontSize::Px(config.view.font_size),
        font: FontSource::Handle(letters.0.clone()),
        ..default()
    };
    let strip = commands
        .spawn((
            DebugToolEntity,
            FramesStrip,
            ImageNode::new(image),
            Node { width: Val::Px(points), height: Val::Px(TALL), ..default() },
        ))
        .id();
    let words = commands
        .spawn((
            DebugToolEntity,
            FramesWords,
            Text::new(""),
            font.clone(),
            TextColor(text),
            Node { margin: UiRect::top(Val::Px(3.0)), ..default() },
        ))
        .id();
    let legend = commands
        .spawn((DebugToolEntity, Node { column_gap: Val::Px(10.0), margin: UiRect::top(Val::Px(2.0)), ..default() }))
        .id();
    for (name, colour) in legend_of(lang) {
        let swatch = commands
            .spawn((
                DebugToolEntity,
                Node { width: Val::Px(9.0), height: Val::Px(9.0), margin: UiRect::top(Val::Px(3.0)), ..default() },
                BackgroundColor(Color::srgb_u8(colour[0], colour[1], colour[2])),
            ))
            .id();
        let label = commands.spawn((DebugToolEntity, Text::new(name), font.clone(), TextColor(text))).id();
        let pair = commands.spawn((DebugToolEntity, Node { column_gap: Val::Px(4.0), ..default() })).id();
        commands.entity(pair).add_children(&[swatch, label]);
        commands.entity(legend).add_child(pair);
    }
    // With no window, UI has no camera to go to and is drawn nowhere: a run
    // that renders into an image -- taking pictures, or a game on a virtual
    // screen -- has to be pointed at its camera by hand.
    let lonely_camera = windows.is_empty().then(|| cameras.iter().next()).flatten();
    let root = commands
        .spawn((
            DebugToolEntity,
            FramesPanel,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(12.0),
                bottom: Val::Px(12.0),
                flex_direction: FlexDirection::Column,
                padding: UiRect::axes(Val::Px(8.0), Val::Px(6.0)),
                display: Display::None,
                ..default()
            },
            BackgroundColor(srgba(config.colors.panel)),
            ZIndex(20),
        ))
        .id();
    if let Some(camera) = lonely_camera {
        commands.entity(root).insert(UiTargetCamera(camera));
    }
    commands.entity(root).add_children(&[strip, legend, words]);
}

/// What the colours of the strip mean, in the panel's language.
fn legend_of(lang: Lang) -> Vec<(String, [u8; 3])> {
    let mut out: Vec<(String, [u8; 3])> = Stages::default()
        .named()
        .iter()
        .take(6)
        .map(|(name, _)| (Stages::say(name, lang).to_string(), [0, 0, 0]))
        .collect();
    for (k, (_, colour)) in UP.iter().enumerate() {
        out[k].1 = *colour;
    }
    for (k, (_, colour)) in DOWN.iter().enumerate() {
        out[k + 3].1 = *colour;
    }
    out.push((
        match lang {
            Lang::En => "whole frame".into(),
            Lang::Ru => "длина кадра".into(),
        },
        WHOLE,
    ));
    out.push((
        match lang {
            Lang::En => "more than one step".into(),
            Lang::Ru => "больше шага экрана".into(),
        },
        LATE,
    ));
    out
}

/// Draws the strip and writes the words under it.
#[allow(clippy::too_many_arguments)]
pub fn update(
    state: Res<DebugState>,
    frames: Option<Res<DebugFrames>>,
    cursor: Res<Cursor>,
    config: Res<DebugConfig>,
    images: Option<ResMut<Assets<Image>>>,
    strips: Query<&ImageNode, With<FramesStrip>>,
    mut words: Query<&mut Text, With<FramesWords>>,
    mut panels: Query<&mut Node, With<FramesPanel>>,
    mut age: Local<u32>,
) {
    let (Some(frames), Some(mut images)) = (frames, images) else { return };
    // The strip has a key of its own and does not wait for the observer: a
    // stutter is hunted while playing, and a second camera changes the very
    // frame somebody came to look at.
    let show = state.frames;
    for mut node in &mut panels {
        let want = if show { Display::Flex } else { Display::None };
        if node.display != want {
            node.display = want;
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
    for node in &strips {
        if let Some(mut image) = images.get_mut(&node.image) {
            paint(&mut image, frames.frames(), &verdict, cursor.0);
        }
    }
    for mut text in &mut words {
        text.0 = say(frames.frames(), &verdict, cursor.0, lang, frames.recording());
    }
}

/// What the panel says, in four short lines at most: the run's numbers, the
/// frame the keys stand on, the last spike since the game settled, and how
/// the picture is holding up.
fn say(frames: &Frames, verdict: &Verdict, cursor: Option<u64>, lang: Lang, recording: bool) -> String {
    let ru = lang == Lang::Ru;
    // Not an em dash: the font Bevy ships has no glyph for it, and the panel
    // would show a box where the answer should be.
    let nothing = if ru { "не знаю" } else { "unknown" };
    // A hundred frames are needed before a worst hundredth means anything, and
    // "none" would read as "nothing went wrong" rather than "ask me later".
    let few = if ru { "мало кадров" } else { "too few frames" };
    let low = |ms: Option<f32>| match ms {
        Some(ms) => format!("{ms:.1} ({:.0} fps)", 1000.0 / ms),
        None => few.to_string(),
    };
    let stopped = match (recording, ru) {
        (true, _) => "",
        (false, true) => " | ЗАПИСЬ ОСТАНОВЛЕНА",
        (false, false) => " | RECORDING STOPPED",
    };
    let step = if verdict.pacing.display_known {
        format!("{:.2}", verdict.pacing.display_ms)
    } else if ru {
        "неизвестен".into()
    } else {
        "unknown".into()
    };
    let mut out = if ru {
        format!(
            "обычный {:.1} мс | худший 1 % {} | 0.1 % {} | шаг экрана {step}{stopped}\n",
            verdict.usual_ms,
            low(verdict.low_1),
            low(verdict.low_01)
        )
    } else {
        format!(
            "usual {:.1} ms | worst 1 % {} | 0.1 % {} | display step {step}{stopped}\n",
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
    }
    // The newest spike, not the worst of all time: the one from loading would
    // sit in this line for the rest of the run.
    match verdict.spikes.iter().max_by_key(|spike| spike.index) {
        Some(spike) => {
            let (who, grew) = match &spike.culprit {
                Some((name, grew)) => (Stages::say(name, lang).to_string(), format!("{grew:.1}")),
                None => ((if ru { "не знаю" } else { "unknown" }).to_string(), nothing.to_string()),
            };
            let whose = match (spike.culprit_frame, ru) {
                (Some(waited), true) => format!(" кадра {waited}, которого этот ждал"),
                (Some(waited), false) => format!(" of frame {waited}, which this one waited for"),
                (None, _) => String::new(),
            };
            out.push_str(&if ru {
                format!("рывок на кадре {}: {:.1} мс, вырос «{who}»{whose} на {grew} мс\n", spike.index, spike.total)
            } else {
                format!("spike on frame {}: {:.1} ms, {who}{whose} grew by {grew} ms\n", spike.index, spike.total)
            });
            if let Some(event) = spike.events.first() {
                out.push_str(&format!("    {}\n", event.what));
            }
        }
        None => {
            out.push_str(&verdict.headline(lang));
            out.push('\n');
        }
    }
    out.push_str(&verdict.pacing.headline(lang));
    out
}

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
/// whole length as a line over both. The image's own size decides how wide a
/// column is, so a bigger window means a wider column and not a stretched
/// picture.
fn paint(image: &mut Image, frames: &Frames, verdict: &Verdict, cursor: Option<u64>) {
    let (wide_px, high_px) = (image.width(), image.height());
    let Some(pixels) = image.data.as_mut() else { return };
    // A backing of its own: drawn straight over the scene, a strip of thin
    // bars on grass or snow cannot be read at all.
    for pixel in pixels.chunks_mut(4) {
        pixel.copy_from_slice(&[14, 16, 21, 215]);
    }
    let ring: Vec<&Frame> = frames.frames().iter().collect();
    if ring.is_empty() || wide_px == 0 || high_px == 0 {
        return;
    }
    let step = verdict.pacing.display_ms.max(0.1);
    let ceiling = step * CEILING_STEPS;
    let half = high_px as f32 / 2.0;
    let scale = half / ceiling;
    let shown = ring.len().min(SHOWN);
    let wide = (wide_px as f32 / shown as f32).max(1.0);
    let mut put = |x: u32, y: u32, colour: [u8; 3], strength: u8| {
        if x >= wide_px || y >= high_px {
            return;
        }
        let at = ((y * wide_px + x) * 4) as usize;
        if at + 3 < pixels.len() {
            pixels[at..at + 3].copy_from_slice(&colour);
            pixels[at + 3] = strength;
        }
    };
    // One display step and two: the lines a player feels.
    for steps in 1..=2 {
        let away = step * steps as f32 * scale;
        for x in 0..wide_px {
            put(x, (half - away) as u32, RULE, 170);
            put(x, (half + away) as u32, RULE, 170);
        }
    }
    let spiked: Vec<u64> = verdict.spikes.iter().map(|spike| spike.index).collect();
    for (k, frame) in ring.iter().skip(ring.len() - shown).enumerate() {
        let from = (k as f32 * wide) as u32;
        let to = (((k + 1) as f32 * wide) as u32).max(from + 1).min(wide_px);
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
                for y in [0, 1, 2, high_px - 3, high_px - 2, high_px - 1] {
                    put(x, y, LATE, 255);
                }
            }
        }
        // A spike keeps the colours of its parts and is framed instead:
        // filling it red would hide the one thing worth looking at.
        if spiked.contains(&frame.index) {
            for y in 0..high_px {
                put(from, y, SPIKE, 255);
                put(to.saturating_sub(1), y, SPIKE, 255);
            }
        }
        if cursor == Some(frame.index) {
            for y in 0..high_px {
                put(from, y, [250, 250, 120], 255);
                put(to.saturating_sub(1), y, [250, 250, 120], 255);
            }
        }
    }
}

/// Walks the ring with the arrow keys while the recording is stopped.
pub fn walk(
    // A headless app has no keyboard at all, and the tool must live there too.
    keys: Option<Res<ButtonInput<KeyCode>>>,
    frames: Option<Res<DebugFrames>>,
    mut cursor: ResMut<Cursor>,
) {
    let (Some(keys), Some(frames)) = (keys, frames) else { return };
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

    /// A strip the size the window would ask for at a thousand points wide.
    const TEST_WIDE: u32 = 1530;
    const TEST_HIGH: u32 = 240;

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
            Extent3d { width: TEST_WIDE, height: TEST_HIGH, depth_or_array_layers: 1 },
            TextureDimension::D2,
            &[0, 0, 0, 0],
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::all(),
        );
        let frames = ring(120);
        let verdict = judge(&frames, &Rules::default());
        paint(&mut image, &frames, &verdict, Some(40));
        let pixels = image.data.as_ref().expect("the image has pixels");
        assert_eq!(pixels.len(), (TEST_WIDE * TEST_HIGH * 4) as usize);
        let drawn = pixels.chunks(4).filter(|pixel| pixel[3] > 0).count();
        assert!(drawn > (TEST_WIDE * TEST_HIGH / 20) as usize, "the strip drew almost nothing: {drawn} pixels");
    }

    /// An empty ring is the state a panel opens in: backing and nothing else,
    /// and above all no panic.
    #[test]
    fn an_empty_ring_draws_only_its_backing() {
        let mut image = Image::new_fill(
            Extent3d { width: TEST_WIDE, height: TEST_HIGH, depth_or_array_layers: 1 },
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
