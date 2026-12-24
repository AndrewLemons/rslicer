# Oracle: call the reference's C++ directly

Builds OrcaSlicer 2.5.4's `libslic3r` (native arm64, `-O3`, no GUI) from the untouched source in `.reference/orca-v2.5.4`,
so a porting question can be answered by running the original function. A development aid only: never linked into rslicer.

```sh
tools/oracle/build.sh                                  # once: about 8 min, 600 MB in .reference/oracle-build
tools/oracle/run.sh tools/oracle/examples/offset.cpp -0.4   # compile (about 5 s, then cached) and run a snippet
tools/oracle/run.sh tools/oracle/examples/arachne.cpp
tools/oracle/dump.sh cube-default                      # every pipeline stage of a parity case, as text
```

**Snippets** are ordinary C++ files with a `main`; include `oracle.hpp` for printing (`oracle::print` for points, expolygons
and extrusions, in mm, exact to 1 nm) and for loading models and settings. Put throwaway ones in `.reference/tmp`. Compiled snippets pile up in `.reference/oracle-build/build/snippets`; delete that directory freely.

**Stage dumps** go to `.reference/cases/<case>/stages/`: slices, perimeters and fill areas, typed fill surfaces, fills,
ironing, support, tool order, skirt and brim, plus the G-code. One file per object and stage, so two dumps diff well.
Files are written the moment a stage finishes, before later stages modify the same data.

**Trust:** the probe is the same source under a newer compiler, so rounding differs. Most cases match the official app's G-code
line for line or in all but a few digits. Not so: arcs are grouped differently, random seams move, and organic supports may
merge other branches (`bunny-organic`: 98.1% coverage). `dual-nozzle` gets extra per-layer M-codes, because the CLI fills in
filament-switcher data that `stages.cpp` does not. The official app has the last word.

**Not built** (`stubs/`): STEP, SVG, Draco and Assimp import, texture painting, SLA hollowing. Calling one throws.
