# Interface design

Orca's features are the requirement; its layout is not. This document records the decisions. Code: `crates/ui` (tokens and
widgets), `crates/render` (viewport), `crates/app` (shell).

## Who and what for

| Person | Wants | So the app must |
| --- | --- | --- |
| Newcomer with a downloaded STL | a good print without learning slicing | work with defaults, explain in plain words, point at problems |
| Regular maker | to change five settings and see the effect | find any setting in seconds, keep results beside settings |
| Tuner / print farm | control, repeatability, many plates | show exactly what differs, be fully keyboard-driven, never block |

One job, over and over: **open → check printer, filament, quality → place → adjust a few settings → slice → inspect → print.**
Everything on that path is always on screen. Everything else is one search away.

## What we learned from Orca

| Orca | rslicer |
| --- | --- |
| Prepare and Preview are separate tabs with separate cameras and toolbars | One workspace. Toolpaths appear in the same viewport, same camera; objects and settings stay put |
| 620 visible settings over 20 pages; printer and filament settings open separate windows | One settings panel for all three, ordered by search → essentials → all; filter by level or "changed" |
| "Unsaved changes" dialog when switching a preset | Changes live in the project. Switching keeps them and offers *Discard* in a toast |
| A preset is one line of text that names a printer, a nozzle and a layer height, often of another printer | Name, maker, material, layer height and nozzle are pieces of data, each in its place |
| Another nozzle is another printer preset | The nozzle is a small control beside the printer |
| Three reset arrows and orange text to decode | One mark, the preset's value spelled out, one revert button |
| Object overrides hide behind a Global/Objects switch | The panel follows the selection and says whose settings you are editing |
| About 90 modal dialogs | Sheets that leave the viewport usable; confirmation only for things undo cannot restore |
| Warnings stack over the viewport and vanish | One problems list with *Show me* and, when we can, *Fix* |
| Calibration replaces the open project | Calibration adds a plate to it |
| ⌘D deletes everything | ⌘D duplicates. Deleting is always undoable |
| Preview is empty until you slice in another tab | *Toolpaths* slices if it has to, or opens the problems that prevent it |
| Tab switches views, so the keyboard cannot reach controls | Tab moves focus, everywhere |

## Structure

```
┌ project name · undo redo ───────── Search anything ⌘K ───────── printers · calibrate · more ┐
├ Plates ─────┬────────────────────────────────────────────────┬ Printer  ▾ ───────────────────┤
│ thumbnails  │ tools │        Model | Toolpaths        │ axes  │ Filament ▾  Quality ▾         │
├ Objects ────┤       │                                 │ layer ├ Settings for: whole print ────┤
│ tree        │       │           viewport              │ rule  │ search · level · changed      │
├ Toolpaths ──┤       │                                 │       │ sections                      │
│ legend      │       │         move scrubber           │       │                               │
├─────────────┴────────────────────────────────────────────────┴───────────────────────────────┤
└ problems · status / progress ──────────────────────────── time · filament · cost   [ Slice ▾ ]┘
```

- **Left: what is being printed.** Plates, objects, and once sliced the toolpath legend.
- **Right: how it is printed.** Setup on top, settings below.
- **Bottom: the result and the next step.** One primary button that is always the next step: *Slice* → *Print* (or *Export*).
  The worst problem is written out beside it; the rest are one click away.
- **Sheets** (print, printers, calibration, presets, libraries, preferences, shortcuts) cover the right panel only. Esc closes them;
  the viewport stays live. There is no home screen: while the project is empty, the object list
  offers *Open*, basic shapes and recent files, and the plate stays in view.
- Narrow windows (< 1100 pt) collapse the left panel first, then the tool labels. Minimum 880 × 600.

## Settings

1. **Search first.** Matches label, key, explanation, and everyday words ("stringing" finds retraction).
2. **Essentials** is a hand-picked page of about 20 settings with plain explanations. *Standard*,
   *Advanced* and *Everything* follow Orca's modes. Search always looks through every level, labels the settings hidden from
   the current one, and says how many more it found behind the other tabs.
