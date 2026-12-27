//! Sending a sliced plate, or a G-code file on show, to a printer.

use egui::{Align, Id, Rect, Sense, Ui, pos2, vec2};
use rslicer_ui::theme::{Type, colors, radius, size, space};
use rslicer_ui::{
    Button, Icon, ScrollArea, Section, Select, SelectItem, empty_state, label, label_color, number_swatch,
    section_header, text_field, truncated,
};

use super::{inside, remark, state_words, switch_row, tell, tell_notice};
use crate::printers::spools::Spool;
use crate::state::sending::{Delivery, SendButton, SendPage, SendTarget, SpoolLine, StorageLine};
use crate::state::stage::{PrinterPage, Surface};
use crate::state::tone::Tone;
use crate::state::units::grams;
use crate::view::{Shell, rgb};

/// Of the picture of the plate, which is as wide as a card.
const PICTURE: egui::Vec2 = vec2(84.0, 56.0);
/// Of the picture of the printer.
const PORTRAIT: f32 = 40.0;

impl Shell {
    /// The page. The next step is the button at the top of the window.
    pub(in crate::view) fn send_page(&mut self, ui: &mut Ui) {
        let Some(page) = self.workspace.send_page(&mut self.printers) else {
            ui.add_space(space::XXXL);
            let text = "The plate changed or was never sliced. Slice it, then print.";
            return empty_state(ui, Icon::Slice, "Slice first", text, |_| {});
        };
        ScrollArea::vertical().id_salt("send").auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(space::INSET).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = space::M;
                self.what_is_sent(ui, &page);
                self.where_to(ui, &page);
                if let Some(delivery) = &page.delivery {
                    self.delivery(ui, &page, delivery);
                }
                if let Some(other) = &page.other {
                    ui.add_space(space::S);
                    self.other_way(ui, other);
                }
            });
        });
    }

    /// Something else to do than what the button at the top of the window is for.
    fn other_way(&mut self, ui: &mut Ui, button: &SendButton) {
        let response =
            ui.add_enabled(button.obstacle.is_none(), Button::new(&button.label).icon(button.icon));
        if response.on_disabled_hover_text(button.obstacle.unwrap_or_default()).clicked() {
            self.workspace.press_send(&mut self.printers, button.act);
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
                label(ui, &page.time, Type::Strong);
                label_color(ui, &page.amount, Type::Small, c.ink_2);
                if let Some(surface) = &page.surface {
                    truncated(ui, surface, Type::Small, c.ink_2);
                }
            });
        });
        if let Some(origin) = &page.origin {
            label_color(ui, origin, Type::Small, c.ink_2);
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
            if ui.add(Button::new("Add a printer").icon(Icon::Plus)).clicked() {
                self.add_connection();
            }
            return;
        }
        self.receiver(ui, page);
        for notice in &page.notices {
            tell_notice(ui, notice, &[]);
        }
        if let Some(advice) = &page.advice {
            remark(ui, Tone::Plain, advice);
        }
        let id = self.workspace.prefs.send_to.clone();
        self.transfers(ui, &id, None);
    }

    /// The printer with its picture and how it is doing. Where there are several, its name is a choice.
    fn receiver(&mut self, ui: &mut Ui, page: &SendPage) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::L;
            if let Some(entry) = &page.chosen {
                let (rect, _) = ui.allocate_exact_size(vec2(PORTRAIT, PORTRAIT), Sense::hover());
                self.portrait(ui, entry.picture.as_ref(), rect);
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = space::HAIR;
                if page.printers.len() > 1 {
                    ui.spacing_mut().item_spacing.y = space::XS;
                    self.choose_receiver(ui, &page.printers);
                } else if let Some(entry) = &page.chosen {
                    truncated(ui, &entry.name, Type::Strong, colors(ui).ink).on_hover_text(&entry.model);
                }
                if let Some(entry) = &page.chosen {
                    state_words(ui, entry, &entry.text);
                }
            });
        });
    }

    fn choose_receiver(&mut self, ui: &mut Ui, printers: &[SendTarget]) {
        let items: Vec<_> = printers
            .iter()
            .map(|target| SelectItem { detail: &target.detail, ..SelectItem::new(&target.name) })
            .collect();
        let at = printers.iter().position(|target| target.is_chosen);
        let select = Select::new("Send to", Id::unique("send-to")).width(ui.available_width());
        if let (_, Some(index)) = select.placeholder("Choose a printer").show(ui, &items, at) {
            self.workspace.send_to(&printers[index].id);
        }
    }

    fn delivery(&mut self, ui: &mut Ui, page: &SendPage, delivery: &Delivery) {
        if let Some(lines) = &delivery.spools {
            section_header(ui, "In the project → Spool", None, |_| {});
            ui.scope(|ui| {
                // A remark belongs to the line above it.
                ui.spacing_mut().item_spacing.y = space::XS;
                for (index, line) in lines.iter().enumerate() {
                    if index > 0 {
                        ui.add_space(space::S);
                    }
                    if let Some(chosen) = spool_line(ui, index, line, &delivery.choices) {
                        self.workspace.choose_spool(index, delivery.choices[chosen].id);
                    }
                }
                if lines.iter().any(|line| line.is_missing) {
                    let id = self.workspace.prefs.send_to.clone();
                    let link = Button::link("Loaded something else? Update the spool");
                    if ui.add(link).clicked() {
                        self.workspace.show(Surface::Printer(PrinterPage::One(id)));
                    }
                }
            });
        }
        self.concerns(ui, page, delivery);
        let page = delivery;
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
        // Its arrow stands where the text above begins, not the edge of the row.
        let mut row = ui.available_rect_before_wrap();
        row.min.x -= space::S;
        let mut below = ui.new_child(egui::UiBuilder::new().max_rect(row));
        Section::new("Details", Id::unique("send-details")).default_open(false).show(&mut below, |ui| {
            let inset = egui::Margin { left: space::S as i8, ..egui::Margin::ZERO };
            egui::Frame::new().inner_margin(inset).show(ui, |ui| self.file(ui, page));
        });
        ui.advance_cursor_after_rect(below.min_rect().with_min_x(row.left() + space::S));
    }

    /// What it is called on the printer, and where it goes there.
    fn file(&mut self, ui: &mut Ui, page: &Delivery) {
        ui.spacing_mut().item_spacing.y = space::XS;
        let ink = colors(ui).ink_2;
        if !page.storages.is_empty() {
            label_color(ui, "Store it on", Type::Small, ink);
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
        label_color(ui, "Name on the printer", Type::Small, ink);
        let mut name = page.name.clone();
        let (id, width) = (Id::unique("remote-name"), ui.available_width());
        if text_field(ui, id, "Name on the printer", &mut name, &page.usual_name, width).changed() {
            self.workspace.name_print(page, &name);
        }
    }

    /// What speaks against printing it.
    fn concerns(&mut self, ui: &mut Ui, page: &SendPage, delivery: &Delivery) {
        for complaint in &delivery.complaints {
            let past =
                if complaint.is_past { "The print goes on, so this may be settled already. " } else { "" };
            tell(ui, complaint.tone, &complaint.text, &format!("{past}Code {}", complaint.code), &[]);
        }
        let unload = delivery.unload.as_ref().map(|unload| &unload.notice);
        // The one that the button at the top solves offers to go on without that.
        let mut anyway = page.anyway.as_ref();
        for notice in delivery.nozzle.iter().chain(unload) {
            let button = anyway.take();
            let actions: Vec<&str> = button.iter().map(|button| button.label.as_str()).collect();
            let (title, about) = notice.text.split_once('\n').unwrap_or((&notice.text, ""));
            if tell_below(ui, notice.tone, title, about, &actions)
                && let Some(button) = button
            {
                self.workspace.press_send(&mut self.printers, button.act);
            }
        }
        for notice in &delivery.notices {
            tell_notice(ui, notice, &[]);
        }
        if let Some((harm, is_accepted)) = &delivery.harm {
            tell_notice(ui, harm, &[]);
            let mut is_on = *is_accepted;
            switch_row(ui, &mut is_on, "Send it anyway", "Only if you know what the file does, and why");
            if is_on != *is_accepted {
                self.workspace.accept_harm(delivery, is_on);
            }
        }
    }
}

