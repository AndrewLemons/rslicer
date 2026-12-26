//! What happens between two layers: pauses, other filaments and the user's own G-code.

use egui::{Align, Id, Layout, Popup, ScrollArea, Ui};
use rslicer_ui::theme::{Type, colors};
use rslicer_ui::{Button, NumberField, RuleResponse, dialog, label, label_color};

use crate::state::layers::LayerQuestion;
use crate::view::{Shell, menu_row};

const WIDTH: f32 = 440.0;

impl Shell {
    pub(super) fn layer_menu(&mut self, ui: &Ui, response: &RuleResponse) {
        let memory = Id::unique("layer-menu");
        if response.context.secondary_clicked()
            && let Some(layer) = response.hovered_layer
        {
            ui.data_mut(|d| d.insert_temp(memory, layer));
        }
        Popup::context_menu(&response.context).show(|ui| {
            let layer = ui.data(|d| d.get_temp::<usize>(memory)).unwrap_or(0);
            let Some(menu) = self.workspace.layer_menu(layer) else { return };
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.set_max_width(270.0);
            label(ui, &menu.title, Type::Small);
            ui.add_space(4.0);
            if let Some(why) = menu.obstacle {
                label_color(ui, why, Type::Small, colors(ui).ink_3);
                ui.add_space(4.0);
            }
            let mut chosen = None;
            for item in &menu.changes {
                if menu_row(ui, Some(item.icon), &item.text, "", item.is_enabled) {
                    chosen = Some(item.action);
                }
            }
            ui.separator();
            for item in &menu.views {
                if menu_row(ui, Some(item.icon), &item.text, "", item.is_enabled) {
                    chosen = Some(item.action);
                }
            }
            if let Some(action) = chosen {
                self.workspace.do_at_layer(layer, action);
            }
        });
    }

    pub(in crate::view) fn layer_dialog(&mut self, ctx: &egui::Context) {
        let Some(question) = self.workspace.layer_question_mut() else { return };
        let mut answer = None;
        let modal = dialog(ctx, Id::unique("layer-question")).show(ctx, |ui| {
            ui.set_width(if matches!(question, LayerQuestion::Code { .. }) { WIDTH } else { 260.0 });
            label(ui, &question.title(), Type::Heading);
            let about = question.about();
            if !about.is_empty() {
                label_color(ui, &about, Type::Body, colors(ui).ink_2);
            }
            ui.add_space(6.0);
            let field = match question {
                LayerQuestion::Code { text, .. } => {
                    let field = ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                        let edit = egui::TextEdit::multiline(text)
                            .id(Id::unique("layer-code"))
                            .font(Type::Value.font())
                            .desired_width(f32::INFINITY)
                            .desired_rows(8);
                        let response = ui.add(edit);
                        ui.ctx().accesskit_node_builder(response.id, |node| node.set_label("G-code"));
                        response
                    });
                    field.inner
                }
                LayerQuestion::GoTo { layer, count } => {
                    let field =
                        NumberField::new("Layer", layer).range(1.0, *count as f64).step(1.0).decimals(0);
                    let field = field.width(224.0).show(ui, Id::unique("layer-number"));
                    if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        answer = Some(true);
                    }
                    field
                }
            };
            if ui.memory(|m| m.focused().is_none()) {
                field.request_focus();
            }
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let go = Button::primary(question.action());
                if ui.add_enabled(question.is_complete(), go).clicked() {
                    answer = Some(true);
                }
                if ui.add(Button::new("Cancel")).clicked() {
                    answer = Some(false);
                }
            });
        });
        if modal.should_close() {
            answer = answer.or(Some(false));
        }
        if let Some(is_yes) = answer {
            self.workspace.answer_layer_question(is_yes);
        }
    }
}
