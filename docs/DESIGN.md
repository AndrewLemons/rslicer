# Interface design: Stage

This is the specification of the interface, and why it is the way it is. OrcaSlicer's features are the requirement; its layout
is not. Code: `crates/ui` (tokens and widgets), `crates/render` (scene), `crates/app` (shell).

Spelling is American English everywhere: interface, docs, identifiers.

## Who and what for

| Person | Wants | So the app must |
| --- | --- | --- |
| Newcomer with a downloaded STL | a good print without learning slicing | work with defaults, speak in outcomes, point at problems and offer the fix |
| Regular maker | to change five things and see the effect | find any setting in seconds, keep results beside settings |
| Tuner / print farm | control, repeatability, many plates and printers | show exactly what differs, be fully keyboard-driven, never block |
| Owner of a printer | to look after it: load filament, calibrate, watch, maintain | reach the printer without a project being involved |

One job, over and over: **open → check printer, filament, quality → place → adjust → slice → inspect → print.**
Everything on that path is on screen at the moment it is needed, and only then. Everything else is one search away.

## Principles

1. **The plate is the window.** The scene fills the window from edge to edge. Chrome is a few quiet panels resting on it.
2. **One next step.** One primary button, always the same place, always the next thing to do. A problem that blocks it
   becomes its label.
3. **Chrome follows the moment.** Preparing, inspecting and looking after printers each show what they need, in the same
   places, so nothing has to be found twice.
4. **Outcomes first, numbers one step behind.** A person chooses *Strong*; the settings that this changed are one click
   below, by their real names. Nothing is simplified away, and nothing differs between "modes".
5. **Color belongs to the work**: models, filaments, toolpaths. Chrome is neutral with one accent that the user chooses.
6. **Anchored, not floating.** Panels have fixed places, and can be folded and resized. Nothing has to be arranged before
   work can start, and nothing covers something else by accident.
7. **Say it once, in plain words.** One name per thing (see *Words*), no jargon where an everyday word exists.
8. **Never block, never lose.** Everything long runs as a job. Everything is undoable. No question without a reason.

## What we learned

From the most-reported complaints about Orca, Bambu Studio, PrusaSlicer and Cura, and from a critique of our own first
interface:

| Elsewhere, and in our first version | Stage |
| --- | --- |
| Prepare and Preview are separate tabs with separate cameras | One scene, one camera. *Prepare* and *Preview* change what rests on it |
| 620 settings in tabs; three "modes" that hide and disable | Five dials that open into the real settings, then *All* with search. Pins make it personal |
| A wall of identical boxed fields | Quiet rows: label, value. A field shows its outline when the pointer or the focus is on it |
| "Unsaved changes: Keep / Discard / Transfer?" when switching a preset | Changes live in the project and come along. One list of what is changed, with *Reset* and *Save as preset* beside it |
| A column of 15 unlabeled tool icons | A dock of labeled tools in groups, and the most likely actions at the selection itself |
| The result of slicing is a legend | A result: time, material, cost, where the time goes, and what would make it better |
| A warning list that leaves "Slice" looking ready | The button names the problem: *Fix 1 problem* |
| Printers squeezed into a side sheet; two unrelated lists of printers | *Printers* is a place of its own with the whole stage; one printer is one thing: profile, connection, spools, state |
| Object overrides hide behind a Global/Objects switch | A switch in the inspector: *Whole print · Bracket*. Inherited values are visibly inherited |
| Tab switches views; modal dialogs everywhere | Tab moves focus. Panels and popovers, with a dialog only when a decision cannot wait |
| ⌘D deletes | ⌘D duplicates. Deleting is always undoable |

## Words

One word for one thing, everywhere: menus, buttons, messages, docs.

| Word | Means | Never |
| --- | --- | --- |
| **Plate** | one of the project's plates: a set of objects printed together | "bed" |
| **Build surface** | the sheet on the bed: Textured PEI, Smooth PEI… | "plate type" |
| **Printer** | the user's printer: its profile, connection, spools and state | "machine", "device" |
| **Filament** | a material preset; a **spool** is filament loaded in a printer | |
| **Quality** | the process preset: Draft, Standard, Fine… | "process" in buttons and labels |
| **Slice**, **Print**, **Export** | the three steps of the primary button | "Print" as a name for settings |
| **Quality / Filament / Printer** | the three scopes of *All* | "Process", "Print settings" |
| **Whole print** / the object's name | what the inspector is editing | "Global" |
| **Changed** | differs from the preset in use | "modified", "dirty" |
| **Pinned** | a setting that the user keeps in view | "favorite" for settings |

## Say it once

Every fact has one owner in each place. Everything else about it may dim or carry a mark without words, but never a second
text, number, bar or button. Whoever adds a sign looks here first.

| Fact | Owner | Others may |
| --- | --- | --- |
| How far slicing is | the primary button: bar, percentage, *Cancel* | dim the last result and the old toolpaths; ring on the thumbnail of a plate that is *not* on show |
| The result is out of date | the primary button: *Slice again* | dim the toolpaths, with one small label *Out of date*; no check mark on the thumbnail |
| How many problems | `state/problems.rs`, one function. *Problem* is only what blocks: *Fix 2 problems*. The rest are warnings: *and 1 warning* | |
| What a problem is, and its remedy | the *Problems* row and page of the inspector; while it is open, the first remedy is also the primary button | a mark on the object, its row, the thumbnail; the result does not repeat it |
| What a printer is doing | Prepare, Preview: the chip. Printers: the list; with *All printers*, its card or row | the header of the inspector has the name and what to do, not the state |
| How a print goes: layer, time left | Printers: beside the picture of the print. Prepare, Preview: the chip, short | the layer rule fills |
| What a printer needs from a person | Printers: the strip at its print, with the remedy | the sign in the list and in the chip |
| *Pause*, *Resume*, *Print* | the primary button | *Stop* and *Skip objects* stand at the print; on *All printers*, each card or row has its own |
| How far an upload is | the chip; on *Send*, the primary button | |
| Changed settings | the dot at the row, and *Changed n* | a dot on what holds the row while it is not on show: a dial, a tile, a chip, a segment |
| Which filament is where | the filament's own chip or row: ✓ and the slot | |
| Which settings are listed | the segments above the list; which filament's: its chip in the setup card | |
| The name of the plate on show | its thumbnail | *Send* names it once, because the printer notices no other |

