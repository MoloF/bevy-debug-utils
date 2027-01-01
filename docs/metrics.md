# Metrics

Every number the tool collects, what it means, and what it cannot tell you.
Read the last column first: a metric whose limits you do not know is worse
than no metric, because you will act on it.

Switch the whole thing on with the `metrics` cargo feature (on by default) and
read it through the `DebugMetrics` resource. Switch it off with
`MetricsSettings { enabled: false }` and nothing is inserted and no system
runs — there is no "cheap when disabled", there is nothing.

```rust
app.insert_resource(MetricsSettings::default());   // or load a .ron
app.add_plugins(DebugUtilsPlugin::default());
```

## Reading them

```rust
fn panel(metrics: Res<DebugMetrics>) {
    for track in metrics.tracks() {
        track.name();                 // "frame", "memory.process", ...
        track.unit();                 // "ms", "MB", "count"
        track.group();                // Time | Memory | Counts | Custom
        track.known();                // false -> show a dash, never a zero
        track.latest();               // last reading
        track.stats();                // p50 / p95 / p99 / worst / best / mean
        track.recent().iter();        // fine ring, for the graph
        track.history().iter();       // one reading a second, for the trend
        track.slope_per_min(1.0 / 3.0);
    }
    for leak in metrics.leaks() {
        println!("{}", leak.summary());
    }
}
```

Two rings, because the questions differ. *How is the frame doing now* wants
every frame of the last few seconds; *is memory climbing* wants the whole run,
and keeping every frame of a five-minute run only to sort it would cost more
than the leak you are hunting.

## The metrics

| Name | Unit | What it is | What it is not |
|---|---|---|---|
| `frame` | ms | Wall clock from one frame to the next, as the player feels it. | Not the sum of the CPU numbers below. With pipelined rendering the two worlds overlap. |
| `cpu.main` | ms | The main world's schedules, `First` through the end of `Last`. Measured after the metrics themselves, so the tool's own cost is inside it. | Not extract, not the render world, not the GPU. |
| `cpu.render` | ms | The render world's `Render` schedule, end to end. | Unknown with no renderer. Not GPU time: this is the thread that records commands. |
| `gpu.total` | ms | Every timed pass added up. | Unknown unless **every** pass could be timed — see below; on most Apple GPUs that is never. Passes can overlap on some hardware, so even then it is an upper bound rather than the frame's GPU time. |
| `gpu.pass.<name>` | ms | One render pass on the GPU. Every pass Bevy instruments, plus any of yours that uses `RenderContext::diagnostic_recorder`. | A pass that is not instrumented, or that the adapter cannot time, does not appear at all. Absence is not zero. On most Apple GPUs there are no such rows unless you ask — see below. |
| `memory.process` | MB | What the operating system says this process holds. Per system, below. | Not what your game allocated. Not comparable across operating systems. |
| `memory.gpu_estimate` | MB | Texture and geometry bytes added up from the loaded assets. | An **estimate**, and the report says so. Misses render targets, uniform and storage buffers, padding and driver overhead. Counts an asset whether or not it was uploaded. |
| `entities` | count | Entities alive in the main world. | Render-world entities are not counted. |
| `entities.component.<Name>` | count | Entities carrying one component. This is what names a leak. | Only components above `component_floor_entities`, and at most `most_component_tracks` of them — first come, by count at first sight. Needs the `names` feature (see below). |
| `assets.<kind>` | count | Assets loaded of one kind: `mesh`, `image`, `material`. | Only the kinds this crate's Bevy features guarantee. A handle count, not bytes. |
| `lights` | count | Point, spot and directional lights. | Not how many actually reach a shadow pass. |
| `meshes` | count | Entities with a `Mesh3d`. | Not draw calls: batching and culling happen later. |
| `triangles` | count | Triangles in those meshes, instances included. | What the scene holds, not what was drawn. Unknown without an `Assets<Mesh>`. |
| your own | yours | `app.add_debug_metric("name", "unit", system)`, where `system` returns `f64`. | Runs once a frame, like everything else: an expensive one must guard itself. |

## GPU pass times: two capabilities, and what Apple GPUs cannot do

`TIMESTAMP_QUERY` is enabled for you. Under Bevy's default
`WgpuSettingsPriority::Functionality` the device is asked for everything the
adapter offers, so a game normally adds no line at all. If your game narrows
the priority and still wants pass times, pass our helper:

