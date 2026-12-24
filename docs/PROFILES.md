# Vendor profiles

rslicer uses the printer, filament and process presets that OrcaSlicer collects from vendors: 72 vendors, 12,000 presets,
450 printer models. In Orca they are 15,000 JSON files. Here they are three things in `crates/presets/data`, compiled into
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

The format is described in `crates/presets/src/pack/mod.rs`. It is private: no compatibility between versions is needed,
since the reader and the file are always built together.
