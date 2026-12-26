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
    /// More about it, on hover.
    pub tip: &'a str,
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
    // Below this width the names need the room of the word.
    const NARROW: f32 = 290.0;
    let c = colors(ui);
    let is_narrow = ui.available_width() < NARROW;
    let more_width = if is_narrow { size::TARGET } else { MORE };
    let height = row_height(ui) + 16.0;
    let (track, group) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    ui.ctx().accesskit_node_builder(group.id, |node| {
        node.set_role(Role::RadioGroup);
        node.set_label(name);
    });
    ui.painter().rect_filled(track, radius::CARD, c.sunken);
    let inner = track.shrink(INSET);
    let room = inner.width() - if more { more_width } else { 0.0 };
    // Equally wide as long as every name fits; else as wide as the names ask for.
    let equal = room / items.len().max(1) as f32;
    let wanted: Vec<f32> = items
        .iter()
        .map(|item| {
            let name = paint::text(ui, item.name, Type::Strong).size().x;
            name.max(paint::text(ui, item.caption, Type::ValueSmall).size().x) + 2.0 * space::M
        })
        .collect();
    let spare = room - wanted.iter().sum::<f32>();
    // Closer together before a name is cut.
    let is_equal = spare < -(items.len() as f32 * (2.0 * space::M - space::HAIR))
        || wanted.iter().all(|wanted| *wanted <= equal);
    let mut left = inner.left();
    let places: Vec<Rect> = wanted
        .iter()
        .map(|wanted| {
            let width = if is_equal { equal } else { wanted + spare / items.len() as f32 };
            let place = Rect::from_min_size(pos2(left, inner.top()), vec2(width, inner.height()));
            left += width;
            place
        })
        .collect();
    if let Some(chosen) = chosen.filter(|chosen| *chosen < items.len()) {
        let x = motion::eased(ui.ctx(), id.with("x"), places[chosen].left() - track.left(), motion::PANEL);
        let at = Rect::from_min_size(pos2(track.left() + x, inner.top()), places[chosen].size());
        paint::thumb(ui, at, radius::CONTROL);
    }
    let mut picked = None;
    for (index, item) in items.iter().enumerate() {
        let place = places[index];
        let is_chosen = chosen == Some(index);
        let mut response = ui.interact(place, id.with(index), Sense::click());
        if !item.tip.is_empty() {
            response = response.on_hover_text(item.tip);
        }
        let arrow = response.gained_focus() && response.focused_via().is_some_and(is_arrow);
        if (response.clicked() || arrow) && !is_chosen {
            picked = Some(Choice::Item(index));
        }
        let enabled = ui.is_enabled();
        response.widget_info(|| WidgetInfo::selected(Role::RadioButton, enabled, is_chosen, item.name));
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(item.caption));
        let ink = if is_chosen || response.hovered() { c.ink } else { c.ink_2 };
        let style = if is_chosen { Type::Strong } else { Type::Body };
        let room = place.width() - space::XS;
        let galley = elided(ui, item.name, style, Color32::PLACEHOLDER, room);
        paint::put_center(ui.painter(), galley, place.center() - vec2(0.0, 7.0), ink);
        if item.dot {
            // In the corner, where it moves nothing.
            paint::dot(ui.painter(), place.right_top() + vec2(-space::S, space::S), c.accent);
        }
        let caption =
            elided(ui, item.caption, Type::ValueSmall, Color32::PLACEHOLDER, place.width() - space::HAIR);
        paint::put_center(ui.painter(), caption, place.center() + vec2(0.0, 8.0), c.ink_2);
        focus_ring(ui, &response, place);
    }
    if more {
        let place = inner.with_min_x(inner.right() - more_width);
        let response = ui.interact(place, id.with("more"), Sense::click());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("More: {name}")));
        let ink = if response.hovered() { c.ink } else { c.ink_2 };
        if is_narrow {
            Icon::ChevronDown.paint(ui.painter(), place.center(), size::ICON_SMALL, ink);
        } else {
            paint::put_center(ui.painter(), paint::text(ui, "More", Type::Body), place.center(), ink);
        }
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

const PICTURE: f32 = 32.0;
const PICTURE_GAP: f32 = 6.0;
/// Between a picture and its name, and between rows of pictures.
const NAME_GAP: f32 = 3.0;
const WIDEST: f32 = 120.0;

/// The name of a picture in at most two lines.
fn picture_name(ui: &Ui, name: &str, is_chosen: bool, width: f32) -> std::sync::Arc<egui::Galley> {
    let style = if is_chosen { Type::Strong } else { Type::Body };
    // Small, but as heavy as its place says.
    let font = egui::FontId::new(Type::Caption.font().size, style.font().family);
    let mut job = egui::text::LayoutJob::simple(name.into(), font, Color32::PLACEHOLDER, width);
    job.sections
        .iter_mut()
        .for_each(|part| part.format.line_height = Some(Type::Caption.line_height() - 1.0));
    job.wrap.max_rows = 2;
    job.halign = egui::Align::Center;
    ui.painter().layout_job(job)
}

