//! The panel that gives the colours of a new model their filaments.

use egui::{Id, Pos2, Ui};
use rslicer_ui::theme::{Type, colors};
use rslicer_ui::{Button, Icon, Select, SelectItem, label, label_color, truncated};

use super::paint::number;
use crate::state::workspace::MOST_COLORS;
use crate::view::{Shell, fitted, rgb};

impl Shell {
    pub(super) fn matching_panel(&mut self, ui: &mut Ui, at: Pos2, width: f32) {
        let Some(matching) = &self.workspace.matching else { return };
        let (name, colors_of): (_, Vec<_>) = (matching.name.clone(), matching.colors().collect());
        let (can_vary, most) = (matching.can_vary(), matching.most);
        let w = &mut self.workspace;
        fitted(ui, Id::unique("matching"), at, width, |ui| {
            let c = colors(ui);
            label(ui, "Colours and filaments", Type::Strong);
            truncated(ui, &name, Type::Small, c.ink_3);
            if can_vary {
                let mut count = most as f64;
                if number(ui, "At most", &mut count, "", (2.0, MOST_COLORS as f64)) {
                    w.match_count(count.round() as usize);
                }
            }
            rslicer_ui::hairline(ui);
            let filaments = w.presets().filaments.iter().enumerate();
            let labels: Vec<String> = filaments
                .map(|(i, f)| format!("{} {}", i + 1, rslicer_presets::alias(&f.preset.name)))
                .collect();
            let items: Vec<_> = labels.iter().map(|label| SelectItem::new(label)).collect();
            let mut chosen = None;
            egui::ScrollArea::vertical().max_height(216.0).show(ui, |ui| {
                for (index, (tint, slot)) in colors_of.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        spot(ui, tint.color);
                        let (rect, _) = ui.allocate_exact_size(egui::vec2(16.0, 20.0), egui::Sense::hover());
                        Icon::ChevronRight.paint(ui.painter(), rect.center(), 14.0, c.ink_3);
                        spot(ui, w.project().color(*slot));
                        let name = format!("Filament for colour {}", index + 1);
                        let select = Select::new(&name, Id::unique(("match", index)));
                        let select = select.width(ui.available_width()).list_width(260.0);
                        if let (_, Some(slot)) = select.show(ui, &items, Some(*slot)) {
                            chosen = Some((index, slot));
                        }
                    });
                }
            });
            if let Some((index, slot)) = chosen {
                w.match_color(index, slot);
            }
            if ui
                .add(Button::new("Add these as filaments").icon(Icon::Plus).min_width(ui.available_width()))
                .on_hover_text(
                    "One filament for each colour, like your first one. Load them in the printer later.",
                )
                .clicked()
            {
                w.match_new();
            }
            if ui
                .add(Button::new("Use the most similar").min_width(ui.available_width()))
                .on_hover_text("Of the filaments you have in this project")
                .clicked()
            {
                w.match_nearest();
            }
            label_color(ui, "You can change this later by painting.", Type::Small, c.ink_3);
            if ui.add(Button::primary("Done").min_width(ui.available_width())).clicked() {
                w.matching = None;
            }
        });
    }
}

fn spot(ui: &mut Ui, color: [u8; 3]) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::hover());
    let line = egui::Stroke::new(1.0, colors(ui).outline);
    ui.painter().circle(rect.center(), 8.5, rgb(color), line);
}