```rust
App::new().add_plugins(DefaultPlugins.set(RenderPlugin {
    render_creation: bevy_debug_utils::metrics::gpu::request_timestamps().into(),
    ..default()
}));
```

The capability that decides whether the numbers *mean* anything is a second
one, `TIMESTAMP_QUERY_INSIDE_PASSES`, and **it cannot be forced**: a required
feature the adapter lacks stops the device being created, and a debug tool must
never be the reason a game refuses to start.

Bevy instruments its passes in two ways:

| How | Needs | Which passes |
|---|---|---|
| `time_span` | `INSIDE_ENCODERS` | `upscaling`, `clustering`, `msaa_writeback` — the cheap ones |
| `pass_span` | `INSIDE_PASSES` | the opaque 3D pass, prepass, deferred — the ones that do the work |

When `INSIDE_PASSES` is missing, `DiagnosticsRecorder::write_timestamp`
returns `None` and **the pass is skipped in silence**. On Metal the two are
gated separately in wgpu-hal — `TIMESTAMP_QUERY` and `INSIDE_ENCODERS` on
`STAGE_BOUNDARIES` in wgpu 29, `INSIDE_ENCODERS` moving to `ON_BLIT_ENCODER` in
wgpu 30, `INSIDE_PASSES` on `INSIDE_WGPU_PASSES` — and plenty of
Apple GPUs have the first and not the second.

So on those machines:

- `gpu.total` is **unknown**, not a number. Adding up `upscaling` and
  `clustering` would report a fraction of a millisecond as the frame's GPU time
  while the pass that does the work went uncounted — small, confident and
  wrong, which is worse than no number at all;
- **the timing is not switched on**, so there are no `gpu.pass.*` rows either;
- the log and the report carry a note saying exactly this, and the report's
  environment block records both capabilities separately.

Why not show the cheap rows anyway? Because they can cost you the game. Bevy's
recorder makes a new query set whenever the GPU has not yet handed back an old
one, so a GPU that falls behind makes the pool grow, and Metal gives a process
only so many: 32, measured on an M4 Max. The refusal after that is not an error
anyone can catch: wgpu reports the device as lost, and Bevy quits.

```
ERROR wgpu_hal::metal::device: Failed to create counter sample buffer: … "Cannot allocate sample buffer"
ERROR bevy_render::error_handler: Quitting the application due to DeviceLost RenderError
```

We met it in our own examples, rendering without a window while other programs
kept the GPU busy. Three rows reading `0.0 ms` are not worth that. If you do want them — say, for a pass
of your own timed with `time_span` — add Bevy's plugin yourself and its rows
will show up here, each of them real:

```rust
app.add_plugins(bevy::render::diagnostic::RenderDiagnosticsPlugin);
```

Where both are present, `gpu.total` is the sum of every pass Bevy instruments,
plus any pass of your own that uses `RenderContext::diagnostic_recorder`.

**There is no `gpu.frame`.** A true frame-wide GPU figure on a machine without
`INSIDE_PASSES` would need timestamps bracketing the whole frame in our own
query set. Wrapping the frame in Bevy's recorder instead is not an option: its
diagnostic paths are built from the span stack, so an outer span renames every
pass row beneath it. Until that is worth a second query set of our own, the
honest answer is `unknown`.

## Process memory, per operating system

## Process memory, per operating system

| System | Asked | Includes GPU memory |
|---|---|---|
| macOS | `footprint <pid>`, total less the allocator's unused pool | yes |
| Linux | `/proc/self/smaps_rollup` field `Pss`, or `VmRSS` from `/proc/self/status` | no |
| Windows | `tasklist`, working set | no |
| anything else | nothing | `unknown` |

No extra crates, by design: the whole tool builds on the day a new Bevy ships.

### A run without a window can look like a leak

A window holds the CPU back: there are only so many images to present. A run
without one has no such brake. On a busy GPU the frames not yet drawn pile up,
each with its buffers, and the process swells. Our own `forest` example, with
five more copies drawing beside it, M4 Max, peak `footprint`:

| | run 1 | run 2 |
|---|---|---|
| nothing holds the CPU back | 4585 MB | 1537 MB |
| waits for the GPU once a frame | 1023 MB | 1017 MB |

So before you judge memory in a windowless run, give it the brake:

```rust
app.add_systems(First, |device: Res<RenderDevice>| {
    let limit = Some(std::time::Duration::from_secs(10));
    let _ = device.poll(PollType::Wait { submission_index: None, timeout: limit });
});
```