3. **Changed** lists only what differs from the preset. Each changed row carries an ochre bar, the preset value, and revert.
4. **In context.** With an object selected, the panel edits that object, and says so. An object that was only just added is
   selected too, but nobody chose it, so the panel stays with the whole print until the object is clicked. Overridden rows carry a blue bar and the inherited
   value; other rows show what they inherit.
5. **Explained.** Hover or press F1 on a row: what it does, what happens when you go up or down, range, preset value, file key.
6. Number fields take expressions (`0.4*1.1`), units and percentages, arrow keys (Shift ×10, Alt ×0.1), and drag.

## Printers, filaments and quality

`PRESETS.md` describes the presets themselves.

- **Printers are the user's own**, by the name that they gave them. Model and nozzle are in the list; size, flow and material of
  the nozzle are behind one button. Adding one is: maker, picture, nozzle, name. The first run is the same.
- **Lists say each thing once.** A filament shows its name, and its material or maker; the maker is the heading. A quality
  shows its layer height. Favourites and what was last used come first. A mark says what is tuned for the printer in use, and what
  it means is a hover away. Only what fits the printer is offered.
- **Where a value is from** is a click on the name of a setting (or ⇧F1): the preset that says it, when it does
  ("for 0.2 mm nozzles"), and what that replaced, down to the built-in value.
- **Saving asks for a name** and for which printers to list the preset. Everything else follows from what is open. Ids, files
  and what it builds on are never typed. A changed preset of the user's own is saved with one click.
- **The presets sheet** lists the user's own first, with all that can be done with them, and says in plain words what is wrong with
  a file that was edited by hand. Files changed by other programs are read when the window gets the focus.
- **Libraries** of others are used only after a look at what in them could do harm, and so is each new version. Being offline is
  no error: only who asks for an update hears that there was no network.

## Interaction model

- **Undo covers everything** in the project: transforms, settings, presets, plates, names. A drag is one step. Toasts for
  destructive actions carry *Undo*. Undo also takes back what was done to the user's own presets: saving, renaming,
  copying, deleting and importing one. The file is then exactly as it was. If another program changed it since, it stays.
- **Messages about errors stay** until they are dismissed. At most three are shown, with a count of the rest and
  *Dismiss all*, so a run of notices cannot push an error out.
- **Changes come along to another preset**: one value for all nozzles stays that, others go to the same nozzle. A change also
  survives a preset that happens to have the same value; if that is so for some of the nozzles only, a message says so,
  because a list does not tell the user's values from the preset's. What has no place there is named, with *Undo*.
- **Objects with many rows start closed** in the list, so that a calibration tower does not hide the rest.
- **Questions wait their turn.** One is shown at a time, and each belongs to what it was asked about: a plate, a print, a
  project. When that is gone, so is the question.
- **Typing counts.** A command first takes over the value that is still being typed, so ⌘S or ⌘R never uses the old one.
- **Toolpaths stay visible when they go stale,** dimmed and labelled "out of date", so you can compare before re-slicing.
  *Slice automatically* is an option in the Slice menu.
- **Problems** come from live validation (off plate, collisions, unsupported overhangs, incompatible filament). *Show me* frames
  the object, or opens and flashes the setting.
- **Command palette** (⌘K): actions, settings (with current value), objects, presets, plates in one list.
- **Nothing blocks.** Import, slicing, arranging, saving run as jobs with progress and cancel in the bottom bar.

## Tools

A tool opens a small panel beside the tool bar, works on the plate itself, and shows what it would do before it does it.
Choosing it again, or Esc, puts it away. Slow parts run on workers; each finished step is one step to undo.

