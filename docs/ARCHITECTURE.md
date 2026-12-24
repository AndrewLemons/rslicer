# Architecture

One Cargo workspace, no dependency cycles. Orca's source tells us **what** to compute. How it is structured is a product of
fifteen years and four projects, and we do not inherit it: design each crate as you would if you knew the algorithms and
had a blank page.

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

`formats` also uses `step` (CAD files), which needs only `mesh`.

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
| `presets` | vendor profiles, inheritance, user presets, compatibility |
| `model` | the project document: objects, parts, instances, painting, plates |
| `formats` | importers and exporters |
| `print` | shared engine data: layers, regions, surfaces, flow, toolpaths |
| `walls`, `fill`, `support` | toolpath generation |
| `plan` | tool order, prime tower, seams, travel, the order of everything: toolpaths in, moves out |
| `gcode` | the move stream and what happens to it: cooling, fans, time estimation, emission, reading |
| `engine` | pipeline, incremental re-slicing, cancellation, progress, warnings |
| `arrange` | nesting and auto-orient |
| `device` | printer protocols and discovery |
| `render` / `ui` / `app` | viewport, design system, application |

## Core decisions

- **Coordinates are `i32` in units of 10 nm** (`UNITS_PER_MM = 100_000`, a compile-time constant; range ±21 m, so no
  "large printer" mode and no global scale). A point is 8 bytes, half of the reference's. Differences are taken in `i64`,
  and dot/cross products return `i64`, which is exact for any bed under 10 m; the types make the widening automatic.
  Real-valued millimetres are `f64` (`f32` for stored mesh vertices and per-segment attributes).
- **Newtypes over bare numbers** where units get confused (mm, scaled units, mm/s, mm³/s), if they stay out of the way.
- **Ownership is a tree; cross-references are typed ids.** No parent pointers, no `Rc<RefCell>`, no global state.
- **The pipeline is pure functions** `fn step(input: &In, ctx: &Ctx) -> Out`, parallel per layer with rayon. Per-layer inputs
  that need neighbours declare them. Step outputs are immutable and keyed by the settings they depend on, so changing one
  setting recomputes only what it affects.
- **Toolpaths are data, not a class hierarchy:** flat arrays of points and widths plus compact path records (role, flow,
  speed class, flags), not nested boxed entities.
- **The G-code stage works on typed moves.** Cooling, pressure equalising, fan timing, arc fitting and time estimation
  transform a move stream; text is written once at the end. (The reference re-parses its own text at each stage.)
  Statistics and the preview come from the same stream, so we never parse our own output.
- **Configs are typed structs** generated from one option table that also drives the UI, CLI and files. Dynamic maps exist
  only at the edges.
- **The engine is UI-free.** It takes an immutable snapshot and returns a handle with progress, cancellation, partial results
  and typed warnings.

## Performance and memory budget

- Beat the reference on wall time and peak memory on every corpus case; aim for 2x on both.
- Free or compact intermediates as soon as no later step needs them. Stream output instead of building it in memory.
- No per-point allocation. Prefer flat buffers with ranges, `SmallVec`, `Box<[T]>`, scratch reuse, and `Arc` sharing between
  instances, undo snapshots, renderer and engine: one copy of each mesh.
- Idle app: under 150 MB with an empty project. Window visible in under 300 ms. The UI thread never blocks.
