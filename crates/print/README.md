The data model between the steps of slicing, and the plumbing they share. The crates for walls, fill, support and G-code
read and write these types; `rslicer-engine` runs the steps and keeps their results.

# Conventions

- Positions and distances along a layer are in **units** (`Point`, or `f64` for lengths), as in `rslicer-geometry`.
- Heights, line widths and layer heights are in **mm**, volumes in **mm³**, flows in mm³ per mm.
- Positions are relative to the object, so that copies share everything.
- Ids are zero-based newtypes. Filament settings count from one, with 0 for "whichever is loaded": read them with
  `Tools::filament` or `FilamentId::from_config`.

# How a step looks

A step is a function. It gets the job, the `ObjectContext` and the outputs it reads, and returns new outputs, one item
per layer. Nothing points back, nothing is changed in place, and a missing input is a compile error.

```rust,ignore
// walls
pub fn walls(job: &Job, object: &ObjectContext, islands: &Layered<IslandLayer>, outlines: &Layered<RegionAreas>)
    -> Result<(Layered<Toolpaths>, Layered<WallAreas>, Layered<Hazards>), SliceError>;

// fill: decides what each area becomes, then fills it
pub fn shells(job: &Job, object: &ObjectContext, islands: &Layered<IslandLayer>, outlines: &Layered<RegionAreas>,
    areas: &Layered<WallAreas>, model: &Model) -> Result<Shells, SliceError>;
pub fn infill(job: &Job, object: &ObjectContext, islands: &Layered<IslandLayer>, exposed: &Layered<Surfaces>,
    fill: &Layered<Surfaces>, areas: &Layered<WallAreas>, guides: &Guides, model: &Model)
    -> Result<Layered<Toolpaths>, SliceError>;
pub fn contour(job: &Job, step: Step, object: &ObjectContext, paths: &Layered<Toolpaths>, mesh: Mesh)
    -> Result<Layered<Toolpaths>, SliceError>;

// support, whose layers have heights of their own
pub fn support(job: &Job, object: &ObjectContext, input: &SupportInput)
    -> Result<Vec<SupportLayer>, SliceError>;

// gcode
pub fn write(job: &Job, objects: &[(&ObjectContext, &ObjectLayers)], out: &mut impl Write)
    -> Result<(), SliceError>;
```

`Job::par_layers` runs the layers of a step in parallel, checks for cancellation, reports progress and keeps the order.
`Job::par_layers_with` adds scratch space that threads reuse, such as a clipper. This walls step puts one loop around
each island:

```rust
use rslicer_config::Step;
use rslicer_print::*;

fn walls(
    job: &Job,
    object: &ObjectContext,
    islands: &Layered<IslandLayer>,
) -> Result<Layered<Toolpaths>, SliceError> {
    job.par_layers(Step::Walls, object.plan.len(), |layer| {
        let mut out = Toolpaths::new();
        for region in object.region_ids() {
            let style = PathStyle::new(Role::OuterWall, &object.flow(region, FlowRole::OuterWall, layer)?);
            for (i, area) in islands[layer].areas().iter().enumerate() {
                let island = IslandId::from_index(i);
                let mut group = out.group(GroupInfo::new(region, island, Order::Fixed));
                for hole in area.holes() {
                    group.ring(&style, hole, ChainInfo { hole: true, ..ChainInfo::LOOP });
                }
                group.ring(&style, area.contour(), ChainInfo::LOOP);
            }
        }
        out.shrink_to_fit();
        Ok(out)
    })
}
```

# Toolpaths

A `Toolpaths` holds the lines of one layer in a few flat buffers, on three levels:

| Level | What | Reference |
| --- | --- | --- |
| path | a stretch of line with one `PathStyle`: role, width, height, flow | `ExtrusionPath` |
| chain | paths extruded in one go, open or closed, sharing their end points | `ExtrusionLoop`, `ExtrusionMultiPath` |
| group | chains with an `Order`, a region and an island | `ExtrusionEntityCollection` with `no_sort` |

A chain with a change of style is written path by path. Each has to start where the last one ended:

```rust
# use rslicer_print::*;
# use rslicer_geometry::Point;
# let flow = Flow::new(0.45, 0.2, 0.4)?;
# let [a, b, c, d] = [(0, 0), (900_000, 0), (900_000, 900_000), (0, 900_000)].map(Point::from);
let normal = PathStyle::new(Role::OuterWall, &flow);
let overhang = PathStyle::new(Role::OverhangWall, &Flow::bridging(0.4, 0.4)?);
let mut out = Toolpaths::new();
out.group(GroupInfo::new(RegionId(0), IslandId(0), Order::Fixed))
    .chain(ChainInfo::LOOP)
    .path(&normal, &[a, b])
    .path(&overhang, &[b, c])
    .path(&normal, &[c, d, a]);
assert_eq!((out.chain_count(), out.path_count()), (1, 3));
# Ok::<(), FlowError>(())
```

