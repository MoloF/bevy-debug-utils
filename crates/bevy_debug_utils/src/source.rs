//! The data contract between the tool and whatever draws your game.
//!
//! The tool knows nothing about your renderer. Everything it shows arrives
//! through the types in this file. Data is **pushed**: a source is an ordinary
//! Bevy system that writes into [`DebugFrame`] once per frame.
//!
//! ```ignore
//! use bevy::prelude::*;
//! use bevy_debug_utils::prelude::*;
//!
//! fn my_source(mut frame: ResMut<DebugFrame>, cams: Res<DebugCameras>) {
//!     let Some(eye) = cams.judging() else { return };
//!     let mut s = frame.source("clusters", SourceCaps { verdict: true, lod: true, ..default() });
//!     s.stage("frustum", 4096, 1200);
//!     s.item(DebugItem {
//!         id: s.id(7),
//!         name: "cluster 7".into(),
//!         verdict: Verdict::Drawn,
//!         distance: Some(eye.translation.distance(Vec3::ZERO)),
//!         ..default()
//!     });
//! }
//!
//! app.add_debug_source("clusters", my_source);
//! ```
//!
//! Rules of the contract:
//!
//! * **Numbers are honest.** What you cannot measure is `None`, never zero and
//!   never a guess. The panels print `unknown` for `None`.
//! * **The verdict belongs to the player's eye**, not to the observer. Read the
//!   eye to judge from with [`DebugCameras::judging`]; while the tool is frozen
//!   that is the parked player camera.
//! * **Sources are cheap when the tool is off.** They only run while
//!   [`DebugFrame::wanted`] is true.

use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use std::borrow::Cow;

/// Why an item looks the way it does in the player's frame.
///
/// One item, one verdict: the first step that threw it out wins, so the colour
/// answers "what killed it", not "everything wrong with it".
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Verdict {
    /// Submitted to the GPU for the player's eye.
    Drawn,
    /// Outside the player's view frustum: behind, beside or past the far plane
    /// by the frustum test itself.
    OffScreen,
    /// Inside the frustum but hidden behind other geometry (depth / occlusion
    /// culling). Most renderers cannot answer this; say [`Verdict::Unknown`]
    /// rather than guessing.
    Occluded,
    /// Dropped by a distance rule — `VisibilityRange`, a draw distance, a fade.
    TooFar,
    /// Still there, but reduced: fewer instances, fewer points, a stand-in
    /// billboard. Thinning is a *weaker* statement than [`Verdict::TooFar`].
    Thinned,
    /// Switched off by hand: `Visibility::Hidden`, a layer mask, or the tool's
    /// own "hide" / "solo" buttons.
    Hidden,
    /// Nobody could say. The default, and the only correct answer when the
    /// renderer keeps the decision on the GPU.
    #[default]
    Unknown,
}

impl Verdict {
    /// Every verdict, in legend order.
    pub const ALL: [Verdict; 7] = [
        Verdict::Drawn,
        Verdict::OffScreen,
        Verdict::Occluded,
        Verdict::TooFar,
        Verdict::Thinned,
        Verdict::Hidden,
        Verdict::Unknown,
    ];

    /// Short name for the legend and the `.ron` file.
    pub const fn key(self) -> &'static str {
        match self {
            Verdict::Drawn => "drawn",
            Verdict::OffScreen => "off_screen",
            Verdict::Occluded => "occluded",
            Verdict::TooFar => "too_far",
            Verdict::Thinned => "thinned",
            Verdict::Hidden => "hidden",
            Verdict::Unknown => "unknown",
        }
    }

    /// Does the player actually see this item?
    pub const fn visible(self) -> bool {
        matches!(self, Verdict::Drawn | Verdict::Thinned)
    }
}

/// Which level of detail the player's eye picked, and how many there are.
///
/// `level` is zero for the most detailed one, as every engine counts them.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Lod {
    /// Chosen level, `0` = finest.
    pub level: u8,
    /// How many levels this item has. `1` means "no levels".
    pub of: u8,
}

impl Lod {
    /// A level out of a known count.
    pub const fn new(level: u8, of: u8) -> Self {
        Self { level, of }
    }
}

/// A world-space axis-aligned box around an item.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Bounds {
    /// Centre in world space.
    pub center: Vec3,
    /// Half the size along each world axis. Never negative.
    pub half: Vec3,
}

