//! The command palette, centered on the stage or the window.

use egui::{Align, Key, Modifiers, Ui, pos2};
use rslicer_ui::theme::{Type, colors, space};
use rslicer_ui::{Button, CommandPalette, PaletteRow, key_hint, label_color, shortcut_text};

use super::{Layout, Shell};
use crate::state::palette::{Destination, Found, Palette};

#[derive(Default)]
pub struct PaletteView {
    list: CommandPalette,
    all: Palette,
    found: Vec<Found>,
}

impl PaletteView {
    pub fn is_open(&self) -> bool {
        self.list.is_open()
    }

    pub fn close(&mut self) {
        self.list.close();
    }
}

impl Shell {
    pub fn open_palette(&mut self, query: &str) {
        let printers = self.workspace.printer_entries(&self.printers);
        let all = Palette::new(&mut self.workspace, &printers);
        let found = all.find(&self.workspace, query);
        let mut list = CommandPalette::default();
        list.open(query);
        self.palette = PaletteView { list, all, found };
    }

    pub(super) fn show_palette(&mut self, ui: &mut Ui, layout: &Layout) {
        if !self.palette.is_open() {
            return;
        }
        let ctx = ui.ctx().clone();
        let entry = |view: &PaletteView| {
            let found = view.found.get(view.list.highlighted())?;
            Some(view.all.entries[found.entry].target.clone())
        };
        let target = entry(&self.palette);
        let command = match target {
            Some(Destination::Command(command)) => Some(command),
            _ => None,
        };
        let recording = self.workspace.recording().cloned();
        let mut wants_keys = recording.is_none()
            && command.is_some()
            && ctx.input_mut(|i| i.consume_key(Modifiers::ALT, Key::Enter));

        let view = &mut self.palette;
        let w = &self.workspace;
        let rows: Vec<PaletteRow> = view
            .found
            .iter()
            .map(|found| {
                let entry = &view.all.entries[found.entry];
                PaletteRow {
                    heading: found.heading.as_deref(),
                    icon: entry.icon,
                    title: &entry.title,
                    matches: &found.matches,
                    detail: w.palette_detail(entry),
                    shortcut: match entry.target {
                        Destination::Command(command) => w.shortcuts.keys(command),
                        _ => "",
                    },
                }
            })
            .collect();
        // It takes the place of the capsule with the field that opened it, so that there is one field to type in.
        let at = pos2(layout.places.center().x, layout.places.top());
        let (mut takes_over, mut gives_up) = (false, false);
        let shown = view.list.show(&ctx, at, layout.window, &rows, recording.is_some(), |ui| {
            let c = colors(ui);
            let at_end = egui::Layout::right_to_left(Align::Center);
            if let Some(recording) = &recording {
                let text = match &recording.conflict {
                    Some((keys, owner)) => {
                        let keys = shortcut_text(ui.ctx(), keys);
                        format!("{keys} belongs to “{}”", owner.title())
                    }
                    None => format!("Press the new keys for “{}”", recording.command.title()),
                };
                label_color(ui, &text, Type::Body, c.ink);
                ui.with_layout(at_end, |ui| {
                    ui.spacing_mut().item_spacing.x = space::S;
                    gives_up = ui.add(Button::quiet("Cancel").compact()).clicked();
                    if recording.conflict.is_some() {
                        takes_over = ui.add(Button::new("Reassign").compact()).clicked();
                    }
                });
                return;
            }
            if let Some(target) = &target {
                key_hint(ui, "enter", target.verb());
            }
            key_hint(ui, "esc", "Close");
            if command.is_some() {
                ui.with_layout(at_end, |ui| {
                    ui.spacing_mut().item_spacing.x = space::XS;
                    rslicer_ui::keys(ui, "alt+enter");
                    wants_keys |= ui.add(Button::quiet("Assign shortcut…").compact()).clicked();
                });
            }
        });
        if shown.is_query_changed {
            view.found = view.all.find(w, view.list.query());
        }
        if takes_over {
            self.workspace.reassign();
        } else if gives_up || !self.palette.is_open() {
            self.workspace.stop_recording();
        }
        if let Some(command) = command.filter(|_| wants_keys) {
            self.workspace.begin_recording(command);
        }
        if let Some(index) = shown.picked {
            let target = self.palette.all.entries[self.palette.found[index].entry].target.clone();
            self.workspace.go_to(target);
        }
    }

    /// While keys for a command are asked for, they are for nothing else.
    pub(super) fn record_keys(&mut self, ctx: &egui::Context) {
        let has_conflict = self.workspace.recording().is_some_and(|recording| recording.conflict.is_some());
        let [escape, enter] = ctx.input_mut(|i| {
            [
                i.consume_key(Modifiers::NONE, Key::Escape),
                has_conflict && i.consume_key(Modifiers::NONE, Key::Enter),
            ]
        });
        if escape {
            self.workspace.stop_recording();
        } else if enter {
            self.workspace.reassign();
        } else if let Some(keys) = super::keys::pressed(ctx, false).first() {
            self.workspace.record(keys);
        }
    }
}
