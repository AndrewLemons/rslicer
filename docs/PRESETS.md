# Presets

How rslicer stores, shares and resolves settings. This replaces the system inherited from OrcaSlicer, which had one
preset per printer and nozzle (12,000 files for 1,049 filaments and 992 process qualities), names such as
`0.20mm Standard @BBL X1C` that doubled as keys, untyped values and no schema version.

## Words

| Word | Meaning |
| --- | --- |
| **Setting** | One value the slicer reads, such as `retraction.length`. Defined once, in the option table of `rslicer-config`. |
| **Preset** | A named set of settings of one **kind**, in one TOML file. |
| **Kind** | `printer`, `filament` or `process`. The same three words in files, the command line and the interface. |
| **Library** | A folder of presets with a manifest. What others call a repository: it can be built in, downloaded or your own. |
| **My printers** | Printers you own. Each is a printer preset in your own library that extends a printer model. |
| **Configuration** | The result of resolving one printer, its filaments, a process and the project's changes. This is what is sliced. |

## Principles

1. **One file per thing.** One printer model, one filament product, one process quality. What differs for a certain
   printer or nozzle is a scoped override inside the file, not another preset.
2. **Ids are keys, names are for people.** Presets refer to each other by id. A name can change at any time.
3. **Files stand on their own.** Typed values, grouped settings, comments allowed, nothing positional. A file says what it
   is (`kind`, `id`, `schema`), so it can be mailed, and a published schema lets editors check it.
4. **The program edits files as carefully as a person.** Comments, order and settings it does not know survive.
5. **Shallow inheritance.** One `extends` link, shared bases, and every value can be traced to the line it comes from.
6. **Orca only at the border.** `rslicer-orca` imports Orca's and Bambu Studio's presets and keeps projects readable for
   them. Nothing else knows their names or formats.

## A preset file

```toml
schema = 1
kind = "filament"
id = "bambu/pla-basic"
name = "PLA Basic"
extends = "generic/pla"
description = "Bambu Lab's standard PLA."

[for]                               # which printers it is offered for; absent: all
printer = ["bambu/p1s", "bambu/x1c", "bambu/a1", "bambu/a1-mini"]

[settings.material]
vendor = "Bambu Lab"
density = 1.26

[settings.temperature]
nozzle = 220

[settings.flow]
max_volumetric_speed = 21

[[when]]                            # only what differs
printer = ["bambu/a1", "bambu/a1-mini"]
nozzle = 0.2
[when.settings.flow]
max_volumetric_speed = 2
```

### Header