impl Bounds {
    /// A box from its centre and half-size.
    pub const fn new(center: Vec3, half: Vec3) -> Self {
        Self { center, half }
    }

    /// A box around a single point.
    pub const fn point(center: Vec3) -> Self {
        Self { center, half: Vec3::ZERO }
    }

    /// The eight corners, for drawing and for screen-size maths.
    pub fn corners(&self) -> [Vec3; 8] {
        let (c, h) = (self.center, self.half);
        [
            c + Vec3::new(-h.x, -h.y, -h.z),
            c + Vec3::new(h.x, -h.y, -h.z),
            c + Vec3::new(-h.x, h.y, -h.z),
            c + Vec3::new(h.x, h.y, -h.z),
            c + Vec3::new(-h.x, -h.y, h.z),
            c + Vec3::new(h.x, -h.y, h.z),
            c + Vec3::new(-h.x, h.y, h.z),
            c + Vec3::new(h.x, h.y, h.z),
        ]
    }
}

/// Which source an item came from. Handed out by [`DebugFrame::source`].
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct SourceId(pub u16);

/// A stable name for one item, used by selection, "hide", "solo" and "hold".
///
/// It must stay the same from frame to frame, or the buttons will point at a
/// different thing next frame.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ItemId {
    /// A Bevy entity. The built-in mesh source uses this.
    Entity(Entity),
    /// Anything that is not an entity: a cluster, a chunk, a batch, a tile.
    /// Build it with [`SourceReport::id`] so two sources cannot collide.
    Foreign {
        /// Who reported it.
        source: SourceId,
        /// The source's own number for the item.
        index: u64,
    },
}

impl ItemId {
    /// The entity, when the item is one.
    pub const fn entity(self) -> Option<Entity> {
        match self {
            ItemId::Entity(e) => Some(e),
            ItemId::Foreign { .. } => None,
        }
    }
}

/// One thing the player's eye had an opinion about.
///
/// Fill in what you know and leave the rest `None`: every `None` is printed as
/// `unknown`, which is the truth, unlike a zero.
#[derive(Clone, Debug)]
pub struct DebugItem {
    /// Stable identity. See [`ItemId`].
    pub id: ItemId,
    /// What to call it in the list and the panel.
    pub name: Cow<'static, str>,
    /// Free-form group for filtering and the per-group summary: `"tree"`,
    /// `"rock"`, `"ui"`. Empty means "ungrouped".
    pub group: Cow<'static, str>,
    /// Where it is, for gizmos and for the distance read-out.
    pub bounds: Option<Bounds>,
    /// What the player's eye decided.
    pub verdict: Verdict,
    /// Which level that eye picked.
    pub lod: Option<Lod>,
    /// Distance from the judging eye, in world units.
    pub distance: Option<f32>,
    /// How big it is in the player's frame, in logical points — the number the
    /// level and the thinning rules actually look at.
    pub screen_points: Option<f32>,
    /// Triangles submitted for the chosen level.
    pub triangles: Option<u32>,
    /// Vertices submitted for the chosen level.
    pub vertices: Option<u32>,
    /// Bytes of memory the item is responsible for, GPU included when known.
    pub bytes: Option<u64>,
}

impl Default for DebugItem {
    fn default() -> Self {
        Self {
            id: ItemId::Foreign { source: SourceId(u16::MAX), index: 0 },
            name: Cow::Borrowed(""),
            group: Cow::Borrowed(""),
            bounds: None,
            verdict: Verdict::Unknown,
            lod: None,
            distance: None,
            screen_points: None,
            triangles: None,
            vertices: None,
            bytes: None,
        }
    }
}

/// One step of a culling chain: how many went in, how many came out.
#[derive(Clone, Debug)]
pub struct CullStage {
    /// What the step is called, in the order the renderer runs it.
    pub name: Cow<'static, str>,
    /// Items handed to the step.
    pub considered: u64,
    /// Items that survived it. `None` when the step runs on the GPU and does
    /// not report back.
    pub passed: Option<u64>,
}