/// How many pictures fit side by side so that no word of any of these names is cut.
pub fn thumbnail_columns<'a>(ui: &Ui, names: impl IntoIterator<Item = &'a str>, width: f32) -> usize {
    let font = egui::FontId::new(Type::Caption.font().size, Type::Strong.font().family);
    let measure =
        |word: &str| ui.painter().layout_no_wrap(word.into(), font.clone(), Color32::BLACK).size().x;
    let widest = names.into_iter().flat_map(str::split_whitespace).map(measure).fold(0.0, f32::max);
    let least = widest.max(PICTURE * 1.5) + PICTURE_GAP / 2.0;
    (((width + PICTURE_GAP) / (least + PICTURE_GAP)) as usize).max(1)
}

fn picture_width(columns: usize, width: f32) -> f32 {
    ((width + PICTURE_GAP) / columns.max(1) as f32 - PICTURE_GAP).min(WIDEST)
}

/// How high [`thumbnails`] are in this width.
pub fn thumbnails_height<'a>(
    ui: &Ui,
    names: impl IntoIterator<Item = &'a str>,
    columns: usize,
    width: f32,
) -> f32 {
    let each = picture_width(columns, width) + PICTURE_GAP / 2.0;
    let lines: Vec<usize> =
        names.into_iter().map(|name| picture_name(ui, name, true, each).rows.len()).collect();
    let rows = lines.chunks(columns.max(1)).map(|row| row.iter().copied().max().unwrap_or(1));
    rows.map(picture_row_height).sum()
}

fn picture_row_height(lines: usize) -> f32 {
    PICTURE + NAME_GAP + lines as f32 * (Type::Caption.line_height() - 1.0) + PICTURE_GAP
}

/// Pictures in rows with their names below, the chosen one outlined. Returns the one that was picked.
pub fn thumbnails(
    ui: &mut Ui,
    id: Id,
    name: &str,
    items: &[Thumbnail],
    chosen: Option<usize>,
    columns: usize,
) -> Option<usize> {
    let c = colors(ui);
    let columns = columns.max(1);
    let height = thumbnails_height(ui, items.iter().map(|item| item.name), columns, ui.available_width());
    let (rect, group) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    ui.ctx().accesskit_node_builder(group.id, |node| {
        node.set_role(Role::RadioGroup);
        node.set_label(name);
    });
    let width = picture_width(columns, rect.width());
    let mut picked = None;
    let mut top = rect.top();
    for (row, some) in items.chunks(columns).enumerate() {
        let names: Vec<_> = some
            .iter()
            .enumerate()
            .map(|(column, item)| {
                let is_chosen = chosen == Some(row * columns + column);
                picture_name(ui, item.name, is_chosen, width + PICTURE_GAP / 2.0)
            })
            .collect();
        let lines =
            some.iter().map(|item| picture_name(ui, item.name, true, width + PICTURE_GAP / 2.0).rows.len());
        let high = picture_row_height(lines.max().unwrap_or(1));
        for (column, (item, label)) in some.iter().zip(names).enumerate() {
            let index = row * columns + column;
            let left = rect.left() + column as f32 * (width + PICTURE_GAP);
            let place = Rect::from_min_size(pos2(left, top), vec2(width, high - PICTURE_GAP));
            let picture = Rect::from_min_size(place.min, vec2(width, PICTURE));
            let is_chosen = chosen == Some(index);
            let response = ui.interact(place, id.with(index), Sense::click());
            let arrow = response.gained_focus() && response.focused_via().is_some_and(is_arrow);
            if (response.clicked() || arrow) && !is_chosen {
                picked = Some(index);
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
            let at = pos2(place.center().x, picture.bottom() + NAME_GAP);
            ui.painter().galley(at, label, if is_chosen { c.ink } else { c.ink_2 });
            focus_ring_with(ui, &response, picture, radius::CONTROL);
        }
        top += high;
    }
    picked
}

/// How far a plate is, for the mark beside its name.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum PlateMark {
    #[default]
    None,
    /// Sliced and up to date.
    Done,
    /// The part of the work that is done, from 0 to 1.
    Busy(f32),
    Warning,
    /// It cannot be printed like this.
    Blocked,
}

impl PlateMark {
    fn spoken(self) -> Option<String> {
        Some(match self {
            Self::None => return None,
            Self::Done => "Sliced".into(),
            Self::Busy(part) => format!("Slicing, {:.0}%", part * 100.0),
            Self::Warning => "Has a warning".into(),
            Self::Blocked => "Has a problem".into(),
        })
    }
}

