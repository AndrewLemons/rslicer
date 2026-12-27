//! Lists that go on where they fade out.

use egui::containers::scroll_area::{ScrollAreaOutput, ScrollBarVisibility};
use egui::epaint::Vertex;
use egui::{AsIdSalt, Color32, Mesh, Pos2, Rangef, Rect, Shape, Ui, Vec2, lerp, pos2, vec2};

use super::Backdrop;
use crate::theme::space;

/// The length of a fade.
const FADE: f32 = space::XL;
/// From the bar to the edge that it is at.
pub(crate) const EDGE: f32 = space::XS;

/// What a list lies on, for it to fade into exactly that. A surface tells it to what is in it.
#[derive(Clone, Debug)]
pub(super) struct Ground {
    /// Where that is known beforehand.
    pub rect: Option<Rect>,
    pub radius: f32,
    pub fill: Color32,
    /// What shines through `fill`.
    pub backdrop: Option<Backdrop>,
}

impl Ground {
    pub(super) const TAG: &'static str = "ground";

    fn of(ui: &Ui) -> Self {
        for node in ui.stack().iter() {
            if let Some(ground) = node.tags().get_downcast::<Self>(Self::TAG) {
                return ground.clone();
            }
            if node.frame().fill != Color32::TRANSPARENT {
                break;
            }
        }
        Self { rect: None, radius: 0.0, fill: ui.stack().bg_color(), backdrop: None }
    }

    /// How far it reaches at the height `y`, within its outline and its round corners.
    fn across(&self, y: f32) -> Rangef {
        let Some(rect) = self.rect else { return Rangef::EVERYTHING };
        let (rect, radius) = (rect.shrink(1.0), self.radius - 1.0);
        let up = (rect.top() + radius - y).max(y - rect.bottom() + radius).clamp(0.0, radius);
        rect.x_range().shrink(radius - (radius * radius - up * up).sqrt())
    }
}

/// [`egui::ScrollArea`] in the house style: it fades into what it lies on where there is more, and neither the fade nor the
/// bar gets into the outline and the round corners of a panel.
#[must_use]
pub struct ScrollArea {
    area: egui::ScrollArea,
    most: f32,
}

impl ScrollArea {
    fn new(area: egui::ScrollArea) -> Self {
        Self { area, most: f32::INFINITY }
    }

    pub fn vertical() -> Self {
        Self::new(egui::ScrollArea::vertical())
    }

    pub fn horizontal() -> Self {
        Self::new(egui::ScrollArea::horizontal())
    }

    pub fn both() -> Self {
        Self::new(egui::ScrollArea::both())
    }

    pub fn id_salt(self, salt: impl AsIdSalt) -> Self {
        Self { area: self.area.id_salt(salt), ..self }
    }

    pub fn max_height(self, most: f32) -> Self {
        Self { area: self.area.max_height(most), most }
    }

    pub fn min_scrolled_height(self, least: f32) -> Self {
        Self { area: self.area.min_scrolled_height(least), ..self }
    }

    pub fn auto_shrink(self, shrink: impl Into<egui::Vec2b>) -> Self {
        Self { area: self.area.auto_shrink(shrink), ..self }
    }

    pub fn scroll_bar_visibility(self, visibility: ScrollBarVisibility) -> Self {
        Self { area: self.area.scroll_bar_visibility(visibility), ..self }
    }

    pub fn vertical_scroll_offset(self, offset: f32) -> Self {
        Self { area: self.area.vertical_scroll_offset(offset), ..self }
    }

    pub fn horizontal_scroll_offset(self, offset: f32) -> Self {
        Self { area: self.area.horizontal_scroll_offset(offset), ..self }
    }