It costs the overlap between the CPU and the GPU, so frame times from such a
run are higher than a window would give. Judge memory there, and speed in a
window.
What cannot be learnt that way is `unknown`.

Both Linux figures are already in kilobytes. `/proc/self/statm` is in pages and
is deliberately not used: a page is 4 KB on most machines but 16 or 64 KB on
some ARM, and multiplying by the wrong one is a silent factor of sixteen.

The allocator's free pool is subtracted on macOS because it moves in steps of
its own — hundreds of megabytes under load with nothing allocated — and a
number that jumps cannot be judged.

The probe is a subprocess on two of the three systems, which takes tens of
milliseconds, so it runs on its own thread and the frame only reads the last
answer. One sleeping thread per process, started once, however many times the
tool is switched on and off.

## Percentiles start after the run settles

A frame during loading means something different from a frame during play.
Building shader pipelines honestly takes seconds, and one 32-second frame in a
five-second run makes `cpu.render` p99 read 32 000 ms — true of the window, and
useless as an answer to "how is it running".

So the first `settle_secs` seconds (3.0 by default, 0 to keep everything) go to
the trend but not to the percentiles. Nothing is hidden: the trend, the leak
scan and the report all see every reading, and the report carries a note saying
the percentiles start late and by how much. Only the p50/p95/p99/worst window
waits for the run to settle, because that window exists to answer a question
about playing.

`latest()` falls back to the trend while the fine ring is still empty, so a
panel shows a number at startup rather than a blank row.

## Trend, leaks and stutters

**Trend** is a Theil–Sen slope: the median of the slopes of every pair of
readings. One dropped reading, one 100 MB dip, one spike — none of them move
it. A least-squares line moves on all three, which is how the same build earns
two different verdicts on two runs. The first third of a run is cut away
before judging: loading climbs steeply and would read as a leak.

**A leak finding** names the series, the growth per minute, the same as a
share of where the run started, and what to blame: the component path or the
asset kind. A series must cross both an absolute threshold and a share
threshold — a handful of entities on a scene of ten is a big share and no
leak, and 0.3% of a million is no leak either. A series that starts at zero has
no share at all, so it has to clear the absolute threshold on its own.

Two things are **never** called leaks:

- **Frame time.** A frame that slowly lengthens is worth knowing and is
  reported as a budget check. "Leak" would be the wrong word.
- **Your own metrics**, unless you ask with `leak.watch_custom: true`. The
  tool knows what `entities` and `memory.process` mean; it has no idea what a
  metric called `score` means. A score, a distance walked, a waypoint count
  and a kill counter all climb for ever and none of them is a bug. Switched
  on, they are reported as `rising` rather than `leaking`, and never as firm:
  only you know whether climbing is what the number is for.

Findings on a run shorter than `leak.firm_from_secs` (five minutes) are marked
`weak, run longer` rather than hidden. Loading can creep past the warm-up.

**Stutters** are frames longer than `stutter_factor` medians — twice, by
default. The report gives the count, the share of all frames, the longest, and
the period when the gaps are even enough to call one. An even period means
something on a timer; a clump means something else, and the report says which.

## Budgets, reports and exit codes

Budgets live in the settings and are judged when a run ends.

```ron
budgets: (
    frame_p99_ms: Some(25.0),
    frame_worst_ms: Some(120.0),
    memory_mb: Some(4000.0),
    memory_mb_per_min: Some(2.0),
    entities_percent: Some(5.0),
    hangs: Some(0),
    judge_memory_from_secs: 300.0,
)
```

| Exit code | Meaning |
|---|---|
| 0 | Everything judged met its budget. |
| 1 | A budget was breached. The verdict line names which. |
| 2 | Nothing was breached, but a budget asked for a reading that could not be taken. The run cannot vouch for itself. |

Code 2 is not a pass. A measurement that silently failed is exactly how a leak
ships, so a missing reading fails the run that asked for it. The one exception
is memory on a run shorter than `judge_memory_from_secs`, which is recorded as
deliberately not judged and does not fail anything.

A report is written as JSON, for a script, and as Markdown, for a person and a
pull request. Both carry the environment: operating system, architecture,
debug or release, the adapter, the backend, whether timestamps were available,
and the render surface in physical pixels.

## Comparing two runs

```rust
let before = soak::read_report(Path::new("…/before.json"))?;
let after  = soak::read_report(Path::new("…/after.json"))?;
println!("{}", compare(&before, &after, &Noise::default()).to_markdown());
```