/// What a source can honestly answer. The panels grey out the rest and say why,
/// instead of showing a zero.
///
/// Build one with struct update syntax:
/// `SourceCaps { verdict: true, lod: true, ..default() }`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct SourceCaps {
    /// Reports a real [`Verdict`], not just `Unknown`.
    pub verdict: bool,
    /// Reports [`Lod`].
    pub lod: bool,
    /// Can tell [`Verdict::Occluded`] from [`Verdict::Drawn`].
    pub occlusion: bool,
    /// Fills in [`DebugItem::screen_points`].
    pub screen_size: bool,
    /// Fills in triangle and vertex counts.
    pub geometry: bool,
    /// Fills in [`DebugItem::bytes`].
    pub memory: bool,
    /// Obeys [`DebugOverrides`]: hide, solo and hold actually do something.
    pub overrides: bool,
}

impl SourceCaps {
    /// Everything: only claim this if it is true.
    pub const EVERYTHING: Self = Self {
        verdict: true,
        lod: true,
        occlusion: true,
        screen_size: true,
        geometry: true,
        memory: true,
        overrides: true,
    };

    /// Add another source's claims to this one.
    pub fn merge(&mut self, other: Self) {
        self.verdict |= other.verdict;
        self.lod |= other.lod;
        self.occlusion |= other.occlusion;
        self.screen_size |= other.screen_size;
        self.geometry |= other.geometry;
        self.memory |= other.memory;
        self.overrides |= other.overrides;
    }
}

/// What one source reported this frame.
#[derive(Clone, Debug)]
pub struct SourceInfo {
    /// The name given to `add_debug_source`.
    pub name: Cow<'static, str>,
    /// What it can answer.
    pub caps: SourceCaps,
    /// Items it pushed this frame.
    pub items: usize,
    /// Its culling chain, in order.
    pub stages: Vec<CullStage>,
    /// A line for the panel: a limitation, a warning, why something is
    /// `unknown`. Keep it short.
    pub note: Option<Cow<'static, str>>,
}

/// Everything the sources said this frame.
///
/// Cleared once per frame in [`DebugSystems::Prepare`], filled in
/// [`DebugSystems::Collect`], read from [`DebugSystems::Resolve`] onwards.
#[derive(Resource, Default, Debug)]
pub struct DebugFrame {
    /// Every item, from every source, in the order they were pushed.
    pub items: Vec<DebugItem>,
    /// One entry per source that spoke this frame.
    pub sources: Vec<SourceInfo>,
    /// Whether the tool wants data at all. Sources are already gated on this by
    /// `add_debug_source`; check it yourself only in a hand-written system.
    pub wanted: bool,
}

impl DebugFrame {
    /// Start reporting as `name`. Call it once per frame per source; calling it
    /// twice with the same name keeps adding to the same entry.
    pub fn source(&mut self, name: impl Into<Cow<'static, str>>, caps: SourceCaps) -> SourceReport<'_> {
        let name = name.into();
        let at = match self.sources.iter().position(|s| s.name == name) {
            Some(at) => at,
            None => {
                self.sources.push(SourceInfo { name, caps, items: 0, stages: Vec::new(), note: None });
                self.sources.len() - 1
            }
        };
        self.sources[at].caps.merge(caps);
        SourceReport { frame: self, at }
    }

    /// Find an item by its id. Linear; fine for a panel, not for a loop.
    pub fn find(&self, id: ItemId) -> Option<&DebugItem> {
        self.items.iter().find(|i| i.id == id)
    }

    /// How many items got each verdict.
    pub fn tally(&self) -> [usize; 7] {
        let mut out = [0usize; 7];
        for item in &self.items {
            let at = Verdict::ALL.iter().position(|v| *v == item.verdict).unwrap_or(6);
            out[at] += 1;
        }
        out
    }

    /// Empty the frame, keeping the allocations.
    pub fn clear(&mut self) {
        self.items.clear();
        self.sources.clear();
    }
}

/// A source's handle on the frame. Get it from [`DebugFrame::source`].
pub struct SourceReport<'a> {
    frame: &'a mut DebugFrame,
    at: usize,
}