    pub fn show<R>(self, ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> ScrollAreaOutput<R> {
        self.faded(ui, |area, ui, place| {
            area.show(ui, |ui| {
                let inner = content(ui);
                *place = Some(ui.painter().add(Shape::Noop));
                inner
            })
        })
    }

    pub fn show_rows<R>(
        self,
        ui: &mut Ui,
        height: f32,
        count: usize,
        content: impl FnOnce(&mut Ui, std::ops::Range<usize>) -> R,
    ) -> ScrollAreaOutput<R> {
        self.faded(ui, |area, ui, place| {
            area.show_rows(ui, height, count, |ui, rows| {
                let inner = content(ui, rows);
                *place = Some(ui.painter().add(Shape::Noop));
                inner
            })
        })
    }

    /// `show` leaves a place for the fades between the content and the bar, which is drawn last.
    fn faded<R>(
        self,
        ui: &mut Ui,
        show: impl FnOnce(egui::ScrollArea, &mut Ui, &mut Option<egui::layers::ShapeIdx>) -> ScrollAreaOutput<R>,
    ) -> ScrollAreaOutput<R> {
        let ground = Ground::of(ui);
        // How large it is, is known afterwards. Last time it was as large as now, or else the bar is right a frame later.
        let id = ui.auto_id_with("size of a list");
        let room = ui.available_rect_before_wrap();
        let size = room.size().min(vec2(f32::INFINITY, self.most));
        let known = ui.data(|d| d.get_temp::<Vec2>(id)).unwrap_or(size);
        let area =
            self.area.scroll_bar_rect(bar_place(Rect::from_min_size(room.min, known.min(size)), &ground));
        let mut place = None;
        let shown = show(area, ui, &mut place);
        if shown.inner_rect.size() != known {
            ui.data_mut(|d| d.insert_temp(id, shown.inner_rect.size()));
        }
        if let Some(place) = place {
            let fades = fades(&ground, shown.inner_rect, shown.content_size, shown.state.clamped_offset());
            ui.painter().set(place, fades);
        }
        shown
    }
}

/// The bar keeps clear of the ends, and of round corners there.
fn bar_place(list: Rect, ground: &Ground) -> Rect {
    let mut place = list.shrink(EDGE);
    if let Some(rect) = ground.rect {
        place = place.intersect(rect.shrink(ground.radius));
    }
    if place.is_positive() { place } else { list }
}

fn fades(ground: &Ground, list: Rect, content: Vec2, offset: Vec2) -> Shape {
    // On the bare scene there is nothing to fade into.
    if ground.fill == Color32::TRANSPARENT {
        return Shape::Noop;
    }
    let after = content - list.size() - offset;
    let list = ground.rect.map_or(list, |rect| list.intersect(rect.shrink(1.0)));
    let mut shapes = Vec::new();
    for (more, from, to) in [
        (offset.y, list.left_top(), vec2(0.0, 1.0)),
        (after.y, list.left_bottom(), vec2(0.0, -1.0)),
        (offset.x, list.left_top(), vec2(1.0, 0.0)),
        (after.x, list.right_top(), vec2(-1.0, 0.0)),
    ] {
        // It comes and goes with the first and last points of the way.
        let strength = (more / FADE).clamp(0.0, 1.0);
        if strength > 0.0 {
            fade(ground, list, from, to, strength, &mut shapes);
        }
    }
    Shape::Vec(shapes)
}

/// Covers one side of `list` with the ground, from `edge` on in direction `inwards`, less and less.
fn fade(ground: &Ground, list: Rect, edge: Pos2, inwards: Vec2, strength: f32, shapes: &mut Vec<Shape>) {
    const STEPS: u32 = 12;
    let backdrop = ground.backdrop.filter(|_| !ground.fill.is_opaque());
    let opacity = f32::from(ground.fill.a()) / 255.0;
    let mut below = backdrop.map(|backdrop| Mesh::with_texture(backdrop.texture));
    let mut above = Mesh::default();
    for step in 0..=STEPS {
        let t = step as f32 / STEPS as f32;
        let at = edge + inwards * (t * FADE);
        let ends = if inwards.x == 0.0 {
            let across = ground.across(at.y).intersection(list.x_range());
            if across.min >= across.max {
                continue;
            }
            [pos2(across.min, at.y), pos2(across.max, at.y)]
        } else {
            [pos2(at.x, list.top()), pos2(at.x, list.bottom())]
        };
        let cover = strength * (1.0 - t);
        // Two layers, one over the other, that together are the ground at this strength.
        let tint = if backdrop.is_some() { cover * opacity } else { cover };
        let blurred = if tint < 1.0 { lerp(0.0..=cover, 1.0 - opacity) / (1.0 - tint) } else { 0.0 };
        let [r, g, b, _] = ground.fill.to_srgba_unmultiplied();
        for pos in ends {
            above.colored_vertex(pos, Color32::from_rgb(r, g, b).gamma_multiply(tint));
            if let (Some(mesh), Some(backdrop)) = (&mut below, backdrop) {
                let uv = backdrop.uv(Rect::from_min_max(pos, pos)).min;
                mesh.vertices.push(Vertex { pos, uv, color: Color32::WHITE.gamma_multiply(blurred) });
            }
        }
    }
    for mut mesh in below.into_iter().chain([above]) {
        for at in (0..(mesh.vertices.len() as u32 / 2).saturating_sub(1)).map(|row| row * 2) {
            mesh.add_triangle(at, at + 1, at + 2);
            mesh.add_triangle(at + 1, at + 2, at + 3);
        }
        shapes.push(Shape::mesh(mesh));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ground(rect: Rect) -> Ground {
        Ground { rect: Some(rect), radius: 12.0, fill: Color32::WHITE, backdrop: None }
    }

    #[test]
    fn neither_fade_nor_bar_gets_into_the_corners_of_a_panel() {
        let panel = Rect::from_min_size(pos2(8.0, 60.0), vec2(300.0, 500.0));
        let ground = ground(panel);
        let list = panel.with_min_y(200.0);
        let bar = bar_place(list, &ground);
        assert_eq!((bar.top(), bar.bottom()), (204.0, 548.0));
        let Shape::Vec(shapes) = fades(&ground, list, vec2(300.0, 1000.0), vec2(0.0, 50.0)) else { panic!() };
        assert_eq!(shapes.len(), 2);
        let corner = panel.shrink(12.0).left_bottom();
        for shape in shapes {
            let Shape::Mesh(mesh) = shape else { panic!() };
            assert!(mesh.is_valid());
            for Vertex { pos, .. } in &mesh.vertices {
                assert!(panel.shrink(0.99).contains(*pos), "{pos:?}");
                let is_in_corner = pos.x < corner.x && pos.y > corner.y;
                assert!(!is_in_corner || (*pos - corner).length() < 11.01, "{pos:?}");
            }
        }
    }

    #[test]
    fn a_list_that_is_shown_whole_does_not_fade() {
        let list = Rect::from_min_size(Pos2::ZERO, vec2(100.0, 100.0));
        let Shape::Vec(shapes) = fades(&ground(list), list, vec2(100.0, 100.0), Vec2::ZERO) else { panic!() };
        assert!(shapes.is_empty());
    }
}
