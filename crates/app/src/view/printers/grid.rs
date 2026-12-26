//! All printers at a glance.

use egui::{Id, Rect, Role, ScrollArea, Sense, Ui, UiBuilder, WidgetInfo, pos2, vec2};
use rslicer_ui::theme::{Type, colors, focus_ring_with, radius, size, space};
use rslicer_ui::{Icon, Surface, progress_bar, truncated};

use super::{inside, mood_ink};
use crate::state::tone::Tone;
use crate::state::workspace::PrinterEntry;
use crate::view::shell::cover;
use crate::view::{Layout, Region, Shell, tone_look};

/// No card is narrower than this, nor much wider.
const LEAST: f32 = 200.0;
const MOST: f32 = 300.0;
const PICTURE: f32 = 116.0;
/// Room for the name, what it is doing, and how far it is.
const WORDS: f32 = 62.0;

impl Shell {
    pub(super) fn printer_grid(&mut self, ui: &mut Ui, layout: &Layout, entries: &[PrinterEntry]) {
        let stage = layout.stage;
        cover(ui, Id::unique("printers"), stage);
        let columns = ((stage.width() + space::GAP) / (LEAST + space::GAP)).floor().max(1.0);
        let columns = columns.min(entries.len() as f32);
        let width = ((stage.width() - (columns - 1.0) * space::GAP) / columns).min(MOST);
        let size = vec2(width.floor(), PICTURE + WORDS + 2.0 * space::INSET);
        let step = size + vec2(space::GAP, space::GAP);
        let left = stage.center().x - (columns * step.x - space::GAP) / 2.0;
        let mut opened = None;
        let mut child = ui.new_child(UiBuilder::new().id_salt("printer grid").max_rect(stage));
        // The bar would lie over the cards; the wheel and the focus scroll just as well.
        // It lies on the scene, so there is no color to fade to.
        child.spacing_mut().scroll.fade.strength = 0.0;
        let area = ScrollArea::vertical().auto_shrink([false, false]);
        area.scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(
            &mut child,
            |ui| {
                self.transfer_panel(ui, layout, None);
                let top = ui.next_widget_position().y;
                let rows = entries.len().div_ceil(columns as usize);
                ui.allocate_space(vec2(stage.width(), rows as f32 * step.y - space::GAP));
                for (index, entry) in entries.iter().enumerate() {
                    let (row, column) = (index / columns as usize, index % columns as usize);
                    let min = pos2(left + column as f32 * step.x, top + row as f32 * step.y);
                    if self.printer_card(ui, layout, entry, Rect::from_min_size(min.round(), size)) {
                        opened = Some(entry.id.clone());
                    }
                }
            },
        );
        if let Some(id) = opened {
            self.show_printer(&id);
        }
    }

    /// Returns whether it was clicked.
    fn printer_card(&mut self, ui: &mut Ui, layout: &Layout, entry: &PrinterEntry, rect: Rect) -> bool {
        let c = colors(ui);
        let id = Id::unique(("printer card", &entry.id));
        let response = ui.interact(rect, id, Sense::click());
        response.widget_info(|| {
            WidgetInfo::labeled(Role::Button, true, format!("{}, {}", entry.name, entry.text))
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
        let content = rect.shrink(space::INSET);
        self.portrait(ui, entry.picture.as_ref(), content.with_max_y(content.top() + PICTURE));
        let words = content.with_min_y(content.bottom() - WORDS + space::M);
        inside(ui, words, |ui| {
            ui.spacing_mut().item_spacing.y = space::HAIR;
            truncated(ui, &entry.name, Type::Strong, c.ink);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::XS;
                if matches!(entry.mood.tone(), Tone::Warning | Tone::Danger) {
                    let (icon, ink, _) = tone_look(c, entry.mood.tone());
                    let (sign, _) =
                        ui.allocate_exact_size(vec2(size::ICON_SMALL, size::ICON_SMALL), Sense::hover());
                    icon.paint(ui.painter(), sign.center(), size::ICON_SMALL, ink);
                } else {
                    let (dot, _) = ui.allocate_exact_size(
                        vec2(size::DOT + space::HAIR, Type::Small.line_height()),
                        Sense::hover(),
                    );
                    super::mood_dot(ui, dot.center(), entry.mood);
                }
                let ink = mood_ink(ui, entry.mood);
                truncated(ui, &entry.text, Type::Small, ink);
            });
            let done = entry.sending.or(entry.job.as_ref().and_then(|(_, done)| *done));
            if let Some(done) = done {
                progress_bar(ui, Some(done), ui.available_width(), &entry.name);
            }
        });
        self.printer_context_menu(&response, entry);
        let job = entry.job.as_ref().map_or(entry.model.as_str(), |(name, _)| name);
        let is_clicked = response.clicked();
        response.on_hover_text(format!("{job}\n{}", entry.text).trim());
        is_clicked
    }

    /// Nothing is there yet.
    pub(super) fn no_printers(&mut self, ui: &mut Ui, layout: &Layout) {
        let rect = layout.center(vec2(420.0, 220.0));
        cover(ui, Id::unique("printers"), rect);
        let text =
            "Connect a printer to send prints to it, watch it work, and look after its spools and settings.";
        let add = Surface::panel().backdrop(layout.backdrop).margin(24).show_in(ui, rect, |ui| {
            rslicer_ui::empty_state(ui, Icon::Printer, "No printers yet", text, |ui| {
                ui.add(rslicer_ui::Button::raised("Connect a printer").icon(Icon::Plus)).clicked()
            })
        });
        if add {
            self.add_connection();
        }
    }
}
