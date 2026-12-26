use egui::{Color32, Id, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2};

use super::paint;
use crate::Icon;
use crate::theme::{Type, colors, contrast, focus_ring, radius, readable_on, row_height, size, space};

/// Paints a color of the work with its number in black or white, whichever reads.
pub fn paint_swatch(ui: &Ui, rect: Rect, color: Color32, text: &str) {
    let c = colors(ui);
    let corner = if rect.height() > 22.0 { radius::CONTROL } else { radius::MARK };
    // An edge of its own shade keeps it quiet. One that would be lost on the panel gets a line that can be seen.
    let edge = if contrast(color, c.panel) < 1.6 {
        c.outline
    } else {
        color.lerp_to_gamma(readable_on(color), 0.22)
    };
    ui.painter().rect(rect, corner, color, Stroke::new(1.0, edge), StrokeKind::Inside);
    if !text.is_empty() {
        let mut style = Type::Heading;
        if rect.height() < 18.0 || text.len() > 1 {
            style = Type::Caption;
        }
        paint::put_center(ui.painter(), paint::text(ui, text, style), rect.center(), readable_on(color));
    }
}

/// A swatch that only shows, 18 pt like the icons beside it.
pub fn number_swatch(ui: &mut Ui, color: Color32, number: usize) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
    paint_swatch(ui, rect, color, &number.to_string());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("Filament {number}")));
    response
}

/// A filament of the project: its numbered color, its name, and whether that spool is in the printer.
#[must_use]
pub struct FilamentChip<'a> {
    id: Id,
    color: Color32,
    number: usize,
    name: &'a str,
    loaded: Option<&'a str>,
    is_chosen: bool,
    is_swatch: bool,
    is_brief: bool,
}

impl<'a> FilamentChip<'a> {
    pub fn new(id: Id, color: Color32, number: usize, name: &'a str) -> Self {
        Self { id, color, number, name, loaded: None, is_chosen: false, is_swatch: false, is_brief: false }
    }

    /// The slot in the connected printer that has this spool, such as "A2".
    pub fn loaded(mut self, slot: Option<&'a str>) -> Self {
        self.loaded = slot;
        self
    }

    /// Its picker is open.
    pub fn chosen(mut self, chosen: bool) -> Self {
        self.is_chosen = chosen;
        self
    }

    /// Where it is loaded is told on hover, and only a check mark says that it is.
    pub fn brief(mut self, brief: bool) -> Self {
        self.is_brief = brief;
        self
    }

    /// Only the color; the name is told on hover. For more filaments than there is room.
    pub fn swatch_only(mut self, swatch_only: bool) -> Self {
        self.is_swatch = swatch_only;
        self
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        const SWATCH: f32 = 18.0;
        let c = colors(ui);
        let height = row_height(ui);
        let slot = self
            .loaded
            .filter(|_| !self.is_swatch && !self.is_brief)
            .map(|slot| paint::text(ui, slot, Type::Caption));
        let has_check = self.loaded.is_some() && !self.is_swatch;
        let trail = slot.as_ref().map_or(if has_check { 16.0 } else { 0.0 }, |slot| slot.size().x + 20.0);
        let lead = 5.0 + SWATCH;
        let room = ui.available_width() - lead - trail - 16.0;
        let name = (!self.is_swatch).then(|| paint::elided(ui, self.name, Type::Body, c.ink, room));
        let width = name.as_ref().map_or(SWATCH + 10.0, |name| lead + 6.0 + name.size().x + trail + 10.0);
        let (_, rect) = ui.allocate_space(vec2(width, height));
        let response = ui.interact(rect, self.id, Sense::click());
        let enabled = ui.is_enabled();
        let spoken = format!("Filament {}: {}", self.number, crate::line(self.name));
        response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, &spoken));
        if let Some(slot) = self.loaded {
            ui.ctx()
                .accesskit_node_builder(self.id, |node| node.set_description(format!("Loaded in {slot}")));
        }
        let fill = if self.is_chosen {
            c.accent_soft
        } else {
            paint::fill(
                ui,
                &response,
                if self.is_swatch { Color32::TRANSPARENT } else { c.sunken },
                c.press,
                c.press,
            )
        };
        let painter = ui.painter();
        painter.rect(rect, radius::CONTROL, fill, Stroke::new(1.0, c.edge), StrokeKind::Inside);
        let place = paint::square_at(rect.left() + 5.0, rect, SWATCH);
        paint_swatch(ui, place, self.color, &self.number.to_string());
        if let Some(name) = name {
            let end = paint::put(painter, name, pos2(place.right() + 6.0, rect.center().y), c.ink);
            if has_check {
                let check = pos2(end + space::XS + 7.0, rect.center().y);
                Icon::Check.paint(painter, check, 12.0, c.success);
                if let Some(slot) = slot {
                    let shift = paint::base_shift(Type::Body, Type::Caption);
                    paint::put(painter, slot, check + vec2(8.0, shift), c.ink_2);
                }
            }
        } else if self.loaded.is_some() {
            painter.circle(place.right_top(), 3.5, c.success, Stroke::new(1.5, c.panel));
        }
        focus_ring(ui, &response, rect);
        if self.is_swatch {
            let told = self.loaded.map_or(self.name.to_owned(), |slot| format!("{} · {slot}", self.name));
            return response.on_hover_text(told);
        }
        if let Some(slot) = self.loaded.filter(|_| self.is_brief) {
            return response.on_hover_text(format!("Loaded in {slot}"));
        }
        response
    }
}

/// The square at the end of a row of filaments that adds one.
pub fn add_button(ui: &mut Ui, name: &str) -> Response {
    let side = row_height(ui).max(size::TARGET);
    super::icon_toggle(ui, Icon::Plus, name, false, side)
}
