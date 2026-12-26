use egui::{Color32, Id, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2};

use super::filament::paint_swatch;
use super::paint::{self, elided};
use crate::Icon;
use crate::theme::{
    COMPACT_HEIGHT, Type, colors, focus_ring, focus_ring_with, motion, radius, row_height, size, space,
};

/// An on/off switch. The place of the knob carries the state, not only the color.
pub fn switch(ui: &mut Ui, on: &mut bool, name: &str) -> Response {
    let c = colors(ui);
    let (rect, mut response) = ui.allocate_exact_size(vec2(34.0, COMPACT_HEIGHT), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::Switch, enabled, *on, name));
    let t = motion::toggled(ui.ctx(), response.id, *on, motion::PANEL);
    let track = Rect::from_center_size(rect.center(), vec2(32.0, 18.0));
    let off = if response.hovered() { c.ink_3 } else { c.outline };
    let painter = ui.painter();
    painter.rect_filled(track, 9.0, off.lerp_to_gamma(c.accent, t));
    let knob = pos2(egui::lerp(track.left() + 9.0..=track.right() - 9.0, t), track.center().y);
    painter.circle_filled(knob, 7.0, if *on { c.on_accent } else { c.raised });
    focus_ring_with(ui, &response, track.expand(1.0), 10);
    response
}

/// One choice of a segmented control.
#[derive(Clone, Copy, Default)]
pub struct Segment<'a> {
    pub text: &'a str,
    pub icon: Option<Icon>,
    /// Small text after the name, such as "1 override".
    pub detail: &'a str,
    /// Something behind it is changed.
    pub dot: bool,
}

impl<'a> Segment<'a> {
    pub fn new(text: &'a str) -> Self {
        Self { text, ..Self::default() }
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn detail(mut self, detail: &'a str) -> Self {
        self.detail = detail;
        self
    }

    pub fn dot(mut self, dot: bool) -> Self {
        self.dot = dot;
        self
    }
}

/// A sunken track with one raised segment that slides. Arrow keys move between segments.
#[must_use]
pub struct Segments<'a> {
    id: Id,
    name: &'a str,
    items: &'a [Segment<'a>],
    height: Option<f32>,
    width: Option<f32>,
    padding: f32,
    style: [Type; 2],
}

impl<'a> Segments<'a> {
    pub fn new(id: Id, name: &'a str, items: &'a [Segment<'a>]) -> Self {
        Self { id, name, items, height: None, width: None, padding: 10.0, style: [Type::Body, Type::Strong] }
    }

    /// As wide as this, instead of as wide as the texts are.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    pub fn height(mut self, height: f32) -> Self {
        self.height = Some(height);
        self
    }

    /// Smaller, with at least `padding` beside each text, for choices within a row.
    pub(super) fn small(mut self, padding: f32) -> Self {
        self.padding = padding;
        self.style = [Type::Small, Type::Heading];
        self
    }

    /// Returns the segment that was picked, if it is another one than `chosen`. `None` is for when nothing is.
    pub fn show(self, ui: &mut Ui, chosen: Option<usize>) -> Option<usize> {
        const INSET: f32 = 2.0;
        let c = colors(ui);
        let height = self.height.unwrap_or_else(|| row_height(ui));
        let extras = |item: &Segment| {
            let icon = if item.icon.is_some() { size::ICON + space::S } else { 0.0 };
            let detail = if item.detail.is_empty() {
                0.0
            } else {
                paint::text(ui, item.detail, Type::Caption).size().x + 6.0
            };
            icon + detail + if item.dot { size::DOT + 5.0 } else { 0.0 }
        };
        // Measured heavy, so that nothing moves when another one is chosen.
        let texts: Vec<f32> =
            self.items.iter().map(|item| paint::text(ui, item.text, self.style[1]).size().x).collect();
        let extras: Vec<f32> = self.items.iter().map(extras).collect();
        let widths: Vec<f32> = texts.iter().zip(&extras).map(|(t, e)| t + e + self.padding * 2.0).collect();
        let natural = widths.iter().sum::<f32>();
        let width = self.width.unwrap_or(natural + INSET * 2.0).min(ui.available_width().max(60.0));
        let room = width - INSET * 2.0;
        let equal = room / self.items.len().max(1) as f32;
        let widths: Vec<f32> = if self.width.is_some() && widths.iter().all(|w| *w <= equal) {
            vec![equal; widths.len()]
        } else {
            let extra = (room - natural) / self.items.len().max(1) as f32;
            widths.iter().map(|w| w + extra).collect()
        };
        let (track, group) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        ui.ctx().accesskit_node_builder(group.id, |node| {
            node.set_role(Role::RadioGroup);
            node.set_label(self.name);
        });
        ui.painter().rect_filled(track, radius::CARD, c.sunken);
        let mut left = track.left() + INSET;
        let places: Vec<Rect> = widths
            .iter()
            .map(|w| {
                let place =
                    Rect::from_min_size(pos2(left, track.top() + INSET), vec2(*w, height - INSET * 2.0));
                left += w;
                place
            })
            .collect();
        if let Some(place) = chosen.and_then(|chosen| places.get(chosen)) {
            // Relative to the track, so that it does not slide when the panel moves.
            let at = |name: &str, x: f32| motion::eased(ui.ctx(), self.id.with(name), x, motion::PANEL);
            let x = at("x", place.left() - track.left()) + track.left();
            let thumb =
                Rect::from_min_size(pos2(x, place.top()), vec2(at("w", place.width()), place.height()));
            paint::thumb(ui, thumb, radius::CONTROL);
        }
        let mut picked = None;
        for (index, (item, place)) in self.items.iter().zip(&places).enumerate() {
            let response = ui.interact(*place, self.id.with(index), Sense::click());
            let arrow = response.gained_focus() && response.focused_via().is_some_and(is_arrow);
            let is_chosen = chosen == Some(index);
            if (response.clicked() || arrow) && !is_chosen {
                picked = Some(index);
            }
            let enabled = ui.is_enabled();
            response.widget_info(|| WidgetInfo::selected(Role::RadioButton, enabled, is_chosen, item.text));
            if !item.detail.is_empty() {
                ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(item.detail));
            }
            let ink = if is_chosen || response.hovered() { c.ink } else { c.ink_2 };
            let extra = extras[index];
            let galley = elided(
                ui,
                item.text,
                self.style[usize::from(is_chosen)],
                Color32::PLACEHOLDER,
                (place.width() - extra - 6.0).max(12.0),
            );
            let mut at = pos2(place.center().x - (galley.size().x + extra) / 2.0, place.center().y);
            if let Some(icon) = item.icon {
                icon.paint(ui.painter(), at + vec2(size::ICON / 2.0, 0.0), size::ICON, ink);
                at.x += size::ICON + space::S;
            }
            at.x = paint::put(ui.painter(), galley, at, ink);
            if !item.detail.is_empty() {
                let shift = paint::base_shift(Type::Body, Type::Caption);
                let detail = paint::text(ui, item.detail, Type::Caption);
                at.x = paint::put(ui.painter(), detail, at + vec2(6.0, shift), c.ink_2);
            }
            if item.dot {
                paint::dot(ui.painter(), at + vec2(5.0 + size::DOT / 2.0, 0.0), c.accent);
            }
            focus_ring(ui, &response, *place);
        }
        picked
    }
}