Each row comes out `better`, `WORSE`, `noise` or `unknown`. A move must clear
both a percentage and a floor in the metric's own unit: 10% of a 0.2 ms pass
is 0.02 ms and tells nobody anything. The comparison warns, loudly and before
the table, when the two runs are not the same test — a different build, a
different surface size, a different adapter, or run lengths far apart.

Test a hypothesis with at least two runs per variant. One run catches
randomness.

## Automatic runs

```rust
app.insert_resource(DebugSoak { seconds: 300.0, label: "forest".into(), ..default() });
```

The run judges itself after `seconds`, writes its report and leaves with the
exit code above. What moves the camera is not this module's business — add the
soak and whatever autopilot the game has. Drive at the fastest speed a player
can manage; that is the case that breaks.

## Frame watchdog

`watchdog_secs` in the settings (five seconds by default, zero to switch off)
starts a thread that watches a timestamp the main thread writes each frame.

**Before the first frame the patience is different**, and so are the words.
A cold start loads a scene and builds shader pipelines, and on a slow machine
that honestly takes tens of seconds. Judged by `watchdog_secs` it would be
called a hang on every first run, and `sample` — which itself slows the
process — would be launched into the middle of the loading it was supposed to
be watching. So `watchdog_first_frame_secs` is its own setting (a minute by
default, never shorter than `watchdog_secs`), and the finding reads "the first
frame had not arrived after N s" rather than "no frame finished".

When nothing has been written for that long it logs once and takes a stack of
the process — `sample <pid>` on macOS, which is the one piece of evidence that
says where the loop stopped. Elsewhere the log line stands alone and the
report says the stack was not taken.

It fires once per hang, not once per check. If the watchdog itself was not
woken for longer than the threshold, the machine was asleep: that is a reset,
not a finding. The two cannot be told apart from the inside, and calling a
closed lid a hang would be worse than missing one.

## Cost

| State | Cost |
|---|---|
| Feature off | The module is not compiled. |
| `enabled: false` | No resource, no system. |
| On | Under 0.2 ms of main-thread time a frame. |

What keeps it there: the sweeps that cost anything — archetypes, assets,
triangles — run once a second, not once a frame; percentiles are sorted every
`refresh_every_frames` frames, not every frame; the memory probe is on its own
thread; the leak scan runs once a second, because the trend it reads only
changes once a second; and the trend itself, whose cost grows with the square
of the readings, is taken over at most 192 evenly spaced points of a ring,
which is just as robust and bounded.

### Measured

A headless app with 5000 entities, counters forced to every frame rather than
once a second, frame time of the whole app:

| | p50 | p95 | p99 | worst |
|---|---:|---:|---:|---:|
| memory probe off | 0.106 | 0.271 | 0.418 | 0.961 ms |
| memory probe on, once a second | 0.101 | 0.294 | 0.470 | 0.764 ms |

Two runs per variant, the worse of the two shown; one run catches randomness
rather than a cause. Asking macOS for `footprint` once a second costs
**+0.05 ms at p99** and does not produce a visible jolt, which is why
`memory_every_secs` defaults to 1.0. The worst frame came out lower with the
probe on, which is simply noise at this scale and worth saying so.

Measure it on your own game rather than trusting this table: the numbers depend
on how many components it registers and how many assets it holds.

## The frame instrument

Percentiles answer "how fast". The frame instrument answers "which frame, and
what was it doing" -- the question a stutter actually poses. It keeps the last
frames whole, every stage and every event that landed in them, and names three
faults apart.

### What is measured, and where

| Stage | Thread | What it is |
|---|---|---|
| `main` | main | the main world's schedules, `First` to `Last` |
| `wait for render` | main | waiting for the render world to take the previous frame |
| `extract` | main | handing this frame over, once it is free |
| `prepare` | render | everything before drawing, **less** the wait for the screen |
| `render` | render | recording and submitting the draw |
| `present` | render | waiting for the screen's next texture, and presenting |
| `gpu` | device | what the device reported, where it can be asked |

Two notes that cost a day to learn and a line to write down:

- **A frame is not whole at its own `Last`.** Everything after it -- the
  hand-over, the wait for the renderer, the wait for the screen -- happens
  later, so the length is measured from one `First` to the next. Measured the
  other way, a frame held up by the renderer is written down as a *short* one,
  which is exactly the frame people go looking for.
- **The wait for the screen lives inside `PrepareViews`,** because that is
  where `prepare_windows` asks the swapchain for its next texture and blocks
  there under vsync. Left inside `prepare`, a frame that waited for the screen
  would be reported as preparation that grew. It is bracketed out and counted
  as waiting.

