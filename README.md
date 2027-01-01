# bevy_debug_utils

Park the player's eye, fly away, and look at the frame the game really drew.

[Русская версия](README.ru.md)

A profiler tells you a frame was slow. This tells you **what the frame contained
and why**: which objects were drawn, which were culled and by which step, which
level of detail each one picked, and where the switch lines run. The game's
camera does not move and does not stop rendering while you look — that is the
whole trick, because occlusion, level of detail and thinning are all decided from
the size an object has *in the player's frame*. Fly the main camera up to a tree
and you have changed the answer you came to measure.

![The field, tinted by verdict](docs/pictures/forest-verdict.jpg)

Boxes are coloured by what happened to each object in the parked eye's frame; the
white outline is that eye's view frustum, near plane in its own colour. The inset
is the player's frame, live, at full size.

![The same field, tinted by level of detail](docs/pictures/forest-lod.jpg)

The same field by level of detail: the switch distances come out as rings you can
walk up to.

## Install

Behind a feature of your own, so the tool is in your development build and not
in the one you ship.

```toml
# Cargo.toml of your game
[dependencies]
bevy_debug_utils = { git = "https://github.com/MoloF/bevy-debug-utils", branch = "bevy-0.20", optional = true }

[features]
debug = ["dep:bevy_debug_utils"]
```

One file knows whether the tool is there; the rest of the game does not:

```rust
// src/debug.rs
use bevy::prelude::*;

#[cfg(feature = "debug")]
pub fn plugin(app: &mut App) {
    app.add_plugins(bevy_debug_utils::DebugUtilsPlugin::default());
}

#[cfg(not(feature = "debug"))]
pub fn plugin(_app: &mut App) {}

/// Run condition for your own input systems.
#[cfg(feature = "debug")]
pub use bevy_debug_utils::prelude::game_has_input;

/// Without the tool nobody takes the input away, so the game always has it.
#[cfg(not(feature = "debug"))]
pub fn game_has_input() -> bool {
    true
}
```

```rust
// src/main.rs
mod debug;

fn main() {
    let mut app = App::new();
    app.add_plugins(DefaultPlugins);
    debug::plugin(&mut app);                                    // after DefaultPlugins
    app.add_systems(Update, my_input.run_if(debug::game_has_input));
    app.run();
}
```

```sh
cargo run --features debug     # with the tool
cargo run                      # the build you ship: not a line of it is linked
```

Press **`` ` ``** (backquote, the key above Tab).

That is the whole installation. Everything else is optional.

**Why not `[dev-dependencies]`:** those are visible to tests, examples and
benches, not to `main.rs`. A game that put it there would not compile.

| Bevy | crate | branch | state |
|---|---|---|---|
| 0.19 | 0.1.x | `bevy-0.19` | ready |
| 0.20 | 0.2.x | `bevy-0.20` | ready |

`main` follows the newest release the tool supports; take a branch when you want
to stay on one Bevy version.

The tool follows Bevy release for release: a crate that spans two Bevy versions
breaks on the first difference in the render world, so there is a branch per
release instead and the difference is kept in one file.

## Keys

Only **`` ` ``** is read while the tool is off, so no key of ours can clash with your
game. Every key is set in `debug_utils.ron`.