impl SourceReport<'_> {
    /// This source's id, for [`ItemId::Foreign`].
    pub fn source_id(&self) -> SourceId {
        SourceId(self.at as u16)
    }

    /// An id for one of this source's own, non-entity items.
    pub fn id(&self, index: u64) -> ItemId {
        ItemId::Foreign { source: self.source_id(), index }
    }

    /// Push one item.
    pub fn item(&mut self, item: DebugItem) {
        self.frame.items.push(item);
        self.frame.sources[self.at].items += 1;
    }

    /// Push many at once.
    pub fn items(&mut self, items: impl IntoIterator<Item = DebugItem>) {
        for item in items {
            self.item(item);
        }
    }

    /// Record one step of the culling chain. Order of calls is order of steps.
    pub fn stage(&mut self, name: impl Into<Cow<'static, str>>, considered: u64, passed: u64) {
        self.frame.sources[self.at].stages.push(CullStage { name: name.into(), considered, passed: Some(passed) });
    }

    /// A step whose outcome stays on the GPU: honest `unknown` instead of zero.
    pub fn stage_blind(&mut self, name: impl Into<Cow<'static, str>>, considered: u64) {
        self.frame.sources[self.at].stages.push(CullStage { name: name.into(), considered, passed: None });
    }

    /// A line for the panel: a limitation, or why a column is `unknown`.
    pub fn note(&mut self, note: impl Into<Cow<'static, str>>) {
        self.frame.sources[self.at].note = Some(note.into());
    }
}

/// A camera as the tool sees it: enough to judge an item without touching the
/// ECS, and the same numbers for a frozen eye as for a live one.
#[derive(Clone, Debug)]
pub struct ViewInfo {
    /// The camera entity, if you need to go back to the ECS.
    pub entity: Entity,
    /// Where the eye is, in world space.
    pub translation: Vec3,
    /// Which way it looks. Bevy cameras look down `-Z`.
    pub rotation: Quat,
    /// Vertical field of view in radians, for a perspective camera.
    pub fov_y: Option<f32>,
    /// Near plane.
    pub near: f32,
    /// Far plane, when the projection has one.
    pub far: Option<f32>,
    /// Size of the image this eye renders into, in physical pixels.
    pub pixels: UVec2,
    /// Scale between physical pixels and logical points of that image.
    pub scale: f32,
    /// `clip_from_world`: project a world point with it, then divide by `w`.
    pub clip_from_world: Mat4,
}

impl ViewInfo {
    /// Where a world point lands in this view, in logical points from the top
    /// left, plus its distance along the view axis. `None` when it is behind
    /// the eye.
    pub fn project(&self, world: Vec3) -> Option<(Vec2, f32)> {
        let clip = self.clip_from_world * world.extend(1.0);
        if clip.w <= f32::EPSILON {
            return None;
        }
        let ndc = clip.truncate() / clip.w;
        let size = self.pixels.as_vec2() / self.scale.max(f32::EPSILON);
        let point = Vec2::new((ndc.x + 1.0) * 0.5 * size.x, (1.0 - ndc.y) * 0.5 * size.y);
        Some((point, clip.w))
    }

    /// How wide a box looks in this view, in logical points: the longest side
    /// of the rectangle its corners project into. `None` when it is behind the
    /// eye. This is the number LOD and thinning rules compare against.
    pub fn screen_points(&self, bounds: &Bounds) -> Option<f32> {
        let (mut lo, mut hi) = (Vec2::MAX, Vec2::MIN);
        let mut any = false;
        for corner in bounds.corners() {
            if let Some((p, _)) = self.project(corner) {
                lo = lo.min(p);
                hi = hi.max(p);
                any = true;
            }
        }
        any.then(|| (hi - lo).max_element())
    }
}

/// Who is who, and whether the player's eye is parked.
///
/// The tool keeps this up to date every frame; sources and panels read it.
#[derive(Resource, Default, Debug)]
pub struct DebugCameras {
    /// The game's own camera — the one whose verdict we want. `None` when the
    /// game has no camera at all, which the tool must survive.
    pub player: Option<ViewInfo>,
    /// The tool's free-flying camera. `None` while the tool is off.
    pub observer: Option<ViewInfo>,
    /// True once the toggle key has parked the player's eye and handed input to the
    /// observer. The player's eye keeps rendering: that is what makes the
    /// occlusion verdict real.
    pub frozen: bool,
    /// True when the player's frame is the big one and the observer sits in the
    /// inset — the two swap with one key.
    pub swapped: bool,
}