| Field | Required | Meaning |
| --- | --- | --- |
| `schema` | yes | Schema version of this file, an integer. See [Versions](#versions). |
| `kind` | yes | `printer`, `filament` or `process`. |
| `id` | yes | Key within its library and kind. Segments of `a-z 0-9 . -` joined by `/`, by convention `maker/product`, the maker being who maintains the file. |
| `name` | yes | What people see. No printer or nozzle in it: the interface shows those from the data. |
| `extends` | no | Id of the parent preset of the same kind. `library:id` names another library. |
| `abstract` | no | `true` for a base that is never offered for printing. |
| `description` | no | One or two sentences. |
| `formerly` | no | Earlier ids of this preset, so that references to them still resolve. |
| `replaces` | no | Id of a preset this one stands in for: where both are offered, only this one is shown. |

`replaces` is how a printer maker's tuning of a general filament is told apart from it: `creality/generic-petg` replaces
`generic/petg` on Creality's printers, and everyone else still gets the general one.

A reference without a library prefix means the same library. The official library has the id `rslicer`, your own has
`my`. No other library can have these ids, or one that begins with `project-`: that is what the presets are in that a
project brought along. Inside a library, a preset lives at `<kind>s/<id>.toml`; `rslicer library check` reports files
where path and header disagree.

### Facts and scopes

A **fact** is something known about the printer being printed with. `[for]` and `[[when]]` test facts:

| Fact | Value | Matches when |
| --- | --- | --- |
| `printer` | id or list of ids | the printer is that preset or extends it |
| `nozzle` | diameter in mm, or list | the installed nozzle has one of these diameters |
| `nozzle_flow` | `"standard"`, `"high"`, ... | the installed nozzle is of that flow type |
| `nozzle_material` | `"brass"`, `"hardened_steel"`, ... | the installed nozzle is made of that |
| `extruder` | `"direct_drive"`, `"bowden"` | the extruder is of that type |
| `tags` | list of words | the printer carries **all** of them (`[printer] tags`) |
| `tool` | number from 1, or list | the value is for that tool of a printer with several |
| `mode` | `"normal"`, `"quiet"` | the printer runs in that mode (printer presets only; without a mode, `normal`) |
| `process` | id or list of ids | that process is chosen (only in the `[for]` of a filament) |

Facts in one table must all hold. A list means any of its values, except for `tags`. A table with a fact this program
does not know never matches, and the program says so.

`[for]` decides where a preset is offered. Written as `[[for]]` several times, any one table is enough. A preset
without `[for]` is offered where its parent is; a preset with no parent, or with an empty `[for]`, is offered
everywhere. A printer preset has no `[for]`.

`[[when]]` tables apply in the order written, each on top of the last, so later ones win. Besides `settings`, a
`[[when]]` in a printer may hold `printer` fields that differ (`[when.printer]`), such as the default process for a
nozzle.

There is no expression language: if a new distinction is needed, a fact is added to this table with a schema version.

### Settings

Settings are grouped by what they are about (`[settings.retraction]`, `length = 0.8`); the full name is
`retraction.length`. `docs/SETTINGS.md` lists them all. `library/schema/preset.schema.json` describes preset files for
editors: with Taplo or Even Better TOML, a first line such as `#:schema ../../schema/preset.schema.json` gives completion
and checks. `cargo xtask settings` writes both from the option table. Naming rules:

- lower case, words joined by `_`, groups by `.`; full words; American spelling
- no kind prefix (`filament_`, `machine_`); no unit in the name
- one word per concept everywhere: `first_layer`, `prime_tower`, `wall`, `min`/`max` as prefix
- a switch for a feature is `<feature>.enabled`; no negated names
- enum values are lower case with `_`

Values are typed:

| Type | Written as |
| --- | --- |
| number, switch, text | `0.8`, `true`, `"text"` |
| percentage | `"50%"`; where a length or a percentage is allowed, `0.42` or `"105%"` |
| choice | `"gyroid"` |
| point, outline | `[10, 20]`, `[[0, 0], [256, 0], [256, 256], [0, 256]]` |
| one value per tool | a plain value for all tools, or a list |
| G-code | a multi-line string: `'''` ... `'''` |

A filament preset may set a printer setting that the option table marks as *adjustable per filament* (retraction, for
one); it then replaces the printer's value for that filament. There is no second name for it. To take that back, where a
parent or an earlier table says something, the preset names whose value counts again: `length = "printer"`. For the few
settings that belong to a process (ironing), it is `"process"`. No other setting needs this: state the value to have.

Inheritance: the parent chain is applied from the root down. For each preset, first `[settings]`, then every matching
`[[when]]`. A setting that is not mentioned keeps what it had; a list value replaces the whole list.

### Templates

G-code and the name of the file are templates: `{temperature.nozzle[0]}` or `[layer.height]` stands for a setting, by the
name that it has here. Templates that people wrote for OrcaSlicer work as they are, with Orca's names, and always will.
A template in one of our files only differs in the names; importing presets from Orca replaces them, and writing a project
or G-code that Orca can open puts them back.

- What a filament says about a setting of the printer is `filament.retraction.length`; `retraction.length` is what counts.
- A choice is spelled like the setting is: `{if bed.type == "textured_pei"}` or `{if curr_bed_type == "Textured PEI Plate"}`.
  Templates that print a choice, such as `;TYPE:{curr_bed_type}`, keep Orca's name when they are imported, so that they
  print the same.
- What is not a setting, such as `layer_num` or `initial_extruder`, has the name that Orca gave it, and no dots.

Scripts that change the finished G-code (`output.post_processing_scripts`) find each setting twice in their environment:
as `RSLICER_LAYER_HEIGHT` with our name and spelling (dots become `_`), and as `SLIC3R_LAYER_HEIGHT` as OrcaSlicer passes it.

### Kind sections

What describes the thing but is not a setting lives in a table named after the kind.

```toml
[printer]                           # in a printer model
maker = "Bambu Lab"                 # as people write it; lists group printers by it
model = "Bambu Lab P1S"             # what G-code calls it; only needed if it is not the maker with the preset's name
nozzles = [0.2, 0.4, 0.6, 0.8]      # diameters that can be installed; the first listed after default is offered first
default_nozzle = 0.4
default_nozzle_material = "stainless_steel"   # what these nozzles are made of; one, or one per tool
nozzle_flows = ["standard", "high"]
tools = 1                           # how many tools (extruders) it has
tags = ["enclosed", "ams"]
image = "assets/bambu/p1s.png"
bed = { model = "assets/bambu/p1s-bed.stl", texture = "assets/bambu/p1s-bed.svg" }
hotend_model = "assets/bambu/p1s-hotend.stl"
default = { process = "bambu/standard-0.20", filaments = ["bambu/pla-basic"] }   # what a new project starts with
starter_filaments = ["bambu/pla-basic", "bambu/petg-hf"]   # offered when the printer is added
runs_gcode_of = ["bambu/p1p"]       # printers whose G-code this one can also print
unsupported_plates = ["textured_pei"]
codes = { bambu = "C12" }           # what the printer calls itself on the network
host_type = "bambu"                 # how it is usually reached; a suggestion when one is added

[[when]]                            # nozzles of some sizes can be made of something else
nozzle = [0.6, 0.8]
[when.printer]
default_nozzle_material = "hardened_steel"

[installed]                         # in one of "my printers"
nozzle = 0.4                        # one value, or one per tool: [0.4, 0.6]
nozzle_flow = "standard"
nozzle_material = "hardened_steel"

[filament]
codes = { bambu = "GFA00" }         # what a spool's tag or an AMS reports
```

Fields of a kind section are inherited one by one. What is installed is the source of the nozzle's diameter, flow type
and material: the settings of the same meaning (`nozzle.diameter`, `nozzle.flow`, `nozzle.material`) are filled in from
it and are not written in files. Where `[installed]` is silent, a printer has what its model comes with: `default_nozzle`,
the first of `nozzle_flows` and `default_nozzle_material`, the last two for the diameter that is installed.

Connection details (address, access code, keys) are never part of a preset. The application keeps them apart and
refers to the printer by id. `host_type` only says which kind of connection to begin with.

## A library

```
library.toml
printers/<brand>/<model>.toml
filaments/<brand>/<product>.toml
processes/<brand>/<quality>.toml
assets/...                          pictures and bed models that presets name
interop/orca.toml                   optional: names these presets have in OrcaSlicer, used only by the importer
```

```toml
# library.toml
schema = 1
id = "rslicer"
name = "rslicer presets"
version = "2026.12.0"               # of the library's content; any ordering the author likes, compared as numbers
description = "Printers, filaments and processes maintained with rslicer."
license = "AGPL-3.0-only"
authors = ["rslicer contributors"]
homepage = "https://example.org"

[dependencies]                      # libraries whose presets are extended or named here
# other = { source = "https://example.org/other-presets" }
```

### Where libraries come from

| Source | Example | Notes |
| --- | --- | --- |
| built in | the official library | a snapshot inside the program, so it works offline and the command line is reproducible |
| update of the built-in | | a newer release of the official library replaces the snapshot until the program catches up. Every release of rslicer has the library beside it, see [RELEASING.md](RELEASING.md) |
| address | `https://github.com/someone/presets` | fetched as an archive over HTTPS, pinned by hash; no git client |
| folder | `~/presets-work` | read in place; changes show at once |
| your own | `<data>/presets` | the library `my`, in the same format; share it by publishing the folder |

A source may offer `index.toml`, which lists releases by schema, so that a program gets the newest release it can read:

```toml
[[release]]
schema = 1
version = "2026.12.3"
url = "https://example.org/presets-2026.12.3.zip"
sha256 = "..."
```

Without an index, the archive of the address is the release.

`<data>/libraries.toml` records what was added: source, pinned hash, version, whether it updates by itself, and what
the user agreed to. Downloads live in `<data>/libraries/<id>/` and are replaced as a whole.

### Trust

A library other than the built-in one is a stranger's file. When it is added, and again whenever an update changes
them, the application shows what could do harm before any of it is used: G-code, scripts that run after slicing,
temperatures and limits beyond the printer's own. See `docs/THREAT-MODEL.md`. Presets embedded in a project and single
files opened from disk are treated the same way.

## Versions

Three numbers, each with one job:

| Number | Changes when | Who reads it |
| --- | --- | --- |
| **Schema** (`schema = 1`) | a setting is renamed or removed, a value changes meaning, the file layout changes | the loader |
| **Library version** | its content changes | the updater |
| **Program version** | the program is released | people |

- Adding a setting, a choice or an optional field does **not** change the schema. Older programs keep such values
  untouched and say that they do not know them.
- Every schema change comes with a migration in `crates/config/migrations/`, mostly declarative (renames, value maps).
  The program reads every schema up to its own by running the migrations in memory.
- A file is rewritten in the current schema only when it is saved, after a dated backup, or on request with
  `rslicer preset upgrade`. Going back to an older program therefore keeps working until then.
- A file with a newer schema than the program can be looked at and used, with a notice of what was not understood,
  but not edited.
- A library states one schema for all its files. The updater only takes releases the program can read.

## From presets to a configuration

A printer in use gives the facts: its model and what that extends, the installed nozzle, flow type, extruder type and
tags. The process and each filament are resolved under these facts, then joined:

```
defaults  <  process  <  filaments  <  printer  <  changes of the project
```

`rslicer preset explain` and the interface show, for any setting, the file and scope each value came from.

## In a project

A project (3MF) says which presets it uses, what was changed about them, and has copies of those that another computer may
not have. `rslicer_formats::presets` reads and writes this; the files are in `Metadata/rslicer/` of the archive:

```
setup.toml                      the presets in use, changes, versions of their libraries
overrides.toml                  what plates, objects, parts and height ranges change
presets/<library>/library.toml  each folder is a small library
presets/<library>/filaments/... copies of preset files, comments included
```

```toml
# setup.toml
schema = 1

[printer]
preset = "my:garage"            # always with the library
name = "Garage"                 # for people, should the preset be missing
hash = "93bd04..."              # of the files it consists of: itself and all it extends
[printer.installed]
nozzle = [0.4]
[printer.settings.bed]          # changes that are not saved in the preset
printable_height = 240

[process]
preset = "rslicer:bambu/standard-0.20"

[[filaments]]                   # by slot
preset = "shop:pla"
[filaments.settings.flow]
max_volumetric_speed = { each = [12, "unchanged"] }   # a change with a value for each slot

[project.settings.wall]         # changes of the project; also [project.printer] and [project.filament]
loops = 3

[libraries.shop]
version = "3"
source = "https://example.org/shop"
```

`overrides.toml` has `[[plate]]`, `[[object]]`, `[[object.part]]` (each with a `number` from 1) and `[[object.range]]` (`from`,
`to`), with tables as in `[project]`. Presets of the official library are never copied, and how to reach a printer is never
written.

The same project has the resulting configuration in Orca's files, so that OrcaSlicer and Bambu Studio open it. Our files count
where both are there. If they are missing or damaged, the presets have to be found from the configuration, as for projects of
others. A package for a printer (`.gcode.3mf` without models) and the settings in G-code are for other programs only, have
every value and name no presets of ours.

### Opening it elsewhere

Each preset of a project is one of these (`Origin`):

| | When | What is used |
| --- | --- | --- |
| **Same** | the same preset is here, apart from comments and pictures | the one of this computer |
| **Changed** | a library that is not copied has another version here, older or newer | the one of this computer |
| **Copy** | the project has a copy, and this computer has no such preset or a different one | the copy |
| **Missing** | it is neither here nor in the project | a preset made up from the configuration, for the installed nozzle |

- The result is compared with the configuration that the project was saved with. Every setting that differs is told
  (`differences`), and the user can have the old values back, which become changes of the project (`keep_saved`). Presets of
  this computer count until then, because newer values usually correct something.
- Where a copy is used although this computer has a preset of that name, the user can choose the latter.
- Copies become a library of their own that belongs to the document, not to the user: `project-` and a hash of its content. Its
  presets are called `<library>/<id>`, and it is a stranger's in every question of trust. A preset with conditions on a printer or
  process that is a copy is a copy too. When the project is saved, copies get their old names back, so that its author finds
  the own presets again.
- A missing preset with too little in the configuration to replace it is an error that names it, and where its library is.
- Changes that do not go with the printer any more, such as a list for two nozzles, are left out and told (`dropped`).
- A newer schema is used as far as it is understood. What is not is told, and lost when the project is saved; copies of presets
  keep it. The application should say so before it saves over such a file (`is_newer`).

## Command line

```
rslicer library list | add <address or folder> | accept <id> | refuse <id> | remove <id>
rslicer library update [id] [--check] [--to V | --latest | --back]
rslicer library new <folder> | check <folder> | pack <folder>
rslicer preset  list [--kind K] [--for <printer>] [--nozzle D] [--search text] | show <id>
rslicer preset  explain <id> [setting or group] [--printer <id> --nozzle D]
rslicer preset  new <name> --extends <id> [--set name=value] | validate <file> | upgrade <file>
rslicer preset  import <Orca file, bundle or data folder>      # into your library
rslicer slice model.stl --printer bambu/p1s --nozzle 0.4 --filament bambu/pla-basic --process bambu/standard-0.20
```

Every command takes `--json` and `--datadir`. `--printer`, `--filament` and `--process` take an id, the name of one of
your own presets, or a file (`.toml` is ours, `.json` is OrcaSlicer's). Exit codes: 0 done, 1 failed or mistakes found,
2 wrong arguments, 4 waiting for your agreement to something that could do harm.

## Maintaining it

| To | Do |
| --- | --- |
| add a setting | add it to its group in `crates/config/options/`, with `orca = "..."` if Orca has it; run `cargo xtask settings`. No schema change. |
| rename or remove a setting, or change what a value means | raise `SCHEMA`, add `crates/config/migrations/<n>.toml` (see the README there), run `cargo xtask settings`. Files of the old schema keep loading. |
| add a fact or a header field | add it in `rslicer-presets` and to the tables above; raise the schema only if older programs would misread files that use it. |
| add or fix a preset in the official library | edit the file in `library/`; `rslicer library check library` must report nothing. Raise `version` in `library/library.toml` for a release. |
| take over a newer OrcaSlicer's profiles | see [PROFILES.md](PROFILES.md). Once `library/` has been edited by hand, port changes file by file: `cargo xtask convert-orca` overwrites it. |
| publish a release of a library | `rslicer library pack <folder> --url <where it will be>` writes the archive and its `index.toml` entry. |

## Crates

| Crate | Owns |
| --- | --- |
| `rslicer-config` | settings, their names in this format and in Orca's, value types, the schema number, migrations |
| `rslicer-presets` | preset files, libraries and their sources, facts and resolution, your library and printers, trust |
| `rslicer-model` | the presets in use, in the project document |
| `rslicer-formats` | the presets in project files, and finding them on another computer |
| `rslicer-orca` | Orca's and Bambu Studio's presets, bundles and installations in; names that their projects expect out |

The official library is `library/` in this repository and is packed into the program when it is built. It was
converted once from OrcaSlicer 2.5.4's profiles and is maintained here from then on.
