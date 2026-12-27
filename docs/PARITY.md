# Comparing with OrcaSlicer 2.5.4

rslicer is based on OrcaSlicer, so we compare its G-code with that of OrcaSlicer 2.5.4, "the reference".

**Same model + same settings → the same print.** We match what the reference *means*, not its bits. Toolpaths should do the
same things in the same places at the same speeds; the digits, vertex order and tie-breaking may differ.

## What counts as a match

| Aspect | Target against the reference |
| --- | --- |
| Layers | same count and heights |
| Features per layer (walls, infill kinds, support, skirt, ...) | same set |
| Extruded volume per layer and feature | within 1% (tiny features: within one line width of path) |
| Coverage: rasterized extrusion per layer | ≥ 99% overlap at 0.05 mm |
| Speeds, accelerations, temperatures, fan, retraction, flow | same rules applied, same values to printed precision |
| Total filament / estimated time | within 0.5% / within 2% |
| Start/end/tool-change G-code and config block | same commands and values |
| Seam position, order of islands and lines | same strategy; ties may resolve differently |
| Safety | no violation, whatever the reference does |

A difference that comes from us doing better (fewer artifacts, less travel, a reference bug fixed) is welcome. Record it
under "Deliberate differences" below. A difference we cannot explain is a bug.

Measure first, explain second, and do not chase rounding. Never make code worse to win a digit: no emulation of libc++ sort
order, hash iteration order, FMA or Eigen evaluation order.

We do require **determinism**: the same input gives byte-identical output from rslicer on every run and thread count. Use
stable sorts or total orders, `f64::total_cmp`, no hash-map iteration that reaches the output, and seeded RNG.

## Tools

