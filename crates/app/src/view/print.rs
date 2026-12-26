//! Sending a sliced plate, or a G-code file on show, to a printer.

use egui::{Align, Id, Layout, Ui, vec2};
use rslicer_ui::theme::{Colors, Type, colors};
use rslicer_ui::{
    Button, ButtonKind, Icon, Select, SelectItem, badge, empty_state, hairline, label, label_color, notice,
    text_field,
};

use super::sheets::{choice, toggle_line};
use super::{Shell, printers, rgb, say, tone_look};
use crate::printers::spools::Spool;
use crate::state::command::Command;
use crate::state::sending::{Delivery, SendTarget, SpoolLine};
use crate::state::workspace::Request;

impl Shell {
    pub(super) fn print_sheet(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let Some(page) = self.workspace.send_page(&mut self.printers) else {
            empty_state(ui, Icon::Layers, "Slice first", "The plate changed or was never sliced.", |ui| {
                if ui.add(Button::primary("Slice plate").icon(Icon::Layers)).clicked() {
                    self.workspace.run(Command::Slice);
                }
            });
            return;
        };
        label(ui, &page.title, Type::Heading);
        for fact in &page.facts {
            label_color(ui, fact, Type::Body, c.ink_2);
        }
        if let Some(exceptions) = page.exceptions {
            ui.add_space(4.0);
            let (icon, ink, fill) = tone_look(c, exceptions.notice.tone);
            notice(ui, icon, ink, fill, &exceptions.notice.text, |ui| {
                if let Some((count, details)) = exceptions.more
                    && ui.add(Button::new(&format!("Show {count} more")).compact()).clicked()
                {
                    self.workspace.requests.push(Request::Explain(details));
                }
            });
        }
        ui.add_space(8.0);
        if page.printers.is_empty() {
            label(ui, "Send to a printer", Type::Strong);
            let text = "Connect your printer once, and prints go there with one click.";
            label_color(ui, text, Type::Body, c.ink_2);
            if ui.add(Button::primary("Add a printer").icon(Icon::Plus)).clicked() {
                self.add_connection();
            }
        } else {
            self.choose_target(ui, &page.printers);
            for one in &page.notices {
                say(ui, one);
            }
            if let Some(delivery) = &page.delivery {
                self.delivery(ui, delivery);
            }
        }
        if !self.workspace.is_viewing() {
            ui.add_space(8.0);
            hairline(ui);
            ui.add_space(8.0);
            label(ui, "Or save the file", Type::Strong);
            if ui.add(Button::new("Export G-code…").icon(Icon::Download)).clicked() {
                self.workspace.run(Command::ExportGcode);
            }
        }
    }

