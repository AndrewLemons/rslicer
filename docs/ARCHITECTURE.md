# Architecture

One Cargo workspace. Arrows point at dependencies; there are no cycles.

```
app ─┬─ ui (design system)        cli ── engine
     ├─ render (wgpu viewport)
     ├─ device (printer connections)
     └─ engine ─┬─ gcode ─────┐
                ├─ support ─┐ │
                ├─ fill ────┤ │
                ├─ walls ───┴─┴─ print (data model) ─ model ─┬─ mesh ─ geometry ─┬─ clipper
                └─ arrange, presets, formats                 └─ config           ├─ voronoi
                                                                                 └─ compat
```

| Crate | Owns | Main reference files |
| --- | --- | --- |
| `compat` | libc++ sort/heap/hash order, RNG, number formatting | — |
| `clipper` | Clipper2 port | `deps_src/clipper2` |
| `voronoi` | boost::polygon voronoi port | boost headers |
| `geometry` | points, polygons, expolygons, clipper ops, medial axis, voronoi offset, hulls, AABB trees, KD tree, edge grid, shortest path, region expansion | `Point`, `Polygon`, `ExPolygon`, `ClipperUtils`, `Geometry/`, `AABBTree*`, `EdgeGrid`, `ShortestPath`, `Algorithm/` |
| `mesh` | indexed triangle sets, repair, slicing, booleans, decimation, triangle selector | `TriangleMesh*`, `MeshBoolean`, `MeshRepair`, `QuadricEdgeCollapse`, `TriangleSelector`, `CutSurface` |
| `config` | option registry, typed configs, (de)serialization, placeholder parser | `Config`, `PrintConfig`, `PlaceholderParser`, `CustomGCode` |
| `presets` | vendor profiles, inheritance, bundles | `Preset*`, `AppConfig` |
| `model` | project document | `Model`, `ModelArrange`, `CutUtils`, `BuildVolume` |
| `formats` | importers and exporters | `Format/` |
| `print` | `Print`, `PrintObject`, `Layer`, `Surface`, `Flow`, extrusion entities, slicing parameters. **Data and small helpers only.** | `Print.hpp`, `Layer`, `Surface*`, `Flow`, `ExtrusionEntity*`, `Slicing*`, `PrintRegion`, `PrintApply` |
| `walls` | perimeter generation, Arachne, fuzzy skin | `PerimeterGenerator`, `Arachne/`, `Feature/FuzzySkin` |
| `fill` | infill, ironing, lightning, adaptive cubic | `Fill/` |
| `support` | normal, tree, organic support, brim | `Support/`, `Brim` |
| `gcode` | tool ordering, wipe tower, seams, travel, writer, cooling, processor | `GCode*`, `GCode/` |
| `engine` | pipeline steps, invalidation, cancellation, progress | `Print.cpp`, `PrintObject*.cpp`, `MultiMaterialSegmentation` |
| `arrange` | nesting and auto-orient | `Arrange`, `Orient`, libnest2d |
| `device` | printer protocols and discovery | `slic3r/Utils` print hosts and agents |
| `render` / `ui` / `app` | viewport, design system, application | `slic3r/GUI`, `libvgcode` (inspiration only) |

## Principles

- **The engine is UI-free.** `engine` takes an immutable snapshot of a project plus configs, and returns results through a
  handle that offers progress, cancellation and typed warnings.
- **Ownership is a tree, cross-references are ids.** No pointers back to parents: algorithms receive a context struct.
- **Steps are pure where possible:** `fn step(&Input, &Config) -> Output`, run per layer with rayon.
- **Configs are typed structs** generated from one declarative option table, which also carries label, tooltip, unit, range,
  category and mode for the UI, CLI and serialization.
- **The UI thread never blocks.** Import, slicing, arranging and network work run on background threads and post messages.
- **Launch is lazy.** Window first, then the profile cache, then thumbnails. Profiles are packed at build time.
