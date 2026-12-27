//! All printers at a glance, as cards or as a list.

use egui::{
    Align, Color32, Id, Layout as Flow, Rect, Role, Sense, Stroke, StrokeKind, Ui, UiBuilder, WidgetInfo,
};
use egui::{TextureOptions, pos2, vec2};
use rslicer_ui::theme::{Type, colors, focus_ring_with, radius, size, space};
use rslicer_ui::{
    Button, Icon, ScrollArea, Segment, Segments, Surface, chip, label_color, paint_ring, paint_status,
    paint_swatch, search_field, truncated,
};

use super::{inside, mood_ink, step_button};
use crate::state::printer::{self, Mood};
use crate::state::steps::Step;
use crate::state::workspace::{Crowd, PrinterEntry, among};
use crate::view::images::{fit, tile};
use crate::view::shell::{Slot, cover};
use crate::view::top::status_of;
use crate::view::{Layout, Region, Shell};

/// No card is narrower than this, nor much wider.
const LEAST: f32 = 232.0;
const MOST: f32 = 320.0;
const PICTURE: f32 = 128.0;
/// Room for the name, how it is doing, what it prints, its spools, and what to do.
const WORDS: f32 = 132.0;
/// Of the ring that says how far a print is: in the corner of its picture, or instead of one.
const RING: [f32; 2] = [18.0, 40.0];
const SWATCH: f32 = 14.0;
/// More printers than this are looked for by typing.
const FEW: usize = 6;
const QUERY: f32 = 160.0;
/// Narrower lists leave out layers and spools.
const WIDE: f32 = 760.0;

impl Shell {
    pub(super) fn printer_grid(&mut self, ui: &mut Ui, layout: &Layout, entries: &[PrinterEntry]) {
        let stage = layout.stage;
        cover(ui, Id::unique("printers"), stage);
        let top = self.printers_bar(ui, layout, entries) + space::GAP;
        let sheet = &self.sheets.printers;
        let shown = among(entries, sheet.crowd, &sheet.query);
        // It goes on to the edge of the window, so that a card that is cut there is seen to go on.
        let area = stage.with_min_y(top).with_max_y(layout.window.bottom());
        let opened = if shown.is_empty() {
            let ink = colors(ui).ink_2;
            let place = area.with_max_y(area.top() + size::CAPSULE);
            inside(ui, place, |ui| {
                ui.centered_and_justified(|ui| label_color(ui, "No printer like that", Type::Body, ink));
            });
            None
        } else if self.workspace.prefs.lists_printers {
            self.printer_rows(ui, layout, area, &shown)
        } else {
            self.printer_cards(ui, layout, area, &shown, entries.len())
        };
        if let Some(id) = opened {
            self.show_printer(&id);
        }
    }

    /// Returns the one that was clicked.
    fn printer_cards(
        &mut self,
        ui: &mut Ui,
        layout: &Layout,
        area: Rect,
        shown: &[PrinterEntry],
        all: usize,
    ) -> Option<String> {
        let columns = ((area.width() + space::GAP) / (LEAST + space::GAP)).floor().max(1.0);
        let columns = columns.min(all as f32);
        let width = ((area.width() - (columns - 1.0) * space::GAP) / columns).min(MOST);
        let size = vec2(width.floor(), PICTURE + WORDS + 2.0 * space::INSET);
        let step = size + vec2(space::GAP, space::GAP);
        let left = area.center().x - (columns * step.x - space::GAP) / 2.0;
        let mut opened = None;
        let mut child = ui.new_child(UiBuilder::new().id_salt("printer grid").max_rect(area));
        // The bar would lie over the cards; the wheel and the focus scroll just as well.
        let scroll = ScrollArea::vertical().auto_shrink([false, false]);
        scroll.scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(
            &mut child,
            |ui| {
                let top = ui.next_widget_position().y;
                let rows = shown.len().div_ceil(columns as usize);
                ui.allocate_space(vec2(area.width(), rows as f32 * step.y));
                for (index, entry) in shown.iter().enumerate() {
                    let (row, column) = (index / columns as usize, index % columns as usize);
                    let min = pos2(left + column as f32 * step.x, top + row as f32 * step.y);
                    if self.printer_card(ui, layout, entry, Rect::from_min_size(min.round(), size)) {
                        opened = Some(entry.id.clone());
                    }
                }
            },
        );
        opened
    }

