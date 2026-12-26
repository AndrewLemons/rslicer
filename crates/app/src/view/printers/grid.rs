//! All printers at a glance.

use egui::{Align, Color32, Id, Layout as Flow, Rect, Role, Sense, Ui, UiBuilder, WidgetInfo};
use egui::{TextureOptions, pos2, vec2};
use rslicer_ui::theme::{Type, colors, focus_ring_with, radius, size, space};
use rslicer_ui::{
    Button, Icon, ScrollArea, Surface, chip, label_color, paint_ring, paint_swatch, state_line, truncated,
};

use super::{inside, state_words, step_button};
use crate::state::printer;
use crate::state::workspace::{Crowd, PrinterEntry, by_need};
use crate::view::images::fit;
use crate::view::shell::cover;
use crate::view::{Layout, Region, Shell};

/// No card is narrower than this, nor much wider.
const LEAST: f32 = 232.0;
const MOST: f32 = 320.0;
const PICTURE: f32 = 128.0;
/// Room for the name, how it is doing, what it prints, its spools, and what to do.
const WORDS: f32 = 132.0;
/// Of the ring that says how far a print is.
const RING: f32 = 18.0;
const SWATCH: f32 = 14.0;

impl Shell {
    pub(super) fn printer_grid(&mut self, ui: &mut Ui, layout: &Layout, entries: &[PrinterEntry]) {
        let stage = layout.stage;
        cover(ui, Id::unique("printers"), stage);
        let mut top = stage.top();
        if entries.len() > 1 {
            top = self.crowds(ui, layout, entries) + space::GAP;
        }
        // Whoever needs somebody is seen first.
        let mut shown: Vec<PrinterEntry> = entries.to_vec();
        by_need(&mut shown);
        if let Some(crowd) = self.sheets.printers.crowd {
            shown.retain(|entry| Crowd::of(entry) == crowd);
        }
        // It goes on to the edge of the window, so that a card that is cut there is seen to go on.
        let stage = stage.with_min_y(top).with_max_y(layout.window.bottom());
        let columns = ((stage.width() + space::GAP) / (LEAST + space::GAP)).floor().max(1.0);
        let columns = columns.min(entries.len() as f32);
        let width = ((stage.width() - (columns - 1.0) * space::GAP) / columns).min(MOST);
        let size = vec2(width.floor(), PICTURE + WORDS + 2.0 * space::INSET);
        let step = size + vec2(space::GAP, space::GAP);
        let left = stage.center().x - (columns * step.x - space::GAP) / 2.0;
        let mut opened = None;
        let mut child = ui.new_child(UiBuilder::new().id_salt("printer grid").max_rect(stage));
        // The bar would lie over the cards; the wheel and the focus scroll just as well.
        let area = ScrollArea::vertical().auto_shrink([false, false]);
        area.scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(
            &mut child,
            |ui| {
                let top = ui.next_widget_position().y;
                let rows = shown.len().div_ceil(columns as usize);
                ui.allocate_space(vec2(stage.width(), rows as f32 * step.y));
                for (index, entry) in shown.iter().enumerate() {
                    let (row, column) = (index / columns as usize, index % columns as usize);
                    let min = pos2(left + column as f32 * step.x, top + row as f32 * step.y);
                    if self.printer_card(ui, layout, entry, Rect::from_min_size(min.round(), size)) {
                        opened = Some(entry.id.clone());
                    }
                }
            },
        );
        fade(ui, stage);
        if let Some(id) = opened {
            self.show_printer(&id);
        }
    }

