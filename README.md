<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.svg">
    <img src="assets/logo.svg" width="300" alt="rslicer">
  </picture>
</p>

<p align="center">A free and open source slicer for 3D printers, written in Rust.</p>

<p align="center">
  <a href="https://github.com/AndrewLemons/rslicer/actions/workflows/ci.yml"><img src="https://github.com/AndrewLemons/rslicer/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-2B59E8" alt="License: AGPL-3.0"></a>
</p>

![A plate with some objects, the printer, filaments and five dials for the settings](docs/images/prepare.png)

rslicer turns 3D models into G-code. It has a desktop app and a command line. The way it slices is based on
[OrcaSlicer](https://github.com/OrcaSlicer/OrcaSlicer) 2.5.4, and we compare our G-code with Orca's. The interface, the preset
format and the structure of the engine are our own.

> [!WARNING]
> rslicer is at an early stage. The only real printer it has run on is a Bambu Lab P1S, which printed a small part. Check
> the preview before you print, and do not leave the printer alone.

## What it does

- Five dials (Strength, Supports, Surface, Speed and Adhesion) change the most common settings. Each one opens to show the settings
  behind it. A search finds all the others by name, or by a problem such as stringing.
- If an object needs supports, the app says so before you slice and offers a button to turn them on.
- The preview lists how long each kind of line, each filament change and all travel take.
- Each preset is a TOML file that contains only the values that differ from its parent. The [library](library) covers
  printers from 72 makers. You can also import presets from OrcaSlicer and Bambu Studio.
- The app shows you custom G-code in a project from someone else before it uses it. The
  [threat model](docs/THREAT-MODEL.md) lists what files may do and their limits.

| | |
| --- | --- |
| ![The preview in the dark theme, with a list of times and a ruler of layers](docs/images/preview.png) | ![Painting supports onto a sphere](docs/images/paint-supports.png) |
| Preview of a sliced plate | Painting supports |
| ![Three printers with their state, progress and spools](docs/images/printers.png) | ![Strength opened into its settings, two of them changed](docs/images/settings.png) |
| Printers on the network | The settings behind the Strength dial |

## Status

| | |
| --- | --- |
| Slicing | Classic and Arachne walls, all of Orca's infill patterns, normal and tree supports, several filaments with a prime tower, seams, ironing, arcs and cooling |
| Comparison with OrcaSlicer | Of 134 test cases, 63 pass, 10 pass with warnings and 61 differ in at least one measure. [PARITY.md](docs/PARITY.md) lists the causes and the deliberate differences |
| File formats | 3MF, STL, OBJ, AMF, PLY, glTF, Draco, SVG and STEP |
| Printer connections | Bambu Lab in LAN mode, Moonraker (Klipper), OctoPrint and similar hosts. Except for the P1S, we have only tested them against simulated printers |
| Systems | We develop on macOS. The automated tests pass on Linux. Nobody has tried the app on Linux or Windows yet |

rslicer will not include Bambu Lab's proprietary network plugin, cloud accounts or OrcaSlicer's Python plugins.

## Install

Download rslicer from the [latest release](https://github.com/AndrewLemons/rslicer/releases/latest). Each archive has the app
and the command line:

| System | File |
| --- | --- |
| macOS 11 or later, Apple silicon | `rslicer-<version>-macos-arm64.zip` |
| Linux, x64 | `rslicer-<version>-linux-x64.tar.gz` |
| Windows, x64 | `rslicer-<version>-windows-x64.zip` |

To build it yourself you need [rustup](https://rustup.rs), which downloads the right version of Rust.
[CONTRIBUTING.md](CONTRIBUTING.md#setting-up) lists what else each system needs.

```sh
git clone https://github.com/AndrewLemons/rslicer && cd rslicer

cargo xtask bundle                                     # macOS: target/bundle/rslicer.app
cargo build --release -p rslicer-app -p rslicer-cli    # Linux and Windows: two programs in target/release
```

rslicer has its own data folder and does not change OrcaSlicer's. It collects no usage data. Once a day the app asks GitHub
whether there is a newer version. You can turn that off in the preferences.

## Command line

```sh
rslicer preset list --kind printer --search p1s
rslicer slice part.stl --printer bambu/p1s --output-dir out
rslicer slice part.stl --printer bambu/p1s --nozzle 0.6 --process bambu/standard-0.30 \
    --filament bambu/generic-petg --set sparse_infill.density=20% --output-dir out
rslicer slice project.3mf --output-dir out             # uses the settings in the project
```

`--printer`, `--process` and `--filament` also accept a `.toml` file of rslicer or a `.json` file of OrcaSlicer. `--json`
prints results as JSON. `rslicer --help` lists all commands.

## Speed and memory

Time and peak memory for slicing a model to finished G-code with both command lines:

| Print | OrcaSlicer 2.5.4 | rslicer |
| --- | --- | --- |
| 3DBenchy, Voron 2.4 | 0.72 s, 321 MB | 0.27 s, 111 MB |
| 3DBenchy, Bambu Lab X1 Carbon | 0.89 s, 374 MB | 0.32 s, 120 MB |
| 3DBenchy, Bambu Lab P1S | 0.92 s, 376 MB | 0.31 s, 123 MB |
| Stanford bunny with organic supports | 2.3 s, 973 MB | 1.3 s, 180 MB |

We measured this on 2026-12-27 on an Apple M4 Pro, with the fastest time and the highest memory of five runs. In all four
prints our G-code still differs from Orca's in at least one measure. `cargo parity run perf --bench` repeats the measurement.

The engine slices a ball of 1 million triangles in 1.0 s and one of 23 million in 1.3 s.
[ARCHITECTURE.md](docs/ARCHITECTURE.md#performance-and-memory-budget) has more on large models.

## Contributing

We welcome [bug reports](https://github.com/AndrewLemons/rslicer/issues/new/choose), presets and code. Tests on other printers,
on Linux and on Windows help the most right now. [CONTRIBUTING.md](CONTRIBUTING.md) explains how to start, and
[docs/](docs/README.md) describes how rslicer works. Ask questions in the
[discussions](https://github.com/AndrewLemons/rslicer/discussions), and report security problems [privately](SECURITY.md).

## License

rslicer is licensed under the [GNU Affero General Public License, version 3](LICENSE). It is derived from
[OrcaSlicer](https://github.com/OrcaSlicer/OrcaSlicer), which is derived from
[Bambu Studio](https://github.com/bambulab/BambuStudio), [PrusaSlicer](https://github.com/prusa3d/PrusaSlicer) and
[Slic3r](https://github.com/slic3r/Slic3r). Thank you to everyone who worked on them. rslicer is not affiliated with these
projects or with any printer maker.
