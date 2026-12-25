# What files of strangers may do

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

Custom G-code goes to the printer as it is. We do not judge whether it is safe for the machine.

## Programs

- Only `post_process` can start programs. `rslicer_gcode::post_process` needs an `Approval`, which can only be made from
  `Scripts` and holds for exactly that text. Without one it returns `NotApproved` and runs nothing.
- An approval never comes from a project, a preset, a bundle or G-code. The app asks and remembers hashes in its own
  data. The command line shows and refuses all commands unless `--allow-scripts` is given, those from a file named with
  `--process` as well: people download presets. Only a command typed with `--set` needs no more consent.
- `rslicer_config::names::visible` shows commands, and names in a terminal. It writes blanks beyond ASCII, control, format
  and other characters that nobody sees as `\u{202e}`, and long runs of blanks as their number.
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
- Presets from elsewhere lose the picture and model of the bed (`bed_custom_texture`, `bed_custom_model`), unless their
  bundle contains them. The settings of a project lose them too.
- The manifest of a vendor lists only files in the vendor's folder.
- Whatever is opened by a path from a file is checked first: a regular file, of limited size. Devices and pipes never
  end.

## Limits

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

## Printers and the network

- If the user pinned certificates, only these are accepted, even if an authority signed another one.
- Credentials follow a redirect only to the same host and port, or from HTTP to HTTPS on the usual ports.
- Many printers speak only HTTP. `PrinterConfig::sends_credentials_in_clear` tells when a key or password could be read
  on the network, so that the user can be told. Flashforge's protocol has no encryption, so an `https` address with a
  check code is refused.

## Checks

A change to one of these rules needs a test that fails without it, beside the code. Run a file that may be hostile with a limit on memory:
`tools/capped.py --gb 2 <command>`.
