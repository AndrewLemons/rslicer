# Migrations of preset files

A setting that is renamed or removed, or a value that changes its meaning, raises `rslicer_config::schema::SCHEMA` by one and
comes with a file here: `2.toml` leads from schema 1 to schema 2. Nothing else has to be changed; files of every earlier
schema are brought up to date in memory when they are read. Adding settings or choices needs no migration.

A published migration is never changed, because files have already been through it.

```toml
summary = "Skirts are called skirts."   # for people, required

[[rename]]                              # first all of these
from = "apron.loops"
to = "skirt.loops"
kinds = ["process"]                     # optional: only in presets of these kinds

[[values]]                              # then these, by the new names
setting = "skirt.type"
map = { joined = "combined", false = "none" }   # what is not listed stays as it is

[[remove]]                              # then these
setting = "skirt.colour"
reason = "skirts have the color of the first filament"

[[hook]]                                # at last, for the rare case that needs code: a function in src/schema.rs
name = "split_skirt_distance"
```
