//! Telling a printer what is on a spool that it cannot read.

use egui::{Align, Color32, Id, Layout, Ui, vec2};
use rslicer_device::{Command as Order, FilamentSlot, SlotId};
use rslicer_ui::theme::{Type, colors};
use rslicer_ui::{Button, Select, SelectItem, dialog, label, label_color, swatch};

use super::{Shell, bytes, rgb};
use crate::state::project::FILAMENT_COLORS;
use crate::state::workspace::Offer;

const WIDTH: f32 = 340.0;

pub(super) struct SpoolEdit {
    printer: String,
    slot: SlotId,
    /// Its name on the printer.
    name: String,
    offers: Vec<Offer>,
    chosen: Option<usize>,
    color: Color32,
}

impl Shell {
    pub(super) fn edit_spool(&mut self, printer: &str, slot: SlotId, name: String, filament: &FilamentSlot) {
        let offers = self.workspace.all_filaments();
        let like = self.workspace.filament_of(&offers, filament);
        self.sheets.printers.spool = Some(SpoolEdit {
            printer: printer.into(),
            slot,
            name,
            chosen: like.and_then(|like| offers.iter().position(|offer| offer.name == like)),
            offers,
            color: match filament.colors.first() {
                Some([r, g, b, _]) => Color32::from_rgb(*r, *g, *b),
                None => rgb(FILAMENT_COLORS[0]),
            },
        });
    }

    pub(super) fn spool_dialog(&mut self, ui: &Ui, id: &str) {
        let Some(mut work) = self.sheets.printers.spool.take().filter(|work| work.printer == id) else {
            return;
        };
        let mut done = None;
        let modal = dialog(ui.ctx(), Id::unique("edit spool")).show(ui.ctx(), |ui| {
            let c = colors(ui);
            ui.set_width(WIDTH);
            label(ui, &format!("What is in {}?", work.name), Type::Heading);
            let text = "For spools without a tag that the printer can read. The printer remembers it until the spool is changed.";
            label_color(ui, text, Type::Small, c.ink_2);
            ui.add_space(8.0);
            let items: Vec<_> = work
                .offers
                .iter()
                .map(|offer| SelectItem { label: &offer.label, detail: &offer.detail, group: &offer.group })
                .collect();
            let select = Select::new("Filament on the spool", Id::unique("spool-filament")).width(WIDTH);
            if let (_, Some(chosen)) = select.show(ui, &items, work.chosen) {
                work.chosen = Some(chosen);
            }
            ui.add_space(8.0);
            label_color(ui, "Colour", Type::Small, c.ink_2);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                for (i, color) in FILAMENT_COLORS.into_iter().enumerate() {
                    if swatch(ui, rgb(color), "", &format!("Colour {}", i + 1), 28.0).clicked() {
                        work.color = rgb(color);
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.color_edit_button_srgba(&mut work.color);
                label(ui, "Any colour", Type::Body);
            });
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled(work.chosen.is_some(), Button::primary("Tell the printer")).clicked() {
                    done = Some(true);
                }
                if ui.add(Button::new("Cancel")).clicked() {
                    done = Some(false);
                }
            });
        });
        match done {
            Some(true) => {
                let name = work.chosen.map(|chosen| work.offers[chosen].name.clone()).unwrap_or_default();
                match self.workspace.slot_filament(&name, bytes(work.color)) {
                    Ok(filament) => self.printers.command(id, Order::EditSlot { slot: work.slot, filament }),
                    Err(error) => self.workspace.fail(error.to_string()),
                }
            }
            Some(false) => {}
            None if modal.should_close() => {}
            None => self.sheets.printers.spool = Some(work),
        }
    }
}