`cargo parity` slices a corpus with both slicers and scores the table above, plus wall time and peak memory for each.
The reference is the official app, native arm64. It has to be in `.reference/`, which is not in the repository; see
[CONTRIBUTING.md](../CONTRIBUTING.md#comparing-with-orcaslicer).

```
cargo parity list [filter]                 # cases, tags and models
cargo parity run [filter] [-v]             # build rslicer, slice, score, one line per case and a summary
cargo parity run infill --bin path/to/rslicer
cargo parity run benchy --bench            # time both slicers now, best of five; use it for any speed claim
cargo parity show cube-default             # every row of the last run, with the worst places
cargo parity diff cube-default -n 20       # first textual differences with layer and feature; an aid, not a verdict
cargo parity overlay cube-default --layer 12 [--feature "Sparse infill"] [--reference-only] [-o out]
cargo parity compare a.gcode b.gcode       # score any two files
cargo parity check a.gcode ...             # only the safety of any files, from either slicer
cargo parity reference [filter] [--force]  # fill the reference cache
cargo parity project tower-type1-rib       # the arranged plate as 3MF, to open in OrcaSlicer
```

A filter is a comma-separated list of tags and name fragments. Cases live in `crates/parity/cases.toml`, easiest first,
with Orca's names of settings, since they drive Orca too; results in `.reference/cases/<case>/{reference,rslicer}/`. Overlays are PNG and SVG: gray where both extrude, red where
only the reference does, blue where only rslicer does. Without `--layer` you get the worst layer.

`run` exits non-zero when a case fails. The time and memory columns are rslicer / OrcaSlicer, so below 1 is better.
Without `--bench` the reference cost comes from the cache, measured under whatever load the machine had then.

How it scores:

- Coverage forgives one pixel (0.05 mm) along edges. It is scored for all features together and for each feature alone;
  the latter needs 97%, because the border between two features may move without changing the print.
- **Joins of sparse infill.** Along the walls, it is often a tie which neighboring lines get joined, and the reference's own
  function decides otherwise when its lines come in another order. So on a layer whose coverage is off, sparse infill within
  0.6 mm of whatever else the reference prints there is left out of both coverage rows, but only if the sparse volume agrees
  within 4% and we have no more separate sparse paths than the reference. On such layers 4% is also the limit of the "Volume"
  row for sparse infill, as other joins have another length. Otherwise the layer counts as it is. The "Coverage" row says how
  many layers used this rule. Lightning infill gets no exemption. "Filament" counts all joins, so `infill-octagramspiral`
  fails there: on each layer the reference joins 1.7% more. Over all infill cases we leave 3% fewer separate paths, but in
  single ones more (`infill-quartercubic`, 18 layers with three instead of two).
- **Bridges over infill that turn.** Which way they run is often a tie (see "Direction of bridges over infill" below), and
  lines that run another way end elsewhere. Where a bridge turned but is as good as that of the reference, the rows
  "Volume", "Coverage", "Feature sets" and "Line directions" leave out bridges over infill, solid infill and sparse infill
  on that layer and the three above, and say on how many layers. As good means (`crates/parity/src/bridges.rs`): our lines
  hang free at most 10% longer on average, three quarters of each bridge are solid on the other side as well, and so is
  everything farther than half a mean span inside its edge. A bridge that is too narrow to have such an inside gets no
  exemption. "Filament" and all other features count as usual. "Bridge spans" tells how far the lines hang free, for
  information.
- **Organic support** is judged by what it holds, since its branches may stand elsewhere. Where the settings give organic
  trees, support is left out of the coverage rows and of the volumes per layer. The row "Support" takes their place
  (`crates/parity/src/holding.rs`): nothing in the air and nothing in the object (1 mm² in a whole print passes as rounding), at
  least as much of the steep overhangs above support as in the reference minus 1 point, and a total volume of support within
  15%. "Filament" leaves support out too, as its volume has that limit. All other features and rows are as strict as elsewhere.
- **Speeds of layers that cool.** The reference gives such layers less time than their filament needs (see "Cooling" below), so
  its speeds there are no measure. The "Speed" row leaves a layer out only if ours takes the needed time within 2% and the
  reference's is too short, and says how many those are. The row "Layer time" (`crates/parity/src/cooling.rs`) checks ours
  instead: it fails if one of our layers is more than 2% short of that time while slower lines could still add some.
- Rows beyond the table (line directions, jerk, layer commands) exist because coverage misses them: solid
  infill turned by 90 degrees still covers everything.
- A feature that only one side has on a layer is ignored if it holds less than 0.1 mm³, about 1 mm of line: rounding makes
  or drops such specks. The "Feature sets" row says how many were ignored. Their plastic still counts in the totals.
- Seams, travel distance and other matters of taste only warn.
- **Safety** is not a comparison. `crates/parity/src/safety.rs` runs our file on a pretend printer that shares no code with
  the slicer. A single violation fails the case, and `unstable` does not excuse it. It looks for: moves through
  plastic that is already printed; the toolhead, rod or lid in a finished object when printing by object; travels that pass
  less than 0.4 mm above a finished object; travels that
  sink from above the usual lift while they cross the plate; positions outside the printable area and height or in the
  excluded area, unless a template of the printer asks for them; lines where the printer feels for clumps on the nozzle
  (`clumping_detection.excluded_area`), if it does; extrusion below 170 °C or before the nozzle was waited for;
  a nozzle that has taken over from another one and prints more than 10 °C below its target, or any nozzle that prints below
  the least temperature of its filament, if nozzles heat and cool at the rates of the printer profile;
  more flow than the filament allows (forming a tip on the tower has its own limit); heaters left on at the end;
  placeholders and numbers that are none. Klipper macros are trusted: a file cannot tell what they do.
- Commands in start, end and layer G-code are compared word by word. Numbers may differ by 0.05 if either has a decimal
  point. Whole numbers (temperatures, tools, fan speeds), letters, the number of lines, and their order in start and end
  G-code are strict. The order of commands within a layer is not scored.
- The config block has to agree on every key but six: `flashforge_serial_number`, always empty here, since we keep the serial
  number of the printer out of files; `plugins`, `print_plugin_config_overrides`, `printer_plugin_config_overrides` and
  `slicing_pipeline_plugin`, always empty, since Orca's plugins are out of scope; and `flush_volumes_vector`, which the
  reference's command line leaves at eight values whatever the number of filaments, and which nothing reads.
  `filament_ids` may be empty in the reference alone: its command line knows only the id that the very file names, not the one
  that it inherits. Otherwise they are Orca's ids; only what goes to a printer of Bambu Lab has that maker's (`GFA00`).
- The reference ends a vase with a layer that does not rise and prints the last ring once more, with less and less plastic. We
  print the same ring as part of the last layer. Such a layer, at the same height and along the same lines as the one
  below, is scored together with it.
- Every printer in the manifest sets `curr_bed_type`, so that both sides slice for the same plate (see below).
- `unstable` in the manifest names rows that only warn for a case, because the reference does not repeat itself there or
  a rounding difference changes the outcome.

The reference repeats itself: slicing the corpus twice gave identical files apart from the timestamp, except for
`fuzzy-classic` (coverage 98.7% against itself) and `fuzzy-perlin` (seams only). So a failing row elsewhere is ours.

`tools/oracle` builds libslic3r from the reference source, to run C++ snippets against it and to dump the slices,
walls, fills and supports of each stage. See its README.

## Command line that `cargo parity` needs

The reference takes every setting as its own flag. We take profiles and key/value pairs instead:

```
rslicer slice [options] <model.stl|model.3mf>... --output-dir <dir>
```

| Flag | Meaning | Reference equivalent |
| --- | --- | --- |
| `--printer <file.json>` | printer profile | first part of `--load-settings` |
| `--process <file.json>` | process profile | second part of `--load-settings` |
| `--filament <file.json>` | filament profile; repeat once per filament slot, in order | `--load-filaments "a;b"` |
| `--filament-ids <1,2,...>` | filament of each model, 1-based | `--load-filament-ids` |
| `--set <key>=<value>` | override one option, key and value spelled as in a profile; repeatable | `--key-name=value` |
| `--output-dir <dir>` | where the G-code goes | `--outputdir` |

- Priority, lowest first: defaults, project settings, profiles, `--set`.
- `--printer`, `--process` and `--filament` usually take ids of our own presets. A `.json` file goes through the border to
  OrcaSlicer (`rslicer_orca::open::load_files`) and is a preset like any other from there on, so the corpus tests both the slicer
  and that border.
- Profiles are files from `resources/profiles/<vendor>/`. Resolve `inherits` by name within the vendor, then in
  `OrcaFilamentLibrary`.
- Models are dropped on the bed. A single model goes where the reference puts it. Several are arranged by `rslicer-arrange`,
  whose result differs, so cases with several models slice a project that the reference exported. A 3MF
  project keeps its placement and brings its own settings, so it needs no profile flags.
- Write the first plate to `<dir>/plate_1.gcode`. Exit 0 on success; otherwise exit non-zero with the reason as the last
  lines on stderr, which `cargo parity run` quotes.
- An unknown key or an unparsable value in `--set` is an error.
- The package is `rslicer-cli` and its binary is `rslicer`.

## Deliberate differences

- **Nearly coincident edges** are resolved correctly in polygon booleans. Clipper2 rounds as it sweeps and sometimes loses a
  sliver, misplaces a hole or leaves rings that cross; the reference has code to repair the results.
- **Offsets keep all points.** The reference first merges points closer than 0.5% of the offset distance, which can turn a
  narrow spike inside out. We only drop repeated points.
- **Lines along a clip boundary count as outside**, always. In Clipper2 it varies.
- **Layer height limits with mapped filaments.** Where `project.filament_to_extruder` feeds filaments to a few nozzles, the limits of adaptive
  layers and the height of raft layers come from the nozzle that prints the filament. The reference takes the nozzle whose
  number is that of the filament.
- **Flow ratios above 1** widen a line that has room to its sides. `Flow::with_cross_section` passes on the old area there, so
  nothing changes. It only matters where the spacing is wider than the line needs.
- **Lines of varying width** keep a width per vertex, with even changes in between. The reference cuts them into pieces of
  constant width in steps of 0.05 mm, and gives most of them the width of their thicker end. Our Arachne walls therefore take
  up to 0.9% less plastic where many lines change width.
- **Specks in Arachne corners.** Where the width of a corner is just at the limit for another bead, the reference prints a loop
  0.26 mm long in some corners and not in others of the same shape, as rounding has it (`brim-*`, layers 1 to 13). We
  print none, and widen the outer walls alike in all corners.
- **Narrow areas with Arachne** get the same beads as their mirror image. The reference's `discretize_parabola` forgets to mark the
  start of a curved edge if its loop did not reach it, so of two mirrored shapes one may get a single wide bead and the
  other two thin ones. With that mistake copied, the inner walls of `contoured`, `benchy-voron` and `benchy-lightning` agree
  within 1% instead of 4%. Such areas are also sensitive by themselves: in 464 of them from `p1s-petg`, the reference
  differs from itself by more than 1% in 22 if points move by 1 µm, and from ours in 27.
  A single area can flip on its own: one crescent of 3.9 mm² in `seam-aligned` gets between 3.30 and 3.72 mm² of lines from
  the reference after such moves, and 3.30 from us.
- **Solid infill beside narrow parts.** The reference grows the wide part of an area by half a line into the narrow one without
  taking that from the narrow one. The lines would be half a line apart at the border, but since the wide part is then a whole
  number of lines wide, rounding loses its last line, and they are one and a half lines apart: too little plastic
  instead of too much. Ours share a border and never lose a line, so all are one line apart.
- **Curled lines** are looked for in all outer walls. The reference skips each wall whose first piece hangs over, so it misses
  most of those that curl up. We slow down for more of them.
- **One wall on top** judges the cover above an island by its whole outline. The reference clips that outline to a box first and
  sometimes loses it, and then fills an area that should have walls (`benchy-x1c`, layer 159).
- **Extra walls on overhangs** start at the point that is anchored deepest. The reference means to do so, too, but compares
  yes and no instead of distances.
- **Extra walls on overhangs** print with the filament of the inner walls where there are any. They lie behind the outer wall
  and hold up the walls that follow, but the reference gives them the filament of the outer wall.
- **Fuzzy skin** draws its random numbers from the place of a wall, so it repeats itself. Voronoi noise keeps within its
  thickness; in the reference an integer overflow lets it reach three times as far.
- **Precise Z height** leaves a layer alone once it has reached the height limit. The reference goes on changing it.
- **Arranging** places the same parts differently, usually closer together. The room between two parts counts the brim or
  support of these two; the reference gives every part the widest tree support of all. Parts go into each other's notches, and
  a prime tower takes room only on plates that need one. Priority and filament groups work as they do there.
- **Room between objects printed one after another** is measured from what stands of the earlier object, with its support, to
  everything that the later one prints: brim, raft, support and skirt. The reference looks at the objects and skirts only, so its toolhead
  hits a finished object while it prints a brim or raft next to it, also on plates that it has arranged itself. The settings tell about most brims and rafts before slicing;
  the rest (automatic brims, support) is checked again once they are known. The error names both objects and the
  missing distance. Arranging leaves this room, and the command line arranges again with more of it if slicing finds
  that it was not enough. Positions that are given are never changed.
- **Objects left out during the print.** On a printer that can skip objects (`M624`, `M486`, `EXCLUDE_OBJECT`), nothing that
  follows an object relies on what was only said between its marks (`crates/gcode/src/stages/skips.rs`). Height, speed,
  accelerations, jerk, pressure advance, fans, temperatures, limits and flow are stated again before they are needed, unless they
  are certain either way or the same object goes on. Filament is pulled back equally far on both sides of each mark. Changes of
  filament and the G-code before a layer come after the end of the object before them, and the set of objects that a change
  is for includes those of later layers. Pictures in the middle of a line get no marks of their own, which would end
  those of the object. The reference restates the height at the start of a layer and an absolute E, no more: other objects
  may print with the settings, the retraction or even the filament of the one before. The comparison of commands therefore
  ignores `M624`, `M625`, fan speeds that are said again, and accelerations in the end G-code. `crates/engine/tests/suite/skips.rs` leaves out each object in turn.
- **Travels over finished objects** stay at least 0.4 mm above them, also with lifts off. The reference slides over
  them at exactly their height.
- **Cooling** slows layers to the time they really need. The reference takes the last E value for a length on lines that set a
  speed and carry no E, so with relative E it believes that layers take longer than they do; small layers come out up to 5% slower
  here (`brim-auto_brim` takes 3% longer). Waits in custom G-code do not count toward the layer time, as printers may skip them (time-lapse).
  With a minimum speed of 0, only the filaments with that setting are stretched.
- **Fan lead time** counts the time of arcs.
- **The pressure equaliser** looks at a whole run of lines rather than the last 128, includes the last line, and handles arcs.
- **Spiral vase** eases flow in and out with absolute E as well.
- **Progress (`M73`)** goes on to the end of multi-filament prints on Bambu printers, where the reference stops part of the way.
  It is not written into custom G-code.
- **G-code text** states speed and line tags anew in each layer, so layers can be formatted independently, and leaves out Z
  words that change nothing. Rounding of relative E is always carried on to the next line.
- **Pressure advance for RepRapFirmware** goes to the extruder that prints the filament.
- **ColPic thumbnails** wider than 512 pixels are scaled down. The reference shears them.
- **Skirts of height 0 loops.** `first_layer_print_min` and `first_layer_print_size` in the start G-code of printers that probe
  only below the print come from the first layer. Without any skirt loops the reference still uses the outline that a skirt
  would have, which includes the layers above it up to `skirt.layers`, so its area is up to 0.3 mm larger (`idler-mk4s`).
- **Skirts** stay on the bed: loops are cut at its edge, or left out with a message if there is no room. The reference prints
  them beside the bed. Any other move out of the printable space is an error, and there is no G-code.
- **Preheating** starts with the first layer if a tool change follows sooner than the preheat time.
- **Cooling idle nozzles** of Bambu printers with two nozzles (`nozzle.preheating`): the command to heat up, which stops the
  print for a moment, goes between two lines if there is a chance within 5 s, not into one. A nozzle that has no time to cool
  is still heated early, where the reference leaves it to the change. On the first layer a nozzle starts with the full
  temperature of that layer.
- **Line numbers** (`output.line_numbers`) only go in front of commands. The reference numbers comments and settings as well,
  so that no program finds them any more.
- **Files of strangers** can do less: commands in `output.post_processing_scripts` need consent, `output.filename_format` cannot choose a folder or an
  ending other than those of G-code, and settings about the connection to a printer are neither written to files nor read
  from them. See [THREAT-MODEL.md](THREAT-MODEL.md).
- **The plate** is the one that the profile of the printer names, or else the smooth PEI plate, also on the command line. The
  reference does so in its window only; its command line slices for a cool plate.
- **Order of filaments** wastes the least over all layers together, for any number of filaments. The reference looks one layer
  ahead and gives up on the optimum above eight. A custom order for a layer is kept exactly, also across nozzles.
- **Filaments for nozzles** are chosen by a search with a fixed number of steps, so the result is always the same. The
  reference searches until a time limit. On its golden cases ours scores from 1.2% worse to 5% better, except
  for three: a tiny one (6 s instead of 4 s), one that matches loaded colors, where we tell finer differences apart (19%
  worse by its measure), and another of these that takes less than half. Identical filaments may use different nozzles, and
  the nozzle on the main extruder only swaps with another if that wastes hardly more.
- **Purging into support** is decided for each copy and each part of the support.
- **A first layer more than 1 mm below Z 0** (height plus `bed.z_offset`) is an error, and so is a draft shield or high skirt around all objects
  that are printed one after another. The reference slices both.
- **All shipped printers slice** with their own presets, for one filament and for two, except for the printers with a belt,
  which are not supported. An ignored test of the command line checks each of them. The command line of the reference
  refuses about 45 of them for values out of range, its window takes any value of a preset:
  - Limits that presets break for a reason are wider here: `retraction.cut.length` (and the one of filaments) goes
    from 0, which never cuts, to 50 mm, and `extruder.printable_height` as high as `bed.printable_height`.
  - `line_width.bridge` in percent counts on the nozzle that prints the bridge, not on the largest one.
  - Four plain mistakes in presets get their sane meaning, with a warning: a fan at 255% or 1000% is one at 100%, and a
    filament that keeps 0.22% of its height keeps 99.78% (`validate::misprint`). The window of the reference writes `S650`
    for the first, and makes the print 450 times as high for the last. Any other value out of range is still an error.
  - The reference has no limits for 278 of the 470 options with numbers. Ours are far beyond any shipped preset; a test
    compares them with all of these.
  - Firmware retraction works with wiping: `G10` comes before the wipe, as the firmware pulls everything at once.
  - Prime towers work with absolute extruder positions.
  - Relative positions without `G92 E0` in the G-code for layers get one on Marlin, and `G92 E0` is fine with absolute ones.
  - Ooze prevention is left out with a warning if a tower is printed and all filaments share a nozzle.
  - Lines as wide as the layer is high are a warning. Narrower ones are an error.
- **Before the first line** the nozzle goes up to the first layer if the start G-code leaves it below, and only then across the
  bed, as in the reference.
- **Prime towers** share one design for all printers (`cargo run -p rslicer-engine --example towers` compares them):
  - Those of the generic design end with the last change of filament, like the others, instead of a layer above it.
  - All lines of a wipe are whole and meander from side to side, and each layer starts in the next of four corners. The
    reference has this for one design and turns the other around on every second layer.
  - A purge gets the volume it asks for, less what walls and fill of the layer take. The generic design with ribs deducts
    more than that in the reference: in `tower-type2-rib` about 97 of 118 mm³ are purged. Ours takes 6% more filament there.
  - Towers with ribs are as small a square as the rows allow.
  - A tower with blocks for several kinds of filament keeps its depth up to the top. Ribs always run along the diagonals
    of the lowest layer, so nothing hangs over where a tower gets less deep.
  - Without sparse layers, the brim is below the first layer with a change, on all printers.
  - Without sparse layers, the nozzle goes down to the tower only if nothing in reach of the toolhead stands in its way.
    Otherwise the tower gets all its layers, with a note. The reference refuses to slice. The nozzle is only below the print
    when it is above the tower.
  - A tower that overlaps an object, its support or the edge of the bed is an error that names the object. The command line, and the
    app until the user has placed the tower, move it to the closest free place first. The reference only keeps it on the bed.
  - Fewer changes on the busiest layer make a smaller tower: `p1s-ams-tower` has as many changes as the reference, but
    never two on a layer, so its tower takes a third less on the first layer and overlaps by about half.
  - `M220` only sets the speed back to 100% on Marlin, which can restore it. After priming there is no pause.
  - Every wipe speeds up to the speed that is set. The reference's tower for Bambu printers stays at 80 of the 90 mm/s. Travels on
    the tower always have the travel speed.
  - The nozzle waits for the end of all moves (`G4 S0`, `M400` in Klipper) once in a change: when the filament was pulled out,
    so that no tool change begins too soon. The reference also waits before each temperature and at the end of each stay,
    where a wait does nothing but let the nozzle ooze.
  - The tower of a tool changer has the default acceleration. In the reference it has whatever was set last.
  - Pressure advance stays on while nozzles of a tool changer ram. The reference turns it off, also where nothing turns it on
    again. For the tip of a filament that is pulled out it is off here as well.
  - The nozzle comes down to the first layer at the first line. The reference comes down first and then travels.
  - The last filament is always rammed before it is pulled out, also above the end of a lower tower.
  - The size shown before slicing comes from the same planner as the tower, so it is exact if all filaments print on one
    layer in the order of the list. Usually it is larger than the tower turns out.
- **Ends of sparse infill** are linked along the walls, the nearest first. In regular patterns many links are equally long, and
  rounding below 1 nm decides which come first; each choice moves all that follow. So on some layers our links run between
  the other pairs of lines, often as a mirror image. The lines themselves are the same: away from the walls (0.6 mm),
  coverage is 99.5% or more for all patterns but lightning. Such a layer can hold up to 4% more or less infill.
  The reference's own function gives 1 to 5 paths for the same lines, depending on the order they come in. Ours tries more
  orders and keeps the one with the fewest paths, so there are 2% fewer than in the reference.
- **Direction of bridges over infill** follows the lines below that are nearest to the edge of the bridge. Over a grid or
  cross hatch, two directions often have about the same number of votes. The reference's `determine_bridging_angle` then
  turns the bridge if points move by 1 µm, or if the outline merely starts at another corner, as it skips the last edge and
  a line takes a vote as a whole. Ours counts by length and shares votes between lines that are nearly as close. If another
  direction has at least 70% of the most votes, the one wins in which the lines hang free for the shorter way. Moving the
  points of 282 bridges of our test prints by up to 1, 5 and 20 µm turns 7, 19 and 42 of them, and 34, 47 and 69 with the
  rule of the reference. Of several directions with the same span (5%), it is always the same one. A bridge that turns ends
  elsewhere, so those on the next layers move too.
  Lines that would run along those below, or cross them late, are then turned by 15 degrees to the side where they hang free
  for less, if that is less than 90% (`infill-concentric`: 4.4 instead of 8.8 mm).
- **Limits on areas** are sharp. In `idler-rrf` and `idler-repetier`, layer 127, sparse infill of 15.1 mm² stays in the reference. Ours
  is a bit smaller there, so it falls below the limit of 15 mm² and becomes solid, and the bridge lies on that layer instead of the next.
  In the `seam-*` cases, layer 37, one leg of the model is solid in ours and sparse in the reference, whose other leg, its
  mirror image, is solid.
- **Jerk of inner walls that hang over** is that of inner walls. The reference forgets them and uses the default (`overhang-walls`).
- **Purge volumes of printers with two nozzles** start from the minimum of each nozzle. The reference's command line takes that of
  the first nozzle for both (`dual-nozzle`).
- **Lightning infill**:
  - Trees begin at places in a seeded random order. The order in the reference depends on how its library sorts, since
    its comparison contradicts itself. Both hold up the same areas, but no branch is in the same place.
    The amount varies by about 10% either way with the order alone.
  - Branches are cut where they cross the wall. The reference passes end points where a function takes directions, and
    cuts some branches at random places.
- **Expanded surfaces**, such as tops and bridges, have finer arcs, so small ones are 1% to 2% larger.
- **Contouring in Z** measures heights from the object, not from the raft below it. On a slope a line gets the plastic for
  the mean of the heights at its ends. The reference takes the height at the end, so tops hold 0.7% more there (`contoured`).
- **Support** reads only what slicing made, so no setting of walls or infill computes it anew, unless it reads that setting.
  Where the reference reads infill and bridges, ours finds them again from the outlines. Infill held at one end is not a bridge.
- **Overhangs** are looked for in the same way whatever the size of the model. The reference stops looking for sharp tails and
  small overhangs when that takes long.
- **Organic support** has branches in other places, so it is scored by what it holds (see above;
  `cargo run --profile fast -p rslicer-support --example support-parity quality` measures the same before there are lines):
  - Tips below interface are as far apart as they are wide. Branches merge in a fixed order, neighbors first, so the
    result is always the same.
  - Branches at most 1 mm apart are linked by a line there and one back, never in a circle, so that the outline of all still
    runs around each one. The nozzle therefore retracts less: 923 instead of 1107 times in `p1s-tree-support`, 4177 instead
    of 4960 in `bunny-organic`. Merging branches earlier would save as much, but only with thinner trunks.
  - Whether an outline gets a second one is up to the size of each thick part, not of all that is linked.
  - Branches may climb past layers where they cannot be placed, and take steps of limited size next to walls.
  - Interface at the foot of all branches starts with their lowest layer. The reference leaves out one more layer below some.
- **Slim, strong and hybrid trees** hold every overhang of a cluster. The reference loses the second one on a layer. Trees of
  the hollow pattern hold up holes without moving anything sideways. Lightning branches are spaced by the width of
  support lines rather than that of the first region's infill.
- **Lines of support** that nothing carries lie on parts of the outline that a simpler rule picks, which gives up to 5% more
  plastic on layers of small columns. Lines above contacts are thinned also where the contacts were merged into the base.
- **Brims** of auto width look at the bodies that stand apart, and at the worst material of an object. Brims keep off support by its
  outline. They combine when they touch, whatever the skirts are, but not when objects print one after the other. A painted
  ear belongs to the nearest island. Brims stay on the part of the bed that their nozzle can reach.
- **Seams**:
  - Of places that are equally good, the one farthest to the back right wins. The reference takes whichever comes first.
  - Corners are judged by whether a wall surrounds a hole, not by the direction it is drawn in.
  - Painted zones begin and end exactly where the paint does, and how much of a wall they cover is measured along the wall.
  - Aligned seams follow a spline fitted in double precision.
- **Order of islands** is improved by turning around parts of the tour until that stops helping, which also removes all crossings.
  With a prime tower a layer ends near it. The reference means to do so, too, but mixes up units and ends near the origin.
- **Lines without a fixed order**, such as infill, are ordered all together, also across regions that print one after the other.
- **Lines of varying width** get their flow and speed line by line, so the limit for volumetric speed holds everywhere. Lines
  in a row whose speeds would differ by no more than 1 mm/s share the lowest one.
- **Custom G-code** that changes the height of the nozzle is followed, so the next travel starts from where the nozzle really is.
- **Travels never sink on the way.** From any height above the target the nozzle crosses first and goes down there. The
  reference sinks along the way from above a finished object to the next one. If custom G-code leaves the nozzle lower
  than the print, or a tool change might have, it first rises above everything printed so far.
- **Wiping back over a slope** (`z_contouring.enabled`) happens at the height of its highest point. The reference wipes at the height
  of its end, through the ridge.
- **Avoiding walls**:
  - Detours follow the walls at up to 1.5 times their distance, and closer in narrow parts. The reference varies the
    distance from point to point.
  - Travels between objects or copies stay straight. The reference leads them around holes only.
  - Travels that go around an excluded volume choose the side that stays on the bed.
- **Wiping inward** follows the outer wall at one distance, up to the inner wall. The reference tries up to five kinds of ways and
  scores them. In `wipe-inward` both wipe inward after 97% to 98% of outer walls, with the same distance of 0.2 mm.
- **Loading time** counts only where the file chooses a filament.
- **Packages for printers** (`.gcode.3mf`) have the model of the printer and the ids of filaments, translated to those of Bambu
  Lab. The reference does this in its window, but its command line leaves them empty. The other differences are deliberate:
  layers that print nothing are not listed, `filament_maps` has an entry for each filament, the layout has the numbers by which
  the G-code knows the objects and the size of the prime tower, `pick_1.png` has exactly these numbers as colors, and the
  settings do not say how to reach a printer. `crates/engine/tests/suite/package.rs` compares the rest.
- **Limits.** Paint finer than a million pieces is made coarser, outlines with crowded corners are offset in two steps, and layers
  whose edges cross each other more than 262,144 times are refused (`docs/THREAT-MODEL.md`). The reference takes any time and memory.
- **Calibrations** have the purpose and the ranges of the reference's, but pieces of our own with the values on them, and
  settings on their plate that switch off whatever would spoil the result. The temperature tower covers the range of the
  filament, maximum flow runs from 0.3 to 2 times the present limit as far as the printer can move, and results are written into
  the filament that was tested. Retraction, VFA, input shaping, cornering and the lines and patterns for pressure advance are
  not offered.

## Results

The whole corpus on 24 December 2026: 134 cases, 63 pass, 10 warn, 61 fail. Safety finds nothing in ours, except in
`cutter-kobra3`: that printer heats with a command of its own (`G9111`), which the check does not know. Geometric
means of rslicer / OrcaSlicer: wall time 0.18 (this run on a busy machine; the reference from the cache), peak memory 0.22, free
span of bridges over infill 0.96. A case fails if a single row does, so most of these prints agree to more than 99.8% in coverage.

On 25 December 2026, with the presets of the corpus read through the border to OrcaSlicer, the counts and all rows are the same.

| Cases that fail | Rows | Cause |
| --- | --- | --- |
| `infill-quartercubic`, `infill-graded-distance_warp`, `-smooth_blend`, `-lobes`, `-normal_z`, `infill-double-adaptivecubic`, `hole-arachne`, `bridge`, `voron-cube`, `vertical-shells-*` (3) | Volume, Coverage or both | Joins of sparse infill where our order gives more paths or a volume more than 4% off. `vertical-shells-ensure_moderate` also has turned bridges and narrow solid areas |
| `infill-octagramspiral` | Filament | Joins: the reference has 1.7% more sparse infill through them |
| `infill-lightning`, `infill-double-lightning`, `benchy-lightning` | Feature sets, Volume, Coverage; `infill-double-lightning` also Filament, Retractions, Travel distance | Trees in a random order |
| `contoured`, `contoured-ironing`, `benchy-voron`, `benchy-x1c`, `p1s-benchy` | Volume; Feature sets but for `benchy-voron`; Coverage in `contoured*` | Narrow areas with Arachne, which the reference fills unlike their mirror image; a bridge that begins one layer earlier or later |
| `seam-*` (5), `avoid-walls`, `wipe-inward`, `idler-*` (9), `p1s-petg` | Volume, Coverage; Feature sets in `idler-rrf`, `-repetier`, `-delta` | Turned bridges that cover more or less than the reference's, narrow solid areas, limits on areas (15 mm²) |
| `idler-rrf`; `idler-repetier`, `idler-delta`, `avoid-walls` | Speed; Time | Slowing down for lines that curl up |
| `idler-repetier` | Layer commands | Acceleration for the bridge that is on another layer |
| `idler-mk4s` | Start G-code | Outline of a skirt without loops |
| `adaptive-layers` | Config block | `different_settings_to_system`: the project declares a change of a process that the case replaces, and the reference keeps the note |
| `idler-mk4s`, `tower-type2-*` (3), `dual-nozzle` | Config block | `extruder_variant_list`: a printer has all its types of nozzles here, where Orca has another preset for some, or another order. The nozzle that prints is the same |
| `toolchanger`, `dual-nozzle` | Config block | One value for each tool where the reference leaves one or none (`extruder_max_nozzle_count`, `grab_length`, `physical_extruder_map`, `extruder_bed_exclude_volumes`), and `10` for `10.0` in `filament_ramming_parameters`; `flush_volumes_matrix` of `dual-nozzle` on purpose, see below |
| `overhang-walls` | Jerk | The reference forgets inner walls that hang over |
| `brim-auto_brim` | Time | The reference gives small layers less time than they need |
| `support-grid`, `support-tree_*` (3) | Volume, Coverage | Simpler outlines of supports, and overhangs that the reference loses |
| `support-organic` | Time (+2.4%) | 13% more plastic in supports: on layers 96 to 120 ours have four branches, the reference's two |
| `p1s-tree-support` | Coverage, Start G-code | The bridge of layer 32 runs across the reference's, and corners below it are filled differently; the probed area follows the branches |
| `bunny-organic` | Feature sets, Start G-code | Small interface areas on branches; the probed area |
| `tower-type1-*` (2), `tower-type2-*` (3), `flush-into-infill`, `support-interface`, `toolchanger`, `dual-nozzle`, `p1s-ams-tower`, `cutter-*` (3) | many | One design of prime tower for all printers. `dual-nozzle` also purges by the least volume of each nozzle |

Warnings: Travel distance in `infill-supportcubic`, `infill-double-honeycomb`, `thin-classic` and `plate-by-layer`; Seams in `spiral-vase`
and `brim-*` (4); `fuzzy-classic`, where the reference does not repeat itself.

Not explained one by one: small differences of single layers in the `idler-*` and `seam-*` cases. They were sampled only, and the samples were narrow areas and bridges.