| Key | What |
|---|---|
| `` ` `` | observer on and off (`F3` on macOS is Mission Control's, so it never reaches a window). The key left of `1` counts whichever it sends, `Backquote` or `IntlBackslash` |
| `Tab` | swap the big picture and the inset |
| `C` | tint: off, verdict, level, group |
| `B` | boxes on and off |
| `V` | the player's view frustum |
| `L` | legend |
| `G` | the numbers line |
| `H` | the key menu |
| `P` | pause game time (the observer keeps flying) |
| `X` | hide the selected object |
| `O` | draw only the selected object |
| `Space` | pick whatever the crosshair is on |
| `M` | wireframe: off, the selected object, everything |
| `N` | bones of a skinned mesh: off, the selected object, everything |
| `K` | where the player may walk |
| `F` | metrics: times, memory, counts, what is growing |
| `T` | the strip of frames: every frame stage by stage. Works with the observer **off** |
| `Y` | stop the strip on what is on screen; `←` `→` walk it frame by frame |
| `R` | write the frame report: JSON, Markdown and a Perfetto trace |
| `Z` | show everything again |
| `1`…`9` | hold the selected object at that level |
| `0` | let it float again |
| `W A S D` | fly |
| `Q` / `E` | down / up |
| wheel | speed |
| `Shift` | faster while held |

## What the colours mean

One object, one verdict: the first step that threw it out wins, so the colour
answers "what killed it", not "everything wrong with it".

| Verdict | Meaning |
|---|---|
| **drawn** | submitted to the GPU for the player's eye |
| **off screen** | outside the player's frustum |
| **occluded** | inside it, but behind other geometry |
| **too far** | dropped by a distance rule |
| **thinned** | still there, but reduced: fewer instances, fewer points, a stand-in |
| **hidden** | switched off by hand, by a layer, or by this tool |
| **unknown** | nobody could say — and we will not guess |

The colours differ in lightness as well as hue, so they stay apart under both
common kinds of colour blindness and in a greyscale print. All seven are set in
`debug_utils.ron`.

## Settings

`debug_utils.ron` next to the game, all of it optional:

```ron
(
    keys: (toggle: "Backquote", swap: "Tab", tint: "C"),
    colors: (
        drawn: (0.35, 0.70, 1.00),
        off_screen: (0.45, 0.25, 0.70),
        lods: [(0.20, 0.85, 0.45), (0.30, 0.65, 1.00), (0.95, 0.80, 0.20)],
    ),
    view: (inset_share: 0.28, max_boxes: 4096, show_culled: true),
    start: (frozen: false, tint: lod, help: true),
    fly: (speed: 12.0, fast: 6.0, sensitivity: 0.003),
)
```

Unknown fields are an error, and the error names the file, the line and the
column: a typo that silently did nothing would be worse than a message. Without
the file you get the defaults, which is what the examples run on.

## Cargo features

| Feature | Default | What it brings |
|---|---|---|
| `cameras` | yes | the observer, the parked eye, the inset, the built-in mesh source |
| `overlays` | yes | gizmos, tints, legend, numbers, key menu |
| `metrics` | yes | frame times, memory, counters, leak hunting, run reports, comparing two runs |
| `names` | yes | component type names, so the leak scan can say *what* is leaking |
| `all` | no | all of the above |

Still to come, and deliberately not declared as features yet: Bevy's own dev
tools on our keys, a depth and overdraw view, and the magnifier.

Nothing outside Bevy, `serde` and `ron` is pulled in by any of them. That is
deliberate: the crate builds on the day a Bevy release lands, with nothing new to
download.

## Your own game

### Which camera gets parked

By default, the active 3D camera with the highest `order` that draws a window.
Say so yourself when that guess is wrong:

```rust
commands.spawn((Camera3d::default(), DebugPlayerCamera, /* … */));
```

### Your own input

```rust
app.add_systems(Update, player_input.run_if(game_has_input));
```

Without it the player walks while you fly. `game_has_input` is true when the tool
is absent, so adding it costs a game nothing.

### Your own renderer

The tool knows nothing about meshes, splats, clusters or chunks. It shows
whatever a **source** pushes at it, and a source is an ordinary Bevy system:

```rust
fn my_source(mut frame: ResMut<DebugFrame>, cams: Res<DebugCameras>, mine: Res<MyRenderer>) {
    // The verdict belongs to the player's eye. Ours is parked; theirs is not.
    let Some(eye) = cams.judging() else { return };

    let mut s = frame.source("clusters", SourceCaps { verdict: true, lod: true, ..default() });
    s.stage("clusters", 4096, 1200);     // one step of your culling chain
    s.stage_blind("gpu depth", 1200);    // a step whose outcome stays on the GPU
    s.note("cluster triangle counts live on the GPU: unknown on purpose");

    for (index, cluster) in mine.clusters.iter().enumerate() {
        s.item(DebugItem {
            id: s.id(index as u64),
            name: format!("cluster {index}").into(),
            group: "clusters".into(),
            bounds: Some(Bounds::new(cluster.centre, cluster.half)),
            verdict: cluster.verdict,
            lod: Some(Lod::new(cluster.level, 4)),
            distance: Some(eye.translation.distance(cluster.centre)),
            ..default()          // everything you cannot measure stays unknown
        });
    }
}

