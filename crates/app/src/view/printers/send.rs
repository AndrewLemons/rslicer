//! Sending a sliced plate, or a G-code file on show, to a printer.

use egui::{Id, Rect, ScrollArea, Sense, Ui, pos2, vec2};
use rslicer_ui::theme::{Type, colors, radius, size, space};
use rslicer_ui::{
    Button, ButtonKind, Icon, Select, SelectItem, empty_state, hairline, label, label_color, paint_swatch,
    section_header, text_field, truncated,
};

use super::{faults, inside, mood_dot, mood_ink, remark, switch_row, tell, tell_notice};
use crate::printers::spools::Spool;
use crate::state::command::Command;
use crate::state::sending::{Delivery, SendButton, SendPage, SendTarget, SpoolLine, StorageLine};
use crate::state::tone::Tone;
use crate::view::{Shell, rgb};

/// Of the picture of the plate, which is as wide as a card.
const PICTURE: egui::Vec2 = vec2(84.0, 56.0);
/// The colors of a filament and its spool, side by side.
const SWATCH: egui::Vec2 = vec2(20.0, 28.0);

impl Shell {
    /// The page, with its buttons always in view at the bottom.
    pub(in crate::view) fn send_page(&mut self, ui: &mut Ui) {
        let Some(page) = self.workspace.send_page(&mut self.printers) else {
            ui.add_space(space::XXXL);
            empty_state(ui, Icon::Layers, "Slice first", "The plate changed or was never sliced.", |ui| {
                if ui.add(Button::primary("Slice plate").icon(Icon::Layers)).clicked() {
                    self.workspace.run(Command::Slice);
                }
            });
            return;
        };
        let memory = Id::unique("height of the send buttons");
        let known: f32 = ui.data(|d| d.get_temp(memory)).unwrap_or(96.0);
        let foot = if page.delivery.is_some() { known } else { 0.0 };
        let height = (ui.available_height() - foot).max(120.0);
        let area = ScrollArea::vertical().id_salt("send").auto_shrink([false, false]).max_height(height);
        area.show(ui, |ui| {
            egui::Frame::new().inner_margin(space::INSET).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = space::M;
                self.what_is_sent(ui, &page);
                self.where_to(ui, &page);
                if let Some(delivery) = &page.delivery {
                    self.delivery(ui, delivery);
                }
                if !self.workspace.is_viewing() {
                    hairline(ui);
                    if ui.add(Button::quiet("Export G-code…").icon(Icon::Download)).clicked() {
                        self.workspace.run(Command::ExportGcode);
                    }
                }
            });
        });
        let Some(delivery) = &page.delivery else { return };
        hairline(ui);
        let frame = egui::Frame::new().inner_margin(space::INSET);
        let shown = frame.show(ui, |ui| send_buttons(ui, delivery));
        let needed = shown.response.rect.height() + 1.0;
        if (needed - known).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(memory, needed));
            ui.ctx().request_repaint();
        }
        if let Some(prints) = shown.inner {
            self.workspace.send(delivery, prints);
        }
    }

    /// The plate with its picture, and what is to be known about it.
    fn what_is_sent(&mut self, ui: &mut Ui, page: &SendPage) {
        let c = colors(ui);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::L;
            if let Some(plate) = page.plate {
                let (rect, _) = ui.allocate_exact_size(PICTURE, Sense::hover());
                ui.painter().rect_filled(rect, radius::CARD, c.sunken);
                if let Some(texture) = self.viewport.thumbnail(ui, &self.workspace, plate) {
                    // It is a little wider than this, so its sides are left out rather than squeezed.
                    let share = PICTURE.x / PICTURE.y / (240.0 / 140.0);
                    let part = Rect::from_center_size(pos2(0.5, 0.5), vec2(share.min(1.0), 1.0));
                    egui::Image::new((texture, PICTURE))
                        .uv(part)
                        .corner_radius(radius::CARD)
                        .paint_at(ui, rect);
                }
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                truncated(ui, &page.title, Type::Strong, c.ink);
                label(ui, &page.time, Type::Value);
                label_color(ui, &page.amount, Type::Small, c.ink_2);
            });
        });
        for fact in &page.facts {
            label_color(ui, fact, Type::Small, c.ink_2);
        }
        let Some(exceptions) = &page.exceptions else { return };
        let more = exceptions.more.as_ref().map(|(count, _)| format!("Show {count} more"));
        let actions: Vec<&str> = more.as_deref().into_iter().collect();
        if tell_notice(ui, &exceptions.notice, &actions).is_some()
            && let Some((_, details)) = &exceptions.more
        {
            self.workspace.explain(details.clone());
        }
    }

    fn where_to(&mut self, ui: &mut Ui, page: &SendPage) {
        section_header(ui, "Printer", None, |_| {});
        if page.printers.is_empty() {
            let text = "Connect your printer once, and prints go there with one click.";
            label_color(ui, text, Type::Body, colors(ui).ink_2);
            if ui.add(Button::primary("Add a printer").icon(Icon::Plus)).clicked() {
                self.add_connection();
            }
            return;
        }
        let chosen = page.printers.iter().find(|target| target.is_chosen);
        if page.printers.len() > 1 {
            let of = |target: &'_ SendTarget| (target.name.clone(), target.detail.clone());
            let texts: Vec<_> = page.printers.iter().map(of).collect();
            let items: Vec<_> =
                texts.iter().map(|(name, detail)| SelectItem { detail, ..SelectItem::new(name) }).collect();
            let at = page.printers.iter().position(|target| target.is_chosen);
            let select = Select::new("Send to", Id::unique("send-to")).width(ui.available_width());
            if let (_, Some(index)) = select.placeholder("Choose a printer").show(ui, &items, at) {
                self.workspace.send_to(&page.printers[index].id);
            }
        } else if let Some(only) = chosen {
            label(ui, &only.name, Type::Body);
        }
        if let Some(target) = chosen {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::S;
                let (dot, _) = ui.allocate_exact_size(
                    vec2(size::DOT + space::HAIR, Type::Small.line_height()),
                    Sense::hover(),
                );
                mood_dot(ui, dot.center(), target.mood);
                let ink = mood_ink(ui, target.mood);
                label_color(ui, &target.detail, Type::Small, ink);
            });
        }
        for notice in &page.notices {
            tell_notice(ui, notice, &[]);
        }
        let id = self.workspace.prefs.send_to.clone();
        self.transfers(ui, Some(&id));
    }

    fn delivery(&mut self, ui: &mut Ui, page: &Delivery) {
        if let Some(lines) = &page.spools {
            section_header(ui, "Filaments", None, |_| {});
            for (index, line) in lines.iter().enumerate() {
                if let Some(chosen) = spool_line(ui, index, line, &page.choices) {
                    self.workspace.choose_spool(index, page.choices[chosen].id);
                }
            }
        }
        self.concerns(ui, page);
        if !page.switches.is_empty() {
            section_header(ui, "Options", None, |_| {});
        }
        for switch in &page.switches {
            let mut is_on = switch.is_on;
            switch_row(ui, &mut is_on, switch.kind.label(), switch.kind.about());
            if is_on != switch.is_on {
                self.workspace.set_send_switch(switch.kind, is_on);
            }
        }
        section_header(ui, "File", None, |_| {});
        if !page.storages.is_empty() {
            let of = |storage: &'_ StorageLine| (storage.name.clone(), storage.detail.clone());
            let texts: Vec<_> = page.storages.iter().map(of).collect();
            let items: Vec<_> =
                texts.iter().map(|(name, detail)| SelectItem { detail, ..SelectItem::new(name) }).collect();
            let at = page.storages.iter().position(|storage| storage.is_chosen);
            let select = Select::new("Store it on", Id::unique("print-storage")).width(ui.available_width());
            if let (_, Some(index)) = select.show(ui, &items, at) {
                self.workspace.store_on(&page.storages[index].path);
            }
        }
        let mut name = page.name.clone();
        let (id, width) = (Id::unique("remote-name"), ui.available_width());
        if text_field(ui, id, "Name on the printer", &mut name, &page.usual_name, width).changed() {
            self.workspace.name_print(page, &name);
        }
    }

    /// What speaks against printing it.
    fn concerns(&mut self, ui: &mut Ui, page: &Delivery) {
        faults(ui, &page.complaints);
        if let Some(unload) = &page.unload {
            let text = &unload.notice.text;
            let (title, about) = text.split_once(". ").unwrap_or((text, ""));
            let title = format!("{title}.");
            let about = if unload.waits { "It is on its way out." } else { about };
            let actions: &[&str] = if unload.can && !unload.waits { &["Unload"] } else { &[] };
            if tell(ui, unload.notice.tone, &title, about, actions).is_some() {
                let id = self.workspace.prefs.send_to.clone();
                self.printers.command(&id, rslicer_device::Command::UnloadFilament);
            }
        }
        for notice in &page.notices {
            tell_notice(ui, notice, &[]);
        }
        if let Some((harm, is_accepted)) = &page.harm {
            tell_notice(ui, harm, &[]);
            let mut is_on = *is_accepted;
            switch_row(ui, &mut is_on, "Send it anyway", "Only if you know what the file does, and why");
            if is_on != *is_accepted {
                self.workspace.accept_harm(page, is_on);
            }
        }
    }
}

