//! Choices that are easier to tell apart as tiles or pictures than as words in a list.

use egui::epaint::RectShape;
use egui::{
    Color32, Id, Painter, Rect, Response, Role, Sense, Stroke, StrokeKind, TextureId, Ui, WidgetInfo, pos2,
    vec2,
};

use super::paint::{self, elided};
use super::toggle::is_arrow;
use crate::Icon;
use crate::theme::{Type, colors, focus_ring, focus_ring_with, motion, radius, row_height, size, space};

/// One of a few presets: its name, and the number that tells it from the others.
#[derive(Clone, Copy, Default)]
pub struct Tile<'a> {
    pub name: &'a str,
    pub caption: &'a str,
    /// The project changes it.
    pub dot: bool,
}

/// What was chosen among tiles or pictures.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Choice {
    Item(usize),
    /// The rest of the list was asked for.
    More,
}

/// Tiles side by side on a track, one of them raised, and *More* at the end if there are `more` than these.
pub fn tiles(
    ui: &mut Ui,
    id: Id,
    name: &str,
    items: &[Tile],
    chosen: Option<usize>,
    more: bool,
) -> Option<Choice> {
    const INSET: f32 = 2.0;
    const MORE: f32 = 50.0;
    let c = colors(ui);
    let height = row_height(ui) + 16.0;
    let (track, group) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    ui.ctx().accesskit_node_builder(group.id, |node| {
        node.set_role(Role::RadioGroup);
        node.set_label(name);
    });
    ui.painter().rect_filled(track, radius::CARD, c.sunken);
    let inner = track.shrink(INSET);
    let width = (inner.width() - if more { MORE } else { 0.0 }) / items.len().max(1) as f32;
    let place = |index: usize| {
        Rect::from_min_size(
            pos2(inner.left() + index as f32 * width, inner.top()),
            vec2(width, inner.height()),
        )
    };
    if let Some(chosen) = chosen {
        let x = motion::eased(ui.ctx(), id.with("x"), place(chosen).left() - track.left(), motion::PANEL);
        let at = Rect::from_min_size(pos2(track.left() + x, inner.top()), place(chosen).size());
        paint::thumb(ui, at, radius::CONTROL);
    }
    let mut picked = None;
    for (index, item) in items.iter().enumerate() {
        let place = place(index);
        let is_chosen = chosen == Some(index);
        let response = ui.interact(place, id.with(index), Sense::click());
        let arrow = response.gained_focus() && response.focused_via().is_some_and(is_arrow);
        if (response.clicked() || arrow) && !is_chosen {
            picked = Some(Choice::Item(index));
        }
        let enabled = ui.is_enabled();
        response.widget_info(|| WidgetInfo::selected(Role::RadioButton, enabled, is_chosen, item.name));
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(item.caption));
        let ink = if is_chosen || response.hovered() { c.ink } else { c.ink_2 };
        let style = if is_chosen { Type::Strong } else { Type::Body };
        let room = width - if item.dot { size::DOT + 10.0 } else { space::S };
        let galley = elided(ui, item.name, style, Color32::PLACEHOLDER, room);
        let dot = if item.dot { size::DOT + 4.0 } else { 0.0 };
        let start = place.center().x - (galley.size().x + dot) / 2.0;
        let end = paint::put(ui.painter(), galley, pos2(start, place.center().y - 7.0), ink);
        if item.dot {
            paint::dot(ui.painter(), pos2(end + 4.0 + size::DOT / 2.0, place.center().y - 7.0), c.accent);
        }
        let caption = elided(ui, item.caption, Type::ValueSmall, Color32::PLACEHOLDER, width - 8.0);
        paint::put_center(ui.painter(), caption, place.center() + vec2(0.0, 8.0), c.ink_2);
        focus_ring(ui, &response, place);
    }
    if more {
        let place = inner.with_min_x(inner.right() - MORE);
        let response = ui.interact(place, id.with("more"), Sense::click());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("More: {name}")));
        let ink = if response.hovered() { c.ink } else { c.ink_2 };
        paint::put_center(ui.painter(), paint::text(ui, "More", Type::Body), place.center(), ink);
        focus_ring(ui, &response, place);
        if response.clicked() {
            picked = Some(Choice::More);
        }
    }
    picked
}