app.add_debug_source("clusters", my_source);
```

`cargo run --example custom_source` is this, complete and running:

![Clusters from a source of your own, tinted by level](docs/pictures/custom-lod.jpg)

Two rules make a source honest: judge against `cams.judging()`, never against the
observer; and leave `None` where you cannot measure. The panel prints `unknown`,
which is the truth — a zero reads as good news.

### Your own metric

The system returns the reading; the tool files it next to the frame time, with
the same percentiles, graph and leak check.

```rust
app.add_debug_metric("splats.drawn", "count", |stats: Res<MyStats>| stats.drawn as f64);
```

### Your own layer

A system that draws while the tool is on, switched by its own key:

```rust
app.add_debug_layer("paths", KeyCode::KeyJ, draw_my_paths);
```

### Your own look

The observer copies Bevy's own look components — exposure, tone curve, fog,
colour grading — so its picture matches the game's. Add your own:

```rust
app.copy_to_observer::<MyPostProcessSettings>();
```

### Where the player may walk

For a game that fences the player in — a corridor game, a room, a level
boundary — the tool draws the fence, green for allowed and red with a cross for
refused, in both frames. It knows nothing about your walking rules; you push
zones and it draws them.

```rust
use bevy_debug_utils::zones::{DebugZone, DebugZones, Walkable, ZoneShape};

fn my_zones(mut zones: ResMut<DebugZones>, ground: Res<MyGround>) {
    let mut z = zones.source("ground");
    for cell in ground.cells() {
        z.zone(DebugZone {
            shape: ZoneShape::Cell { center: cell.centre, size: Vec2::splat(ground.step) },
            walkable: if cell.slope > 0.7 { Walkable::no("too steep") } else { Walkable::Yes },
            ..default()
        });
    }
    // Or a whole corridor in one line.
    z.walkable_box("corridor", Bounds::new(centre, half));
}