| Tool | Decisions |
| --- | --- |
| Painting (supports, seam, colour, fuzzy skin) | One easel for all four: circle, sphere, fill up to sharp edges, height band. ⇧ erases. The brush shows its true size on the surface. Paint is drawn as a skin over the model, in the colours of the filaments or of the meaning |
| Cut | Drag a plane; pins, dovetail or plain. Pins are placed by clicking the cut face; both halves are kept unless one is unticked |
| Measure, place on face | Faces, edges, circles and corners light up under the pointer. Two picks give distance and angle, and can be turned into a move |
| Layer heights | A curve beside the plate, drawn with the pointer or fitted to the shape, and ranges with settings of their own. The object shows the band in question |
| Between layers | Right-click on the layer rule: pause, change filament, insert G-code. Marks stay on the rule. Objects printed in turn have their layers stacked on the rule, one object above the other; nothing can be inserted there, as in the reference |
| Brim ears | A click next to a corner adds one, dragging moves it, a right-click removes it; or all sharp corners at once |
| Text and drawings | Parts that remember their text or SVG, so double-click edits them later. Raised, cut in, or standing alone; dragging slides them along the surface. Styles can be kept |
| Colours of a model | A model with several colours arrives with a panel that gives each one a filament, or adds filaments |
| Repair, simplify, join, subtract | Report what changed; undo brings the old mesh back |
| Fill plate | As many copies as fit around what is there |

The plate shows what is printed on the real one: the kind of plate on Bambu Lab printers, the marks of the vendor on others. It
is drawn in the colour of the grid. A person can see which plate the settings are for without reading the panel.

## Files

- A project, a model and G-code all open the same way: *Open*, drop, Finder, Dock. Models are added, projects ask before they
  replace unsaved work, G-code is shown beside the project without touching it.
- 3MF files without settings count as models: they are printed with the printer and filaments in use.
- What a file lost, or what was replaced, is said once with the list behind *Details*. The first save over a file that was read
  only in part keeps a copy of it.
- Quitting asks when work would be lost, whichever way it comes: the menu, the window, the Dock or logging out. *Save* is one of
  the answers. The question never answers itself: when a file on its way arrives or fails, the window stays to say so. A result that
  arrives late (a save, an arrangement, sliced G-code) is applied only to the project and state it was made from.
- Unsaved work is copied to the data folder five seconds after the last change, at most every thirty, and offered again after a
  crash. The copy is removed only when the work was saved or the user chose to lose it. Those copies are readable only by their owner.

## Printers

- **Adding one takes a click and a code.** The search lists what announces itself; only the access code is asked for, with
  directions to it. The first contact shows the certificate and asks whether this is the printer; a changed certificate is never
  accepted silently. After *Print → Add a printer* the way leads straight back to the print.
- **The print sheet** assigns each filament of the plate to a spool by material and colour, and lets the user change it. It names
  the plate the print is for, because the printer does not notice another one.
- **Status is what the printer said.** Unknown values are left out, never shown as 0. The camera picture tells its age once it
  is older than five seconds.
- **What the printer is not sure of is not shown as certain.** No slot is marked as in use while the filament is being changed.
  Faults still reported after the print went on are shown calmly, not as new ones.
- **Filament from the spool holder stops a print from the AMS.** The print sheet says so and offers to unload it, but does not
  block: the user may know better.
- Each print sent to a Bambu printer in the local network gets a number in its file name, because the printer tells prints
  apart by nothing else.
- **Orders that spoil a print are asked for first**: stopping, skipping objects. They name the print and are sent only while
  that print is still running. Objects to skip are chosen on a map of the plate, or in a list, for prints started from here.
- A file that failed can be sent again only while the spools chosen for it are known to be in the printer still.
- Nothing connects to a printer before the user looks at printers or prints.

## Trust

- Access codes, keys and passwords live in the system's keychain, never in preferences, projects or logs. Logins typed into an
  address are moved there. A stored secret is not sent to a new address: it is asked for again, unless the printer proves with
  its known certificate that it is the same one. Where a protocol sends them unencrypted, the form says so.
- Projects and presets can carry commands to run on finished G-code. They run only after a yes for exactly that text,
  and only if all of it fits on the screen at once: with a list to scroll there is always something that nobody looked at.
  "Run" waits for a second without clicks, never has the focus, and nothing else ever takes its place.
- What a plate, object, part or height range has for itself is listed above the settings and before sending. Values that can
  damage a printer come first.