/// One choice out of a few. Arrow keys move between segments. [`Segments`] can do more.
pub fn segmented<T: PartialEq + Copy>(
    ui: &mut Ui,
    value: &mut T,
    options: &[(T, &str)],
    fill_width: bool,
) -> bool {
    let id = ui.auto_id_with("segments");
    let items: Vec<Segment> = options.iter().map(|(_, text)| Segment::new(text)).collect();
    let mut segments = Segments::new(id, "", &items);
    if fill_width {
        segments = segments.width(ui.available_width());
    }
    let picked = segments.show(ui, options.iter().position(|(option, _)| option == value));
    if let Some((option, _)) = picked.and_then(|picked| options.get(picked)) {
        *value = *option;
    }
    picked.is_some()
}

pub(super) fn is_arrow(direction: egui::FocusDirection) -> bool {
    use egui::FocusDirection::*;
    matches!(direction, Left | Right)
}

/// A small filter toggle with an optional count.
pub fn chip(ui: &mut Ui, on: &mut bool, text: &str, count: Option<usize>) -> Response {
    pill(ui, on, text, count, false)
}

/// The same with the dot of what is changed.
pub fn dot_chip(ui: &mut Ui, on: &mut bool, text: &str, count: Option<usize>) -> Response {
    pill(ui, on, text, count, true)
}

fn pill(ui: &mut Ui, on: &mut bool, text: &str, count: Option<usize>, has_dot: bool) -> Response {
    let c = colors(ui);
    let text = match count {
        Some(count) => format!("{text} {count}"),
        None => text.to_owned(),
    };
    let galley = paint::text(ui, &text, Type::Small);
    let lead = if has_dot { size::DOT + 6.0 } else { 0.0 };
    let wanted = vec2(galley.size().x + lead + 20.0, COMPACT_HEIGHT);
    let (rect, mut response) = ui.allocate_exact_size(wanted, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, enabled, *on, &text));
    let hover = paint::fill(ui, &response, Color32::TRANSPARENT, c.hover, c.press);
    let (fill, border, ink) =
        if *on { (c.accent_soft, c.accent, c.accent) } else { (hover, c.outline, c.ink) };
    let painter = ui.painter();
    painter.rect(rect, COMPACT_HEIGHT / 2.0, fill, Stroke::new(1.0, border), StrokeKind::Inside);
    if has_dot {
        paint::dot(painter, pos2(rect.left() + 10.0 + size::DOT / 2.0, rect.center().y), c.accent);
    }
    paint::put(painter, galley, pos2(rect.left() + 10.0 + lead, rect.center().y), ink);
    focus_ring_with(ui, &response, rect, 12);
    response
}

/// A filament color with its number, as a button.
pub fn swatch(ui: &mut Ui, color: Color32, text: &str, name: &str, size: f32) -> Response {
    let c = colors(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, name));
    let inner = rect.shrink(2.0);
    if response.hovered() {
        ui.painter().rect_filled(rect, radius::CONTROL, c.press);
    }
    paint_swatch(ui, inner, color, text);
    focus_ring(ui, &response, inner);
    response.on_hover_text(name)
}
