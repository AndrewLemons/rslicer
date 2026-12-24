# Parity with OrcaSlicer 2.5.4

**Same model + same settings → the same print.** We match what the reference *means*, not its bits. Toolpaths should do the
same things in the same places at the same speeds; the digits, vertex order and tie-breaking may differ.

## What counts as a match

| Aspect | Target against the reference |
| --- | --- |
| Layers | same count and heights |
| Features per layer (walls, infill kinds, support, skirt, ...) | same set |
| Extruded volume per layer and feature | within 1% (tiny features: within one line width of path) |
| Coverage: rasterised extrusion per layer | ≥ 99% overlap at 0.05 mm |
| Speeds, accelerations, temperatures, fan, retraction, flow | same rules applied, same values to printed precision |
| Total filament / estimated time | within 0.5% / within 2% |
| Start/end/tool-change G-code and config block | same commands and values |
| Seam position, order of islands and lines | same strategy; ties may resolve differently |

A difference that comes from us doing better (fewer artefacts, less travel, a reference bug fixed) is welcome. Record it
under "Deliberate differences" below. A difference we cannot explain is a bug.

Measure first, explain second, and do not chase rounding. Never make code worse to win a digit: no emulation of libc++ sort
order, hash iteration order, FMA or Eigen evaluation order.

We do require **determinism**: the same input gives byte-identical output from rslicer on every run and thread count. Use
stable sorts or total orders, `f64::total_cmp`, no hash-map iteration that reaches the output, and seeded RNG.

## Tools

`cargo parity` slices a corpus with both slicers and scores the table above, plus wall time and peak memory for each.
The reference is the official app, native arm64.

## Deliberate differences

None yet.
