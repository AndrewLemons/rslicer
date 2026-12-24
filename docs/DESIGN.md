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
- **Sheets** (print, printers, calibration, presets, preferences, shortcuts) cover the right panel only. Esc closes them;
  the viewport stays live. There is no home screen: while the project is empty, the object list
  offers *Open*, basic shapes and recent files, and the plate stays in view.
- Narrow windows (< 1100 pt) collapse the left panel first, then the tool labels. Minimum 880 × 600.

## Settings

1. **Search first.** Matches label, key, explanation, and everyday words ("stringing" finds retraction).
2. **Essentials** is a hand-picked page of about 20 settings with plain explanations. *Standard*,
   *Advanced* and *Everything* follow Orca's modes. Search always looks through every level, labels the settings hidden from
   the current one, and says how many more it found behind the other tabs.
3. **Changed** lists only what differs from the preset. Each changed row carries an ochre bar, the preset value, and revert.
4. **In context.** With an object selected, the panel edits that object. Overridden rows carry a blue bar and the inherited
   value; other rows show what they inherit.
5. **Explained.** Hover or press F1 on a row: what it does, what happens when you go up or down, range, preset value, file key.
6. Number fields take expressions (`0.4*1.1`), units and percentages, arrow keys (Shift ×10, Alt ×0.1), and drag.

## Interaction model

- **Undo covers everything** in the project: transforms, settings, presets, plates, names. A drag is one step. Toasts for
  destructive actions carry *Undo*.
- **Toolpaths stay visible when they go stale,** dimmed and labelled "out of date", so you can compare before re-slicing.
  *Slice automatically* is an option in the Slice menu.
- **Problems** come from live validation (off plate, collisions, unsupported overhangs, incompatible filament). *Show me* frames
  the object, or opens and flashes the setting.
- **Command palette** (⌘K): actions, settings (with current value), objects, presets, plates in one list.
- **Nothing blocks.** Import, slicing, arranging, saving run as jobs with progress and cancel in the bottom bar.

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
| ⌘0–⌘6 views, ⌘7 projection | [ ] previous / next plate | ⌘, preferences | ? shortcuts |
| ← → ↑ ↓ • nudge 10 mm (⇧ 1 mm); in toolpaths, step moves and layers (⇧ ×10) | F6 • next region | Esc • cancel, close, deselect | F1 • explain |

⇧⌘R slices all plates, ⌘⌥1 and ⌘⌥2 fold the side panels, ⇧ and drag selects with a box. Single letters work only while no
text field has focus. C, L, P and N are kept free for cut, support, seam and colour painting.

## Accessibility rules

- Text contrast ≥ 4.5:1, control outlines and marks ≥ 3:1, in both themes. `ui::theme` tests enforce it for every token pair.
- Everything works by keyboard, in reading order. Focus shows a 2 pt ring, drawn only for keyboard focus.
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

Measured on an M4 Pro with `rslicer --measure [model.stl]`: first frame about 160 ms after `main`, 120 MB resident when idle, no
redraws at rest. `cargo run -p rslicer-app --example shots -- DIR [name]` renders every screen without a window; look at them
after each visual change. A selection is in `docs/screenshots/`.