## Structure

Reference size 1440 × 900 pt. All numbers are points at 100% scale.

```
 ┌──────────────────────────────────────────── scene, edge to edge ───────────────────────────────────────────┐
 │ ╭ ● ● ●  ▯ Bracket set  ↶ ↷ ╮      ╭ Prepare · Preview · Printers │ ⌕ Search anything ⌘K ╮   ╭ ● P1S Ready ▾  [ Slice plate │▾] ╮ │
 │ ╭ Plates ─────────────────╮                                                         ╭ P1S · 0.4 mm · Textured PEI ▾ ╮ │
 │ │ ▣ ▣ +                   │               ╭ Lay flat · Duplicate · ② ▾ · ⋯ ╮        │ ① PLA Basic  ② PLA Matte  +   │ │
 │ ├ Objects ────────────────┤                        (at the selection)               │ Optimal · Standard · Draft · More │ │
 │ │ tree                    │                                                         ├ Whole print │ Bracket ────────┤ │
 │ │                         │                      the plate, centered                │ ⌕ Find a setting              │ │
 │ │ (Preview: Toolpaths     │                      in the free space                  │ Essentials │ All    Changed 3 │ │
 │ │  legend)                │                                                         │ dials, pins, rows             │ │
 │ ├─────────────────────────┤  ╭ view ╮      ╭ Select Move Rotate Scale │ Orient      │                               │ │
 │ │ Calibrate · Library · ⚙ │  ╰──────╯      ╰ Arrange │ Cut Paint Measure │ Add ⋯ ╯  │                               │ │
 │ ╰─────────────────────────╯                                                         ╰───────────────────────────────╯ │
 └────────────────────────────────────────────────────────────────────────────────────────────────────────────┘
```

- **Scene**: the whole window, under everything. The camera frames things in the *free space*, for which there is one
  source (`Layout::free`): the window minus the panels, the layer rule, the G-code, the curve of layer heights, the row at
  the bottom with the place for a strip above it, and the place for a pill at the top. Those places are kept also while
  nothing is in them, so that choosing a tool moves nothing. Bars and marks at the objects stay in it too; only the cluster
  at the lower left stands inside, and what is framed goes beside it if it would touch it. Folding a panel moves the plate
  over smoothly; the scene's size never changes, so nothing is reallocated.
- **The camera moves only for a reason.** *Frame* and a plate fill the free space; an object that is worked on takes three
  quarters of it, for its handles. Opening a tool moves the camera only if the object is partly hidden or smaller than a third
  of the free space. What was framed stays framed while panels, scale and window change, until a hand pans or zooms.
- **Panels** rest on the scene with 8 pt to the window's edge and to each other. They are opaque enough to read on
  (see *Material*), have a 12 pt radius and one soft shadow. They do not move, float or overlap.