app.add_debug_zones("ground", my_zones);
```

![The walkable floor from above](docs/pictures/forest-zones.jpg)

Press **K**. Three shapes — a box, a floor polygon with a height, a grid cell —
and three answers: `Yes`, `Walkable::no("why")`, and `Unknown` for a place your
rules could not answer for, which is drawn grey and counted apart, because a
place nobody vouched for is not a place that is fine. A refusal carries its
reason in two or three words and you read it off the screen. Grid cells go into
one drawing that is rebuilt only when the cells change, so forty thousand of
them cost one draw; the cap is `view.max_zone_cells` and the numbers line says
when it bites.

### Grouping and ignoring

```rust
commands.spawn((Mesh3d(handle), DebugGroup("tree".into())));   // group in the panel
commands.spawn((Mesh3d(handle), DebugIgnore));                 // no verdict, no box
```

## Frame instrument: spikes, stutter and who took the time

Percentiles tell you that a run stutters. They never tell you *which* frame,
*what* it was doing, or whether the picture stuttered at all — thirty frames a
second look smooth when every frame takes one step of the screen, and two
hundred look torn when they do not.

Press **`T`** while you play. The observer stays off: a second camera changes
the very frame you came to look at.

![The strip while the game runs](docs/pictures/panel-playing.jpg)

The strip is one column a frame: the main thread above the middle, the render
thread below. They run at the same time, so they are never stacked into one
bar — the frame's whole length is the white line over both. Two rules across
the strip mark one display step and two.

Three faults are named apart, and never guessed:

- **Spike** (hitch): a frame far longer than its neighbours. Framed in red,
  with the colours of its parts kept — filling it red would hide the one thing
  worth looking at. The verdict names the stage that grew most and by how many
  milliseconds, and what the frame was doing.
- **Stutter** (frame pacing): frames that reach the screen after a different
  number of display steps. Marked in the same yellow as the line that reports
  them. With no window to ask, the step is unknown and pacing is **not judged
  at all** rather than invented.
- **Time the game did not spend**: either *the machine was late handing out
  cores* — a heartbeat thread that sleeps a millisecond at a time woke that
  late — or *our own thread waited* for something nobody timed, which its own
  processor clock shows. With neither reading the verdict is "unknown, not
  measured, N ms".

Press **`Y`** to stop on what you just saw and **`←` `→`** to walk the ring
frame by frame; the line under the strip reads out the frame you stand on.

![Stopped on a spike, the keys standing on it](docs/pictures/panel-stopped-on-spike.jpg)

A game that can ask the system when a frame really reached the screen says so,
and then pacing is measured rather than inferred:

```rust
// whenever the platform tells you a frame was presented
frames.presented(frame_index, frames.now_secs());
```

![Frames that reached the screen a step late](docs/pictures/panel-late-frames.jpg)

### Your own stages and events

```rust
use bevy_debug_utils::metrics::DebugFrames;

