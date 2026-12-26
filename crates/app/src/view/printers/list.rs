//! The left panel in Printers: the user's printers and how they are doing.

use egui::{Id, Rect, Role, ScrollArea, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2};
use rslicer_ui::theme::{Type, colors, focus_ring, radius, size, space};
use rslicer_ui::{Button, Icon, TreeRow, progress_bar, section_header, text_field, truncated};

use super::{inside, mood_dot, mood_ink};
use crate::state::printer::Mood;
use crate::state::stage::{PrinterPage, Surface};
use crate::state::workspace::PrinterEntry;
use crate::view::{Region, Shell};

const ROW: f32 = 52.0;
const PICTURE: f32 = 40.0;

impl Shell {
    pub(in crate::view) fn printer_list(&mut self, ui: &mut Ui) {
        let entries = self.workspace.printer_entries(&self.printers);
        let on_show = self.workspace.shown_printer();
        egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 6)).show(ui, |ui| {
            let count = entries.len().to_string();
            section_header(ui, "Printers", (!entries.is_empty()).then_some(&*count), |_| {});
        });
        let mut chosen = None;
        ScrollArea::vertical().id_salt("printer list").auto_shrink([false, true]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin::symmetric(6, 0)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = space::HAIR;
                if entries.len() > 1 {
                    let is_here = *self.workspace.stage().printer() == PrinterPage::Overview;
                    let row = TreeRow::new(Id::unique("all printers"), "All printers").flat();
                    let row = row.icon(Icon::LayoutGrid, colors(ui).ink_2).selected(is_here).show(ui).row;
                    self.begins(Region::Left, row.id);
                    if row.clicked() {
                        self.workspace.show(Surface::Printer(PrinterPage::Overview));
                    }
                }
                for entry in &entries {
                    if self.printer_row(ui, entry, on_show.as_ref() == Some(&entry.id)) {
                        chosen = Some(entry.id.clone());
                    }
                }
                ui.add_space(space::XS);
                let is_adding = *self.workspace.stage().printer() == PrinterPage::Adding;
                let add = ui.add(Button::quiet("Add a printer").icon(Icon::Plus));
                if entries.is_empty() {
                    self.begins(Region::Left, add.id);
                }
                if add.clicked() && !is_adding {
                    self.add_connection();
                }
            });
        });
        if let Some(id) = chosen {
            self.show_printer(&id);
        }
    }

    /// Returns whether it was clicked.
    fn printer_row(&mut self, ui: &mut Ui, entry: &PrinterEntry, is_chosen: bool) -> bool {
        let c = colors(ui);
        let id = Id::unique(("printer", &entry.id));
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), ROW));
        let response = ui.interact(rect, id, Sense::click());
        if self.regions[Region::Left as usize].is_none() {
            self.begins(Region::Left, id);
        }
        response.widget_info(|| WidgetInfo {
            current_text_value: Some(entry.text.clone()),
            ..WidgetInfo::selected(Role::TreeItem, true, is_chosen, &entry.name)
        });
        let fill = match (is_chosen, response.hovered()) {
            (true, _) => Some(c.accent_soft),
            (_, true) => Some(c.hover),
            _ => None,
        };
        if let Some(fill) = fill {
            ui.painter().rect_filled(rect, radius::CONTROL, fill);
        }
        let picture = Rect::from_center_size(
            pos2(rect.left() + space::S + PICTURE / 2.0, rect.center().y),
            vec2(PICTURE, PICTURE),
        );
        ui.painter().rect(picture, radius::CONTROL, c.raised, Stroke::new(1.0, c.line), StrokeKind::Inside);
        self.portrait(ui, entry.picture.as_ref(), picture.shrink(3.0));
        let done = entry.sending.or(entry.job.as_ref().and_then(|(_, done)| *done));
        let lines = Rect::from_min_max(
            pos2(picture.right() + space::M, rect.top() + if done.is_some() { 4.0 } else { 8.0 }),
            rect.max - vec2(space::M, 4.0),
        );
        let is_renamed = self.sheets.printers.renaming.as_ref().is_some_and(|(of, ..)| *of == entry.id);
        inside(ui, lines, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if is_renamed {
                return self.printer_name(ui);
            }
            let style = if is_chosen { Type::Strong } else { Type::Body };
            truncated(ui, &entry.name, style, c.ink);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::XS;
                let (dot, _) = ui.allocate_exact_size(
                    vec2(size::DOT + space::HAIR, Type::Small.line_height()),
                    Sense::hover(),
                );
                mood_dot(ui, dot.center(), entry.mood);
                let ink = mood_ink(ui, entry.mood);
                truncated(ui, &entry.text, Type::Small, ink);
            });
            if let Some(done) = done {
                progress_bar(ui, Some(done), ui.available_width(), &entry.name);
            }
        });
        focus_ring(ui, &response, rect);
        self.printer_context_menu(&response, entry);
        let is_clicked = response.clicked() && !is_renamed;
        let hint = match entry.mood {
            Mood::NotConnected => format!("{}\nNot connected. Open it to connect", entry.model),
            _ => format!("{}\n{}", entry.model, entry.text),
        };
        response.on_hover_text(hint.trim());
        is_clicked
    }

    /// The field for another name. Enter or a click elsewhere keeps it, Esc does not.
    fn printer_name(&mut self, ui: &mut Ui) {
        let Some((id, name, needs_focus)) = &mut self.sheets.printers.renaming else { return };
        let response = text_field(
            ui,
            Id::unique("printer-name"),
            "Name of the printer",
            name,
            "Name",
            ui.available_width(),
        );
        if std::mem::take(needs_focus) {
            response.request_focus();
        } else if response.lost_focus() || !response.has_focus() {
            let (id, name) = (id.clone(), name.clone());
            self.sheets.printers.renaming = None;
            if !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.workspace.rename_printer(&id, &name);
            }
        }
    }
}
