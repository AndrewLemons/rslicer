# Architecture

One Cargo workspace, no dependency cycles. rslicer is based on [OrcaSlicer](https://github.com/OrcaSlicer/OrcaSlicer) 2.5.4,
which these documents call *the reference*. Its source tells us what to compute. We do not copy its structure:
design each crate for the algorithms it has, not after the classes of the reference.

```
app ─┬─ ui (design system)        cli ── engine
     ├─ render (wgpu viewport)
     ├─ device (printer connections)
     ├─ emboss (text and SVG) ─ mesh
     └─ engine ─┬─ plan ─ gcode ┐
                ├─ support ─┐   │
                ├─ fill ────┤   │
                ├─ walls ───┴───┴─ print (data model) ─ model ─┬─ mesh ─ geometry ─┬─ clipper
                └─ arrange, presets, formats                 └─ config           └─ voronoi
```

`formats` also uses `step` (CAD files), which needs only `mesh`. `model` and `formats` use `presets`, which needs only `config`: the
document has the chosen presets, and project files have copies of them. `orca` is used by programs alone; nothing else knows
Orca's presets.

| Crate | Owns |
| --- | --- |
| `compat` | text/number formatting and parsing fit for G-code and Orca's files |
| `primitives` | `Point`, `Vector`, `Rect`, unit conversions, exact predicates; the leaf crate every geometry crate shares |
| `clipper` | polygon booleans and offsetting |
| `voronoi` | Voronoi diagrams of points and segments |
| `geometry` | points, polygons, polygon operations, medial axis, hulls, spatial indices, path ordering |
| `mesh` | indexed meshes, repair, slicing, booleans, decimation, painted facets |
| `emboss` | text and SVG as solids, flat or following a surface; fonts; how they stay editable |
| `step` | STEP files: parser, CAD geometry, closed meshes to a chosen deflection, assemblies, what was lost |
| `config` | declarative option table, typed configs, (de)serialization, migrations, G-code template language |
| `presets` | preset files, libraries of them, facts about the printer, resolution with its trace, checks, and the configuration that follows from chosen presets; see `PRESETS.md` |
| `library` | the official presets in `library/`, packed into the program by its build script |
| `orca` | the only crate that knows the presets of Orca and Bambu Studio |
| `model` | the project document: objects, parts, instances, painting, plates, the presets in use and what was changed about them |
| `formats` | importers and exporters; the presets that a project carries (`formats::presets`) |
| `print` | shared engine data: layers, regions, surfaces, flow, toolpaths |
| `walls`, `fill`, `support` | toolpath generation |
| `plan` | tool order, prime tower, seams, travel, the order of everything: toolpaths in, moves out |
| `gcode` | the move stream and what happens to it: cooling, fans, time estimation, emission, reading |
| `engine` | pipeline, incremental re-slicing, cancellation, progress, warnings |
| `arrange` | nesting and auto-orient |
| `device` | printer protocols and discovery |
| `render` | the scene: models, plates, toolpaths, paint, gizmos and shadows with wgpu, into a texture of its own; the blurred copy that shines through panels; the camera; what a ray hits |
| `ui` | tokens, type, icons and widgets that know nothing of slicing; see `DESIGN.md` |
| `app` | the application; see below |

## Core decisions

- **Coordinates are `i32` in units of 10 nm** (`UNITS_PER_MM = 100_000`, a compile-time constant; range ±21 m, so no
  "large printer" mode and no global scale). A point is 8 bytes, half of the reference's. Differences are taken in `i64`,
  and dot/cross products return `i64`, which is exact for any bed under 10 m; the types make the widening automatic.
  Real-valued millimeters are `f64` (`f32` for stored mesh vertices and per-segment attributes).
- **Newtypes over bare numbers** where units get confused (mm, scaled units, mm/s, mm³/s), if they stay out of the way.
- **Ownership is a tree; cross-references are typed ids.** No parent pointers, no `Rc<RefCell>`, no global state.
- **The pipeline is pure functions** `fn step(input: &In, ctx: &Ctx) -> Out`, parallel per layer with rayon. Per-layer inputs
  that need neighbors declare them. Step outputs are immutable and keyed by the settings they depend on, so changing one
  setting recomputes only what it affects.
- **Toolpaths are data, not a class hierarchy:** flat arrays of points and widths plus compact path records (role, flow,
  speed class, flags), not nested boxed entities.
- **The G-code stage works on typed moves.** Cooling, pressure equalizing, fan timing, arc fitting and time estimation
  transform a move stream; text is written once at the end. (The reference re-parses its own text at each stage.)
  Statistics and the preview come from the same stream, so we never parse our own output.
- **Configs are typed structs** generated from one option table that also drives the UI, CLI and files. Dynamic maps exist
  only at the edges.
- **The engine is UI-free.** It takes an immutable snapshot and returns a handle with progress, cancellation, partial results
  and typed warnings.

## The app

One direction only: a view reads the state and runs commands, the state starts jobs, and jobs hand back results.

| `crates/app/src` | What is there |
| --- | --- |
| `app.rs` | the window around the shell: start-up, menu bar, saving preferences, what goes on while nobody sees the window |
| `state/` | everything that can be decided without drawing; no egui types |
| `view/` | drawing only: tokens for all sizes and colors, no decisions |
| `engine/` | everything the interface needs from the engine: opening, checking, arranging, slicing, G-code as text, calibrations |
| `printers/` | the user's printers on the network, their cameras and spools; `pretend.rs` has printers for tests and pictures |
| `mac/` | macOS: the menu bar, the settings of the system, opening files from the Finder, quitting |
| `jobs.rs` | work in the background, with progress and cancellation |
| `measure.rs` | `--measure`: launch time, memory, frame times, and whether memory levels off |

The center of the state is `workspace.rs` with `workspace/`: the open project and everything that happens to it, one file per
matter (`files`, `objects`, `painting`, `presets`, `sending`, `session`, …). Around it:

- `command.rs` has all commands with title, icon and keys. Menus (`menus.rs`), shortcuts, tooltips and the palette
  (`palette.rs`) are made from it. `primary.rs` and `steps.rs` say what comes next.
- `stage.rs` knows what is on show: the place, the page of the inspector, the sheet, the panels.
- `settings_view.rs`, `settings_list.rs` and `catalog.rs` say which settings are listed and what each row says; `guide/` has the
  dials, everyday words, and which settings do nothing now or are for other hardware.
- `problems.rs`, `result.rs`, `legend.rs`, `sending.rs`, `printer.rs`, `library.rs` hold what the regions of these names show.
- `prefs.rs`, `customizing.rs`, `shelf.rs`: preferences, what people make their own, presets on this computer.

In `view/`, `shell.rs` works out the layout and every other file is a region or part of one:

| `crates/app/src/view` | Draws |
| --- | --- |
| `top` | the three capsules, and the pill for a job below them |
| `left/` | plates, objects, the legend of the toolpaths |
| `inspector/` | the setup card with its pickers, the settings, the result, and pages on top of them |
| `stage/` | the scene and what floats over it: tools and their strips, the bar at the selection, view controls, layer rule, scrubber, G-code |
| `dock` | the tools at the bottom |
| `printers/` | the place for printers: list, cards, one printer with its controls, adding one, sending a print |
| `sheets/` | Library, Preferences, Calibrate, choosing a printer |
| `dialogs`, `palette`, `menus`, `pickers`, `images`, `keys`, `visit` | what several regions use: questions, the command palette, menus, lists of presets, pictures, keys, and where the focus goes |

Window tests are in `crates/app/tests/shell`: they run the whole app without a window and find controls by their names.

## Performance and memory budget

- Beat the reference on wall time and peak memory on every corpus case; aim for 2x on both.
- Free or compact intermediates as soon as no later step needs them. Stream output instead of building it in memory.
- No per-point allocation. Prefer flat buffers with ranges, `SmallVec`, `Box<[T]>`, scratch reuse, and `Arc` sharing between
  instances, undo snapshots, renderer and engine: one copy of each mesh.
- The app: budgets for the first frame, memory at rest and frame times are in `DESIGN.md`, with what was measured last. The
  UI thread never blocks.

Large models, the best of a few runs on an M4 Pro that was busy with other work. The model is a rippled ball of 100 mm in a
binary STL file, sliced with 0.2 mm layers. Memory is the peak: footprint of the whole app, 100 to 230 MB of which it has
before; heap for the engine alone, with the mesh; and heap beyond the mesh for the outline that the arrangement uses.
`crates/engine/examples/memory.rs` gives the last two. Those for the engine alone are newer than those for the app, which include
the same work.

| Triangles | Open and show | Slice in the app | Graphics memory | Engine alone | Outline from above |
|---|---|---|---|---|---|
| 1 million | 0.2 s, 0.42 GB | 1.6 s, 0.62 GB | 31 MB | 1.0 s, 0.14 GB | 0.08 s, 24 MB |
| 3 million | 0.5 s, 0.59 GB | 2.1 s, 0.82 GB | 67 MB | 1.1 s, 0.25 GB | 0.2 s, 26 MB |
| 10 million | 1.4 s, 1.4 GB | 2.3 s, 1.5 GB | 192 MB | 1.1 s, 0.37 GB | 0.6 s, 56 MB |
| 23 million | 3.1 s, 2.9 GB | 3.5 s, 3.1 GB | 427 MB | 1.3 s, 0.74 GB | 1.2 s, 93 MB |

About half of the footprint of the largest is freed memory that the allocator of macOS keeps for later;
`malloc_zone_pressure_relief` does not return it.

Rough models, with thousands of islands and holes on a layer, must not take longer than their size explains. Whoever asks for each
island or hole what is near it uses `geometry::AreaIndex`, `SegmentTree` or `print::IslandFinder` instead of the whole layer.
`crates/engine/tests/suite/growth.rs` slices such shapes with a number of parts and with four times as many, and fails if more than
4.7 times as many points go into arrangements and indices. A P1S with a 0.4 mm nozzle on 12 busy cores, wall time and peak memory:

| Model | Triangles | rslicer | OrcaSlicer 2.5.4 |
|---|---|---|---|
| Peak or pit in every mm², 100 mm wide | 41 000 | 2.7 s, 0.19 GB | 5.7 s |
| The same, 200 mm wide | 162 000 | 13 s, 0.50 GB | 40 s, 2.8 GB |
| Peak or pit in every 0.25 mm², 150 mm wide | 362 000 | 9.2 s, 0.53 GB | 26 s, 1.9 GB |
| Plate with 1600 holes | 168 000 | 4.9 s, 1.1 GB | 27 s, 3.1 GB |
| 784 pins | 50 000 | 3.7 s, 0.32 GB | 7.8 s |
| Lithophane, 200 mm wide | 1 340 000 | 2.6 s, 0.46 GB | 11 s |
| 900 mushrooms on organic supports | 115 000 | 15 to 20 s, 0.6 GB | 37 s, 4.6 GB |
