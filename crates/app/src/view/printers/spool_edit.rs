//! Telling a printer what is on a spool that it cannot read.

use std::sync::Arc;

use egui::{Align, Color32, Id, Layout, Ui, vec2};
use rslicer_device::{Command as Order, FilamentSlot, SlotId};
use rslicer_ui::theme::{Type, colors, row_height, size, space};
use rslicer_ui::{Button, Select, SelectItem, dialog, label, label_color, swatch};

use crate::state::project::FILAMENT_COLORS;
use crate::view::pickers::{Row, Rows, position};
use crate::view::{Shell, bytes, rgb};

const WIDTH: f32 = 340.0;

pub(in crate::view) struct SpoolEdit {
    printer: String,
    slot: SlotId,
    /// Its name on the printer.
    name: String,
    rows: Arc<Rows>,
    chosen: Option<usize>,
    color: Color32,
}

impl Shell {
    pub(super) fn edit_spool(&mut self, printer: &str, slot: SlotId, name: String, filament: &FilamentSlot) {
        let rows = self.rows();
        let like = self.workspace.filament_of(filament);
        self.sheets.printers.spool = Some(SpoolEdit {
            printer: printer.into(),
            slot,
            name,
            chosen: position(&rows.filaments, like.as_ref()),
            rows,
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
            ui.spacing_mut().item_spacing.y = space::M;
            label(ui, &format!("What is in {}?", work.name), Type::Title);
            let text = "For spools without a tag that the printer can read. The printer remembers it until the spool is changed.";
            label_color(ui, text, Type::Body, c.ink_2);
            let items: Vec<_> =
                work.rows.filament_items().into_iter().map(|item| SelectItem { star: None, ..item }).collect();
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = space::XS;
                label_color(ui, "Material", Type::Small, c.ink_2);
                let select = Select::new("Material", Id::unique("spool-filament")).width(WIDTH);
                let select = select.placeholder("Choose a filament");
                if let (_, Some(chosen)) = select.show(ui, &items, work.chosen) {
                    work.chosen = Some(chosen);
                }
            });
            label_color(ui, "Color", Type::Small, c.ink_2);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(space::XS, space::XS);
                for (i, color) in FILAMENT_COLORS.into_iter().enumerate() {
                    if swatch(ui, rgb(color), "", &format!("Color {}", i + 1), row_height(ui)).clicked() {
                        work.color = rgb(color);
                    }
                }
                ui.add_space(space::M);
                let custom = ui.color_edit_button_srgba(&mut work.color).on_hover_text("Choose any other color");
                custom.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Chosen color"));
            });
            ui.add_space(space::XS);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = space::M;
                let save = Button::primary("Save").height(size::PRIMARY);
                let save = ui.add_enabled(work.chosen.is_some(), save);
                if save.on_disabled_hover_text("Choose a material first").clicked() {
                    done = Some(true);
                }
                if ui.add(Button::new("Cancel").height(size::PRIMARY)).clicked() {
                    done = Some(false);
                }
            });
        });
        match done {
            Some(true) => {
                let chosen = work.chosen.and_then(|chosen| work.rows.filaments.get(chosen));
                match chosen.map(|Row { key, .. }| self.workspace.slot_filament(key, bytes(work.color))) {
                    None => {}
                    Some(Ok(filament)) => {
                        self.printers.command(id, Order::EditSlot { slot: work.slot, filament })
                    }
                    Some(Err(error)) => self.workspace.fail(error),
                }
            }
            Some(false) => {}
            None if modal.should_close() => {}
            None => self.sheets.printers.spool = Some(work),
        }
    }
}