/// Returns whether to print it, or only to send it.
fn send_buttons(ui: &mut Ui, page: &Delivery) -> Option<bool> {
    ui.spacing_mut().item_spacing.y = space::M;
    let mut chosen = None;
    let print = page.print.as_ref().map(|print| (print, true, !page.is_file_only));
    let send = (&page.send, false, page.is_file_only || page.print.is_none());
    let mut buttons: Vec<_> = print.into_iter().chain([send]).collect();
    // What the page was opened for comes first.
    buttons.sort_by_key(|(_, _, is_first)| !is_first);
    let mut told = None;
    for (button, prints, is_first) in buttons {
        // The same reason once is enough.
        if let Some(why) = button.obstacle.filter(|why| is_first && told != Some(*why)) {
            label_color(ui, why, Type::Small, colors(ui).ink_2);
            told = Some(why);
        }
        if send_button(ui, button, prints, is_first) {
            chosen = Some(prints);
        }
    }
    chosen
}

fn send_button(ui: &mut Ui, button: &SendButton, prints: bool, is_first: bool) -> bool {
    let kind = match (button.is_risky, is_first) {
        (true, _) => ButtonKind::Danger,
        (_, true) => ButtonKind::Primary,
        _ => ButtonKind::Secondary,
    };
    let icon = if prints { Icon::Play } else { Icon::Upload };
    let look = Button::new(button.label).kind(kind).icon(icon).height(size::PRIMARY);
    let look = look.min_width(ui.available_width());
    let response = ui.add_enabled(button.obstacle.is_none(), look);
    response.on_disabled_hover_text(button.obstacle.unwrap_or_default()).clicked()
}