    /// How many printers are doing what. A click shows only those. Returns where it ends.
    fn crowds(&mut self, ui: &mut Ui, layout: &Layout, entries: &[PrinterEntry]) -> f32 {
        let count = |crowd: Crowd| entries.iter().filter(|entry| Crowd::of(entry) == crowd).count();
        let crowds = Crowd::ALL.map(|crowd| (crowd, count(crowd)));
        let chosen = &mut self.sheets.printers.crowd;
        *chosen = chosen.filter(|chosen| crowds.iter().any(|(crowd, count)| crowd == chosen && *count > 0));
        let slot = crate::view::shell::Slot {
            pivot: egui::Align2::CENTER_TOP,
            at: layout.stage.center_top(),
            most: vec2(layout.stage.width(), size::PRIMARY),
            backdrop: layout.backdrop,
        };
        let shown = slot.show(ui, Id::unique("crowds"), Surface::bar().margin(space::XS), |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::XS;
                for (crowd, count) in crowds.into_iter().filter(|(_, count)| *count > 0) {
                    let mut is_on = *chosen == Some(crowd);
                    if chip(ui, &mut is_on, &crowd.count(count), None).clicked() {
                        *chosen = is_on.then_some(crowd);
                    }
                }
            });
        });
        shown.response.rect.bottom()
    }

    /// Returns whether it was clicked.
    fn printer_card(&mut self, ui: &mut Ui, layout: &Layout, entry: &PrinterEntry, rect: Rect) -> bool {
        let c = colors(ui);
        let id = Id::unique(("printer card", &entry.id));
        let response = ui.interact(rect, id, Sense::click());
        let job = entry.job.as_ref().map(|(name, _)| name.as_str());
        response.widget_info(|| {
            let about = job.map(|job| format!(", {job}")).unwrap_or_default();
            WidgetInfo::labeled(Role::Button, true, format!("{}, {}{about}", entry.name, entry.whole_state()))
        });
        if self.regions[Region::Stage as usize].is_none() {
            self.begins(Region::Stage, id);
        }
        if !ui.is_rect_visible(rect) {
            return response.clicked();
        }
        Surface::panel().backdrop(layout.backdrop).paint(ui, rect);
        if response.hovered() {
            ui.painter().rect_filled(rect, radius::PANEL, c.hover);
        }
        focus_ring_with(ui, &response, rect, radius::PANEL);
        self.printer_context_menu(&response, entry);

        let content = rect.shrink(space::INSET);
        let picture = content.with_max_y(content.top() + PICTURE);
        self.what_it_makes(ui, entry, picture);
        if let Some(done) = entry.sending.or(entry.job.as_ref().and_then(|(_, done)| *done)) {
            let center = picture.right_top() + vec2(-RING - space::S, RING + space::S);
            ui.painter().circle_filled(center, RING + space::S, c.raised);
            paint_ring(ui, center, RING, done, c.ink);
            let percent = format!("{:.0}%", done * 100.0);
            let style = Type::Caption.font();
            ui.painter().text(center, egui::Align2::CENTER_CENTER, percent, style, c.ink);
        }

        let step = self.workspace.next_step(&self.printers, entry);
        let words = content.with_min_y(picture.bottom() + space::M);
        inside(ui, words, |ui| {
            ui.spacing_mut().item_spacing.y = space::HAIR;
            truncated(ui, &entry.name, Type::Strong, c.ink);
            // The ring in the corner says how far it is.
            let text = entry.text.split_once("% · ").map_or(&*entry.text, |(_, left)| left);
            state_words(ui, entry, text);
            truncated(ui, job.unwrap_or(&entry.model), Type::Small, c.ink_2);
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), SWATCH + space::M),
                Flow::right_to_left(Align::Center),
                |ui| {
                    if let Some(ends) = &entry.ends {
                        state_line(ui, Icon::Clock, c.ink_3, &format!("Done {ends}"));
                    }
                    ui.with_layout(Flow::left_to_right(Align::Center), |ui| spools(ui, entry));
                },
            );
        });
        let foot = words.with_min_y(words.bottom() - size::TARGET);
        inside(ui, foot, |ui| {
            if step.sending.is_some() {
                label_color(ui, "The file is on its way", Type::Small, c.ink_2);
                return;
            }
            let button = step_button(ui, &step, size::TARGET);
            ui.ctx().accesskit_node_builder(button.id, |node| {
                node.set_label(format!("{}: {}", entry.name, step.label));
            });
            if button.clicked() {
                self.workspace.take_step(&mut self.printers, step.act);
            }
        });
        response.clicked()
    }

    /// The plate that is being printed, if it was sent from here, or else the printer.
    fn what_it_makes(&mut self, ui: &Ui, entry: &PrinterEntry, rect: Rect) {
        let print = entry.connection.as_ref().zip(entry.job.as_ref()).and_then(|(id, (job, _))| {
            let (name, picture) = self.printers.last_picture(id)?;
            (printer::print_name(name) == *job).then_some((id, name, picture))
        });
        let Some((id, name, image)) = print else {
            return self.portrait(ui, entry.picture.as_ref(), rect);
        };
        let known = &mut self.sheets.printers.prints;
        if known.get(id).is_none_or(|(of, _)| of != name) {
            let size = [image.width() as usize, image.height() as usize];
            let image = egui::ColorImage::from_rgba_unmultiplied(size, image);
            let texture = ui.ctx().load_texture(format!("print {id}"), image, TextureOptions::LINEAR);
            known.insert(id.clone(), (name.to_owned(), texture));
        }
        let c = colors(ui);
        ui.painter().rect_filled(rect, radius::CARD, c.sunken);
        if let Some((_, texture)) = known.get(id) {
            fit(ui, texture, rect);
        }
    }

    /// Nothing is there yet.
    pub(super) fn no_printers(&mut self, ui: &mut Ui, layout: &Layout) {
        let slot = crate::view::shell::Slot {
            pivot: egui::Align2::CENTER_CENTER,
            at: layout.stage.center(),
            most: vec2(420.0, 280.0),
            backdrop: layout.backdrop,
        };
        let text = "Connect one to print with one click, to watch it, and to look after it.";
        let add = slot.show(ui, Id::unique("no printers"), Surface::panel().margin(space::XXL), |ui| {
            ui.set_width(420.0 - 2.0 * space::XXL);
            rslicer_ui::empty_state(ui, Icon::Printer, "No printers yet", text, |ui| {
                ui.add(Button::new("Find printers").icon(Icon::Wifi).height(size::PRIMARY)).clicked()
            })
        });
        if add.inner {
            self.add_connection();
        }
    }
}