    /// One line for each. Returns the one that was clicked.
    fn printer_rows(
        &mut self,
        ui: &mut Ui,
        layout: &Layout,
        area: Rect,
        shown: &[PrinterEntry],
    ) -> Option<String> {
        let mut opened = None;
        let most = area.height() - space::GAP;
        let whole = shown.len() as f32 * size::CAPSULE + 2.0 * space::S;
        let size = vec2(area.width(), whole.min(most));
        let slot = Slot {
            pivot: egui::Align2::CENTER_TOP,
            at: area.center_top(),
            most: size,
            within: area.x_range(),
            backdrop: layout.backdrop,
        };
        // The bar has room of its own beside the buttons.
        let bar = if whole > most { space::L } else { 0.0 };
        slot.show(ui, Id::unique("printer rows"), Surface::panel().margin(space::S), |ui| {
            ui.set_min_size(size - vec2(2.0, 2.0) * space::S);
            ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for entry in shown {
                    let (_, rect) = ui.allocate_space(vec2(ui.available_width() - bar, size::CAPSULE));
                    if self.printer_in_list(ui, entry, rect) {
                        opened = Some(entry.id.clone());
                    }
                }
            });
        });
        opened
    }

    /// How many printers are doing what: a click shows only those. Then the field for looking for one, and how they are
    /// shown. Returns where it ends.
    fn printers_bar(&mut self, ui: &mut Ui, layout: &Layout, entries: &[PrinterEntry]) -> f32 {
        let count = |crowd: Crowd| entries.iter().filter(|entry| Crowd::of(entry) == crowd).count();
        let crowds = Crowd::ALL.map(|crowd| (crowd, count(crowd)));
        let sheet = &mut self.sheets.printers;
        sheet.crowd =
            sheet.crowd.filter(|chosen| crowds.iter().any(|(crowd, count)| crowd == chosen && *count > 0));
        let is_searched = entries.len() > FEW && layout.stage.width() > WIDE;
        if !is_searched {
            sheet.query.clear();
        }
        let slot = Slot {
            pivot: egui::Align2::CENTER_TOP,
            at: layout.stage.center_top(),
            most: vec2(layout.stage.width(), size::CAPSULE),
            within: layout.stage.x_range(),
            backdrop: layout.backdrop,
        };
        let lists = &mut self.workspace.prefs.lists_printers;
        let margin = egui::Margin::symmetric(space::M as i8, space::S as i8);
        let shown = slot.show(ui, Id::unique("crowds"), Surface::bar().margin(margin), |ui| {
            // As high as the highest, so that all of them stand on one line.
            ui.set_height(ui.spacing().interact_size.y.max(size::TARGET));
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = space::XS;
                for (crowd, count) in crowds.into_iter().filter(|(_, count)| *count > 0) {
                    let mut is_on = sheet.crowd == Some(crowd);
                    if chip(ui, &mut is_on, &crowd.count(count), None).clicked() {
                        sheet.crowd = is_on.then_some(crowd);
                    }
                }
                if is_searched {
                    ui.add_space(space::S);
                    let id = Id::unique("find printer");
                    search_field(ui, id, "Find a printer", &mut sheet.query, "Find a printer", QUERY);
                }
                ui.add_space(space::S);
                let items = [Segment::new("Cards"), Segment::new("List")];
                let segments = Segments::new(Id::unique("cards or list"), "Show printers as", &items);
                if let Some(index) = segments.show(ui, Some(usize::from(*lists))) {
                    *lists = index == 1;
                }
            });
        });
        shown.response.rect.bottom()
    }

    /// What can be clicked of a printer as a whole. `None` if nobody sees it.
    fn printer_place(&mut self, ui: &Ui, entry: &PrinterEntry, rect: Rect) -> (egui::Response, bool) {
        let id = Id::unique(("printer card", &entry.id));
        let response = ui.interact(rect, id, Sense::click());
        response.widget_info(|| {
            let about = entry.job.as_ref().map(|(job, _)| format!(", {job}")).unwrap_or_default();
            WidgetInfo::labeled(Role::Button, true, format!("{}, {}{about}", entry.name, entry.whole_state()))
        });
        if self.regions[Region::Stage as usize].is_none() {
            self.begins(Region::Stage, id);
        }
        (response, ui.is_rect_visible(rect))
    }

    /// Whoever needs somebody is seen first.
    fn paint_need(ui: &Ui, entry: &PrinterEntry, rect: Rect, corner: u8) {
        let c = colors(ui);
        let (fill, edge) = match entry.mood {
            Mood::Blocked => (c.danger_soft, c.danger),
            _ if Crowd::of(entry) == Crowd::NeedsYou => (c.warning_soft, c.warning),
            _ => return,
        };
        ui.painter().rect(rect, corner, fill, Stroke::new(1.0, edge), StrokeKind::Inside);
    }

    /// Returns whether it was clicked.
    fn printer_in_list(&mut self, ui: &mut Ui, entry: &PrinterEntry, rect: Rect) -> bool {
        let c = colors(ui);
        let (response, is_visible) = self.printer_place(ui, entry, rect);
        if !is_visible {
            return response.clicked();
        }
        Self::paint_need(ui, entry, rect.shrink2(vec2(0.0, 1.0)), radius::CARD);
        if response.hovered() {
            ui.painter().rect_filled(rect.shrink2(vec2(0.0, 1.0)), radius::CARD, c.hover);
        }
        focus_ring_with(ui, &response, rect, radius::CARD);
        self.printer_context_menu(&response, entry);

        let is_wide = rect.width() >= WIDE;
        let content = rect.shrink2(vec2(space::M, 0.0));
        let step = self.workspace.next_step(&self.printers, entry);
        let action = content.with_min_x(content.right() - 148.0);
        let line = UiBuilder::new().max_rect(action).layout(Flow::right_to_left(Align::Center));
        self.card_step(&mut ui.new_child(line), entry, &step);

        // From the right: what the name and the print leave.
        let mut end = action.left() - space::M;
        let mut column = |width: f32| {
            let place = content.with_max_x(end).with_min_x(end - width);
            end -= width + space::M;
            place
        };
        let cell = |ui: &mut Ui, place: Rect, add: &mut dyn FnMut(&mut Ui)| {
            add(&mut ui
                .new_child(UiBuilder::new().max_rect(place).layout(Flow::left_to_right(Align::Center))));
        };
        if is_wide {
            cell(ui, column(84.0), &mut |ui| spools(ui, entry));
        }
        let times = column(104.0);
        let text = if entry.mood == Mood::Offline {
            entry.seen.as_ref().map_or_else(|| entry.text.clone(), |seen| format!("Seen {seen}"))
        } else {
            entry.left().to_owned()
        };
        let ink = mood_ink(ui, entry.mood);
        cell(ui, times, &mut |ui| _ = truncated(ui, &text, Type::Value, ink));
        if is_wide {
            let layer = entry.layer.as_ref().map(|layer| format!("Layer {layer}")).unwrap_or_default();
            cell(ui, column(116.0), &mut |ui| _ = truncated(ui, &layer, Type::Value, c.ink_2));
        }
        let done = entry.sending.or(entry.job.as_ref().and_then(|(_, done)| *done));
        let percent = done.map(|done| format!("{:.0}%", done * 100.0)).unwrap_or_default();
        cell(ui, column(40.0), &mut |ui| _ = truncated(ui, &percent, Type::ValueStrong, c.ink));

        let sign = pos2(content.left() + size::ICON / 2.0, rect.center().y);
        paint_status(ui, sign, status_of(entry));
        let rest = content.with_max_x(end).with_min_x(content.left() + size::ICON + space::M);
        let name = rest.with_max_x(rest.left() + (rest.width() * 0.4).min(180.0));
        cell(ui, name, &mut |ui| _ = truncated(ui, &entry.name, Type::Strong, c.ink));
        let about = rest.with_min_x(name.right() + space::M);
        let ink = if entry.reason.is_some() { c.ink } else { c.ink_2 };
        cell(ui, about, &mut |ui| _ = truncated(ui, &entry.about(), Type::Body, ink));
        response.clicked()
    }

    /// Returns whether it was clicked.
    fn printer_card(&mut self, ui: &mut Ui, layout: &Layout, entry: &PrinterEntry, rect: Rect) -> bool {
        let c = colors(ui);
        let (response, is_visible) = self.printer_place(ui, entry, rect);
        if !is_visible {
            return response.clicked();
        }
        Surface::panel().backdrop(layout.backdrop).paint(ui, rect);
        Self::paint_need(ui, entry, rect, radius::PANEL);
        if response.hovered() {
            ui.painter().rect_filled(rect, radius::PANEL, c.hover);
        }
        focus_ring_with(ui, &response, rect, radius::PANEL);
        self.printer_context_menu(&response, entry);

        let content = rect.shrink(space::INSET);
        let picture = content.with_max_y(content.top() + PICTURE);
        self.what_it_makes(ui, entry, picture);
        let done = entry.sending.or(entry.job.as_ref().and_then(|(_, done)| *done));
        if let Some(done) = done {
            // Without a picture it is all there is to see.
            let (center, ring, style) = if entry.picture.is_some() || self.has_print_picture(entry) {
                let corner = vec2(-RING[0] - space::S, RING[0] + space::S);
                (picture.right_top() + corner, RING[0], Type::Caption)
            } else {
                (picture.center(), RING[1], Type::Strong)
            };
            ui.painter().circle_filled(center, ring + space::S, c.raised);
            paint_ring(ui, center, ring, done, c.ink);
            let percent = format!("{:.0}%", done * 100.0);
            ui.painter().text(center, egui::Align2::CENTER_CENTER, percent, style.font(), c.ink);
        }

        let words = content.with_min_y(picture.bottom() + space::M);
        inside(ui, words, |ui| {
            ui.spacing_mut().item_spacing.y = space::HAIR;
            truncated(ui, &entry.name, Type::Strong, c.ink);
            let mut text = entry.left().to_owned();
            if let Some(ends) = &entry.ends {
                text += &format!(" · done {ends}");
            } else if let Some(seen) = &entry.seen {
                text += &format!(" · last seen {seen}");
            }
            let line = vec2(ui.available_width(), size::ICON);
            ui.allocate_ui_with_layout(line, Flow::left_to_right(Align::Center), |ui| {
                // The ring says that it prints.
                if done.is_some() && entry.mood != Mood::Paused {
                    truncated(ui, &text, Type::Small, c.ink_2);
                } else {
                    super::state_words(ui, entry, &text);
                }
            });
            truncated(ui, &entry.about(), Type::Small, c.ink_2).on_hover_text(entry.whole_state());
            let line = vec2(ui.available_width(), SWATCH + space::M);
            ui.allocate_ui_with_layout(line, Flow::left_to_right(Align::Center), |ui| spools(ui, entry));
        });
        let foot = words.with_min_y(words.bottom() - size::TARGET);
        let step = self.workspace.next_step(&self.printers, entry);
        inside(ui, foot, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::S;
                self.card_step(ui, entry, &step);
                if entry.mood == Mood::Offline {
                    let button = ui.add(Button::quiet("Address…").height(size::TARGET));
                    ui.ctx().accesskit_node_builder(button.id, |node| {
                        node.set_label(format!("{}: Change the address…", entry.name));
                    });
                    if button.clicked() {
                        self.workspace.edit_connection(&entry.id);
                    }
                }
            });
        });
        response.clicked()
    }

    /// What comes next for this one.
    fn card_step(&mut self, ui: &mut Ui, entry: &PrinterEntry, step: &Step) {
        if step.sending.is_some() {
            label_color(ui, "The file is on its way", Type::Small, colors(ui).ink_2);
            return;
        }
        let button = step_button(ui, step, size::TARGET);
        ui.ctx().accesskit_node_builder(button.id, |node| {
            node.set_label(format!("{}: {}", entry.name, step.label));
        });
        if button.clicked() {
            self.workspace.take_step(&mut self.printers, step.act.clone());
        }
    }

    /// Whether it is known what the print on this printer looks like: it was sent from here.
    pub(super) fn has_print_picture(&self, entry: &PrinterEntry) -> bool {
        entry.connection.as_ref().zip(entry.job.as_ref()).is_some_and(|(id, (job, _))| {
            self.printers.last_picture(id).is_some_and(|(name, _)| printer::print_name(name) == *job)
        })
    }

    /// The plate that is being printed, or else the printer.
    pub(super) fn what_it_makes(&mut self, ui: &Ui, entry: &PrinterEntry, rect: Rect) {
        match &entry.connection {
            Some(id) if self.has_print_picture(entry) => self.last_picture(ui, id, rect),
            _ => {
                tile(ui, rect, radius::CARD);
                self.portrait(ui, entry.picture.as_ref(), rect.shrink(space::XS));
            }
        }
    }

    /// What was printed there last from here.
    pub(super) fn last_picture(&mut self, ui: &Ui, id: &str, rect: Rect) {
        let c = colors(ui);
        ui.painter().rect_filled(rect, radius::CARD, c.sunken);
        let Some((name, image)) = self.printers.last_picture(id) else {
            return Icon::Box.paint(ui.painter(), rect.center(), size::ICON, c.ink_3);
        };
        let known = &mut self.sheets.printers.prints;
        if known.get(id).is_none_or(|(of, _)| of != name) {
            let size = [image.width() as usize, image.height() as usize];
            let image = egui::ColorImage::from_rgba_unmultiplied(size, image);
            let texture = ui.ctx().load_texture(format!("print {id}"), image, TextureOptions::LINEAR);
            known.insert(id.to_owned(), (name.to_owned(), texture));
        }
        if let Some((_, texture)) = known.get(id) {
            fit(ui, texture, rect);
        }
    }

    /// Nothing is there yet.
    pub(super) fn no_printers(&mut self, ui: &mut Ui, layout: &Layout) {
        let slot = Slot {
            pivot: egui::Align2::CENTER_CENTER,
            at: layout.stage.center(),
            most: vec2(420.0, 280.0),
            within: layout.stage.x_range(),
            backdrop: layout.backdrop,
        };
        let text = "Connect one to print with one click, to watch it, and to look after it.";
        let add = slot.show(ui, Id::unique("no printers"), Surface::panel().margin(space::XXL), |ui| {
            ui.set_width(420.0 - 2.0 * space::XXL);
            rslicer_ui::empty_state(ui, Icon::Printer, "No printers yet", text, |ui| {
                ui.add(Button::new("Add a printer").icon(Icon::Plus).height(size::PRIMARY)).clicked()
            })
        });
        if add.inner {
            self.add_connection();
        }
    }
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