/// Lets the user choose a spool for a filament. Both colors touch, so that a difference shows.
fn spool_line(ui: &mut Ui, index: usize, line: &SpoolLine, choices: &[Spool]) -> Option<usize> {
    const NAME: f32 = 72.0;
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
        ui.spacing_mut().item_spacing.x = space::M;
        let (pair, _) = ui.allocate_exact_size(vec2(2.0 * SWATCH.x + 2.0, SWATCH.y), Sense::hover());
        let there = Rect::from_min_size(pair.min + vec2(SWATCH.x + 2.0, 0.0), SWATCH);
        paint_swatch(ui, Rect::from_min_size(pair.min, SWATCH), rgb(line.color), "");
        match line.chosen_color {
            Some([r, g, b, _]) => paint_swatch(ui, there, rgb([r, g, b]), ""),
            None => {
                let edge = egui::Stroke::new(1.0, c.outline);
                ui.painter().rect_stroke(there, radius::MARK, edge, egui::StrokeKind::Inside);
            }
        }
        let (words, _) = ui.allocate_exact_size(vec2(NAME, 34.0), Sense::hover());
        inside(ui, words, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            truncated(ui, &line.name, Type::Body, c.ink);
            label_color(ui, &format!("{:.0} g", line.grams), Type::Small, c.ink_2);
        });
        let items: Vec<SelectItem> =
            texts.iter().map(|(text, brand)| SelectItem { detail: brand, ..SelectItem::new(text) }).collect();
        let name = format!("Spool for {}", line.name);
        let select = Select::new(&name, Id::unique(("spool", index))).width(ui.available_width());
        let chosen = choices.iter().position(|spool| Some(spool.id) == line.chosen);
        picked = select.placeholder("Choose a spool").show(ui, &items, chosen).1;
    });
    if let Some(notice) = &line.notice {
        let tone = if notice.tone == Tone::Plain { Tone::Plain } else { Tone::Warning };
        remark(ui, tone, &notice.text);
    }
    picked
}