- **Top row**, 44 pt high, three capsules:
  - *Project* (as wide as the left panel): window buttons, fold the left panel, the project's name (click: rename; its
    menu: save, save as, recent, reveal), undo, redo.
  - *Places* (centered on the window): `Prepare · Preview · Printers`, one control; then, set apart by a hairline, the
    search field *Search anything ⌘K*. Prepare and Preview are two views of the project. Printers is a place of its own.
  - *Next* (as wide as the inspector): the printer chip (state sign, name, state; click opens Printers on that printer;
    its menu lists the user's printers) and the primary button with its menu. In Printers both are about the printer on
    show.
- **Left panel**, 248 pt (200–360), foldable (⌘⌥1): *Plates* (thumbnails in a row, a check mark when sliced and up to
  date, `+`), *Objects* (tree), and in Preview *Toolpaths* (legend). A footer row holds what is not part of the loop:
  *Calibrate*, *Library* (printers, filaments, quality presets, libraries of others), and the gear (Preferences).
- **Inspector**, 320 pt (280–480), foldable (⌘⌥2): setup card, then settings. Other things open *in* it as a page with a
  back arrow and a title (send a print, save a preset, where a value is from), so the scene stays usable.
- **Bottom of the free space**: at the left one cluster for looking, the axes above a pill with *Frame*, section view,
  perspective and *Views*; centered the tool dock (Prepare) or the move scrubber (Preview). Where the pill does not fit beside
  the dock it is *Frame* and *Views* alone, with the rest in the menu of *Views*, and in narrow windows a column of icons. In
  Preview the layer rule stands at the right edge, with the G-code beside it on request; below 1300 pt the G-code takes the
  place of the inspector. Plate, tool options, dock and scrubber share one middle, as far as the cluster lets them, and
  everything in the bottom row is 44 pt high.
- **Top of the free space**: pills, one below the other. *Section* (axis, place, flip) and *Overhangs under 30°* stay while
  they are on, whatever tool is in use, and each has its *Turn off*. A job comes below them.
- **Focus** (⌘.) hides every panel except *Next*, the printer and the primary button, and brings them back with the same key or Esc. A small
  pill says how to get back for the first few times.
- **Narrow windows**: below 1180 pt the left panel folds by itself; below 780 pt, which only a large scale of the interface
  gets to, there is room for one panel at a time. The tool dock shows icons without names wherever the names do not fit
  between the view controls and the inspector. Minimum 900 × 600.
- **Who gives way in the top row**, in this order: empty room, the printer's state (its sign stays), the names of the
  places; on very small screens at a large scale undo and redo stay in the menus. The primary button never does. *Next* and
  *Project* end where the panel below them does. Names lose their middle last, keep six letters at least, and are told in full
  on hover.
- **Pages that need room** (Library, Preferences, Calibrate, first run) open as a *sheet*: a panel centered
  on the stage (on the window below 1180 pt, so that no side panel is covered by half), at most 880 × 640, with the scene dimmed behind it. Esc closes it. They are not modal for jobs: slicing
  goes on. What is on a page lines up with its title at both sides; the fill of rows and the scroll bar are in the margin.
  A sheet is as high as its page, from 420 pt on; its top stays, so that going from page to page moves nothing.
- **What finishes something is at the lower right** of its sheet, dialog or card, with the way out at its left, in a footer
  that stays while the rest scrolls.
- There is no home screen. An empty project shows the plate and, centered on it, a drop target: *Drop a model here*,
  *Open…*, recent files, *or start with* Cube, Cylinder, Text or More. The dock and the inspector's settings stay quiet until there is something to
  act on. While a file is held over the window, only the plate lights up and says what happens: *Add bracket.stl to
  Plate 1*.

### Prepare

- **Tool dock**: labeled tools in groups: `Select` `Move` `Rotate` `Scale` │ `Orient` `Arrange` │ `Cut` `Paint ▾`
  `Measure` │ `Add ▾` `More ▾`. *Paint* holds supports, seam, color, fuzzy skin; *Add* holds shapes, text, drawings,
  modifiers; *More* holds layer heights, brim ears, simplify, repair, join/subtract. The dock shows the
  tool in use. Its tools are put into another order by dragging them with ⌘ or after a long press, so that clicks stay
  clicks; a right-click offers *Remove from dock* and *Customize…*, which is the way for the keyboard.
- **Tool options** appear as a strip directly above the dock, as wide as it needs to be. All strips have one frame: icon
  and name of the tool │ options │ what a click does │ the end. There are two kinds of tools and two ends. With **live** ones
  every change is there at once: Move, Rotate, Scale, Paint, Text, Brim ears, Layer heights, Measure end with *Done*. **One-shot**
  ones do one thing when asked to: Cut, Arrange, Orient, Join or subtract, Simplify, Lay flat end with that verb and a cross,
  which leaves without doing it. What does not fit, and what is rarely
  needed, is on a page in the inspector, so that nothing covers the object. The name of the tool stays as long as one option
  fits beside it. Brushes have their words on the page always, and in the strip where there is room; the one in use has it
  in any case. Numeric entry is always there: position,
  angle, size. Tools can always be chosen; without a selection they ask for a click on an object.
- **At the selection**: a small bar above the selected object with what is most likely next: *Lay flat*, *Duplicate*,
  the filament, and `⋯` (the object's full menu). It hides while dragging and when a tool with options is open. It goes
  above, below or beside the object, wherever it covers least of its neighbors, marks and the plate's name.
- **Problems are marked where they are**: a warning mark on the object in the tree and in the scene, where it stands at
  the top of the object, over its middle or where it is clear of its neighbors. What is true for more than six copies is
  marked at one of them. A wrong value of the whole print marks the plate, not its objects. *Overhangs* looks at the plate
  from below while it is on, and counts angles as the setting does. Objects in the wrong place get an outline in the color of
  danger, and hatching only where
  they overlap or leave the plate. Their own color stays: it is that of the filament. The explanation
  and the fix are in the inspector's *Problems* row, which appears above the settings only while there are any. Problems of one
  kind are one problem (*3 objects need supports*) with one button that repairs all of them; the worst comes first.

### Preview

- Same scene and camera; the models are replaced by toolpaths. Not sliced yet: Preview slices. Out of date: the old
  toolpaths stay, dimmed and labeled *out of date*, until the new ones arrive.
- **Inspector** starts with the **result**: in a quiet line what it was made with, which leads back to Prepare
  (*P1S · filaments · Standard · 0.20 mm*); time, filament, cost; what takes most of the time in one sentence;
  at most two suggestions with a button (*Printing one object at a time saves about 58 min · Apply*); problems with
  their fixes, in the same *Problems* row as in Prepare; which spool each filament will come from when a printer is
  connected. Whether it is being sliced or out of date is said by the primary button alone; until the first result the
  place says what will be there. Then *Changed* settings with
  *Reset all* and *Save as preset…*, then the ordinary settings, so that tweak → slice → look is one place.
- **Legend** (left panel): *Color by* (feature, speed, flow, layer time, …), and the one list of where the time goes:
  *Filament changes* first if there are any, then *Printing*, then *In between*, each with its total. The rows make up
  the whole time, sorted, each on a tint of its color as wide as its share; shares have a column where the panel is wide
  enough. A click hides or shows a row's lines, rows under 1% fold into *n more*. Changes and waiting have no lines, so
  their rows do not switch anything.
- **Layer rule**: the steel rule with real millimeter graduations and two handles. **Move scrubber**: play, step; in a
  column of fixed width the layer, and below it the feature and speed of the move under the nozzle, or at rest the height and
  how long the printer has been at it by then; the position within the layer on a track in the colors that the toolpaths
  have; *This layer* or *All layers*; how fast it plays. The nozzle is a small brass one, true to scale from nearby.
- Right-click on the rule: pause, change filament, insert G-code at that layer.

### Printers

A place of its own, usable with an empty project: watching a print, loading filament, calibrating, maintenance.

- **Left panel** lists the user's printers (picture, name, state, progress) and *Add a printer*; the project's is marked.
  Several printers: the stage shows *All printers*, as *Cards* or as a *List* with a line for each, those that need somebody
  first and tinted: the plate that is printed or the printer, a ring with the percentage, the job or why it waits, when it is
  done, the loaded spools, one action. Chips above them count what they do, and show only those. More than six can be searched.
- **Stage** shows the print. If it was sliced here and is still in memory, that is the plate of the printer with the print on it
  up to the layer that is being printed, and the layer rule fills beside it. Otherwise it is the picture of the camera; a
  switch *Print │ Camera* chooses where there are both. Of any other print nothing is known but how far it is, so that is the
  picture: a dial. A free printer shows its empty plate. Nothing is ever guessed: a layer that the printer does not tell, or
  another number of layers than the plate has, means no such picture. The lines are kept in memory only while they are printed.
- **A card at the lower end of the stage** has what goes with it: the job, the time left, when it is done, the layer, *Stop*
  and *Skip objects* (only where there is something to skip). For a free printer: what was printed last, with *Print again*,
  and loading and unloading filament. For one that does not answer: when and where it was seen last, and *Change the address…*.
  What has to be known (a fault, a lock, a file that did not arrive) is a tinted strip across its top, with its remedy.
- **Inspector** holds the controls in sections: *Temperatures*, *Spools* (AMS and external; load, unload, name a
  spool), *Move* (jog, home), *Fans and speed*, *Maintenance* (calibrations of the printer, whatever its firmware
  offers), *Connection* (address, access code, certificate), *Profile* (the printer's settings: the same rows as in
  *All settings · Printer*).
- The printer chip in the top row: `● P1S Ready`, `◔ P1S 43% · 1 h 32 min`, `▲ P1S Paused`; why it paused is said on its page.
  In Printers it is there only while the list of printers is not, and never for all of them. A hollow ring is a printer that is not there; the words beside it say whether it ever was.
- Nothing connects to a printer before the user opens Printers or sends a print.

### The primary button

| State | Label | Menu |
| --- | --- | --- |
| Nothing on the plate | *Slice plate* (disabled, says why on hover) | |
| A problem that prevents slicing | *Fix 1 problem* (opens the problem). The number is that of what prevents it; warnings are counted apart, everywhere by the same function | Slice anyway · Slice automatically ✓ |
| Not sliced | *Slice plate* | Slice all plates, if there are several · Slice automatically ✓ |
| Out of date | *Slice again* | the same |
| Slicing | progress inside the button, with *Cancel* | |
| Sliced, a printer is connected | *Print* (opens *Send* in the inspector) | Export G-code… · Send without printing |
| Sliced, no printer | *Export G-code…* | Add a printer… |
| *Problems* is open | the first remedy: *Arrange* | Slice anyway, where that is safe |
| *Send* is open | *Start print*, or what is missing: *Choose a spool*, *Unload and print* | |
| In Printers | the next step of the printer on show: *Connect*, *Print a file…*, *Pause*, *Resume*; nothing that spoils a print | Print the last file again, when the printer is free |
| In Printers, with all of them on show | *Print a file…*: *Send* then asks for the printer | |
| In Printers, without a printer | *Add a printer* | |

When it turns into another button, it ignores clicks for 0.4 s: they were meant for what it was before.

*Send* is an inspector page: the picture of the plate with time, weight and build surface, what to do at the printer (*Leave the
door open for PLA*), each filament mapped to a spool by material and color
(a spool of another material is never chosen for the user: the button stays *Choose a spool* until it is; the
same material in another color is proposed, with both swatches side by side and a remark in the warning tone,
because the colors of a project are often only for the screen), and options that the printer offers. The page has no
button of its own to print: that is the primary one. Another way out stands beside its reason (*Print anyway*). While the file is on
its way the chip shows how far it is; one toast then says what became of it, with *Watch* if it prints.

## Setup card

The top of the inspector, always visible in Prepare, three lines. While the settings below are those of one object, a caption
above them says that they are *For the whole print*.


1. **Printer**: name · nozzle · build surface, on two lines when one is too short. A click opens a popover with the user's printers, the nozzle and the
   build surface. One printer is one row; another nozzle is not another printer.
2. **Filaments**: numbered swatches with names; a check mark and the slot when that spool is loaded in the connected
   printer; `+` adds one. Where the names would need more lines than swatches alone, only the swatches are there, with the name on
   hover and in the popover. A click
   opens the filament picker: a row of materials to narrow it (*PLA, PETG, TPU, ABS/ASA, Other*), then favorites and last
   used, the filaments of the printer's maker, and the others by maker. Only what fits the printer is there. A search
   without a match offers to make a filament of that name. Connected, a filament that is not there says *not loaded*.
   While *All · Filament* is on show, the chips choose whose settings are listed: the first click selects, the next one opens
   the picker.
3. **Quality**: the three presets nearest to the one in use as tiles with name and layer height (*Optimal 0.16 ·
   Standard 0.20 · Draft 0.24*) and *More* for the full list. A dot on a tile says that the project changes it.

Clicking the printer's or a filament's *settings* in its popover shows that scope in *All*.

## Settings

The inspector below the setup card.

1. **Scope switch**, shown while something is selected: `Whole print │ Bracket`. The inspector follows a *deliberate*
   click on an object, never a new or imported one. In an object's scope, values that are inherited are drawn in the
   secondary ink; own values are drawn in full ink with the accent dot and `print: 2` beside them, and a revert arrow.
   While the whole print is on show, a dot on the segment says that the object has settings of its own. Overrides can be copied to other objects from `⋯`.
2. **Search**: *Find a setting, or describe a problem*. Looks through all 661 settings in all three scopes, by label,
   key, explanation, everyday words ("stringing" finds retraction) and the names that other slicers use. Results are
   ranked across scopes and say their scope. For a symptom, the first result is a short diagnosis card.
3. **Two tiers only**: `Essentials │ All`, and a chip *Changed n* that filters both.
4. **Essentials** is, from the top: *Pinned* (the user's own; absent while empty), then five **dials**:

   | Dial | Choices | Opens into |
   | --- | --- | --- |
   | Strength | Light · Normal · Strong | wall loops, infill density, infill pattern, top and bottom layers |
   | Supports | Off · Auto · Painted | support type and style, threshold angle, on plate only, interface layers |
   | Surface | Plain · No seam · Ironed | seam position, scarf seam, ironing, wall order, fuzzy skin |
   | Speed | Quiet · Normal · Fast | speeds of outer wall, inner wall, infill and travel, acceleration |
   | Adhesion | Off · Auto · Brim | brim type and width, skirt, raft, speed and height of the first layer |

   A dial is a row: disclosure arrow, name, a three-way segmented control. *Normal* and *Plain* are the preset's
   own values; the choices of *Supports* and *Adhesion* say what is printed, whichever of them the preset has. Choosing another writes a small, fixed recipe of real settings in one undo step. The dial shows the
   choice whose recipe matches the values now. When none does, no segment is raised, and *Custom* stands at the name, below it
   where name and choices share a line, with an arrow that takes it back: Custom is a state, not a fourth choice. The segments of all dials share one set of equal
   tracks. From 312 pt on, a dial is one line; in a narrower inspector the choices go below the name. Resting on a segment tells the numbers that it would set.
   Open, it lists its five or six real settings as ordinary rows, and a link *All 66 strength settings* that shows the
   group in *All*. Recipes live in `state/guide/dials.rs`, are relative to the preset where that is right (a *Fast* that is a
   factor, a *Strong* that adds), respect the printer's limits, and are tested. Layer height is not a dial: it is the
   Quality tiles.
5. **All** shows `Quality │ Filament │ Printer`, each a list of sections that fold. Sections remember being folded.
   Each section's header carries the count of changed settings in it, which is also the button that takes them back (one
   undo step). A pin on a hovered row pins it. Settings for hardware that the printer does not have fold into one line at the
   end of their page, *12 settings for other hardware*; the search still finds them and says so.
   A section with one setting has no heading for it.
6. **Rows** are 28 pt: label left, value right-aligned with its unit. Everything in the inspector shares three edges: signs
   (the dot, the arrow that folds) in one column at the left, names in the next, values at the right. Search, segments,
   tiles and chips span from the first to the last. No outline at rest; the outline appears on hover
   and the accent ring on focus. A changed row has an accent dot before the label, `was 15%` in small secondary ink
   after it, and a revert arrow on hover. Choices with a picture show the picture: infill patterns, seam positions,
   support styles, brim types are thumbnails, the most common ones in view and the rest behind *All 26*.
7. **Explained**: the focused or hovered row can show, on F1 or after a pause, what the setting does, what happens
   when it goes up or down, its range, the preset's value and its key in files. **Where a value is from** is a click on
   the label: the preset that says it, what that replaced, down to the built-in value.
8. Number fields take expressions (`0.4*1.1`), units and percentages, arrow keys (Shift ×10, Alt ×0.1), and drag.
9. A setting that does nothing right now (supports are off) stays in its place, dimmed, and says why on hover. Nothing
   moves because something else changed.
10. **Changed** lists what differs from the presets, by scope, or from another quality or object with *Compared with*:
    the rows then say `there: 15%`, and the arrow takes that value over. It ends with *Reset all* and *Save as preset…*. Saving
    asks for a name and nothing else that can be derived. Switching a preset never asks: changes come along, and a
    toast names what had no place in the new preset, with *Undo*.

## Customizing

Kept small on purpose: the things people ask for, not a layout engine.

- **Pinned settings** on top of Essentials, in the user's order.
- **Accent color**: cobalt (default), teal, violet, magenta, orange, green, graphite, or the system's.
- **Theme**: follow the system (default), light, dark. **Contrast**: standard or increased.
- **Density**: comfortable (28 pt rows) or compact (24 pt). **Scale** 80–200%.
- **Panels**: widths, folded or not, remembered per place (Prepare, Preview, Printers).
- **Tool dock**: which tools are in it and in which order; the rest stay under *More*.
- **Mouse**: navigation like rslicer (default), OrcaSlicer/Bambu Studio, PrusaSlicer, Blender, Fusion, SolidWorks,
  Tinkercad; zoom direction; zoom to pointer.
- **Shortcuts**: every command can be rebound, on their page of the preferences or from the command palette.
- **Preferences** have a search field above their pages, which shows the preference that was found in its place.
- **Toolpath colors**: color-blind-safe (default) or Orca's classic; viridis (default), cividis or the classic ramp for scales.
- **Slice automatically**, animation, direction of the wheel, projection, the currency.

## Printers, filaments and quality

`PRESETS.md` describes the presets themselves.

- **Printers are the user's own**, by the name that they gave them. Model and nozzle are in the list; size, flow and material of
  the nozzle are behind one button. Adding one is: maker, picture, nozzle, name. The first run is the same. Its first and most
  prominent choice is *Find my printer on the network*: a printer says itself which one it is. Nothing is looked for before
  that is pressed. Closing the first run decides later.
- **One menu to choose a filament of the project**: its color with its number, its name, and where the connected printer has
  it. The tree, the selection, the layer rule and the library open the same one; lists in forms (*Calibrate*, *Send*) draw
  the same rows. Only the brush lays its filaments out side by side: they change with every few strokes.
- **Filaments are called what people call them** (`state::resolved::filament_name`): maker first, *Elegoo PETG*, *Bambu PLA
  Basic*, in lists, messages, facts and tooltips; a chip with little room leaves the maker out. What users named themselves
  is called just that.
- **Lists say each thing once.** A filament shows its name, and its material or maker; the maker is the heading. A quality
  shows its layer height. Favorites and what was last used come first. A mark says what is tuned for the printer in use, and what
  it means is a hover away. Only what fits the printer is offered.
- **Where a value is from** is a click on the name of a setting (or ⇧F1): the preset that says it, when it does
  ("for 0.2 mm nozzles"), and what that replaced, down to the built-in value.
- **Saving asks for a name** and for which printers to list the preset. Everything else follows from what is open. Ids, files
  and what it builds on are never typed. A changed preset of the user's own is saved with one click.
- **The Library sheet** lists the user's own first, with all that can be done with them, and says in plain words what is wrong with
  a file that was edited by hand. Files changed by other programs are read when the window gets the focus. Filaments are
  narrowed by the same row of materials as in the picker. A row has the icon of its kind, what it is, and at its right
  end the mark of what is tuned for the printer in use, the star and the menu, each in its column.
- **Libraries** of others are used only after a look at what in them could do harm, and so is each new version. Being offline is
  no error: only who asks for an update hears that there was no network.
- **A new version of the app** is one quiet message with *See what is new*, once per version. The app asks GitHub at most once a
  day when it starts, unless this is turned off under *Preferences → General*. *Help → Check for updates* asks at once and
  always answers. Nothing is downloaded or installed.

## Interaction model

- **Undo covers everything** in the project: transforms, settings, presets, plates, names. A drag is one step. Toasts for
  destructive actions carry *Undo*. Undo also takes back what was done to the user's own presets: saving, renaming,
  copying, deleting and importing one. The file is then exactly as it was. If another program changed it since, it stays.
- **Messages about errors stay** until they are dismissed. At most three are shown, as one column of equal cards, with a
  count of the rest and *Dismiss all*, so a run of notices cannot push an error out. They begin with what happened (*Could
  not open “Bracket.3mf”*); why, and where the file is, is behind *Details*. While a dialog asks something they wait.
- **Changes come along to another preset**: one value for all nozzles stays that, others go to the same nozzle. A change also
  survives a preset that happens to have the same value; if that is so for some of the nozzles only, a message says so,
  because a list does not tell the user's values from the preset's. What has no place there is named, with *Undo*.
- **Objects with many rows start closed** in the list, so that a calibration tower does not hide the rest.
- **Questions wait their turn.** One is shown at a time, and each belongs to what it was asked about: a plate, a print, a
  project. When that is gone, so is the question.
- **Typing counts.** A command first takes over the value that is still being typed, so ⌘S or ⌘R never uses the old one.
- **Toolpaths stay visible when they go stale,** dimmed and labeled "out of date", so you can compare before re-slicing.
  *Slice automatically* is an option in the Slice menu.
- **Defaults never warn.** With the presets as they come, no printer shows a problem or a warning; a test goes through them.
  What is only something to do at the printer (*Leave the door open for PLA*) is said on *Send*.
- **Problems** come from live validation (off plate, collisions, unsupported overhangs, incompatible filament). *Show me* frames
  the object, or opens and flashes the setting.
- **Command palette** (⌘K): actions, settings (with current value), objects, presets, plates in one list. It
  opens in the place of the Places capsule, so there is one field to type in. Actions that match by name come first, three
  at most if settings match too. Before anything is typed it
  offers what is likely: things to do with the selection by its name, the next step toward a print, then the last commands.
- **Nothing blocks.** Import, slicing, arranging, saving run as jobs. Slicing shows its progress in the primary button; any other job shows as a pill under the Places capsule
  with its text, progress and *Cancel*, and leaves when it is done.

## Tools

A tool opens its options as a strip above the dock, works on the plate itself, and shows what it would do before it does it.
Choosing it again, or Esc, puts it away. Slow parts run on workers; each finished step is one step to undo.

| Tool | Decisions |
| --- | --- |
| Painting (supports, seam, color, fuzzy skin) | One easel for all four: circle, sphere, fill up to sharp edges, height band. ⇧ erases. The brush shows its true size on the surface. Paint is drawn as a skin over the model, in the colors of the filaments or of the meaning |
| Cut | Drag a plane; pins, dovetail or plain. Pins are placed by clicking the cut face; both halves are kept unless one is unticked |
| Measure, lay flat | Faces, edges, circles and corners light up under the pointer. Two picks give distance and angle, and can be turned into a move |
| Layer heights | A curve beside the plate, drawn with the pointer or fitted to the shape, and ranges with settings of their own. The object shows the band in question |
| Between layers | Right-click on the layer rule: pause, change filament, insert G-code, which is asked for beside the rule. Marks stay on the rule. Objects printed in turn have their layers stacked on the rule, one object above the other; nothing can be inserted there, as in the reference |
| Brim ears | A click next to a corner adds one, dragging moves it, a right-click removes it; or all sharp corners at once |
| Text and drawings | Parts that remember their text or SVG, so double-click edits them later. Raised, cut in, or standing alone; dragging slides them along the surface. Styles can be kept |
| Arrange, orient | Options in the strip: spacing, whether objects may be turned, filling the plate. What is selected is concerned, or else the whole plate |
| Colors of a model | A model with several colors arrives with a strip that gives each one a filament, or adds filaments |
| Repair, simplify, join, subtract | Report what changed; undo brings the old mesh back |
| Fill plate | As many copies as fit around what is there |

The plate shows what is printed on the real one: the kind of plate on Bambu Lab printers, the marks of the vendor on others. It
is drawn in the color of the grid. A person can see which plate the settings are for without reading the panel.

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
- **The Send page** assigns each filament of the plate to a spool by material and color, and lets the user change it. It names
  the plate the print is for, because the printer does not notice another one.
- **Status is what the printer said.** Unknown values are left out, never shown as 0. The camera picture tells its age once it
  is older than five seconds.
- **What the printer is not sure of is not shown as certain.** No slot is marked as in use while the filament is being changed.
  Faults still reported after the print went on are shown calmly, not as new ones.
- **Filament from the spool holder stops a print from the AMS.** The Send page says so and offers to unload it, but does not
  block: the user may know better.
- Each print sent to a Bambu printer in the local network gets a number in its file name, because the printer tells prints
  apart by nothing else.
- **Orders that spoil a print are asked for first**: stopping, skipping objects. They name the print and are sent only while
  that print is still running. *Emergency stop* is the exception: it stands in the printer's header, always in sight, and acts at once,
  because a second can cost more than a print. Objects to skip are chosen on a map of the plate, or in a list, for prints started from here.
- **Not enough filament is said, not forbidden**: *A1 has about 40 g, this needs 64 g*, where the printer reports it.
- A file that failed can be sent again only while the spools chosen for it are known to be in the printer still. If the sliced
  file is gone, the way out is *Slice again*.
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
- Steps of our own calibrations are recognized and need no question.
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
| ⌘K command palette | ⌘F find setting, or an object while in a long list of them | ⌘O open | ⌘I import |
| ⌘S / ⇧⌘S save / as | ⌘Z / ⇧⌘Z undo / redo | ⌘R slice | ⌘P print |
| ⌘G export G-code | ⌘D duplicate | ⌘A select all | ⌫ delete |
| ⌘1 Prepare | ⌘2 Preview | ⌘3 Printers | ⌘. focus |
| V select | A arrange | Q orient | Z frame selection |
| M move | R rotate | S scale | F lay flat |
| X section view | U measure | D drop to plate | E print or skip |
| P paint supports | N paint color | H layer heights | K cut |
| B brim ears | T text | O overhangs | C G-code text |
| ⌥0–⌥6 views, ⌥7 projection | [ ] previous / next plate | ⌘, preferences | ? shortcuts |
| ← → ↑ ↓ • nudge 10 mm (⇧ 1 mm); in Preview, step moves and layers (⇧ ×10) | F6 • next region | Esc • cancel, close, deselect | F1 • explain |

⇧⌘R slices all plates, ⌘⌥1 and ⌘⌥2 fold the side panels, ⇧ and drag selects with a box. Single letters work only while
no text field has focus. The table of commands in `state/command.rs` is the source of menus, shortcuts, tooltips and the
palette. The native menu bar stays on macOS; Windows and Linux show the same menus from the project capsule. In a menu
either every row has an icon or none has, and no icon is there twice. A menu names what it is about (*Settings for Cube*);
long lists get headings instead of a word that every row repeats. Deleting is not red where undo brings it back.

## Accessibility rules

- Text contrast ≥ 4.5:1, control outlines and marks ≥ 3:1, in both themes and for every accent. `ui::theme` tests
  enforce it for every token pair. *Increased contrast* raises lines and secondary ink and makes panels fully opaque.
- Everything works by keyboard, in reading order: the plate, the top row, the left panel, what floats over the plate, the
  inspector; in each of them from the top, and rows from the left, also where they are laid out from the right
  (`ui::tabbing`). A page or sheet takes the focus when it opens and gives it back when
  it closes. Focus shows a 2 pt accent ring, drawn only for keyboard focus.
- Every control has an AccessKit role, name and value. Panels, capsules and strips are regions with a name, and the choices of
  one setting are a group with its name, so that each *Normal* says of what. `tests/shell/audit.rs` goes through every
  place, tool, page and sheet for all of this, and presses Tab all the way round. Icon-only buttons take a mandatory label, which is also the
  tooltip. Labels are stable: tests find controls by them.
- Everything that can be dragged can also be typed or stepped: gizmos, the rule, the scrubber, panel widths.
- Color never stands alone: marks pair with text or shape; the legend names every color.
- Targets are at least 24 pt; the handles of the layer rule are smaller, but are taken hold of anywhere on the rule. Scale 80–200%. Reduced motion (system or preference) removes camera flights and
  transitions. Reduced transparency (system or preference) makes panels opaque.

## Visual identity

**Quiet structure, loud work.** The scene is a calm studio: a soft vertical gradient, the plate with a fine grid and a
contact shadow under every object. Panels are paper on it. Structure is felt, not seen: tone steps and space instead of
boxes and rules; a hairline only where two things would otherwise run together.

### Color

Neutrals are cool grays with a trace of blue, defined in OKLCH and stored as sRGB. Exact values live in
`crates/ui/src/theme/colors.rs`; the starting points:

| Token | Light | Dark | Use |
| --- | --- | --- | --- |
| scene top → bottom | `#F3F4F6` → `#DDE0E5` | `#22252A` → `#131417` | behind the plate |
| panel | `#FBFBFC` | `#1D1F23` | panels and capsules |
| raised | `#FFFFFF` | `#2A2D32` | popovers, the chosen segment, fields with focus |
| sunken | `#EEF0F2` | `#15171A` | segmented tracks, search fields, wells |
| hover / press | ink at 6% / 10% | ink at 8% / 14% | rows and quiet buttons |
| line | `#E2E4E8` | `#2F3238` | hairlines |
| outline | `#878D96` | `#7B828C` | field outlines on hover, 3:1 |
| ink / ink 2 / ink 3 | `#16181B` / `#474C54` / `#676D77` | `#F1F2F4` / `#BABFC7` / `#9399A3` | text: primary, secondary, tertiary |
| accent (cobalt) | `#2B59E8` | `#8FA9FF` | selection, focus, changed, links |
| accent soft | `#E3EAFD` | `#27335E` | selected rows |
| warning | `#8A5200` on `#FBF0DC` | `#F0B860` on `#3A2F1C` | with icon |
| danger | `#B3261E` on `#FBE6E3` | `#FF9A8F` on `#4A2623` | with icon |
| success | `#17693F` | `#7FD1A3` | with icon |

- **The primary button is solid ink** (`ink` with `panel`-colored text), so it never competes with the colors of
  toolpaths or filaments. Nothing else in the chrome is filled with ink, except the one button that finishes a sheet or
  dialog. In panels, tool strips and cards the step that finishes is *raised*: `raised` fill, outline, strong text.
- **What cannot be used** looks the same everywhere: `sunken` fill and `ink 3` text, still readable.
- **A problem in the way** leaves the primary button ink; a red sign in it says so. Red signs are for what blocks,
  amber ones for warnings.
- **The accent** marks only: the selection (rows, the outline of the selected object), keyboard focus, *changed*
  (the dot), links. Each accent has a light and a dark value that pass the contrast tests.
- Filament colors, feature colors and scales belong to the work and are never used for chrome. A swatch carries its
  number in black or white, whichever reads.

### Material

- Panels are 92% opaque over a blurred copy of the scene (light: `panel` at 92%; dark: 88%), so a model passing behind
  one is a hint of color, never something to read through. Reduced transparency and increased contrast make them 100%.
  The blur is one downsampled pass that runs only when the scene is redrawn. Without the pass, panels are opaque:
  nothing depends on it.
- One shadow for resting panels (y 2, blur 12, 10% black; dark 40%), one for popovers and sheets (y 8, blur 32, 18%;
  dark 55%), each falling off without edges or spokes, and a 1 px inner line (`line`, in dark a white at 6%) so that panels hold their edge on any scene.
- Every list that scrolls (`ui::ScrollArea`) fades out over 16 pt where there is more, into exactly what it lies on. Neither the
  fade nor the bar, 4 pt from the edge, gets into the outline and the round corners of a panel. The widget does it, never
  the view.
- Radii are concentric: window-edge panels and capsules 12, things inside them 8 (cards, thumbnails, tiles), controls
  6, small marks 4. Popovers 10, sheets 14.

### Type

**Inter** (variable, OFL), with tabular figures, the slashed zero off and the disambiguation set (`ss02`) on in values,
so that `0O` and `1lI` stay apart. **A mono** face only for G-code and expressions being typed.

| Style | Size / line | Weight | Use |
| --- | --- | --- | --- |
| Caption | 11 / 14 | 450 | units, `was 15%`, counts |
| Small | 12 / 16 | 450 | secondary rows, tool labels, legends |
| Body | 13 / 18 | 450 | everything |
| Strong | 13 / 18 | 600 | names, the chosen thing |
| Heading | 12 / 16 | 600, secondary ink | section headers: *Plates*, *Objects*, *Strength* |
| Title | 15 / 20 | 600 | page and sheet titles |
| Display | 26 / 30 | 650 | the result's time |

Section headers are sentence case, never capitals. Numbers and their units are separate runs: the unit is Caption in
secondary ink.

### Measure

| Token | Value |
| --- | --- |
| Space | 2 4 6 8 12 16 24 32 |
| Row / control height | 28 (compact 24); capsule row 44; primary button 32; dock tool 44 × 40 |
| Panel gap and inset | 8 gap, 12 inner padding |
| Icon | 16 in rows and buttons, 18 in the dock; 1.5 pt stroke, rounded joins |
| Motion | 100 ms hover and press · 170 ms panels, pages, disclosure · 250 ms camera · ease-out cubic; nothing over 400 ms |

### Details that carry the identity

- The **steel rule**: the layer slider is an engraved scale with real graduations. Handles sit centered
  on the value they mark and carry no number; the value appears beside the rule while a handle is hovered, dragged or
  focused.
- **Marks are true to scale**: a seam mark is as large as the line it sits on.
- **Segmented controls** are a sunken track with one raised segment that slides.
- **A switch** is filled with the accent when on and only outlined when off, so that a list of them reads at a glance.
- **One icon, one meaning**, in the whole app: a pushpin pins a setting, a star marks a favorite. A printer is always a
  printer and never the verb: that is *Play*. Slicing is the knife, what happens by itself the bolt, not to be printed the
  barred circle. A test keeps two commands from sharing an icon, and the gallery (*Tokens*) lists the meanings.
- **The selected object** has a 1.5 pt accent outline and nothing else: no tint, so its filament color stays true.
- **The plate** shows what the real one shows: the build surface's name and marks, in the color of the grid.
- **One way to write each quantity** (`state/units.rs`): *9.4 g* and *86 g*, *1 h 24 min*, layers of *0.20 mm*, the time of day
  as the system writes it (*20:18* or *8:18 PM*; read from the system on macOS only so far). Texts have
  the characters of print (’ … × −); a test looks at all of them, also at the names and tips of settings.
- **Numbers that are results** (time, grams, cost) are the largest type on screen. Numbers that are settings are quiet.
- **Empty states** say what the place is for in one line and offer the one action that fills it.

## Code

- `crates/ui`: tokens (`theme/`: `Theme` is runtime data: mode, accent, contrast, density), type, icons, motion
  helpers, and widgets with no knowledge of slicing. Every widget has a gallery entry, and a page there says what each icon that could be
  taken for another means and where it stands.
- `crates/app/src/state`: everything that can be decided without drawing: the document, commands, the place in use
  (`Place::{Prepare, Preview, Printers}`), the inspector's page, layout preferences, settings lists, dials, results,
  sending, connections, questions. No egui types.
- `crates/app/src/view`: drawing only. A view reads state and runs commands; a view that needs an `if` about meaning is
  missing a function in `state`. One module per region: `top` (the capsules and the pill under them), `left/…`,
  `inspector/…` (settings and pages), `dock`, `stage/…` (scene, tools, view controls, scales), `printers/…`,
  `sheets/…`; and `menus` and `pickers`, which several of them use.
- `view/shell.rs` works out one `Layout` per frame: the rectangles of capsules, panels and scales, and a `Slot` for
  everything that is as large as what is in it (dock, tool options above it, pill, view controls, messages). Regions ask
  the layout; none places itself. They are drawn from back to front in one layer, and `cover` keeps the pointer from what
  lies behind them.
- `view/visit.rs` moves the keyboard focus into a page or sheet that opens, and back to where it was when it closes.
- No literal sizes or colors in `view`: tokens only. Positions come from the shell's layout, never from counting.
- `cargo run -p rslicer-app --example shots -- DIR [name]` renders every screen without a window; look at them
  after each visual change. The pictures of the README are in `docs/images/`.

## Performance and memory

- Window up first; settings catalog, presets and thumbnails load on workers. Icons rasterize on first use.
- The scene renders to its own texture, and only when camera, scene or size change. Hovering a button never redraws
  the scene. The scene's size is the window's: folding panels changes the camera, not the texture.
- Meshes exist once: `Arc` shared by document, undo history and engine. Undo stores the document tree, not geometry.
- A toolpath segment is 12 bytes on the GPU: chunk-relative 10 µm positions, width, height, flags and one value for the
  current color mode. Changing layer, range, visibility or palette changes uniforms only; changing color mode rewrites
  one 4-byte stream.
- The preview consumes the engine's typed move stream. It never parses G-code.
- Beds, prints on them, meshes, paint and toolpaths are uploaded by workers.

- Nothing is drawn at rest. A window that is minimized or covered draws nothing at all: playing stops, camera pictures are
  not fetched, and only the state of prints is followed. `tests/shell/rest.rs` holds every place to this.

Budgets, measured with `rslicer-app --measure [model.stl] --datadir <new folder>` and written here after each larger change:

| | Budget | Development build | Optimized build |
| --- | --- | --- | --- |
| First frame after `main`, warm | 200 ms | 121–132 ms | 116–128 ms |
| The same, first start after a build | 200 ms | 160 ms | 145 ms |
| Resident at rest, empty project | 160 MB | 134–137 MB | 130–133 MB |
| Resident at rest, model of 53,000 triangles | 160 MB | 151–153 MB | 145–146 MB |
| Resident at rest, model of 79,000 triangles | 160 MB | 156–159 MB | 151–156 MB |
| Redraws of the scene in 3 s at rest | 0 | 0 | 0 |
| Orbiting 589,623 moves, from frame to frame: median, 99th percentile | 8 ms | 2.9, 4.4 ms | 2.9, 4.4 ms |
| Resident after slicing that model, and after orbiting | | 268, 274 MB | 270, 278 MB |
| After 1 and after 6 rounds through everything | levels off | 282, 283 MB | 285, 287 MB |

Measured on 2026-12-26 on an Apple M4 Pro with the screen locked; *optimized* is the profile `fast`. A round goes ten times
through the three places, opens every sheet, duplicates the model, slices it, undoes that and slices again.