- A project from a file or a crash that goes far beyond its presets where that can damage a printer says so, before anything else
  can be done. Which options can do harm, and how far people usually go, is in the crates `config` and `presets`: everything
  that is not known to be harmless counts. G-code is never judged, any difference is shown: first the lines that do something,
  and templates in comments are no comments. Entries are grouped, and long lists say how much they leave out.
- The button for the safe way has the focus: the values of the presets, or closing the project. It does not mend what was found,
  but takes everything that can do harm from presets that did not come with the file, so a gap in the search leaves none in the
  answer. A printer or filament of the file never stays: the user's own printer takes its place, or else the preset that it is
  built on. A printer that is called one thing and built on another is always asked about.
- What a file brings never counts as the user's choice: the presets to go back to are those from before any file, or those of a
  printer that the user picked since.
- "Keep them" waits a second, and holds for this file as it is: another one with the same values is asked about. What the user
  saved is not asked about, and undo asks again about what was turned down.
- The same goes for its printer: what it is built on stands beside the name in the list, in the panel and before sending, and the
  model of that base is the one that counts everywhere. Friends call the same printer something else, so there is only a
  message if the base is a printer that the user has. A question follows if the name speaks of another printer.
- Settings of an object that go too far only together with those around it are asked about like single ones.
- A file chooses the names of its filaments, so what they are based on and their material stand below them, and those that go
  beyond 260 °C are always asked about.
- Vendors change G-code and limits all the time. Where a file does not say that somebody changed a preset, the one here is used
  for everything that matters for safety, with a message that lists what the file had. So ordinary projects stay quiet.
- Steps of our own calibrations are recognised and need no question.
- Ready-made G-code that somebody opens is looked through for the printer it is about to go to: places out of its reach,
  heights below the bed, temperatures that no filament for it needs, and another model or nozzle size. One calm line always
  says that the file was not made here and cannot be checked completely. Harm is listed and needs a deliberate yes for exactly
  that list. So do commands that change offsets, limits, units or sensors of the printer itself, unless its own G-code has them,
  and those that write, delete or run files on it; other settings of the printer are only named. Macros and unknown commands are
  not judged. What was sliced here shows none of this.
- Firmwares read odd spellings differently, and none is imitated. Only the plainest one counts: a letter directly followed by a
  plain number, each letter once, or `NAME KEY=VALUE`. Any other line cannot be read reliably, and that needs a yes too, unless
  the same line is in the printer's own G-code. Where a printer may skip commands, the lower place is assumed.
- What was checked is a private copy, and that copy is what is sent. A package is written again from the files that were read in
  it, so that the printer cannot find another one in it.
- Presets of an existing OrcaSlicer are imported only when asked, and its files are not changed. Those that an earlier version of
  this program kept in its own folder are offered once.
- Development builds refuse the user's own data folder. Start them with `--datadir DIR`. An option that is not known is an
  error, never a file: the app does not start.

## Not there yet

Missing on purpose from the interface, so that nothing pretends to work: drying filament in an AMS, the camera of printers that
send H.264 (X1 and H2 series), sending one plate to several printers at once, skipping objects on Klipper, the 3D bed models of
vendors, Orca's calibration of retraction over height, plates' own custom bed pictures.

## Keyboard

⌘ is Ctrl on Windows and Linux. All are rebindable except those marked •.

| | | | |
| --- | --- | --- | --- |
| ⌘K command palette | ⌘F find setting | ⌘O open | ⌘I import |
| ⌘S / ⇧⌘S save / as | ⌘Z / ⇧⌘Z undo / redo | ⌘R slice | ⌘P print |
| ⌘G export G-code | ⌘D duplicate | ⌘A select all | ⌫ delete |
| V model / toolpaths | A arrange | Q orient | Z frame selection |
| M move | R rotate | S scale | F place on face |
| X section view | U measure | D drop to plate | E print or skip |
| P paint supports | N paint colour | H layer heights | K cut |
| B brim ears | T text | O overhangs | C G-code text |
| ⌘0–⌘6 views, ⌘7 projection | [ ] previous / next plate | ⌘, preferences | ? shortcuts |
| ← → ↑ ↓ • nudge 10 mm (⇧ 1 mm); in toolpaths, step moves and layers (⇧ ×10) | F6 • next region | Esc • cancel, close, deselect | F1 • explain |

