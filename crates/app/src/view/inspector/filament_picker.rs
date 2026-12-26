//! The popover behind a filament: which one, in which color.

use egui::{Id, Popup, Rangef, Rect, Response, Ui, vec2};
use rslicer_presets::Kind;
use rslicer_ui::theme::{Type, colors, space};
use rslicer_ui::{Icon, MenuItem, Pick, PickList, label, label_color, menu_divider, swatch, truncated};

use super::setup::PICKER;
use crate::state::catalogue::Scope;
use crate::state::project::{FILAMENT_COLORS, color};
use crate::view::pickers::position;
use crate::view::{Shell, bytes, rgb};

/// Marks one drag through the colors as one change, with the number of the filament added.
const COLOR: u64 = 0xC0_10_2E;

impl Shell {
    pub(super) fn filament_picker(&mut self, chip: &Response, id: Id, slot: usize, line: Rangef) {
        // As wide as the card, whichever chip it is, so that it stays on the inspector.
        let below = Rect::from_x_y_ranges(line, chip.rect.y_range());
        let popup = Popup::menu(chip)
            .id(id)
            .anchor(below)
            .open_memory(chip.clicked().then_some(egui::SetOpenCommand::Toggle))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .gap(space::XS)
            .accessible_name(format!("Filament {}", slot + 1));
        popup.show(|ui| {
            ui.set_width(PICKER - space::M);
            ui.spacing_mut().item_spacing.y = space::S;
            self.filament_colors(ui, slot);
            let rows = self.rows();
            let current = position(&rows.filaments, self.workspace.key(Scope::Filament, slot));
            let list = PickList::new(id.with("list"), "Find a filament").height(280.0);
            match list.show(ui, &rows.filament_items(), current) {
                Some(Pick::Item(i)) => {
                    self.workspace.choose_filament(slot, &rows.filaments[i].key);
                    ui.close();
                }
                Some(Pick::Star(i)) => self.star(Kind::Filament, &rows.filaments[i]),
                None => {}
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            menu_divider(ui);
            if MenuItem::new("Filament settings").icon(Icon::SlidersHorizontal).show(ui).clicked() {
                self.workspace.show_scope(Scope::Filament, slot);
                ui.close();
            }
            let can_go = self.workspace.document().filament_count() > 1;
            let remove = MenuItem::new("Remove this filament").icon(Icon::Trash2).danger();
            if can_go && remove.show(ui).clicked() {
                self.workspace.remove_filament(slot);
                ui.close();
            }
        });
    }

    fn filament_colors(&mut self, ui: &mut Ui, slot: usize) {
        const SWATCH: f32 = 24.0;
        let c = colors(ui);
        let named = self.workspace.named(Scope::Filament, slot);
        let origin = self.workspace.filament_origin(slot);
        let now = color(self.workspace.document(), slot);
        let mut chosen = None;
        egui::Frame::new().inner_margin(egui::Margin::symmetric(space::M as i8, space::XS as i8)).show(
            ui,
            |ui| {
                ui.spacing_mut().item_spacing.y = space::HAIR;
                truncated(ui, &named.name, Type::Strong, c.ink);
                let about = origin.unwrap_or_else(|| {
                    let known = [&named.brand, &named.material];
                    known.into_iter().filter(|text| !text.is_empty()).cloned().collect::<Vec<_>>().join(" · ")
                });
                if !about.is_empty() {
                    label_color(ui, &about, Type::Small, c.ink_2);
                }
                ui.add_space(space::S);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(space::S, 0.0);
                    for (i, color) in FILAMENT_COLORS.into_iter().enumerate() {
                        if swatch(ui, rgb(color), "", &format!("Color {}", i + 1), SWATCH).clicked() {
                            chosen = Some((color, None));
                        }
                    }
                    let mut shown = rgb(now);
                    ui.spacing_mut().interact_size = vec2(SWATCH, SWATCH);
                    let any = ui.color_edit_button_srgba(&mut shown);
                    any.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ColorWell, true, "Any color"));
                    if any.changed() {
                        chosen = Some((bytes(shown), Some(COLOR + slot as u64)));
                    }
                    label(ui, "Any", Type::Small);
                });
            },
        );
        if let Some((color, tag)) = chosen {
            self.workspace.set_color(slot, color, tag);
        }
    }
}
