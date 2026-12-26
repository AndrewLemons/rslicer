//! The commands of the top layer, in a column beside the layer rule.

use std::sync::Arc;

use egui::{Align, Align2, Id, Key, Layout as Lay, Rect, Ui, vec2};
use rslicer_ui::theme::{Type, colors, radius, size, space};
use rslicer_ui::{
    EdgeHandle, Icon, ScrollArea, Surface, icon_button, icon_toggle, label, search_field, truncated,
};

use crate::engine::LayerText;
use crate::state::command::Command;
use crate::state::layers::LayersOnShow;
use crate::view::shell::{CODE, cover};
use crate::view::{Layout, Shell};

const ROW: f32 = Type::Code.line_height();

/// What is in the column.
pub(super) struct Listing {
    /// Toolpaths and layer.
    of: (usize, usize),
    text: LayerText,
    /// The line of the last visible move, when it was scrolled to.
    line: Option<usize>,
    pub width: f32,
    /// Where the list comes to rest: between two lines, not in one.
    settle: Option<f32>,
    /// What is looked for, and the lines it is in.
    wanted: Option<String>,
    found: Vec<usize>,
    /// Which of them is the one looked at.
    at: usize,
}

impl Default for Listing {
    fn default() -> Self {
        let (text, found) = (LayerText::default(), Vec::new());
        Self { of: (0, 0), text, line: None, width: *CODE.start(), settle: None, wanted: None, found, at: 0 }
    }
}

impl Listing {
    fn read(&mut self, shown: &LayersOnShow) {
        let of = (Arc::as_ptr(&shown.sliced.toolpath) as usize, shown.range[1]);
        if self.of != of {
            (self.of, self.text, self.line) = (of, shown.sliced.gcode.layer(of.1), None);
            self.search();
        }
    }

    fn search(&mut self) {
        let wanted = self.wanted.as_deref().unwrap_or_default().trim();
        self.found = if wanted.is_empty() { Vec::new() } else { self.text.lines_with(wanted) };
        self.at = 0;
    }

    /// The next line that has it, or the one before with `-1`.
    fn step(&mut self, by: isize) {
        let count = self.found.len() as isize;
        if count > 0 {
            self.at = (self.at as isize + by).rem_euclid(count) as usize;
        }
    }
}

impl Shell {
    pub(super) fn gcode(&mut self, ui: &mut Ui, layout: &Layout, shown: &LayersOnShow) {
        let Some(area) = layout.code else {
            let width = self.viewport.listing.width;
            self.viewport.listing = Listing { width, ..Listing::default() };
            return;
        };
        let listing = &mut self.viewport.listing;
        listing.read(shown);
        cover(ui, Id::unique("gcode"), area);
        let mut is_closed = false;
        let surface = Surface::panel().named("G-code").backdrop(layout.backdrop);
        surface.show_in(ui, area, |ui| {
            ui.with_layout(Lay::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                is_closed = listing.header(ui);
                let is_new = listing.find(ui);
                ui.add_space(space::XS);
                let line = listing.text.line_of_move(shown.at.saturating_sub(1));
                listing.lines(ui, line, is_new);
            });
        });
        let handle = EdgeHandle {
            id: Id::unique("gcode edge"),
            name: "Width of the G-code",
            is_right_edge: false,
            usual: *CODE.start(),
            range: CODE,
        };
        let edge = Rect::from_x_y_ranges(area.left() - space::GAP..=area.left(), area.y_range());
        handle.show(ui, edge, &mut self.viewport.listing.width);
        if is_closed {
            self.workspace.run(Command::GcodeText);
        }
    }
}

