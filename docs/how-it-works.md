# How it works

For anyone changing the tool, or porting it to a new Bevy release.

## Two real views, one verdict

The game's camera is **not** switched off when you fly away. It stays where it
was and keeps rendering, at the full size of the window, into an image; that
image is the inset. The observer is a second camera that draws the window.

That is not decoration, it is the mechanism. Occlusion, level of detail and
thinning are decided from the size an object has in a particular view:

- `check_visibility_ranges` writes a per-view bitmask of what is in range
  (`bevy_camera/src/visibility/range.rs`);
- an occlusion pass reads the depth of **its own** view;
- a thinning rule compares against the size in points of **its own** frame.

Give the player's eye a small picture and every one of those answers changes.
Switch it off and Bevy skips it in the visibility pass altogether
(`bevy_camera/src/visibility/mod.rs`, the `is_active` check), so there is no
answer at all.

So: one window-sized image, and exactly one of the two cameras renders into it.
Swapping the frames swaps which. Both cameras render the whole scene, which is
why the frame time with the tool on is not the game's — the panel says so.

## Copying the list

`VisibleEntities` is the list a view will draw. One system copies it from the
parked eye to the observer, so the observer draws the player's choice, with the
level of detail and the distance culling already baked in.

It sits between two of Bevy's own sets:

```
VisibilitySystems::CheckVisibility          <- the list is filled here
    index_lods
    apply_overrides                         <- hide, solo, hold level N
    copy_visible                            <- the copy
VisibilitySystems::MarkNewlyHiddenEntitiesInvisible
    DebugSystems::Prepare                   <- cameras read, frame cleared
    DebugSystems::Collect                   <- sources push items
    DebugSystems::Resolve
    DebugSystems::Draw                      <- gizmos, UI
```

Before `CheckVisibility` the list is empty. After
`MarkNewlyHiddenEntitiesInvisible` an object that only the player can see has
already been marked invisible, and copying then would be too late.

## Which gizmos land in which frame

The verdict boxes and the view frustum go on `RenderLayers::layer(DEBUG_LAYER)`,
and the observer is given that layer on top of the player's. So they appear in
the observer's view and never inside the player's frame — the inset shows the
game's picture, not our notes on it.

The bones and the walkable zones are the other way round, on no layer filter at
all, so they appear in **both** frames. That is deliberate: a bone out of place
is out of place in the game too, and a fence you can only see from outside is
not much of a fence. The wireframe is a property of the mesh's own pipeline, so
it is in every view by construction.

Four gizmo groups, then: solid lines for what the player draws, dashed for what
it does not, one for bones, one for zones. A dashed box and a solid box must
never be confused for each other, and neither must a refused zone and an allowed
one — hence the cross on a refusal, which survives a greyscale print.

## Overrides without residue

"Hide", "solo" and "hold level N" never touch the game's own components. They
filter the lists the two cameras will draw, and for a held level they also set
`ViewVisibility` and push the wanted level into the list. Nothing to restore, and
a hundred toggles leave the world exactly the size it started — there is a test
for that.

The cost is that a light keeps its own list, so a hidden object still casts a
shadow. Written down in the README rather than hidden.

## Working out the levels of one object

Bevy has no "these three meshes are one object" marker. `VisibilityRange` is per
entity, and the convention in Bevy's own docs is that the levels are children of
one parent — but a scene with one `forest` entity over a thousand trees fits that
convention too, and reading it as one object with a thousand levels would make
"hold level 2" hide the whole forest.

So three things must hold for two meshes to be levels of one object:

1. the same parent, or both without one;
2. the same spot, within `SAME_SPOT` metres horizontally;
3. abutting distances: where one level ends, the next begins.

Sorting by parent, then by position, then by start distance puts the levels of
one object next to each other, so the cut is one linear pass rather than a square
of distance checks.

## Surviving the game

A debug tool that crashes a game is worse than the bug it was looking for.
Everything the tool does is idempotent and re-derived every frame, which is what
makes it survive a scene change, a camera that vanishes, a resized window and a
hundred toggles.

Four traps worth naming, each with a test in `tests/headless.rs`:

- **A headless app.** `MinimalPlugins`, a dedicated server or a game's own test
  has no keyboard and no image assets, and a system asking for a missing
  resource takes the program down. The `ready` run condition checks first and the
  tool simply never wakes up.
- **The parked camera stops drawing a window.** Of course it does — it is drawing
  into our image. A tool that re-picks "the camera that draws the window" every
  frame would hand the job to the hands view or the minimap on the next frame.
  The parked camera keeps it while it lives.
- **The window is resized.** The size of the player's frame comes from the game's
  *original* target, never from our own image, or a resize would never reach the
  parked eye again. The scale factor comes from there too: on a dense screen a
  frame at the wrong scale is a frame at the wrong logical size, and a game that
  lays out its HUD by logical size would be measured wrong.
- **The game paused itself.** Our pause remembers what the game's was, and gives
  it back.

## Three traps in Bevy's own code

Both cost a day each, both are invisible until a picture is wrong, and both will
need checking again on every Bevy release.

### Swapping a camera's target does not resize it

`camera_system` (`bevy_render/src/camera.rs`) recomputes a camera's target size
only when the camera is **added**, when the **window or the image** behind the
target changes, when the **projection** changes, or when the viewport changes.
Assigning a different `RenderTarget` to an existing camera is **not** on that
list.

Two things follow, and we were bitten by both:

