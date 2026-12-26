<img src="assets/icon.svg" width="64" height="64" alt="">

# rslicer

A slicer for 3D printers: it turns models into G-code. rslicer is a rewrite in Rust of
[OrcaSlicer](https://github.com/OrcaSlicer/OrcaSlicer) 2.5.4. The same settings and the same model should give the same
print, from a program that is faster, needs less memory and is easier to use. It comes with OrcaSlicer's profiles of
printers and filaments and contains no C or C++.

![A plate with some objects, the printer, filaments and five dials for the settings](docs/screenshots/model.png)

The plate fills the window, and everything else rests on it: plates and objects at the left, what to print with at the right,
tools at the bottom, and one button at the top that is always the next step. Five dials (*Strength*, *Supports*, *Surface*,
*Speed*, *Adhesion*) set the real settings behind them; all 661 of those are one click or one search away.

| | |
| --- | --- |
| ![Toolpaths with where the time goes, warnings and the layer rule, in the dark theme](docs/screenshots/toolpaths-dark.png) | ![Painting supports onto a sphere](docs/screenshots/stage-tool-supports.png) |
| **Preview**: time, cost, where the time goes, and what would make the print better | **Tools** work on the plate, with their options in a strip above the dock |
| ![Three printers with their state, progress and spools](docs/screenshots/printers-three.png) | ![Strength opened into its settings, two of them changed](docs/screenshots/in-dials.png) |
| **Printers** on the network: watch, load and look after them | **Settings**: a dial opens into its rows, and what was changed is marked |

## Status

Early development. **Do not leave a printer alone with its G-code yet.**

- Slicing works from model to G-code: walls (classic and Arachne), all infill patterns, supports, prime tower, seams,
  ironing, arcs, cooling. We compare it with OrcaSlicer over 131 cases. Judged strictly, 50 pass, 3 are close and
  78 still differ in at least one measure. Many of the differences are deliberate or small, but not all of them are
  explained. [docs/PARITY.md](docs/PARITY.md) tells how we judge and lists what we do differently on purpose.
- The app and the command line work on macOS, the only system they have run on. The code is written for Linux and Windows
  as well, but nobody has run it there.
- Connections to printers (Bambu Lab in LAN mode, Klipper with Moonraker, and OctoPrint and similar hosts) are tested
  against simulated printers. The only real one so far is a Bambu Lab P1S, which has printed one small part:
  [docs/P1S-TEST.md](docs/P1S-TEST.md) has the state.
- There are no releases, and settings and files may still change.

## Build

You need [rustup](https://rustup.rs), which fetches the right version of Rust, and Apple's command line tools on macOS. For Linux, see [docs/PACKAGING.md](docs/PACKAGING.md).

```
cargo xtask bundle                       # macOS: target/bundle/rslicer.app, with the command line inside
cargo build --release -p rslicer-app     # target/release/rslicer-app
cargo build --release -p rslicer-cli     # target/release/rslicer
```

## Use

**App.** Start `rslicer.app`, add models, choose the printer, filament and quality, then slice. It keeps its data in a folder
of its own and does not touch OrcaSlicer's; `--datadir <folder>` chooses another one. It opens 3MF, STL, OBJ, AMF, PLY,
glTF, Draco, SVG and STEP.

**Command line.** `rslicer --help` lists everything, and `--json` gives results for scripts.

```
rslicer preset list --kind printer --search p1s
rslicer preset list --kind process --for bambu/p1s
rslicer slice part.stl --printer bambu/p1s --output-dir out
rslicer slice part.stl \
    --printer bambu/p1s --nozzle 0.6 --process bambu/standard-0.30 --filament bambu/generic-petg \
    --set sparse_infill.density=20% --output-dir out
```

Without `--process` and `--filament`, the maker of the printer decides. Each of the three also takes a file: `.toml` of ours, or
`.json` of OrcaSlicer. `rslicer preset import` takes presets of OrcaSlicer and Bambu Studio over for good.

A project (3MF) brings its own settings: `rslicer slice project.3mf --output-dir out`. `--package` also writes the
`.gcode.3mf` that Bambu Lab's printers take.

## Speed and memory

From start to finished G-code with the command lines of both programs, on 2026-12-24:

| Case | OrcaSlicer 2.5.4 | rslicer | Time | Memory |
| --- | --- | --- | --- | --- |
| `benchy-voron`: 3DBenchy, Voron 2.4 | 1.8 s, 333 MB | 0.85 s, 132 MB | 0.47 | 0.40 |
| `benchy-x1c`: 3DBenchy, Bambu Lab X1 Carbon | 2.3 s, 379 MB | 0.91 s, 141 MB | 0.40 | 0.37 |
| `p1s-benchy`: 3DBenchy, Bambu Lab P1S | 2.7 s, 382 MB | 1.1 s, 142 MB | 0.41 | 0.37 |
| `bunny-organic`: Stanford bunny, organic supports | 6.8 s, 974 MB | 5.0 s, 162 MB | 0.73 | 0.17 |

Both ran five times on an Apple M4 Pro with 24 GB. Time is the fastest run, memory the largest resident set of all runs.
**The machine was busy with other builds**, so the seconds are longer than on a quiet one, and the ratios are only
rough. OrcaSlicer is the official build for Apple silicon. In all four cases our G-code still fails at least one measure of the
comparison. To repeat it with the reference app in `.reference`: `cargo parity run perf --bench`.

## Deliberately missing

- Bambu Lab's proprietary network plugin, and with it printing through their cloud
- the accounts and cloud services of Bambu Lab and Orca
- OrcaSlicer's Python plugins

## Documentation

- [ARCHITECTURE.md](docs/ARCHITECTURE.md): the crates and the decisions behind them
- [PARITY.md](docs/PARITY.md): what must match OrcaSlicer, and the tools that check it
- [SECURITY.md](docs/SECURITY.md): what files of strangers may and may not do
- [DESIGN.md](docs/DESIGN.md): the design of the app
- [PRESETS.md](docs/PRESETS.md): preset files, libraries, versions and the commands for them; [SETTINGS.md](docs/SETTINGS.md) lists every setting
- [PROFILES.md](docs/PROFILES.md): how the presets were made from those of OrcaSlicer
- [PACKAGING.md](docs/PACKAGING.md): the app bundle, other systems, licenses of dependencies

## License

GNU Affero General Public License, version 3: see [LICENSE](LICENSE). rslicer is derived from OrcaSlicer, which is derived
from Bambu Studio, PrusaSlicer and Slic3r, all under the same license. `cargo xtask notice <target> <file>` writes the notices of
everything else it contains. rslicer is not connected with any of these projects or with the makers of printers.