- `ChainWriter::variable` takes a width per vertex. The flow follows the width, and a sudden change is fine.
- `ChainWriter::lifted` takes a `Lift` per vertex: an offset in Z and a factor on the flow, for contoured surfaces.
  Chains without them store neither.
- Lines that turned out bridging need the role *and* the flow for it. `PathStyle::dry` moves along without extruding.

**Order.** A printer picks the order of everything it is free to order:

| `Order` | Between chains | Used for |
| --- | --- | --- |
| `Any` | any order, mixed with other `Any` groups of the island and region | rectilinear infill, gap fill |
| `Together` | any order, but as one block | the filling of one support area |
| `Fixed` | as stored, as one block, never reversed | walls, concentric and monotonic fills, ironing |

`GroupInfo::after_previous` ties a group to the one before: an outline in `Fixed` order, then its filling `Together`.
`Toolpaths::units` yields what can be placed as a whole, and `GroupRef::ends` and `ChainRef::ends` go into
`rslicer_geometry::order_paths`. A group is printed with one filament, `ObjectContext::group_filament`: put inner and
outer walls into separate groups if their filaments differ.

**Editing.** `Toolpaths` only grows. To place a seam or cut an end, load the chain into a `ChainBuf`, one per thread:

```rust
# use rslicer_print::*;
# use rslicer_geometry::Point;
fn at_seam(chain: ChainRef<'_>, seam: Point, gap: f64, buf: &mut ChainBuf) {
    buf.load(chain);
    if let Some(at) = buf.nearest(seam, true) {
        buf.start_at(at, 100.0);
    }
    buf.clip_end(gap);
    for path in buf.chain().paths() {
        for line in path.lines() {
            // line.segment, line.flow, line.z
        }
    }
}
```

`ChainBuf::scarf` makes a scarf joint. `Toolpaths::simplified` drops vertices for output. `coverage` returns the area that
the `PathRef::strokes` of any lines take up.

# Areas

`RegionAreas` keeps the areas of all regions of a layer in one `MultiPolygon`, `Surfaces` adds a `Surface` to each. The
areas of one region work with `AreaOps` as they are: `outlines[layer].region(id).difference(&walls)`.

# Outputs and how long they live

`ObjectLayers` keeps the outputs of an object, each behind an `Arc`. `Output::consumers` says who reads which, and
`ObjectLayers::release` drops those that nobody will read anymore:

| Output | Type | Made by | Read by |
| --- | --- | --- | --- |
| `Plan` | `LayerPlan` | Slice | all |
| `Islands` | `Layered<IslandLayer>` | Slice | all but Tools |
| `Outlines` | `Layered<RegionAreas>` | Slice | all |
| `Walls` | `Layered<Toolpaths>` | Walls | Tools, Gcode |
| `WallAreas` | `Layered<WallAreas>` | Walls | Shells, Infill |
| `Hazards` | `Layered<Hazards>` | Walls | Gcode |
| `Exposed` | `Layered<Surfaces>` | Shells | Infill, Gcode |
| `FillSurfaces` | `Layered<Surfaces>` | Shells | Infill, Gcode |
| `Fills` | `Layered<Toolpaths>` | Infill | Tools, Gcode |
| `Support` | `Vec<SupportLayer>` | Support | Tools, SkirtBrim, Gcode |

A step that starts to read another output has to be added there.

# Layer heights

`SlicingParams::new` works out limits, raft and support gaps. A `HeightProfile` gives the layer height at every height:
from ranges, adapted to the slopes of a mesh, smoothed or edited by hand. `LayerPlan::new` turns it into layers.

# Memory

In bytes, on 64-bit machines:

| | here | reference |
| --- | --- | --- |
| vertex | 8 | 24 |
| ... with its own width | 12 | a path for each 0.05 mm of change |
| ... with a lift | 16 | 24, in a path of 144 |
| path | 20 | 120, plus an allocation for its points |
| chain | 20 | 48, plus an allocation for its paths |
| group | 12 | 48, plus an allocation for its items |
| separate line of infill | 56 | 176, in two allocations |
| surface, without its points | 16 | 96 |

Call `shrink_to_fit` on a finished layer: spare capacity is kept for as long as the layer.
