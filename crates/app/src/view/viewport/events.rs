//! What happens between two layers: pauses, other filaments and the user's own G-code.

use egui::{Align, Id, Layout, Popup, ScrollArea, Ui};
use rslicer_config::{CustomGcodeItem, CustomGcodeKind, Lookup, keys};
use rslicer_ui::theme::{Type, colors};
use rslicer_ui::{Button, Icon, NumberField, RuleResponse, dialog, label, label_color};

use crate::view::right::LONGEST_TEXT;
use crate::view::{Shell, menu_row};

const WIDTH: f32 = 440.0;

/// A question about a layer.
pub enum Asking {
    /// The G-code to insert before the layer at this height.
    Code { z: f64, layer: usize, text: String },
    /// Which layer to show, counted from one.
    Jump { layer: f64, count: usize },
}

pub(super) fn look(kind: CustomGcodeKind) -> (Icon, &'static str) {
    match kind {
        CustomGcodeKind::Pause => (Icon::Pause, "Pause"),
        CustomGcodeKind::ToolChange => (Icon::Spool, "Change filament"),
        CustomGcodeKind::ColorChange => (Icon::Droplet, "Change colour"),
        CustomGcodeKind::Template => (Icon::Type, "Template G-code of the printer"),
        _ => (Icon::Type, "Custom G-code"),
    }
}

impl Shell {
    // Orca: IMSlider.cpp::IMSlider::render_add_menu
    pub(super) fn layer_menu(
        &mut self,
        ui: &Ui,
        response: &RuleResponse,
        tops: &[f32],
        events: &[CustomGcodeItem],
        obstacle: Option<&str>,
    ) {
        let memory = Id::unique("layer-menu");
        if response.context.secondary_clicked()
            && let Some(layer) = response.hovered_layer
        {
            ui.data_mut(|d| d.insert_temp(memory, layer));
        }
        let layer = ui.data(|d| d.get_temp::<usize>(memory)).unwrap_or(0).min(tops.len() - 1);
        let presets = self.workspace.presets();
        let filaments: Vec<String> =
            presets.filaments.iter().map(|f| rslicer_presets::alias(&f.preset.name).to_owned()).collect();
        let has_template = !presets.printer.get_or_default(keys::TEMPLATE_CUSTOM_GCODE).trim().is_empty();
        Popup::context_menu(&response.context).show(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.set_max_width(270.0);
            label(ui, &format!("Before layer {}, {:.2} mm", layer + 1, tops[layer]), Type::Small);
            ui.add_space(4.0);
            let z = f64::from(tops[layer]);
            let event = |kind, slot: usize| CustomGcodeItem {
                print_z: z,
                kind,
                extruder: slot as i32 + 1,
                ..CustomGcodeItem::default()
            };
            let can = obstacle.is_none();
            if let Some(why) = obstacle {
                label_color(ui, why, Type::Small, colors(ui).ink_3);
                ui.add_space(4.0);
            }
            if menu_row(ui, Some(Icon::Pause), "Pause here", "", can) {
                self.workspace.add_layer_event(event(CustomGcodeKind::Pause, 0));
            }
            for (slot, name) in filaments.iter().enumerate().filter(|_| can && filaments.len() > 1) {
                let text = format!("Change to {}  {name}", slot + 1);
                if menu_row(ui, Some(Icon::Spool), &text, "", true) {
                    self.workspace.add_layer_event(event(CustomGcodeKind::ToolChange, slot));
                }
            }
            if can
                && has_template
                && menu_row(ui, Some(Icon::Type), "Insert the printer's template", "", true)
            {
                self.workspace.add_layer_event(event(CustomGcodeKind::Template, 0));
            }
            let here = events.iter().find(|e| (e.print_z - z).abs() < 1e-3);
            let code = here.filter(|e| e.kind == CustomGcodeKind::Custom).map(|e| e.extra.clone());
            let name = if code.is_some() { "Edit G-code…" } else { "Insert G-code…" };
            let is_short = code.as_ref().is_none_or(|code| code.len() <= LONGEST_TEXT);
            if menu_row(ui, Some(Icon::Type), name, "", can && is_short) {
                self.viewport.asking = Some(Asking::Code { z, layer, text: code.unwrap_or_default() });
            }
            if let Some(here) = here {
                let name = format!("Remove “{}”", look(here.kind).1);
                if menu_row(ui, Some(Icon::Trash2), &name, "", true) {
                    self.workspace.remove_layer_event(z);
                }
            }
            ui.separator();
            if menu_row(ui, Some(Icon::Layers), "Show only this layer", "", true) {
                self.viewport.show_layers([layer, layer]);
            }
            if menu_row(ui, Some(Icon::Layers2), "Show all layers", "", true) {
                self.viewport.show_layers([0, tops.len() - 1]);
            }
            if menu_row(ui, Some(Icon::Search), "Go to layer…", "", true) {
                self.viewport.asking = Some(Asking::Jump { layer: layer as f64 + 1.0, count: tops.len() });
            }
        });
    }

    pub(in crate::view) fn layer_dialog(&mut self, ctx: &egui::Context) {
        let Some(asking) = &mut self.viewport.asking else { return };
        let mut answer = None;
        let modal = dialog(ctx, Id::unique("layer-question")).show(ctx, |ui| {
            let c = colors(ui);
            ui.set_width(if matches!(asking, Asking::Code { .. }) { WIDTH } else { 260.0 });
            let (field, action, ready) = match asking {
                Asking::Code { z, layer, text } => {
                    label(ui, &format!("G-code before layer {}", *layer + 1), Type::Heading);
                    let about = format!("Inserted as it is, at {z:.2} mm.");
                    label_color(ui, &about, Type::Body, c.ink_2);
                    ui.add_space(6.0);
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
                    (field.inner, "Insert", !text.trim().is_empty())
                }
                Asking::Jump { layer, count } => {
                    label(ui, "Go to layer", Type::Heading);
                    ui.add_space(6.0);
                    let field =
                        NumberField::new("Layer", layer).range(1.0, *count as f64).step(1.0).decimals(0);
                    let field = field.width(224.0).show(ui, Id::unique("layer-number"));
                    if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        answer = Some(true);
                    }
                    (field, "Go", true)
                }
            };
            if ui.memory(|m| m.focused().is_none()) {
                field.request_focus();
            }
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled(ready, Button::primary(action)).clicked() {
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
        let Some(yes) = answer else { return };
        match self.viewport.asking.take() {
            Some(Asking::Code { z, text, .. }) if yes => self.workspace.add_layer_event(CustomGcodeItem {
                print_z: z,
                kind: CustomGcodeKind::Custom,
                extruder: 1,
                color: String::new(),
                extra: text.trim_end().to_owned(),
            }),
            Some(Asking::Jump { layer, count }) if yes => {
                let layer = (layer as usize).clamp(1, count) - 1;
                self.viewport.show_layers([self.viewport.layer_range()[0].min(layer), layer]);
            }
            _ => {}
        }
    }
}