⇧⌘R slices all plates, ⌘⌥1 and ⌘⌥2 fold the side panels, ⇧ and drag selects with a box. Single letters work only while no
text field has focus. The table of commands in `state/command.rs` is the source of menus, shortcuts, tooltips and the palette.

## Accessibility rules

- Text contrast ≥ 4.5:1, control outlines and marks ≥ 3:1, in both themes. `ui::theme` tests enforce it for every token pair.
- Everything works by keyboard, in reading order. A sheet takes the focus when it opens and gives it back when it closes. Focus shows a 2 pt ring, drawn only for keyboard focus.
- Every control has an AccessKit role, name and value. Icon-only buttons take a mandatory label, which is also the tooltip.
- Colour never stands alone: marks pair with text or shape; the legend names every colour.
- Toolpath palettes: *Feature* uses a colour-blind-safe set (default) or Orca's classic one. Scales use viridis or cividis.
- UI scale 80–200%. Targets at least 24 pt. Reduced motion (system or preference) removes camera flights and transitions.

## Visual identity: the workshop bench

**Colour belongs to the work.** The interface is ink on bead-blasted metal: near-neutral greys with a trace of green, hairline
rules, no cards, no gradients, no glow. Only three things in the chrome are coloured, and each always means the same:

| | Light | Dark | Means |
| --- | --- | --- | --- |
| Marking blue | `#2349C6` | `#9DB2FF` | selection, focus, object override |
| Ochre | `#8A5200` | `#E9B15C` | differs from the preset; warning (with icon) |
| Red | `#B3261E` | `#FF9A8F` | error |

The primary button is solid ink, not a brand colour. The signature element is the **steel rule**: the layer slider and the move
scrubber are engraved scales with real millimetre graduations. Handles sit centred on the value they mark and carry no number;
the value appears beside the rule while a handle is hovered, dragged or focused, and the bar below always names the layers.
Marks in the toolpaths, such as seams, are as large as the line they sit on.

Type: **Atkinson Hyperlegible Next** (interface) and **Mono** (values, G-code). They are drawn to keep `0O`, `1lI` and `8B`
apart, which matters in an app made of numbers. Both are OFL.

| Token | Value |
| --- | --- |
| Type | 12 small · 13.5 body · 15 heading · 20 title; weights 400, 500, 600 |
| Space | 2 4 6 8 12 16 24 |
| Control height | 28 (compact 24, primary 34) |
| Radius | 4 control · 8 floating |
| Shadow | floating surfaces only |
| Motion | 120 ms; camera 220 ms ease-out |

## Performance and memory

- Window up first; settings catalogue, presets and thumbnails load on workers. Icons rasterise on first use.
- The viewport renders to its own texture, and only when camera, scene or size change. Hovering a button never redraws the scene.
- Meshes exist once: `Arc` shared by document, undo history and engine. Undo stores the document tree, not geometry.
- A toolpath segment is 12 bytes on the GPU: chunk-relative 10 µm positions, width, height, flags and one value for the
  current colour mode. Changing layer, range, visibility or palette changes uniforms only; changing colour mode rewrites one
  4-byte stream.
- The preview consumes the engine's typed move stream. It never parses G-code.

Beds, prints on them, meshes, paint and toolpaths are uploaded by workers. The print of a bed is one channel at 1536 pixels, 3 MB.

Measured on an M4 Pro with `rslicer-app --measure [model.stl]`: first frame about 150 ms after `main`, 138 MB resident when idle
and no frames at rest. The Stanford bunny (53,000 triangles) takes 131 MB, 250 MB once sliced, and its 590,000 moves turn in 8 ms
per frame. No more than two frames queue up at the GPU: a covered window is not slowed down by the system.

`cargo run -p rslicer-app --example shots -- DIR [name]` renders every screen without a window; look at them
after each visual change. A selection is in `docs/screenshots/`.