/// A warning over the full width, with its button below. Returns whether that was clicked.
fn tell_below(ui: &mut Ui, tone: Tone, title: &str, about: &str, actions: &[&str]) -> bool {
    let tone = if tone == Tone::Danger { rslicer_ui::Tone::Danger } else { rslicer_ui::Tone::Warning };
    rslicer_ui::Card::new(tone, title).detail(about).actions(actions).actions_below().show(ui).is_some()
}

/// Lets the user choose a spool for a filament, which stands at the left with its number.
fn spool_line(ui: &mut Ui, index: usize, line: &SpoolLine, choices: &[Spool]) -> Option<usize> {
    const NAME: f32 = 56.0;
    /// Of two lines.
    const HEIGHT: f32 = 36.0;
    let c = colors(ui);
    let mut picked = None;
    let text = |spool: &Spool| {
        let material = match spool.filament.material.as_str() {
            "" => "Not set",
            material => material,
        };
        (format!("{}  {material}", spool.name), spool.filament.brand.clone())
    };
    let texts: Vec<_> = choices.iter().map(text).collect();
    let row = egui::Layout::left_to_right(Align::Center);
    ui.allocate_ui_with_layout(vec2(ui.available_width(), HEIGHT), row, |ui| {
        ui.spacing_mut().item_spacing.x = space::S;
        number_swatch(ui, rgb(line.color), line.number);
        let (words, _) = ui.allocate_exact_size(vec2(NAME, HEIGHT), Sense::hover());
        inside(ui, words, |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                truncated(ui, &line.material, Type::Body, c.ink);
                label_color(ui, &grams(line.grams), Type::Small, c.ink_2);
            });
        });
        let (arrow, _) = ui.allocate_exact_size(vec2(size::ICON_SMALL, size::ICON_SMALL), Sense::hover());
        Icon::ArrowRight.paint(ui.painter(), arrow.center(), size::ICON_SMALL, c.ink_3);
        let swatch =
            |spool: &Spool| spool.filament.colors.first().map(|[r, g, b, _]| (rgb([*r, *g, *b]), None));
        let items: Vec<SelectItem> = texts
            .iter()
            .zip(choices)
            .map(|((text, brand), spool)| SelectItem {
                detail: brand,
                swatch: swatch(spool),
                ..SelectItem::new(text)
            })
            .collect();
        let name = format!("Spool for {} {}", line.number, line.material);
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