/// How a picture gets on the screen.
#[derive(Clone, Copy)]
pub enum Picture<'a> {
    Texture(TextureId),
    /// Drawn in the given ink, clipped to the place.
    Drawing(&'a dyn Fn(&Painter, Rect, Color32)),
}

#[derive(Clone, Copy)]
pub struct Thumbnail<'a> {
    pub name: &'a str,
    pub picture: Picture<'a>,
}

/// Pictures with their names below, the chosen one outlined, and *n more* at the end if there are more than these.
pub fn thumbnails(
    ui: &mut Ui,
    id: Id,
    name: &str,
    items: &[Thumbnail],
    chosen: Option<usize>,
    more: usize,
) -> Option<Choice> {
    const PICTURE: f32 = 32.0;
    const GAP: f32 = 6.0;
    let c = colors(ui);
    let (rect, group) = ui.allocate_exact_size(vec2(ui.available_width(), PICTURE + 20.0), Sense::hover());
    ui.ctx().accesskit_node_builder(group.id, |node| {
        node.set_role(Role::RadioGroup);
        node.set_label(name);
    });
    let count = items.len() + usize::from(more > 0);
    let width = ((rect.width() + GAP) / count.max(1) as f32 - GAP).min(84.0);
    let mut picked = None;
    let place = |index: usize| {
        let left = rect.left() + index as f32 * (width + GAP);
        Rect::from_min_size(pos2(left, rect.top()), vec2(width, rect.height()))
    };
    for (index, item) in items.iter().enumerate() {
        let place = place(index);
        let picture = Rect::from_min_size(place.min, vec2(width, PICTURE)).shrink(1.0);
        let is_chosen = chosen == Some(index);
        let response = ui.interact(place, id.with(index), Sense::click());
        let arrow = response.gained_focus() && response.focused_via().is_some_and(is_arrow);
        if (response.clicked() || arrow) && !is_chosen {
            picked = Some(Choice::Item(index));
        }
        let enabled = ui.is_enabled();
        response.widget_info(|| WidgetInfo::selected(Role::RadioButton, enabled, is_chosen, item.name));
        let ground = if is_chosen { c.accent_soft } else { c.sunken };
        ui.painter().rect_filled(picture, radius::CONTROL, ground);
        let ink = match (is_chosen, response.hovered()) {
            (true, _) => c.accent,
            (_, true) => c.ink,
            _ => c.ink_2,
        };
        match item.picture {
            Picture::Texture(texture) => {
                let shape = RectShape::filled(picture, radius::CONTROL, Color32::WHITE);
                let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                ui.painter().add(shape.with_texture(texture, whole));
            }
            Picture::Drawing(draw) => {
                // The corners stay free, since a clip cannot be round.
                let inside = picture.shrink(2.0);
                draw(&ui.painter().with_clip_rect(ui.clip_rect().intersect(inside)), inside, ink);
            }
        }
        let stroke = if is_chosen {
            Stroke::new(1.5, c.accent)
        } else {
            Stroke::new(1.0, if response.hovered() { c.outline } else { c.edge })
        };
        ui.painter().rect_stroke(picture, radius::CONTROL, stroke, StrokeKind::Inside);
        let style = if is_chosen { Type::Strong } else { Type::Body };
        // Small, but as heavy as its place says.
        let font = egui::FontId::new(Type::Caption.font().size, style.font().family);
        let mut job = egui::text::LayoutJob::simple_singleline(item.name.into(), font, Color32::PLACEHOLDER);
        job.wrap = egui::text::TextWrapping::truncate_at_width(width + GAP);
        let label = ui.painter().layout_job(job);
        let at = pos2(place.center().x, rect.bottom() - 8.0);
        paint::put_center(ui.painter(), label, at, if is_chosen { c.ink } else { c.ink_2 });
        focus_ring_with(ui, &response, picture, radius::CONTROL);
    }
    if more > 0 {
        let place = place(items.len());
        let place = Rect::from_min_size(place.min, vec2(width, PICTURE)).shrink(1.0);
        let response = ui.interact(place, id.with("more"), Sense::click());
        let text = format!("{more} more");
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{name}: {text}")));
        let fill = paint::fill(ui, &response, Color32::TRANSPARENT, c.hover, c.press);
        ui.painter().rect_filled(place, radius::CONTROL, fill);
        paint::put_center(ui.painter(), paint::text(ui, &text, Type::Small), place.center(), c.ink_2);
        focus_ring(ui, &response, place);
        if response.clicked() {
            picked = Some(Choice::More);
        }
    }
    picked
}