/// Lets the cards at the bottom of the window go over into what is behind them.
fn fade(ui: &Ui, area: Rect) {
    let ground = colors(ui).scene[1];
    let rect = area.with_min_y(area.bottom() - space::XXL).expand2(vec2(space::GAP, 0.0));
    let mut mesh = egui::Mesh::default();
    for (y, color) in [(rect.top(), ground.gamma_multiply(0.0)), (rect.bottom(), ground)] {
        mesh.colored_vertex(pos2(rect.left(), y), color);
        mesh.colored_vertex(pos2(rect.right(), y), color);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 2, 3);
    ui.painter().add(mesh);
}

/// The colors that are loaded. The one in use has a ring.
fn spools(ui: &mut Ui, entry: &PrinterEntry) {
    ui.spacing_mut().item_spacing.x = space::XS;
    for (colors_of, is_in_use) in &entry.spools {
        if ui.available_width() < SWATCH {
            break;
        }
        let (rect, _) = ui.allocate_exact_size(vec2(SWATCH, SWATCH), Sense::hover());
        if let Some([r, g, b, a]) = colors_of.first() {
            paint_swatch(ui, rect, Color32::from_rgba_unmultiplied(*r, *g, *b, (*a).max(60)), "");
        }
        if *is_in_use {
            let ring = egui::Stroke::new(1.5, colors(ui).ink);
            ui.painter().rect_stroke(rect.expand(1.5), radius::MARK, ring, egui::StrokeKind::Outside);
        }
    }
}