/// A plate in the row of plates: its picture, its name, and how far it is.
#[must_use]
pub struct PlateCard<'a> {
    id: Id,
    name: &'a str,
    image: Option<TextureId>,
    is_chosen: bool,
    is_target: bool,
    mark: PlateMark,
}

impl<'a> PlateCard<'a> {
    pub fn new(id: Id, name: &'a str) -> Self {
        Self { id, name, image: None, is_chosen: false, is_target: false, mark: PlateMark::None }
    }

    pub fn image(mut self, image: Option<TextureId>) -> Self {
        self.image = image;
        self
    }

    pub fn chosen(mut self, chosen: bool) -> Self {
        self.is_chosen = chosen;
        self
    }

    /// What is dragged would land on it.
    pub fn target(mut self, target: bool) -> Self {
        self.is_target = target;
        self
    }

    pub fn mark(mut self, mark: PlateMark) -> Self {
        self.mark = mark;
        self
    }

    /// How high a card of this width is. The picture is 5 to 8 high.
    pub fn height(width: f32) -> f32 {
        (width * 0.625).round() + Self::NAME
    }

    /// Room for the name below the picture.
    pub const NAME: f32 = space::XS + size::TARGET;

    pub fn show(self, ui: &mut Ui, width: f32) -> Response {
        let c = colors(ui);
        let (_, rect) = ui.allocate_space(vec2(width, Self::height(width)));
        let sense = Sense::click_and_drag();
        // Tab stops at the chosen one. The arrows lead to the others.
        let sense = if self.is_chosen { sense } else { sense - Sense::FOCUSABLE };
        let response = ui.interact(rect, self.id, sense);
        let enabled = ui.is_enabled();
        response.widget_info(|| WidgetInfo::selected(Role::Tab, enabled, self.is_chosen, self.name));
        if let Some(spoken) = self.mark.spoken() {
            ui.ctx().accesskit_node_builder(self.id, |node| node.set_description(spoken));
        }
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let picture = rect.with_max_y(rect.bottom() - Self::NAME).shrink(1.0);
        ui.painter().rect_filled(picture, radius::CARD, c.sunken);
        if let Some(image) = self.image {
            let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            let shape = RectShape::filled(picture, radius::CARD, Color32::WHITE);
            ui.painter().add(shape.with_texture(image, whole));
        } else {
            Icon::Plate.paint(ui.painter(), picture.center(), 22.0, c.ink_3);
        }
        if self.is_target {
            ui.painter().rect_filled(picture, radius::CARD, c.accent_soft.gamma_multiply(0.7));
        }
        if let PlateMark::Busy(part) = self.mark {
            // On a disc of its own, so that it can be read on any picture.
            const RADIUS: f32 = 9.0;
            let (painter, center) = (ui.painter(), picture.center());
            painter.circle(center, RADIUS + space::S, c.panel, Stroke::new(1.0, c.line));
            painter.circle_stroke(center, RADIUS, Stroke::new(3.0, c.line));
            let turn = part.clamp(0.02, 1.0) * std::f32::consts::TAU;
            let along = |i: u8| {
                center + RADIUS * egui::Vec2::angled(turn * f32::from(i) / 48.0 - std::f32::consts::FRAC_PI_2)
            };
            painter.add(egui::Shape::line((0..=48).map(along).collect(), Stroke::new(3.0, c.ink)));
        }
        let stroke = match (self.is_chosen || self.is_target, response.hovered()) {
            (true, _) => Stroke::new(2.0, c.accent),
            (_, true) => Stroke::new(1.0, c.outline),
            _ => Stroke::new(1.0, c.inner_line),
        };
        ui.painter().rect_stroke(picture, radius::CARD, stroke, StrokeKind::Inside);
        focus_ring_with(ui, &response, picture.expand(1.0), radius::CARD + 1);
        let y = rect.bottom() - size::TARGET / 2.0;
        let mark = match self.mark {
            PlateMark::None | PlateMark::Busy(_) => None,
            PlateMark::Done => Some((Icon::Check, c.success)),
            PlateMark::Warning => Some((Icon::TriangleAlert, c.warning)),
            PlateMark::Blocked => Some((Icon::OctagonX, c.danger)),
        };
        let room = if mark.is_some() { size::ICON } else { 0.0 };
        let (style, ink) = if self.is_chosen { (Type::Heading, c.ink) } else { (Type::Small, c.ink_2) };
        let name = elided(ui, self.name, style, ink, width - space::XS - room);
        paint::put(ui.painter(), name, pos2(rect.left(), y), ink);
        if let Some((icon, ink)) = mark {
            icon.paint(ui.painter(), pos2(rect.right() - size::ICON_SMALL / 2.0, y), size::ICON_SMALL, ink);
        }
        response
    }
}