/// A plate in the row of plates: its picture, its name, and a check mark when it is sliced and up to date.
#[must_use]
pub struct PlateCard<'a> {
    id: Id,
    name: &'a str,
    image: Option<TextureId>,
    is_chosen: bool,
    is_sliced: bool,
}

impl<'a> PlateCard<'a> {
    pub fn new(id: Id, name: &'a str) -> Self {
        Self { id, name, image: None, is_chosen: false, is_sliced: false }
    }

    pub fn image(mut self, image: Option<TextureId>) -> Self {
        self.image = image;
        self
    }

    pub fn chosen(mut self, chosen: bool) -> Self {
        self.is_chosen = chosen;
        self
    }

    pub fn sliced(mut self, sliced: bool) -> Self {
        self.is_sliced = sliced;
        self
    }

    /// The picture is `width` wide and 5 to 8 high.
    pub fn show(self, ui: &mut Ui, width: f32) -> Response {
        let c = colors(ui);
        let height = (width * 0.625).round();
        let (_, rect) = ui.allocate_space(vec2(width, height + 22.0));
        let response = ui.interact(rect, self.id, Sense::click_and_drag());
        let enabled = ui.is_enabled();
        response.widget_info(|| WidgetInfo::selected(Role::Tab, enabled, self.is_chosen, self.name));
        if self.is_sliced {
            ui.ctx().accesskit_node_builder(self.id, |node| node.set_description("Sliced"));
        }
        let picture = Rect::from_min_size(rect.min, vec2(width, height)).shrink(1.0);
        ui.painter().rect_filled(picture, radius::CARD, c.sunken);
        if let Some(image) = self.image {
            let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            let shape = RectShape::filled(picture, radius::CARD, Color32::WHITE);
            ui.painter().add(shape.with_texture(image, whole));
        } else {
            Icon::Plate.paint(ui.painter(), picture.center(), 22.0, c.ink_3);
        }
        let stroke = match (self.is_chosen, response.hovered()) {
            (true, _) => Stroke::new(2.0, c.accent),
            (_, true) => Stroke::new(1.0, c.outline),
            _ => Stroke::new(1.0, c.inner_line),
        };
        ui.painter().rect_stroke(picture, radius::CARD, stroke, StrokeKind::Inside);
        focus_ring_with(ui, &response, picture.expand(1.0), radius::CARD + 1);
        let y = rect.bottom() - 9.0;
        let check = if self.is_sliced { size::ICON } else { 0.0 };
        let (style, ink) = if self.is_chosen { (Type::Heading, c.ink) } else { (Type::Small, c.ink_2) };
        let name = elided(ui, self.name, style, ink, width - 4.0 - check);
        paint::put(ui.painter(), name, pos2(rect.left() + space::XS, y), ink);
        if self.is_sliced {
            Icon::Check.paint(ui.painter(), pos2(rect.right() - 8.0, y), size::ICON_SMALL, c.success);
        }
        response
    }
}