- A camera born pointing at `Window(Primary)` in a run with no window never gets
  a target size at all, and a camera with no target size **never renders**. The
  picture is not wrong, it is absent — which looks exactly like a scene with
  nothing in it. So the observer is spawned with the target it will actually
  draw into.
- A camera whose target is swapped keeps the **old** target's size. Ours agreed
  by luck, because the image is window-sized; on a dense screen or a resize they
  would not. So every time the tool swaps a target it also touches that camera's
  `Projection`, which is on the list, and the size is recomputed.

### Shadows pick their level of detail from one eye

`ShadowLodOrigin` (`bevy_camera`) names the eye that chooses which level of
detail casts a shadow. Its default rule, spelled out in that type's own
documentation, is: an explicitly marked entity, else **a camera that renders to
a window**, else any camera.

Park the player's eye and the camera that renders to the window becomes the
observer — which is a hundred metres away, so every object with a
`VisibilityRange` falls out of range *for the shadow pass* and its shadow
vanishes from the player's frame. A forest keeps its trunk shadows, which have
no levels, and loses its crown shadows, which have. The frame stops being the
frame the game drew, which is the one thing this tool must never do.

So the parked camera is given `ShadowLodOrigin` while the tool is on, and it is
taken off again afterwards — unless the game had one of its own, in which case
we never touched it.

The example checks this rather than claiming it: `forest --shots` remembers the
game's own frame, then compares the parked eye's own target against it with the
observer far away, and fails the run if they differ.

### A shadow's level of detail is looked up with the wrong world's entity

`bevy_render/src/view/mod.rs` — 0.19.0 lines 1083–1096, 0.20.1 lines 1261–1275.
For a **directional**
light's shadow map, the position that decides which level of detail casts a
shadow is fetched like this:

```rust
match views.get(extracted_view.retained_view_entity.auxiliary_entity.entity()) {
    Ok((_, _, camera_view, _, _, _, _)) => camera_view.world_from_view.translation(),
    Err(_) => shadow_lod_origin.0,
}
```

`auxiliary_entity` is a `MainEntity` — an entity number from the **main** world.
`views` is a query over the **render** world. The two worlds number their
entities separately, so the lookup is a coincidence: when the number happens to
name a render-world view, that view's position is used, whoever it belongs to;
when it does not, the fallback is right.

The view it finds is rarely a camera. Every sun cascade of every camera is a
render-world view of its own, so a second camera brings four more. In the
`forest` example the observer's second cascade was given exactly the number of
the player's camera, and the levels of the player's shadows were then chosen from
where that cascade stands, 76 m away. Every object with a `VisibilityRange` that ends before that
fell out of range, and its shadow disappeared from the player's frame while the
object itself stayed. In a forest: trunk shadows remain, because trunks have no
levels, and crown shadows vanish.

The number from the snippet above goes to the GPU, `mesh_preprocess.wgsl:227` and
`mesh_functions.wgsl:149`. The CPU side reads the camera's own view
(`bevy_light/src/lib.rs:431`), which is why the CPU lists look right and the
picture does not.

**What the tool does about it** (`src/eye_ids.rs`). We cannot choose the numbers
Bevy hands out, but we can make sure this one never goes to a view: an empty
render-world entity of ours sits on it. An empty entity is not a view, so the
lookup misses, and the fallback is the eye marked `ShadowLodOrigin` — the parked
one. The seat is taken as soon as the player's camera is known, before the tool
is switched on, because later the number may already be in use; it costs one
empty entity. The same is done for the observer, so both frames cast shadows
from the levels the **player's** eye chose.

When the number is taken before we get to it, the game already draws that way
without the tool, and we leave it alone.

**Still true in Bevy 0.20.1, and measured, not assumed.** The lookup is at
`bevy_render-0.20.1/src/view/mod.rs:1261-1275`; the field became
`Option<MainEntity>` and nothing else changed — the number is still the main
world's and the query is still the render world's. Taking the workaround out and
running `forest --shots` on 0.20.1 gives:

```
forest-player-frame.png          matches the game's own frame
forest-game-again.png            matches the game's own frame
forest-player-frame-overhead.png the player's frame changed:
                                 3.33% of the channels differ by more than 2, worst 173
```

With the workaround in, all three match. Only the overhead case breaks, which is
what a collision of numbers looks like: the observer has to be the view whose
number lands on the player's camera, and from the side it was not.

`forest --shots` checks the result: the parked eye's own frame against the
game's, pixel by pixel, with the observer far to the side and straight above. It
fails the run if they differ, whatever the cause.

## Reading a mesh is fallible

`Mesh::indices` and `Mesh::count_vertices` **panic** when the mesh data has
already gone to the GPU (`asset_usage` without `MAIN_WORLD`):
`bevy_mesh/src/mesh.rs` calls `expect(MESH_EXTRACTED_ERROR)`. Every read of mesh
data goes through the `try_` form, and a failure is `unknown`, never zero.

## Porting to a new Bevy release

The parts that move between releases, in the order they are likely to:

1. the traps above: the `camera_system` condition, the `ShadowLodOrigin` rule
   and the shadow lookup in `prepare_view_uniforms` are the first things to
   re-read. Once Bevy fixes the lookup, `src/eye_ids.rs` can go;
2. the names in `bevy_camera::visibility` — `VisibleEntities`'s field type
   changed name between 0.19 and 0.20 (`TypeIdMap` -> `TypeIdHashMap`), which is why the copy clones the whole
   struct and never names that type;
3. the dev-tools shaders — `.wgsl` in 0.19, `.wesl` in 0.20;
4. UI components and their required components;
5. whatever `Projection` grows.

Keep the difference in one place, so a port is one evening.
