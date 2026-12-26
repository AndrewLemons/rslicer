//! Pages on top of the settings that ask for something: a name for a preset, a long text.

use egui::{Id, ScrollArea, Ui, vec2};
use rslicer_config::OptionId;
use rslicer_ui::theme::{Type, colors};
use rslicer_ui::{Button, label, label_color, segmented, text_field};

use crate::state::catalogue::Scope;
use crate::state::settings_list::Target;
use crate::state::settings_view::LONGEST_TEXT;
use crate::state::stage::InspectorPage;
use crate::view::Shell;

impl Shell {
    /// Asks what a new preset is called and where to list it. All else about it follows from what is open.
    pub(super) fn name_preset(&mut self, ui: &mut Ui, scope: Scope, slot: usize) {
        let c = colors(ui);
        let parent = self.workspace.named(scope, slot).text();
        let offers = self.workspace.offers_for_new(scope);
        let naming = &mut self.settings.naming;
        let (mut save, mut close) = (false, false);
        egui::Frame::new().inner_margin(12).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 8.0);
            close = rslicer_ui::sheet_header(ui, InspectorPage::SavePreset(scope, slot).title()).clicked();
            let field = Id::unique("preset-name");
            let hint = "Name of the new preset";
            let response = text_field(ui, field, hint, &mut naming.name, hint, ui.available_width());
            if ui.memory(|m| m.focused().is_none()) {
                response.request_focus();
            }
            save = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            close |= response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape));
            let problem = self.workspace.name_problem(scope, &naming.name);
            if let Some(problem) = problem.filter(|problem| !problem.is_empty()) {
                label_color(ui, problem, Type::Small, c.changed);
            }
            if !offers.is_empty() {
                label_color(ui, "List it for", Type::Small, c.ink_2);
                let options: Vec<_> =
                    offers.iter().map(|(offered, name)| (*offered, name.as_str())).collect();
                segmented(ui, &mut naming.offered, &options, true);
            }
            let text = format!("Follows “{parent}” in everything that you did not change.");
            label_color(ui, &text, Type::Small, c.ink_3);
            ui.horizontal(|ui| {
                save |= ui.add_enabled(problem.is_none(), Button::primary("Save").compact()).clicked();
                close |= ui.add(Button::quiet("Cancel").compact()).clicked();
            });
        });
        if save {
            self.workspace.save_new_preset(scope, slot, &naming.name, naming.offered);
        } else if close {
            self.workspace.back();
        }
    }

    /// Long text takes the whole panel instead of a dialog.
    pub(super) fn text_page(&mut self, ui: &mut Ui, target: &Target, id: OptionId) {
        let Some(setting) = self.workspace.catalogue.find(id) else { return };
        if self.settings.text.as_ref().is_none_or(|(of, known, _)| (of, *known) != (target, id)) {
            self.settings.text = Some((target.clone(), id, self.workspace.setting_text(target, id)));
        }
        let Some((_, _, text)) = &mut self.settings.text else { return };
        let (title, tip) = (setting.title.as_str(), setting.tip);
        let mut done = None;
        egui::Frame::new().inner_margin(12).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            if rslicer_ui::sheet_header(ui, title).clicked() {
                done = Some(false);
            }
            if !tip.is_empty() {
                label_color(ui, tip, Type::Body, colors(ui).ink_2);
            }
            if text.len() > LONGEST_TEXT {
                // An editor lays out all of it, which can take more memory than there is.
                label_color(
                    ui,
                    "This text is too long to edit here. It begins with:",
                    Type::Body,
                    colors(ui).changed,
                );
                let height = ui.available_height() - 44.0;
                ScrollArea::vertical()
                    .id_salt("block")
                    .max_height(height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| label(ui, text, Type::Value));
                return;
            }
            let height = ui.available_height() - 44.0;
            ScrollArea::vertical().id_salt("block").max_height(height).auto_shrink([false, false]).show(
                ui,
                |ui| {
                    let edit = egui::TextEdit::multiline(text)
                        .id(Id::unique("block-text"))
                        .font(Type::Value.font())
                        .desired_width(f32::INFINITY)
                        .desired_rows((height / 18.0) as usize);
                    let name = title.to_owned();
                    let response = ui.add(edit);
                    ui.ctx().accesskit_node_builder(response.id, |node| node.set_label(name));
                },
            );
            ui.horizontal(|ui| {
                if ui.add(Button::primary("Apply")).clicked() {
                    done = Some(true);
                }
                if ui.add(Button::quiet("Cancel")).clicked() {
                    done = Some(false);
                }
            });
        });
        if let Some(apply) = done {
            if apply {
                self.workspace.set_option(target, id, Some(text), None);
            }
            self.workspace.back();
        }
    }
}
