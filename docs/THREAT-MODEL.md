# Threat model: what files of strangers may do

People open projects, presets, drawings and G-code from the internet, and slicers run on the computer that also holds
their passwords. Every file counts as made by an attacker, also when it comes from a friend. These rules hold for all
crates; a change that breaks one needs a better reason than parity.

| A file may | A file may not |
| --- | --- |
| hold settings, models, pictures and custom G-code | run a program without the user's consent |
| bring its own drawings and images | make us open other files, folders, links or network addresses |
| suggest the name of the G-code file | choose its folder or its kind |
| ask for a font by name | name a font file that the user did not install or add |
| contain errors | crash the program, or use memory and time without limit |

Custom G-code goes to the printer as it is. We do not judge whether it is safe for the machine. Finished G-code of others is
looked through, see [below](#files-for-printers).

## Programs

- Only `output.post_processing_scripts` can start programs. `rslicer_gcode::post_process` needs an `Approval`, which can only be made from
  `Scripts` and holds for exactly that text. Without one it returns `NotApproved` and runs nothing.
- An approval never comes from a project, a preset, a bundle or G-code. The app asks and remembers hashes in its own
  data. The command line shows and refuses all commands unless `--allow-scripts` is given, those from a file named with
  `--process` as well: people download presets. Only a command typed with `--set`, or one that the user allowed in the app
  (`approvals.toml` in the same data folder), needs no more consent.
- `rslicer_config::names::visible` shows commands, and names in a terminal. It writes blanks beyond ASCII, control, format
  and other characters that nobody sees as `\u{202e}`, long runs of blanks as their number, and at most four marks on one
  letter.
- Scripts get the settings in their environment, without those about the connection to the printer.

An approved script can do everything that the user can. We approve commands, not the contents of the programs they call.

## Passwords and addresses

- `OptionId::is_connection` lists the options with addresses, names, keys and passwords of printers. All code that
  reads or writes settings goes through `rslicer_config`, which drops them in both directions: projects, presets,
  bundles, G-code and what is taken over from an installation of Orca. Files from older versions lose them when they are
  saved again, but the old file keeps them.
- Connections belong to the app's own data, their passwords to `Credentials`. `PrinterConfig::split_login` moves a login
  out of an address.
- `Secret` never appears in logs or error messages.

## Other files

- Drawings (SVG) cannot refer to files or images. A new use of `usvg` for files of users must replace its default
  resolvers, which open any path.
- Models can use files in their own folder, after links are resolved. Projects can only use what they contain.
- Names in archives are never used as paths. Bundles of presets are unpacked under names that `is_valid_name` accepts.
- Presets from elsewhere lose the picture and model of the bed (`bookkeeping.bed_texture`, `bookkeeping.bed_model`), unless their
  bundle contains them. The settings of a project lose them too.
- The manifest of a vendor lists only files in the vendor's folder.
- Whatever is opened by a path from a file is checked first: a regular file, of limited size. Devices and pipes never
  end.

## Limits

- What a job may take is limited as a whole (`engine::memory`), as shapes, settings and layers together decide what it needs.
  A thread looks at the memory of the process 50 times a second, compressed and swapped pages included, and beyond the budget
  it cancels the job. What was made is freed, and the error says what helps. The budget is three fifths of the computer's
  memory, or 90% of what is free or ours already if that is less, but at least 6 GB, or half of the memory if that is less. The
  command line has `--max-memory`, and there it holds for everything; work that does not stop within three seconds ends the program.
- In the app, work that reads files, changes or places models, or builds a preview goes through `Engine::guarded`, which watches the
  memory in the same way. Saving has a budget on top of what is in use already (`guarded_writing`), so that a large project can
  always be saved.
- What a print needs at least is estimated from the outlines of its layers (`least_memory`), first from every 16th layer.
  Hopeless jobs end there. Real prints need 1.7 times the estimate or more.
- A watch cannot stop a single huge allocation, and a refused one ends the program. So sizes that files state are compared with
  the size of the file before anything is allocated for them. The other limits below keep steps short enough for the watch.
- Every option with numbers has a lowest and a highest one (`OptionDef::limits`): its own, or one for its key or its unit from
  `config::limits`, far beyond what people use and manufacturers ship. `Plate::new` checks all settings of the plate, objects,
  parts and height ranges before it computes anything (`numbers_out_of_range`). Three ignored tests of the CLI
  (`no_number_is_too_much`) slice with every option at its limits and at numbers beyond them, some 10,000 times. Four more
  (`no_pair_of_...`) set two at once: everything that makes lines or cells small together with everything that makes an area,
  a depth or a count large.
- An object has at most 100,000 layers and is at most 20 m tall (`HeightError`). `SlicingParams::new` checks it before any
  list of layers is made, so a model in the wrong unit can be opened and scaled down.
- Releases check for overflow of whole numbers, so a gap in these rules ends a job instead of moving the nozzle to a wrong place.
- Archives, packed drawings and packed G-code may unpack to a size that depends on their packed size. Beyond it, they
  are an error; nothing is cut silently. The sizes that they state are not trusted.
- Templates share a budget for all text that they make, for each template and for the whole print. The language has no
  loops, so this limits time as well.
- Custom G-code of a print takes at most 128 MB as text and as ops (`MAX_CUSTOM`), whether it comes from templates or was
  inserted at a height. A print with 3123 layers of 0.08 mm and three changes of filament on each needs 28 MB.
- Opened G-code has limited numbers of layers, objects and notes, and at most 25 million commands (`TooLong`); files with
  more are not shown. In the app, the worst such files that we know take 1.2 to 1.7 GB with all that the graphics card
  gets. A print of 2100 layers with 19 million moves is still shown. G-code in packages is read as a stream, so its text
  is never in memory as a whole.
- The estimate of the time cuts an arc into at most 4000 pieces, and into 4 once a file has asked for 50 million.
- All arcs of a file share a budget for the straight pieces that show them (`Detail`), so many arcs look coarser, down to
  one line for each. Those with a radius of 10 m or more are always shown as lines.
- Names from files (presets, objects, parts, plates, filaments, materials) are cut to 256 characters and put on one line by
  `clean_name`, where they are read. So are unusable values and unknown keys that messages quote.
- Regular expressions in templates are limited in number, size and backtracking.
- Towers have at most 1000 mm on each side and 10,000 lines for one change, and no layers that are too high for their lines. The
  layout is checked before anything is drawn (`tower::layout::check`).
- A project has at most 64 filaments and 64 nozzles (`MAX_FILAMENTS`), 20,000 parts and 1000 height ranges per object.
- Outlines of beds and of areas to keep free have at most 1000 points each.
- `is_shallow` refuses drawings whose groups, clip paths, masks, patterns, filters, markers and uses lead more than 500
  steps deep, or in circles, before `usvg` sees them: it follows them on the stack.
- The paint of a project divides its triangles into at most a million pieces (`MAX_PIECES`), counted over all copies of parts
  before any is made. Finer paint is made coarser, evenly and with a note, so its depth costs nothing. Slicing needs up to 1000
  bytes for a piece. With a brush detail of 0.05 mm, that is enough for 13 m of painted borders.
- Interlocking beams are at least 0.1 mm wide and at most 100 mm deep. Their cells are kept as runs, and growing them takes
  time that depends on the outline instead of the volume.
- Edges of a layer cross each other at most 262,144 times, within a part and between parts (`MAX_CROSSINGS`), and parts with
  different settings overlap in at most 4 million pairs on a layer. An object has at most 4096 regions, a million parts and
  modifiers in all of its height ranges together, and 4 million areas (layers by regions). Beyond that, slicing is refused.
- Outlines whose corners are crowded are offset in two halves, simplifying long zigzags has a budget of looks
  (`simplify.rs`), and a seam with more than 16 walls within reach on the next layer follows none
  of them (`CROWD`).
- What asks for neighbors goes through an index (`AreaIndex`, `RectIndex`, `RingIndex`, `SegmentTree`, `PointGrid`), and what
  takes the nearest of what is left through `PointPool`. Asking all islands, parts or holes about all others takes minutes
  for a small file, and a table of all pairs takes gigabytes. `perforated.rs` and `growth.rs` in the engine's tests notice both.
- The search for a short way through the lines of a solid surface compares at most two million ways (`LOOKS`), and that for
  short travel at most 33 million pairs (`MAX_PAIRS`). Then the best way so far is taken.
- Arranging takes a time that grows with the square of the number of different objects. It shows its progress and can be
  canceled.
- Embossed text has at most 10,000 characters. Longer ones are cut where projects are read.
- Replies of printers in JSON have at most 300,000 values. Over connections that stay open, printers can send 500 messages at
  once and then 50 per second (`Pace`); long messages count more.

## Harm to the printer

- `OptionId::harm` says of every option what a stranger's value can do. An option that is in none of its lists counts as
  harmful, and a test fails until somebody puts it into one.
- `rslicer_presets::trust` (`Libraries::setup_risks`) compares a project with presets that do not come from it, with some room
  for ordinary changes. The app asks about what goes further, and the CLI names it in warnings. It does the same for imported
  presets, which count as the user's own afterward.
- Values that go further and that the project does not declare as changes (`different_settings_to_system`) are taken for those
  of an older version of the preset. The preset on this computer decides then (`Opened::followed` in `rslicer_orca::open`),
  and a message says what the file had. App and CLI share this rule. Arguments of the CLI win.
- Between layers only insertions of the kind `Custom` hold G-code, and nothing else that an insertion says is printed.
  Texts in other kinds are dropped, apart from the message of a pause, and unknown kinds are reported.
- A plate can bring settings of its own only for a calibration: with a valid note (`Trial::from_text`), and only those
  options and values that this calibration writes (`Trial::allows`). The rest is reported and left out. A new calibration
  must add its options there; a test in the app checks that all are allowed. Layers are at most as high as the nozzle is wide.
- The engine warns if a nozzle gets hotter than the filament allows, whichever setting asks for it. More than 500 °C
  for a nozzle and 200 °C for a bed are errors; a bed above 120 °C gives a warning.
- Temperatures for flushing, waiting and preheating have the same limits. A filament that may be flushed more than 110 °C
  hotter than it is printed gives a warning.
- Moving a filament by more than 100 mm at a time gives a warning, more than 500 mm is an error. An offset of a nozzle that
  moves the toolhead off the bed gives a warning.
- Many harmless settings make a print wider: skirts, brims, rafts, support, compensation. So nobody judges them one by one:
  `engine::outside` looks at every finished move of our own, printing or not. If one leaves the space in which the printer can
  print, or enters an area that has to stay free, slicing ends with an error and there is no G-code. Travels may go 1 mm
  beyond the area, and priming at the start up to 10 mm. Custom G-code may go where it wants, as the vendors' own does.
- What is certain to be wider than the bed is an error before slicing (`GrownOffBed`), as it would take much memory.
- Objects printed one after another need room for the outlines that are printed, with compensation, brim, skirt, raft and support.
- Not only objects are in the way of the next one: a raft or skirt that gets higher than the nozzle counts like the object,
  and a draft shield or high skirt around all objects is an error if they are printed one after another. There is no prime
  tower then.
- `bed.z_offset` and the height of the first layer count as one value. Below 0.05 mm, or a quarter of the height, there is a warning,
  also below the bed: owners correct wrong endstops with the offset. More than 1 mm below the bed is an error, and so is a first
  layer that is not above it without the offset. For printers of Bambu Lab, what the G-code at the start takes off for the
  kind of plate (`G29.1`) counts too, which is known after slicing.
- `risks` reports a first layer below half of the usual, by the height, the offset or both. The offset of the trusted preset, which
  can be the user's own, counts as right, and is what the file's gives way to.
- Settings that multiply or add up are judged together: the first layer, and the ratios of flow. `combined_risks` does so for the
  settings of plates, objects and parts. A new pair of such settings belongs there.
- Settings of objects and parts have the same limits as those of presets.
- A change of filament that flushes more than 3000 mm³ gives a warning, more than 10,000 mm³ is an error.
- What a printer of a file is called says nothing about it. It is always shown with the known printer that it is built on
  (`ForeignPrinter`, from `risks` for projects and `Imported::printers` for imports). It counts as disguised if its name does not
  begin like that of its base, or speaks of another known model as well.
- The command line does not slice a project that lacks the size of the bed, the height, the nozzle or the G-code flavor of
  its printer, unless `--printer` names one. Defaults would be those of no printer, and nothing could be checked.
- Preset files that the command line gets by path are strangers as well, each in a library of its own (`Incoming::to_library`),
  and warnings name what they do. Values typed with `--set` are the user's word, so nobody warns about those.
  `rslicer preset import` lists the risks and adds nothing without an agreement (`--yes`, or `--safe` to leave them out).
- Limits hold for presets of manufacturers too. Four of their mistakes are known by setting and exact value
  (`rslicer_config::validate::misprint`) and replaced by what was meant, so they open no way around the limits.
- These checks trust the range that the filament states, so a file that also changes the range is only held by the fixed
  limits, and by the question above. Custom G-code is not checked for heat.

## Libraries of presets

`rslicer_presets::sources` gets libraries from the web. `archive.rs` and `review.rs` have the limits.

- Nothing of a library is used before the user agrees to exactly that content (`ContentHash`), and an update waits in a folder of its own.
  `Sources::risks` tells what is new in it. Whatever goes wrong before leaves what is installed as it is.
- Only HTTPS, for redirects too, of which there are at most five. Addresses with a password or something like a key are refused
  before they are stored.
- An archive has at most 64 MB and 50,000 entries, and unpacks to at most 256 MB: 32 MB of presets with 256 kB each, and assets
  with 32 MB each. A packed tar may grow to 1 GB with everything that is skipped.
- Only files that libraries consist of are written (`content::role`), under names of plain ASCII that every system reads the same. An
  archive with a name that leads elsewhere, or with a link or two equal names among its presets, is refused as a whole.
- Before anything is compared, `review` refuses what would take hours or gigabytes: presets that extend each other more than 16 deep,
  more than 100,000 `[[when]]` tables, 20,000 unknown settings, or conditions and names of printers whose product is too large. The
  worst that we know takes 2 s and 1.4 GB. A new check that compares presets with each other needs a limit there.
- The ids `rslicer` and `my`, and those of libraries that are here, cannot be taken by another one.

## New versions of the app

`crates/app/src/state/workspace/updates.rs` asks the GitHub API for the latest release, at most once a day and only if the
preference allows it.

- The request names the program and its version, and nothing about the user, the computer or its printers.
- The answer has a size limit, and only its version number is used. The button opens a page of our own repository, whatever
  address the answer has.
- The app never downloads or runs a program.

## Presets in projects

`rslicer_formats::presets` has them; `Metadata/rslicer/` in the archive is where they are.

- They never become presets of the user or of a library by themselves. They are in a library of the document whose id is made from its
  content, and `Opened::strangers` names it for `Libraries::setup_risks`. All changes in the project count as the stranger's too.
- A project cannot bring an official preset: copies that say so are ignored.
- Our files hold how to reach a printer in neither direction: not in changes, and not in copies of presets.
- There are at most 2000 copies with 256 kB each and 8 MB together, with 5000 tables of conditions and unknown settings in all of
  them, and they extend each other at most 16 deep. `setup.toml` has at most 1 MB, `overrides.toml` 16 MB, each file 500,000 values.
  What is beyond is left out and told; the configuration for other programs is still there.
- Copies count by what is in them. Their paths are never used outside of the archive.

## Files for printers

- Names in archives that we write have one reading: no empty parts, dots, blanks at the ends, control characters or backslashes, and
  no two that differ only in capitals (`names::is_plain`). The writer refuses all others (`Packer`), whoever asks.
- A package for a printer has nothing that came with the project of somebody else: no attached files and no presets. Projects keep
  attached files unless `plain_name` refuses the name or it means something in a project (`is_own_name`).
  What is refused is told when the project is opened (`ProblemKind::NotKept`). Drawings and textures of parts get plain names instead.
- A package that somebody else made is written anew from what was read in it (`write_anew`), and that is checked and sent.
- G-code of others is looked through before it is sent (`engine::inspect`). Harm needs a yes for exactly what was found. Where a
  printer may leave out commands (conditions, objects, small letters), both ways are considered.
  `gcode::scan` follows the lowest height that the nozzle may have. A new command that sets or uses the height belongs into it and
  into its generated test (`inspect/heights.rs`), which compares it with simple printers that leave out what they may.
  An object may be canceled before any of its lines, so what one line does counts even if a later one undoes it. One case is let
  through, as honest files have it: `G91` and then `G90` within an object of a file that is absolute otherwise.
- What cannot be read plainly (`gcode::plain`) counts as harm, unless the same line is in the printer's own G-code.

This is not judged, so a harmless result is no promise:

- what macros, stored files and commands do that we do not know, such as those only for one maker, and what a printer has stored,
- pins, relays, servos and fans (`M42`, `M280`, `M106`), filament sensors turned off (`M412`), and motors turned off (`M18`, `M84`),
- acceleration, jerk and speed (`M201` to `M205`, `F`), which firmware limits itself, and drivers of motors apart from their current,
- temperatures that the printer stands but the filament does not, and heat that stays on after the end,
- collisions with what is already printed, with clips, or with other nozzles after a change of tool,
- whether the first layer sticks, and how good the print is. More than 200 mm of filament beyond what lines take is told over the
  bed, and 4000 mm beside it, where printers flush the nozzle.

## Printers and the network

- If the user pinned certificates, only these are accepted, even if an authority signed another one.
- Credentials follow a redirect only to the same host and port, or from HTTP to HTTPS on the usual ports.
- Texts and names from printers lose the characters that turn the direction of writing (`device_text`).
- Many printers speak only HTTP. `PrinterConfig::sends_credentials_in_clear` tells when a key or password could be read
  on the network, so that the user can be told. Flashforge's protocol has no encryption, so an `https` address with a
  check code is refused.

## Checks

A change to one of these rules needs a test that fails without it, beside the code. Run a file that may be hostile with a limit on memory:
`tools/capped.py --gb 2 <command>`.