impl DebugCameras {
    /// The eye whose verdict the tool reports: the player's when there is one,
    /// otherwise nothing. Judge against this, never against the observer.
    pub fn judging(&self) -> Option<&ViewInfo> {
        self.player.as_ref()
    }

    /// The eye the big picture is drawn from.
    pub fn drawing(&self) -> Option<&ViewInfo> {
        if self.swapped || !self.frozen { self.player.as_ref() } else { self.observer.as_ref() }
    }
}

/// How the big picture is tinted.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Tint {
    /// No tint: the scene as it is.
    #[default]
    Off,
    /// One colour per [`Verdict`].
    Verdict,
    /// One colour per [`Lod::level`], so the switch line is a visible edge.
    Lod,
    /// One colour per [`DebugItem::group`].
    Group,
}

impl Tint {
    /// Every tint, in the order the key cycles them.
    pub const ALL: [Tint; 4] = [Tint::Off, Tint::Verdict, Tint::Lod, Tint::Group];

    /// Name for the HUD and the `.ron` file.
    pub const fn key(self) -> &'static str {
        match self {
            Tint::Off => "off",
            Tint::Verdict => "verdict",
            Tint::Lod => "lod",
            Tint::Group => "group",
        }
    }

    /// The next tint in the cycle.
    pub fn next(self) -> Self {
        let at = Self::ALL.iter().position(|t| *t == self).unwrap_or(0);
        Self::ALL[(at + 1) % Self::ALL.len()]
    }
}

/// What the tool is asking the sources to do differently.
///
/// A source that declares [`SourceCaps::OVERRIDES`] must obey these; the
/// built-in mesh source does. A source that cannot is still listed, and the
/// panel says the buttons will not bite.
#[derive(Resource, Default, Debug)]
pub struct DebugOverrides {
    /// Items you switched off by hand.
    pub hidden: HashSet<ItemId>,
    /// When set, only this item is drawn — "solo".
    pub solo: Option<ItemId>,
    /// Items pinned to one level of detail, whatever the distance says.
    pub hold: HashMap<ItemId, u8>,
    /// Pin *every* item to this level. Set by the "hold level N" key.
    pub hold_all: Option<u8>,
}

impl DebugOverrides {
    /// Should this item be drawn at all?
    pub fn allows(&self, id: ItemId) -> bool {
        if let Some(solo) = self.solo {
            return solo == id;
        }
        !self.hidden.contains(&id)
    }

    /// The level this item is pinned to, if any.
    pub fn held(&self, id: ItemId) -> Option<u8> {
        self.hold.get(&id).copied().or(self.hold_all)
    }

    /// Nothing is overridden: the fast path, and what "show everything" leaves
    /// behind.
    pub fn is_clear(&self) -> bool {
        self.hidden.is_empty() && self.solo.is_none() && self.hold.is_empty() && self.hold_all.is_none()
    }

    /// Undo every override.
    pub fn clear(&mut self) {
        self.hidden.clear();
        self.solo = None;
        self.hold.clear();
        self.hold_all = None;
    }
}

/// Put on every entity the tool itself spawns: the observer camera, the panels,
/// the text in them, the drawings it keeps.
///
/// It is what lets the metrics tell the game's entities from the tool's. An
/// instrument that measures itself and says nothing about it is worse than no
/// instrument: our own panel text would show up as the game's components, and
/// a panel that grows as it fills would read as a leak in the game.
#[derive(Component, Debug, Default, Clone, Copy)]
pub struct DebugToolEntity;

/// Where a debug system runs inside `PostUpdate`.
///
/// Bevy has already decided what is visible by the time `Prepare` runs: the
/// whole chain sits after `VisibilitySystems::CheckVisibility`.
#[derive(SystemSet, Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum DebugSystems {
    /// Cameras are read into [`DebugCameras`] and [`DebugFrame`] is emptied.
    Prepare,
    /// Sources push items, stages and notes. Added by `add_debug_source`.
    Collect,
    /// The tool applies overrides, sorts, selects and counts.
    Resolve,
    /// Gizmos, tints, HUD and panels.
    Draw,
}

/// Run condition: true while the tool wants data.
///
/// `add_debug_source` already wraps your system in it.
pub fn debug_wanted(frame: Option<Res<DebugFrame>>) -> bool {
    frame.is_some_and(|f| f.wanted)
}
