# Vendor profiles

The presets that come with rslicer are in `library/`, described in [PRESETS.md](PRESETS.md). They were made from the profiles
that OrcaSlicer collects from vendors: 72 vendors, 12,000 presets, 450 printer models, 15,000 JSON files. This is about
those, and how they became the library. Nothing here is part of the programs. Only `cargo xtask` and the tests of
`rslicer-orca` with the feature `convert` read the profiles, from two files in `crates/orca/data`:

| File | Size | Contents |
| --- | --- | --- |
| `profiles.pack` | 0.7 MB (25 MB as JSON) | all presets and printer models |
| `assets.pack` | 10.8 MB (26 MB) | pictures of printers, meshes and textures of beds and hotends that a model refers to |

They are in the repository so that the library can be made again and proved without the reference: until its files are edited
by hand for good, a better conversion is worth more than an edit. After that, both can go together with the converter.

`crates/library/data/bambu_filament_ids.tsv` has the codes that printers of Bambu Lab know filaments by.

## Updating

```sh
cargo xtask pack-profiles                       # from .reference/orca-v2.5.4/resources/profiles
cargo xtask pack-profiles <resources/profiles>  # from another version of Orca, or an edited copy
cargo xtask unpack-profiles <directory>         # the JSON files again, to edit them
cargo xtask convert-orca                        # library/ from them
cargo nextest run -p rslicer-orca --features convert
```

`pack-profiles` prints mistakes it finds in the profiles: missing parents, values nobody can read, options that no longer
exist. The output only depends on the input, so an unchanged tree gives unchanged files. Run it as well after renaming an
option in `rslicer-config` or changing the format; the test `embedded_settings_are_current` says when it is due.

The profiles are licensed under the AGPL like rslicer itself. JSON is the form to edit them in, and `unpack-profiles`
restores it completely, without the settings that no version of the slicer knows.

## Why this form

- **Settings stay as the files state them**, with links to parents, not merged. Merged presets would be 50 times larger, and
  the conversion needs to know which values belong together.
- **The index is separate from the settings.** Names, models, materials, inheritance and compatibility answer all searches
  and lists. It opens in 2 ms and takes 3 MB of memory.
- **Settings are compressed per vendor** and read when a preset of that vendor is first used (1 ms for the largest). Equal
  settings are stored once per vendor: a preset is a list of numbers.
- **Resolved presets are not cached.** Merging a preset with its parents takes 0.03 ms on average.

The format is described in `crates/orca/src/profiles/pack/mod.rs`. It is private: no compatibility between versions is needed,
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
such as default presets that do not exist, and things that Orca keeps as printers but are nozzles. One thing is lost: which
printers are reached through SimplyPrint, a service that rslicer does not offer.

## Meeting Orca

`interop/orca.toml` is what remains of Orca's names in the programs: 1.8 MB of text, 115 KB compressed. `interop::Names` reads it
in 40 ms when something from Orca is opened or written for it, and then keeps 4 MB. The tests in `crates/orca/tests/suite/border.rs`
compare what comes in through this border with what the old profiles say (feature `convert`): projects of every seventh
printer, presets of users, and projects of every eleventh printer written again. `files.rs` needs no old profiles.
