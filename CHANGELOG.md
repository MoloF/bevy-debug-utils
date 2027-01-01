# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project
follows Bevy release for release: see the version table in the README.

## [0.2.0] — Bevy 0.20

Everything below, on Bevy 0.20.1, and with it wgpu 30. The three traps in Bevy's
own code are all still there, so the workarounds stay; `docs/how-it-works.md`
says where each one now lives.

### Changed

- `bevy` 0.19.0 -> 0.20.1, `wgpu` 29 -> 30.
- `metrics::gpu::request_timestamps()` no longer demands any feature. It asks
  for the full-functionality priority instead, under which Bevy enables whatever
  the adapter offers. Demanding one it lacks stops the device being created and
  the game with it — and since wgpu 30 Metal gates `TIMESTAMP_QUERY` and
  `TIMESTAMP_QUERY_INSIDE_ENCODERS` separately, so an adapter may well have one
  without the other. Timing needs both: Bevy's recorder returns `None` for every
  span without the second.

## [Unreleased]

### Added

- **The frame instrument.** Every frame kept whole, stage by stage, with what
  it was doing, and three faults named apart: a **spike** far longer than its
  neighbours, a **stutter** where frames reach the screen after a different
  number of display steps, and time the game did not spend -- the machine late
  handing out cores, or our own thread waiting for something nobody timed.
  Neither of the last two is inferred from "no stage grew": one is measured by
  a heartbeat thread, the other by the thread's own processor clock.
  - A strip along the bottom of the window on its own key (`T`), working with
    the observer off, because a second camera changes the frame you came to
    look at. `Y` stops it, `←` `→` walk it, `R` writes the report.
  - A report in three files: JSON for a script, Markdown for a person, and a
    trace Perfetto opens. Written by key, at exit, and beside a soak report.
    Every spike is kept whole for the whole run; when the store fills, the
    worst are kept rather than the first.
  - `DebugFrames::mark`, `::event` and `::restart` for a game's own stages,
    events and "loading is over"; `::presented` for the moment a frame really
    reached the screen, which turns pacing from an inference into a
    measurement.
  - The panel and the report speak the language `view.language` asks for;
    field names, JSON and code stay English. `view.font` points at a font with
    the letters that language needs -- the one Bevy ships has Latin only.

### Changed

- The key that turns the observer on is now `` ` `` (backquote), not `F3`. On
  macOS the window never sees `F3`: Mission Control takes it, the desktop slides
  away and the game looks frozen. Set `keys: (toggle: "F3")` to have it back.
  While the default stands, `IntlBackslash` counts as the same key: that is
  what an ISO keyboard sends from the place left of `1`.
- Three keys are new: `T` for the strip of frames, `Y` to stop it, `R` to write
  its report. `L` and `O` were already the legend and solo.

### Added

- **Two real views, one verdict.** `` ` `` parks the game's camera where it stands.
  It keeps rendering, at the full size of the window, into an image shown in the
  corner; a second camera draws the window and you fly it with the mouse, WASD,
  Q and E, the wheel for speed. The two frames swap with one key.
- **Verdicts.** Every object is boxed in the colour of what happened to it in
  the parked eye's frame: drawn, off screen, occluded, too far, thinned, hidden,
  unknown. Objects the player cannot see get a dashed box, so "gone" and "there"
  never look the same. Colours are told apart by lightness as well as hue.
- **Levels of detail.** A tint by level, so the switch distances read as rings
  in the scene, and `level N of M` for each object, worked out from
  `VisibilityRange`.
- **The player's view frustum**, drawn from the parked eye with the near plane
  in its own colour.
- **A numbers line, a legend and a key menu**, all on `bevy_ui`, with no extra
  dependency.
- **Selection by aiming.** A crosshair in the middle of the observer's view and
  a ray against the boxes the sources reported, so it picks a mesh, a cluster or
  a chunk alike with no picking backend and no extra dependency. The panel then
  gives the name, group, verdict, distance, level of how many, size on the
  player's screen, triangles and vertices — `unknown` where nothing is known.
- **Hide, solo and hold level N**, applied to the lists the two cameras draw, so
  nothing is left behind when the tool goes off.
- **Wireframe and bones**, each off, on the selected object, or on everything,
  and each visible in both frames: the wireframe because it is part of the
  mesh's own pipeline, the bones because they are drawn with no layer filter.
- **Where the player may walk.** `add_debug_zones` takes a system that pushes
  boxes, floor polygons and grid cells with an answer each: allowed, refused
  with a reason in words, or unknown. Drawn in both frames, green and red with a
  cross so it reads without colour. Cells go into one drawing rebuilt only on
  change, so forty thousand of them cost one draw.
- **One interface for any renderer.** `add_debug_source` takes an ordinary Bevy
  system that pushes objects, verdicts, levels and per-step counters. Bevy
  meshes have a source built in.
- `add_debug_metric`, `add_debug_layer`, `copy_to_observer` for a game's own
  numbers, drawings and look.
- **Settings** in `debug_utils.ron`: every key, all seven verdict colours, the
  level colours, the inset, the flight. Unknown fields are an error that names
  the file, the line and the column.
- **Examples** `minimal`, `forest` and `custom_source`, each with
  `--shots <dir>`: no window, a picture of every mode, then exit.

### Notes

- Nothing outside Bevy, `serde` and `ron` is pulled in.
- The tool stays asleep in an app with no window, input or assets, so a
  dedicated server or a game's own headless test is unaffected.
- Bevy can read the wrong position when it picks the level of detail a sun
  shadow is cast from, as soon as there is a second camera. Still true in 0.20.1
  (`bevy_render/src/view/mod.rs`, the lookup of `auxiliary_entity`): the number
  comes from the main world and is looked up in the render world. The tool works
  around it, so the parked frame keeps its shadows; `docs/how-it-works.md` has
  the details.
