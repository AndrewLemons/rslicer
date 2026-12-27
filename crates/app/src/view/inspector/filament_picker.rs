//! The popover behind a filament: which one, in which color.

use egui::{Id, Rangef, Rect, Response, Stroke, StrokeKind, Ui, vec2};
use rslicer_presets::Kind;
use rslicer_ui::theme::{Type, colors, radius, size, space};
use rslicer_ui::{Icon, MenuItem, Pick, PickList, chip, label, label_color, menu_divider, swatch, truncated};

use super::setup::PICKER;
use crate::state::catalogue::Scope;
use crate::state::family::Family;
use crate::state::project::{FILAMENT_COLORS, color};
use crate::view::pickers::position;
use crate::view::{Shell, bytes, rgb};

/// Marks one drag through the colors as one change, with the number of the filament added.
const COLOR: u64 = 0xC0_10_2E;

impl Shell {
    pub(super) fn filament_picker(
        &mut self,
        chip: &Response,
        opens: bool,
        id: Id,
        slot: usize,
        line: Rangef,
    ) {
        // As wide as the card, whichever chip it is, so that it stays on the inspector.
        let below = Rect::from_x_y_ranges(line, chip.rect.y_range());
        let popup = rslicer_ui::menu(chip)
            .id(id)
            .anchor(below)
            .open_memory(opens.then_some(egui::SetOpenCommand::Toggle))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .gap(space::XS)
            .accessible_name(format!("Filament {}", slot + 1));
        popup.show(|ui| {
            ui.set_width(PICKER - space::M);
            ui.spacing_mut().item_spacing.y = space::S;
            self.filament_colors(ui, slot);
            let rows = self.rows();
            let family = families(ui, id.with("family"), &rows.families(), opens);
            let current = position(&rows.filaments, self.workspace.key(Scope::Filament, slot));
            let (places, items) = rows.filaments_of(family);
            let current = places.iter().position(|at| Some(*at) == current);
            let plainest = rows.plainest(&self.workspace.named(Scope::Filament, slot).material);
            let make = plainest.map(|row| format!("Make one from {}", row.name)).unwrap_or_default();
            // Another list starts from its top.
            let list_id = id.with(("list", family.map(Family::label)));
            let list = PickList::new(list_id, "Find a filament").height(280.0).none("filament", &make);
            match list.show(ui, &items, current) {
                Some(Pick::Item(i)) => {
                    self.workspace.choose_filament(slot, &rows.filaments[places[i]].key);
                    ui.close();
                }
                Some(Pick::Star(i)) => self.star(Kind::Filament, &rows.filaments[places[i]]),
                Some(Pick::Make) => {
                    let name = PickList::query(ui, list_id);
                    let made = plainest.and_then(|row| {
                        self.workspace.duplicate_preset(Kind::Filament, &row.key, name.trim())
                    });
                    if let Some(key) = made {
                        self.workspace.choose_filament(slot, &key);
                        ui.close();
                    }
                }
                None => {}
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            menu_divider(ui);
            if MenuItem::new("Filament settings").icon(Icon::SlidersHorizontal).show(ui).clicked() {
                self.workspace.show_scope(Scope::Filament, slot);
                ui.close();
            }
            let can_go = self.workspace.document().filament_count() > 1;
            let remove = MenuItem::new("Remove this filament").icon(Icon::Trash2);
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
                        let one = swatch(ui, rgb(color), "", &format!("Color {}", i + 1), SWATCH);
                        if color == now {
                            let line = Stroke::new(1.5, c.accent);
                            ui.painter().rect_stroke(one.rect, radius::CONTROL, line, StrokeKind::Outside);
                        }
                        if one.clicked() {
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
                    // The color in use is marked among the others already.
                    if FILAMENT_COLORS.contains(&now) {
                        ui.painter().rect_filled(any.rect.expand(1.0), radius::CONTROL, c.sunken);
                        Icon::Palette.paint(ui.painter(), any.rect.center(), size::ICON_SMALL, c.ink_2);
                    }
                    label(ui, "Any color", Type::Small);
                });
            },
        );
        if let Some((color, tag)) = chosen {
            self.workspace.set_color(slot, color, tag);
        }
    }
}

/// Asks for one kind of material. Forgets the last answer when the popover opens anew.
fn families(ui: &mut Ui, id: Id, families: &[Family], is_new: bool) -> Option<Family> {
    let mut chosen = ui.data(|d| d.get_temp::<Option<Family>>(id)).flatten().filter(|_| !is_new);
    if !families.is_empty() {
        let margin = egui::Margin::symmetric(space::M as i8, 0);
        egui::Frame::new().inner_margin(margin).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::S;
                for family in families {
                    let mut is_on = chosen == Some(*family);
                    if chip(ui, &mut is_on, family.label(), None).changed() {
                        chosen = is_on.then_some(*family);
                    }
                }
            });
        });
    }
    ui.data_mut(|d| d.insert_temp(id, chosen));
    chosen
}