The render world runs a frame behind, so its times carry the number of the
frame they drew and are attached to *that* frame. Without the number they
would land on the neighbour, and the verdict would blame the wrong frame.

### Where the lost time went

Never inferred from "no stage grew" -- an unmeasured stage, a lock, a disk read
and a slow device all look the same from the outside. Two separate
measurements:

- a **heartbeat** thread sleeps a millisecond at a time and records how late it
  woke. Late means the machine was not handing out cores: *"the machine was
  late handing out cores"*.
- the thread's **own processor clock**, through `rustix` (a safe wrapper; this
  crate forbids `unsafe`). A thread that was handed a core and hardly used it
  was waiting for something nobody timed: *"our thread waited"*.

Both ends of a clock are read in exclusive systems, because Bevy may run an
ordinary system on any worker thread and two threads' clocks subtracted from
each other produce nonsense -- a real run came back with **-248 ms** of
processor time for a 10 ms frame before this was fixed. A negative span is
thrown away rather than reported.

### Pacing

Steps are counted as a ceiling, not a rounding: a frame longer than a step
occupies the next one too. The display's step comes from the monitor the window
is actually on, re-read once a second so moving the window is noticed. **With
no window to ask, pacing is not judged at all** -- a run that sets its own pace
is not a stutter, and saying otherwise is an invention. A game that can ask the
system when a frame reached the screen calls `DebugFrames::presented`, and then
pacing is measured from those moments rather than from frame lengths; the
report says which of the two it used.

Only verified in a window: the monitor's name and rate, that they follow a
window dragged to another screen, and that the wait for the screen lands in
`present`. A run without a window has none of those to check.

### Cost

| State | Cost |
|---|---|
| `frames: false` | No resource, no system. |
| On | Below what a bench can tell apart. |
| Writing a report by key | 0.13 ms of the frame; the writing itself is on another thread. |

Measured by `cargo run --example cost -- on|off [frames] [heavy]`, interleaved,
on one scene with 400 entities and one with 4000 and thirty stages a frame:

| | p50 | p95 | p99 |
|---|---:|---:|---:|
| instrument on | 0.99 | 1.11 | 1.18 ms |
| instrument off | 1.10 | 1.26 | 1.35 ms |

The instrument came out *ahead*, which means only that its cost is under the
noise of the machine -- not that it makes anything faster. Writing a report
used to take 6.4 ms of the frame that asked for it, and 14.6 on a busy machine;
that is why the key hands it to a thread. Run it on your own game rather than
trusting this table.

## Settings

All of it is `.ron`, with `deny_unknown_fields` — a typo is an error naming the
file, the line and the column, not a shrug.

```ron
(
    enabled: true,
    recent_samples: 512,            // fine ring: about 9 s at 60 Hz
    history_seconds: 1800,          // coarse ring: half an hour
    refresh_every_frames: 15,
    settle_secs: 3.0,              // loading stays out of the percentiles
    stutter_factor: 2.0,
    warmup_share: 0.3333,
    memory: true,
    memory_every_secs: 1.0,
    gpu_passes: true,
    entities_by_component: true,
    assets: true,
    gpu_memory_estimate: true,
    counts_every_secs: 1.0,
    most_component_tracks: 64,
    component_floor_entities: 8,
    component_history_seconds: 600,
    watchdog_secs: 5.0,
    watchdog_first_frame_secs: 60.0,   // loading is slower; see below
    report_dir: "target/debug-utils",
    report_history: false,
    budgets: ( /* above */ ),
    leak: (
        memory_mb_per_min: 2.0,
        count_per_min: 30.0,
        share_percent_per_min: 0.5,
        firm_from_secs: 300.0,
        warmup_share: 0.3333,
        most: 12,
        watch_custom: false,
    ),
    noise: (share_percent: 5.0, floor_ms: 0.2, floor_mb: 20.0, floor_count: 8.0),
)
```

## What this is not

- **Not a profiler.** For a tree of system times use Tracy
  (`--features bevy/trace_tracy`); for a frame broken down by draw call use
  RenderDoc or your vendor's tool. This tool tells you *whether* and *what*,
  those tell you *where in the code*.
- **Not an inspector.** Editing component values is `bevy-inspector-egui` and
  Bevy 0.20's own inspector.
- **Not a memory profiler.** It says which series grows, not which allocation
  site. Take that answer to a heap profiler.
