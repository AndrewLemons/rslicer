# Vendor profiles

rslicer uses the printer, filament and process presets that OrcaSlicer collects from vendors: 72 vendors, 12,000 presets,
450 printer models. In Orca they are 15,000 JSON files. Here they are three things in `crates/orca/data`, compiled into
the program:

| File | Size | Contents |
| --- | --- | --- |
| `profiles.pack` | 0.7 MB (25 MB as JSON) | all presets and printer models |
| `assets.pack` | 10.8 MB (26 MB) | pictures of printers, meshes and textures of beds and hotends that a model refers to |
| `flush/*.txt` | 15 KB | measured purge volumes between colours |

Nothing reads `.reference/` when rslicer is built or run. Programs that do not call `Assets::embedded` (the command line)
do not contain the assets.

## Updating

```sh
cargo xtask pack-profiles                       # from .reference/orca-v2.5.4/resources/profiles
cargo xtask pack-profiles <resources/profiles>  # from another version of Orca, or an edited copy
cargo xtask unpack-profiles <directory>         # the JSON files again, to edit them
```

`pack-profiles` prints mistakes it finds in the profiles: missing parents, values nobody can read, options that no longer
exist. The output only depends on the input, so an unchanged tree gives unchanged files. Run it as well after renaming an
option in `rslicer-config` or changing the format; the test `embedded_settings_are_current` says when it is due.

The profiles are licensed under the AGPL like rslicer itself. JSON is the form to edit them in, and `unpack-profiles`
restores it completely, without the settings that no version of the slicer knows.

## Why this form

- **Settings stay as the files state them**, with links to parents, not merged. Merged presets would be 50 times larger, and
  the interface needs to tell where a value comes from.
- **The index is separate from the settings.** Names, models, materials, inheritance and compatibility answer all searches
  and lists. It opens in 2 ms and takes 3 MB of memory.
- **Settings are compressed per vendor** and read when a preset of that vendor is first used (1 ms for the largest). Equal
  settings are stored once per vendor: a preset is a list of numbers.
- **Resolved presets are not cached.** Merging a preset with its parents takes 0.03 ms on average.

The format is described in `crates/orca/src/pack/mod.rs`. It is private: no compatibility between versions is needed,
since the reader and the file are always built together.

## Conversion to the new library

`cargo xtask convert-orca` turns all of this into `library/`, the presets of [PRESETS.md](PRESETS.md), and proves the result.
It writes the folder anew, so changes made there by hand are lost, and a second run changes nothing. The code is
`rslicer_orca::convert` (feature `convert`); a test does the same in a temporary folder.

| Orca | New |
| --- | --- |
| a preset for each printer and nozzle | one file for each product, with `[[when]]` tables for what differs |
| `Generic PETG @Creality ...` | `creality/generic-petg`: whoever maintains a preset has a file for it, which `replaces` `generic/petg` where Orca hides that |
| `fdm_...` bases | bases by material, maker and firmware, made from what the presets have in common |
| model files | `[printer]`, with pictures and beds as files in `assets/` |
| names, former names, `filament_id`, `setting_id` | `interop/orca.toml` |

Three proofs read the written files back: `check` compares each setting of each preset on each printer that it is offered
for, for every tool, nozzle and mode, and that no other presets are offered. `prove` compares whole configurations from
`Libraries::compose` with those of `Selection::full_config`. The library check finds dangling references.

What differs on purpose is listed by `Deviation`, counted in the output and asserted in the test: mistakes in the profiles,
such as default presets that do not exist, and things that Orca keeps as printers but are nozzles. Two things are lost:
the models of hotends, and through which program a printer is reached (`host_type`, `printer_agent`), since connections
are not part of presets.

## User presets

`Catalog::open` takes a folder with the layout of Orca's `user/default`, and writes files that Orca reads:

```
<folder>/{machine,filament,process}/<name>.json       changes to the parent preset
<folder>/{machine,filament,process}/base/<name>.json  presets without a parent
<folder>/{machine,filament,process}/<name>.info       identity in Orca's cloud; we only keep it
<folder>/_local/<bundle>/                             imported bundles, with a bundle_metadata.json
```

Where we differ from Orca on purpose:

- Files that cannot be read are reported and stay. Orca deletes them.
- Renaming a preset updates the presets that are based on it or name it as compatible.
- Exports leave out the passwords and keys of printers.
- Importing a bundle again replaces it as a whole.
- Presets of a project keep their changes per filament slot. Orca invents a new preset for each changed slot.

`Catalog::import_installation` copies presets and bundles from the data folder of OrcaSlicer or Bambu Studio, and
`OrcaSettings` reads which printers, filaments and colours were in use. Both only read. To try them:
`cargo run -p rslicer-orca --example import -- <data folder>`.