impl Listing {
    /// Returns whether it is to be closed.
    fn header(&mut self, ui: &mut Ui) -> bool {
        let line = vec2(ui.available_width(), size::CAPSULE);
        ui.allocate_ui_with_layout(line, Lay::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(space::S);
            let is_closed = icon_button(ui, Icon::X, "Close the G-code").clicked();
            if icon_button(ui, Icon::Copy, "Copy the G-code of this layer").clicked() {
                ui.ctx().copy_text(self.text.text.clone());
            }
            if icon_toggle(ui, Icon::Search, "Find in this layer", self.wanted.is_some(), size::TARGET)
                .clicked()
            {
                self.wanted = if self.wanted.is_some() { None } else { Some(String::new()) };
                self.search();
            }
            ui.with_layout(Lay::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = space::M;
                ui.add_space(space::L);
                label(ui, "G-code", Type::Strong);
                truncated(ui, &format!("Layer {}", self.of.1 + 1), Type::Small, colors(ui).ink_2);
            });
            is_closed
        })
        .inner
    }

    /// The field for finding something. Returns whether another line is to be shown.
    fn find(&mut self, ui: &mut Ui) -> bool {
        const COUNT: f32 = 62.0;
        let Some(wanted) = &mut self.wanted else { return false };
        let (mut is_changed, mut step) = (false, 0);
        let line = vec2(ui.available_width(), size::CAPSULE);
        let count = match self.found.len() {
            0 if wanted.trim().is_empty() => String::new(),
            0 => "None".into(),
            count => format!("{} of {count}", self.at + 1),
        };
        ui.allocate_ui_with_layout(line, Lay::left_to_right(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = space::XS;
            ui.add_space(space::M);
            let id = Id::unique("gcode find");
            let width = ui.available_width() - COUNT - 2.0 * (size::TARGET + space::XS) - space::M;
            let field = search_field(ui, id, "Find in this layer", wanted, "Find in this layer", width);
            is_changed = field.changed();
            if ui.memory(|m| m.focused().is_none()) && wanted.is_empty() {
                field.request_focus();
            }
            if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                step = if ui.input(|i| i.modifiers.shift) { -1 } else { 1 };
                field.request_focus();
            }
            ui.allocate_ui_with_layout(vec2(COUNT, size::TARGET), Lay::left_to_right(Align::Center), |ui| {
                ui.set_min_width(COUNT);
                truncated(ui, &count, Type::Small, colors(ui).ink_2);
            });
            if icon_button(ui, Icon::ChevronUp, "The one before").clicked() {
                step = -1;
            }
            if icon_button(ui, Icon::ChevronDown, "The next one").clicked() {
                step = 1;
            }
        });
        if is_changed {
            self.search();
        }
        self.step(step);
        (is_changed || step != 0) && !self.found.is_empty()
    }

    /// Every line, with the one that made the last visible move. Only whole lines are seen.
    fn lines(&mut self, ui: &mut Ui, line: usize, is_found: bool) {
        let c = colors(ui);
        // Whole lines need no fading.
        ui.spacing_mut().scroll.fade.strength = 0.0;
        let height = (((ui.available_height() - space::M) / ROW).floor() * ROW).max(ROW);
        let mut target = None;
        if self.line.replace(line) != Some(line) {
            target = Some(line);
        }
        if is_found {
            target = self.found.get(self.at).copied();
        }
        // One for each layer: in the one before, a longer list would scroll beyond the end and spring back.
        let mut scroll =
            ScrollArea::vertical().auto_shrink([false, false]).max_height(height).id_salt(("gcode", self.of));
        if let Some(offset) = self.settle.take() {
            scroll = scroll.vertical_scroll_offset(offset);
        }
        if let Some(target) = target {
            let above = (height / ROW / 2.0).floor();
            // Beyond the end it would spring back, with a speed that takes it to the other end.
            let last = (self.text.len() as f32 - (height / ROW).floor()).max(0.0);
            scroll = scroll.vertical_scroll_offset((target as f32 - above).clamp(0.0, last) * ROW);
        }
        let digits = self.text.len().max(1).ilog10() as f32 + 1.0;
        let gutter = space::M + digits * 8.0;
        let shown = scroll.show_rows(ui, ROW, self.text.len(), |ui, rows| {
            for i in rows {
                let text = self.text.line(i);
                let (_, rect) = ui.allocate_space(vec2(ui.available_width(), ROW));
                let is_now = i == line;
                let place = rect.shrink2(vec2(space::XS, 0.0));
                if is_now {
                    ui.painter().rect_filled(place, radius::MARK, c.accent_soft);
                }
                if self.found.binary_search(&i).is_ok() {
                    let is_one = self.found.get(self.at) == Some(&i);
                    let ink = if is_one { c.accent } else { c.outline };
                    let kind = egui::StrokeKind::Inside;
                    ui.painter().rect_stroke(place, radius::MARK, egui::Stroke::new(1.0, ink), kind);
                }
                let at = rect.left_center() + vec2(gutter, 0.0);
                let ink = if is_now { c.accent } else { c.ink_3 };
                let number = (i + 1).to_string();
                ui.painter().text(at, Align2::RIGHT_CENTER, number, Type::ValueSmall.font(), ink);
                let ink = if text.starts_with(';') { c.ink_2 } else { c.ink };
                let from = at.x + space::M;
                let room = rect.right() - space::L - from;
                let format = egui::TextFormat::simple(Type::Code.font(), ink);
                let mut job = egui::text::LayoutJob::single_section(text.to_owned(), format);
                job.wrap = egui::text::TextWrapping::truncate_at_width(room);
                let galley = ui.painter().layout_job(job);
                if galley.elided {
                    let hover = ui.interact(rect, ui.scope_id().with(i), egui::Sense::hover());
                    hover.on_hover_text(egui::RichText::new(text).font(Type::Code.font()));
                }
                let at = Align2::LEFT_CENTER.anchor_size(egui::pos2(from, at.y), galley.size());
                ui.painter().galley(at.min, galley, ink);
            }
        });
        let offset = shown.state.clamped_offset().y;
        let whole = (offset / ROW).round() * ROW;
        let is_still = shown.state.velocity().y == 0.0
            && ui.input(|i| !i.pointer.any_down() && i.smooth_scroll_delta == egui::Vec2::ZERO);
        if is_still && (offset - whole).abs() > 0.1 {
            self.settle = Some(whole);
            ui.ctx().request_repaint();
        }
    }
}
