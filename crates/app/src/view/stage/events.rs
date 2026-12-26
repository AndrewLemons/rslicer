//! What happens between two layers: pauses, other filaments and the user's own G-code.

use egui::{Id, Popup, Ui};
use rslicer_ui::theme::{Type, colors, space};
use rslicer_ui::{RuleResponse, label, label_color, menu_divider};

use crate::view::{Shell, menu_row};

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
            ui.add_space(space::XS);
            if let Some(why) = menu.obstacle {
                label_color(ui, why, Type::Small, colors(ui).ink_3);
                ui.add_space(space::XS);
            }
            let mut chosen = None;
            for item in &menu.changes {
                if menu_row(ui, Some(item.icon), &item.text, "", item.is_enabled) {
                    chosen = Some(item.action);
                }
            }
            menu_divider(ui);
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
}