fn my_system(mut frames: ResMut<DebugFrames>) {
    frames.mark("terrain: bake chunks", ms);   // a stage of your own
    frames.event("shader compiled: water");    // something that happened
    frames.restart();                          // loading is over, start counting
}
```

A stage you timed yourself wins over the engine stage that contains it:
`terrain: bake chunks` says what to do, `main` only says where to look.

### The report

Written by the `R` key, when the game leaves, and alongside a soak report:
`frames-<time>.json`, `.md` and `.trace.json`. The trace opens in Perfetto by
dragging it in: one row per thread, one slice per stage. The Markdown holds a
table of spikes — which frame, how long, how much too long, where the time
went, what grew and by how much, what happened in that frame and in its
neighbours, and what other programs were taking from the machine at that
moment. That last column sits *beside* the spike and is never its cause.

Every spike is kept whole for the whole run, never averaged away; when the
store fills, the worst are kept rather than the first.

### What it costs

Measured, not asserted, by an example in this repository
(`cargo run --example cost -- on|off`): interleaved runs of the same scene came
back `p50 0.99 ms` with the instrument and `1.10 ms` without — the instrument
ahead, which only means its cost is **below what this bench can tell apart**.
Writing a report used to take 6.4 ms of the frame that asked for it, so the
key hands that to a thread: 0.13 ms. Switched off in the settings, nothing of
it is added to any schedule.

## Metrics, memory and leaks

The same tool, same keys, answering the other half of the question: not "what is
in the frame" but "is anything getting worse". Switched on by the `metrics`
feature, which is on by default.

![The metrics panel](docs/pictures/forest-metrics.jpg)

- **Frame time** p50 / p95 / p99 / worst, plus the main world, the render world
  and, where the adapter can time them, each GPU pass. For a frame-time *graph*
  switch on Bevy's own `FpsOverlayPlugin`, which already has one — we do not
  draw a second.
- **Memory**, as the operating system reports it — on macOS that includes GPU
  memory — with an estimate of texture and geometry bytes alongside.
- **Counters**: entities, entities per component, assets by kind, lights,
  meshes, triangles.
- **Is it a leak?** A Theil–Sen slope — the median of the slopes of every pair of
  readings — over the last part of a run, so one dropped reading or one 100 MB
  dip does not move the verdict. A least-squares line moves on all three, which
  is how the same build gets two different answers on two runs.
- **What is leaking?** The scan names the series, down to the component or asset
  kind behind it.
- **A watchdog**: no finished frame for a few seconds and the tool says so and
  captures a stack of the process.
- **A long run that judges itself**: budgets in a file, a report in JSON and
  Markdown, and a non-zero exit code when a budget is breached — exit 1 for a
  breach, exit 2 when a budget asked for a reading this machine could not take,
  because a run that cannot vouch for itself is not a passing run.

```
VERDICT fail
frame            p50  9.1  p95 14.2  p99 31.8  worst 184.0 ms   budget p99 16.6  BREACH
memory.process   last 1842.0 MB   trend +11.4 MB/min            budget 8.0 MB/min  BREACH
entities.component.PointLight   last 4102   trend +61.0 /min    LEAK (firm)
gpu.total        unknown — most Apple GPUs cannot time the main passes; see docs/metrics.md
```

Every number, what it means and what it cannot tell you: **[docs/metrics.md](docs/metrics.md)**.
Read the last column of that table first — a metric whose limits you do not know
is worse than no metric, because you will act on it.

## Examples

```sh
cargo run --example minimal         # the whole tool on a cube
cargo run --example forest          # 196 trees, three levels each, a wall, a skinned banner
cargo run --example custom_source   # your own renderer in twenty lines
```

Each takes `--shots <dir>`: no window, a picture of every mode, then exit. That
is how the pictures above are made — and how the tool's one promise is checked
rather than claimed. The forest run remembers the frame the game draws with no
tool at all, then flies the observer a hundred metres away and compares the
parked eye's **own** frame against it, pixel by pixel. If they differ by more
than a rounding step the run fails with a non-zero exit code, and it fails again
if the window does not come back as it was when the tool is switched off.

## Limitations

Written down rather than hidden, because a debug tool that lies is worse than
none.

- **Occlusion for ordinary Bevy meshes.** Bevy's CPU culling has no occlusion
  step, so a mesh behind a wall comes back `unknown`, not `occluded`. A renderer
  with its own depth pass reports it through its own source.
- **GPU culling.** A mesh with `NoCpuCulling` is decided on the GPU, which does
  not report back. Its verdict is `unknown`, and the panel says so.
- **Shadows of hidden objects.** "Hide" and "solo" work on the lists the two
  cameras will draw, which is what makes them leave nothing behind — but a light
  has its own list, so a hidden object still casts its shadow.
- **Frame time while flying.** The scene is drawn twice, once per eye, so the
  frame time you see with the tool on is not the game's. Switch it off to
  measure, or read the player's own numbers in the panel.
- **The game's own UI.** While the eye is parked, a UI root with no explicit
  `UiTargetCamera` follows whichever camera draws the window, which is the
  observer — so your HUD appears over the observer's view rather than inside the
  inset. Add `UiTargetCamera` to your HUD root if you want it in the player's
  frame.
- **Fade between levels.** `VisibilityRange` dithers across a margin, and the
  phase of that dither is per view, so the observer's fade can differ from the
  player's. Visible only on the switch line itself.
- **Levels of one object.** Bevy has no "these three meshes are one object"
  marker, so the tool works it out: same parent, same spot, abutting distances.
  A scene that spreads one object's levels across the map will be read as
  several objects.
- **Not here on purpose:** editing components and resources (that is
  `bevy-inspector-egui`, and Bevy 0.20 has an inspector of its own), a system
  timing tree (Tracy: `--features bevy/trace_tracy`), a draw-call breakdown
  (RenderDoc), frame record and replay, metrics over the network, WebGL.

## How it works

Two cameras, one verdict; where the tool's systems sit in Bevy's schedule; how
the levels of one object are told apart from its neighbour's; and the four traps
that could take a game down with the tool: **[docs/how-it-works.md](docs/how-it-works.md)**.
Read it before changing the tool or porting it to a new Bevy release.

## Licence

`MIT OR Apache-2.0`, as Bevy itself. Contributions are accepted under the same
terms.
