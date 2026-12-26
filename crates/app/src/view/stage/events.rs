//! What happens between two layers: pauses, other filaments and the user's own G-code.

use egui::{Align, Area, Id, Key, Layout as Lay, Order, Ui, pos2, vec2};
use rslicer_ui::theme::{Type, colors, size, space};
use rslicer_ui::{
    Button, ButtonKind, Icon, MenuItem, NumberField, RuleResponse, ScrollArea, Surface, code_area, label,
    label_color, menu_divider,
};

use crate::state::layers::{LayerAction, LayerItem, LayerQuestion};
use crate::view::{Layout, Shell, menus};

/// How wide the questions about a layer are.
const CODE: f32 = 340.0;
const NUMBER: f32 = 200.0;

impl Shell {
    pub(super) fn layer_menu(&mut self, ui: &Ui, response: &RuleResponse) {
        let memory = Id::unique("layer-menu");
        let pressed = response.context.interact_pointer_pos().or(response.context.hover_pos());
        if response.context.secondary_clicked()
            && let (Some(layer), Some(at)) = (response.hovered_layer, pressed)
        {
            self.viewport.asked_at = at.y;
            ui.data_mut(|d| d.insert_temp(memory, layer));
        }
        // Not under the pointer, which would cover its heading.
        rslicer_ui::context_menu(&response.context).gap(space::L).show(|ui| {
            let layer = ui.data(|d| d.get_temp::<usize>(memory)).unwrap_or(0);
            let Some(menu) = self.workspace.layer_menu(layer) else { return };
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.set_max_width(270.0);
            ui.horizontal(|ui| {
                ui.add_space(space::M);
                label(ui, &menu.title, Type::Small);
            });
            ui.add_space(space::XS);
            if let Some(why) = menu.obstacle {
                ui.horizontal(|ui| {
                    ui.add_space(space::M);
                    label_color(ui, why, Type::Small, colors(ui).ink_3);
                });
                ui.add_space(space::XS);
            }
            let (mut chosen, mut changed) = (None, None);
            let mut row = |ui: &mut Ui, item: &LayerItem| {
                let line = MenuItem::new(&item.text).icon(item.icon);
                if ui.add_enabled_ui(item.is_enabled, |ui| line.show(ui).clicked()).inner {
                    chosen = Some(item.action);
                    ui.close();
                }
            };
            menu.changes.iter().for_each(|item| row(ui, item));
            if menu.has_filaments {
                MenuItem::new("Change filament to").icon(Icon::Spool).menu(ui, |ui| {
                    let supplies = self.workspace.supplies(&self.printers);
                    changed = menus::filaments(ui, &self.workspace, &supplies, None);
                });
            }
            menu_divider(ui);
            menu.views.iter().for_each(|item| row(ui, item));
            if let Some(action) = changed.map(LayerAction::ChangeFilament).or(chosen) {
                self.workspace.do_at_layer(layer, action);
            }
        });
    }

    /// The G-code before a layer, or the layer to go to: asked for beside the rule, where that layer is.
    pub(super) fn layer_question(&mut self, ui: &Ui, layout: &Layout) {
        let id = Id::unique("layer-question");
        let at = pos2(layout.layer_rule.left() - space::GAP, self.viewport.asked_at);
        let Some(asked) = self.workspace.layer_question_mut() else { return };
        let mut reply = None;
        let is_code = matches!(asked, LayerQuestion::Code { .. });
        // The click that opened it is not one beside it.
        let itself = egui::LayerId::new(Order::Foreground, id);
        let was_there = ui.memory(|m| m.areas().visible_last_frame(&itself));
        let area = Area::new(id).order(Order::Foreground).constrain_to(layout.stage);
        let shown = area.pivot(egui::Align2::RIGHT_CENTER).current_pos(at).show(ui.ctx(), |ui| {
            Surface::popover().show(ui, |ui| {
                let width: f32 = if is_code { CODE } else { NUMBER };
                ui.set_width(width.min(layout.stage.width() - 2.0 * space::XXL));
                ui.spacing_mut().item_spacing.y = space::S;
                label(ui, &asked.title(), Type::Strong);
                let about = asked.about();
                if !about.is_empty() {
                    let text = egui::RichText::new(about).font(Type::Small.font()).color(colors(ui).ink_2);
                    ui.add(egui::Label::new(text).wrap());
                }
                let width = ui.available_width();
                let field = match asked {
                    LayerQuestion::Code { text, .. } => {
                        let scroll = ScrollArea::vertical().max_height(180.0);
                        scroll.show(ui, |ui| code_area(ui, id.with("code"), "G-code", text, width, 6)).inner
                    }
                    LayerQuestion::GoTo { layer, count } => {
                        let most = *count as f64;
                        let field = NumberField::new("Layer", layer).range(1.0, most).step(1.0).decimals(0);
                        let field = field.width(width).show(ui, id.with("number"));
                        if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            reply = Some(true);
                        }
                        field
                    }
                };
                if ui.memory(|m| m.focused().is_none()) {
                    field.request_focus();
                }
                ui.add_space(space::XS);
                let line = vec2(width, size::PRIMARY);
                ui.allocate_ui_with_layout(line, Lay::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = space::M;
                    let yes = Button::new(asked.action()).kind(ButtonKind::Primary);
                    if ui.add_enabled(asked.is_complete(), yes).clicked() {
                        reply = Some(true);
                    }
                    if ui.add(Button::quiet("Cancel")).clicked() {
                        reply = Some(false);
                    }
                });
            });
        });
        // A click beside it closes it, unless that would lose what was written.
        if ui.input(|i| i.key_pressed(Key::Escape))
            || (was_there && shown.response.clicked_elsewhere() && !(is_code && asked.is_complete()))
        {
            reply = reply.or(Some(false));
        }
        if let Some(is_yes) = reply {
            self.workspace.answer_layer_question(is_yes);
        }
    }
}