    /// The list of printers.
    fn choose_target(&mut self, ui: &mut Ui, targets: &[SendTarget]) {
        let c = colors(ui);
        if let [only] = targets {
            ui.horizontal(|ui| {
                label(ui, &only.name, Type::Strong);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (_, ink, fill) = tone_look(c, only.mood.tone());
                    badge(ui, only.mood.label(), ink, fill);
                });
            });
            return;
        }
        label(ui, "Send to", Type::Strong);
        for target in targets {
            let id = Id::unique(("send-to", &target.id));
            if choice(ui, id, target.is_chosen, &target.name, &target.detail, true) {
                self.workspace.send_to(&target.id);
            }
        }
    }

    fn delivery(&mut self, ui: &mut Ui, page: &Delivery) {
        let c = colors(ui);
        if let Some(lines) = &page.spools {
            ui.add_space(8.0);
            label(ui, "Filaments", Type::Strong);
            for (index, line) in lines.iter().enumerate() {
                if let Some(chosen) = spool_line(ui, index, line, &page.choices) {
                    self.workspace.choose_spool(index, page.choices[chosen].id);
                }
            }
        }
        ui.add_space(8.0);
        for switch in &page.switches {
            let mut is_on = switch.is_on;
            toggle_line(ui, &mut is_on, switch.kind.label(), switch.kind.about());
            if is_on != switch.is_on {
                self.workspace.set_send_switch(switch.kind, is_on);
            }
        }
        if !page.storages.is_empty() {
            let item = |storage: &'_ crate::state::sending::StorageLine| {
                (storage.name.clone(), storage.detail.clone())
            };
            let texts: Vec<_> = page.storages.iter().map(item).collect();
            let items: Vec<_> =
                texts.iter().map(|(name, detail)| SelectItem { detail, ..SelectItem::new(name) }).collect();
            let at = page.storages.iter().position(|storage| storage.is_chosen);
            label_color(ui, "Store it on", Type::Small, c.ink_2);
            let select = Select::new("Store it on", Id::unique("print-storage")).width(ui.available_width());
            if let (_, Some(index)) = select.show(ui, &items, at) {
                self.workspace.store_on(&page.storages[index].path);
            }
        }
        label_color(ui, "Name on the printer", Type::Small, c.ink_2);
        let mut name = page.name.clone();
        let (id, width) = (Id::unique("remote-name"), ui.available_width());
        if text_field(ui, id, "Name on the printer", &mut name, &page.usual_name, width).changed() {
            self.workspace.name_print(page, &name);
        }

        ui.add_space(4.0);
        printers::faults(ui, &page.complaints);
        if let Some(unload) = &page.unload {
            let (icon, ink, fill) = tone_look(c, unload.notice.tone);
            notice(ui, icon, ink, fill, &unload.notice.text, |ui| {
                let button = Button::new(if unload.waits { "Unloading" } else { "Unload" }).compact();
                if unload.can && ui.add_enabled(!unload.waits, button).clicked() {
                    let id = self.workspace.prefs.send_to.clone();
                    self.printers.command(&id, rslicer_device::Command::UnloadFilament);
                }
            });
        }
        for one in &page.notices {
            say(ui, one);
        }
        if let Some((harm, is_accepted)) = &page.harm {
            say(ui, harm);
            let mut is_on = *is_accepted;
            toggle_line(ui, &mut is_on, "Send it anyway", "Only if you know what the file does, and why");
            if is_on != *is_accepted {
                self.workspace.accept_harm(page, is_on);
            }
        }
        let mut prints = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if let Some(print) = &page.print {
                let button = match print.is_risky {
                    false => Button::primary(print.label),
                    true => Button::new(print.label).kind(ButtonKind::Danger),
                };
                let button = ui.add_enabled(print.obstacle.is_none(), button.icon(Icon::Play).height(34.0));
                if button.on_disabled_hover_text(print.obstacle.unwrap_or_default()).clicked() {
                    prints = Some(true);
                }
            }
            let send =
                ui.add_enabled(page.send.obstacle.is_none(), Button::new(page.send.label).height(34.0));
            if send.on_disabled_hover_text(page.send.obstacle.unwrap_or_default()).clicked() {
                prints = Some(false);
            }
        });
        if let Some(prints) = prints {
            self.workspace.send(page, prints);
        }
    }
}

/// Lets the user choose a spool for a filament.
fn spool_line(ui: &mut Ui, index: usize, line: &SpoolLine, choices: &[Spool]) -> Option<usize> {
    let c = colors(ui);
    let mut picked = None;
    let text = |spool: &Spool| {
        let material = match spool.filament.material.as_str() {
            "" => "Unknown filament",
            material => material,
        };
        (format!("{}  {material}", spool.name), spool.filament.brand.clone())
    };
    let texts: Vec<_> = choices.iter().map(text).collect();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.set_min_height(32.0);
        dot(ui, c, rgb(line.color));
        ui.scope(|ui| {
            ui.set_width(92.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                label(ui, &line.name, Type::Body);
                label_color(ui, &format!("{:.0} g", line.grams), Type::Small, c.ink_3);
            });
        });
        small_icon(ui, Icon::ChevronRight, c.ink_3);
        dot(ui, c, line.chosen_color.map_or(c.sunken, |[r, g, b, _]| rgb([r, g, b])));
        let items: Vec<SelectItem> =
            texts.iter().map(|(text, brand)| SelectItem { detail: brand, ..SelectItem::new(text) }).collect();
        let name = format!("Spool for {}", line.name);
        let select = Select::new(&name, Id::unique(("spool", index))).width(ui.available_width());
        let chosen = choices.iter().position(|spool| Some(spool.id) == line.chosen);
        picked = select.placeholder("Choose a spool").show(ui, &items, chosen).1;
    });
    if let Some(one) = &line.notice {
        let (icon, ink, _) = tone_look(c, one.tone);
        ui.horizontal(|ui| {
            small_icon(ui, icon, ink);
            label_color(ui, &one.text, Type::Small, ink);
        });
    }
    picked
}

fn dot(ui: &mut Ui, c: &Colors, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(18.0, 18.0), egui::Sense::hover());
    let edge = egui::Stroke::new(1.0, c.outline);
    ui.painter().rect(rect, 4.0, color, edge, egui::StrokeKind::Inside);
}

fn small_icon(ui: &mut Ui, icon: Icon, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), egui::Sense::hover());
    icon.paint(ui.painter(), rect.center(), 14.0, color);
}
