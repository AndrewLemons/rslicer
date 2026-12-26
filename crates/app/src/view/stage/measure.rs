//! Measuring between features of models, putting faces together, and laying objects on a face.

use std::collections::HashMap;
use std::f64::consts::TAU;
use std::sync::{Arc, OnceLock};

use egui::{Color32, Id, Painter, Pos2, Rect, Shape, Stroke, Ui, vec2};
use glam::{DAffine3, DVec3, Vec3};
use rslicer_mesh::{Feature, Features, Measurement, RestingFace, Span, mate, measure};
use rslicer_model::{InstanceId, PartId, SharedMesh, edit};
use rslicer_ui::theme::{Type, colors};
use rslicer_ui::{Button, Icon, icon_button, label, label_color, switch};

use super::{Pick, matrix};
use crate::state::workspace::Tool;
use crate::view::{Shell, Slot, fitted};

pub(super) const WIDTH: f32 = 252.0;
/// Screen distances at which corners, and edges and circles, attract the pointer.
const CORNER: f32 = 10.0;
const EDGE: f32 = 7.0;
/// Pieces that circles are drawn with.
const PIECES: usize = 64;

/// A feature of a part, in the coordinates of its mesh, so that it stays with the part.
#[derive(Clone, PartialEq)]
pub(super) struct Mark {
    copy: InstanceId,
    part: PartId,
    feature: Feature,
}

#[derive(Default)]
pub(super) struct Ruler {
    pub marks: Vec<Mark>,
    hovered: Option<Mark>,
    /// By version of the mesh. Large ones take a while and are made on a thread.
    features: HashMap<u64, Arc<OnceLock<Features>>>,
    /// Those of the face that the pointer was on last.
    face: Option<((u64, u32), Vec<Feature>)>,
    /// Circles count as their middle.
    is_exact: bool,
    /// The faces to lie on, of the copy placed like this.
    rest: Option<((InstanceId, DAffine3), Vec<RestingFace>)>,
}

impl Ruler {
    fn features(&mut self, ctx: &egui::Context, mesh: &SharedMesh) -> Option<&Features> {
        let slot = self.features.entry(mesh.version()).or_insert_with(|| {
            let slot = Arc::new(OnceLock::new());
            let (mesh, made, ctx) = (mesh.mesh().clone(), slot.clone(), ctx.clone());
            std::thread::spawn(move || {
                _ = made.set(Features::new(mesh));
                ctx.request_repaint();
            });
            slot
        });
        slot.get()
    }

    fn forget(&mut self) {
        *self = Self { is_exact: self.is_exact, ..Self::default() };
    }
}

impl Shell {
    fn mark_placement(&self, mark: &Mark) -> Option<DAffine3> {
        let (object, copy) = self.workspace.document().instance(mark.copy)?;
        let part = object.parts.iter().find(|part| part.id == mark.part)?;
        Some(self.workspace.placement(copy) * part.transform)
    }

    /// Where a feature is in the viewport's world.
    fn placed(&self, mark: &Mark) -> Option<Feature> {
        Some(mark.feature.transformed(&self.mark_placement(mark)?))
    }

    /// The corner, edge or circle that is close on the screen, else the face.
    fn feature_at(&mut self, ctx: &egui::Context, hit: &Pick, pointer: Pos2) -> Option<Mark> {
        let document = self.workspace.document().clone();
        let (object, _) = document.instance(hit.copy)?;
        let part = object.parts.iter().find(|part| part.id == hit.part)?;
        let version = part.mesh.version();
        let ruler = &mut self.viewport.ruler;
        let features = ruler.features(ctx, &part.mesh)?;
        let face = features.face_of(hit.triangle);
        let known = ruler.face.take().filter(|(of, _)| *of == (version, face)).map(|(_, list)| list);
        let list = match known {
            Some(list) => list,
            None => ruler.features(ctx, &part.mesh)?.of_face(face),
        };
        let mark = |feature: Feature| Mark { copy: hit.copy, part: hit.part, feature };
        let whole = mark(list.last()?.clone());
        let place = self.mark_placement(&whole)?;
        let on_screen = |p: DVec3| self.project(place.transform_point3(p).as_vec3());
        let mut corner = (CORNER, None);
        let mut line = (EDGE, None);
        for feature in &list {
            let outline = outline(feature);
            let points: Vec<Option<Pos2>> = outline.iter().map(|p| on_screen(*p)).collect();
            if let Feature::Edge { ends, .. } = feature {
                for (end, at) in ends.iter().zip(&points) {
                    if let Some(distance) = at.map(|at| at.distance(pointer)).filter(|d| *d < corner.0) {
                        corner = (distance, Some(Feature::Point(*end)));
                    }
                }
            }
            for pair in points.windows(2) {
                if let [Some(a), Some(b)] = pair {
                    let distance = from_line(pointer, *a, *b);
                    if distance < line.0 {
                        line = (distance, Some(feature.clone()));
                    }
                }
            }
        }
        self.viewport.ruler.face = Some(((version, face), list));
        Some(corner.1.or(line.1).map_or(whole, mark))
    }

    pub(super) fn measure_click(&mut self, ctx: &egui::Context, hit: Option<&Pick>, pointer: Pos2) {
        let mark = hit.and_then(|hit| self.feature_at(ctx, hit, pointer));
        let marks = &mut self.viewport.ruler.marks;
        match mark {
            None => marks.clear(),
            Some(mark) => {
                if marks.len() >= 2 {
                    marks.clear();
                }
                // Clicking the same thing again takes it back.
                if marks.contains(&mark) { marks.clear() } else { marks.push(mark) }
            }
        }
    }

    /// Draws what is under the pointer and what was chosen.
    pub(super) fn measure_overlay(&mut self, ui: &mut Ui, rect: Rect, is_hovered: bool) {
        if self.workspace.tool != Tool::Measure {
            if !self.viewport.ruler.features.is_empty() {
                self.viewport.ruler.forget();
            }
            return;
        }
        // Parts can go while they are marked.
        let marks = std::mem::take(&mut self.viewport.ruler.marks);
        self.viewport.ruler.marks = marks.into_iter().filter(|mark| self.placed(mark).is_some()).collect();
        let pointer = ui.input(|i| i.pointer.hover_pos()).filter(|_| is_hovered);
        self.viewport.ruler.hovered = pointer.and_then(|at| {
            let hit = self.pick(at)?;
            self.feature_at(&ui.ctx().clone(), &hit, at)
        });
        let c = colors(ui);
        let painter = ui.painter_at(rect);
        if let Some(feature) = self.viewport.ruler.hovered.as_ref().and_then(|mark| self.placed(mark)) {
            self.draw_feature(&painter, &feature, c.changed, c.raised);
        }
        for feature in self.viewport.ruler.marks.iter().filter_map(|mark| self.placed(mark)) {
            self.draw_feature(&painter, &feature, c.accent, c.raised);
        }
        let Some((_, _, result)) = self.measurement() else { return };
        if let Some(Span { from, to }) = result.nearest.or(result.perpendicular)
            && let (Some(a), Some(b)) = (self.project(from.as_vec3()), self.project(to.as_vec3()))
        {
            painter.line_segment([a, b], Stroke::new(4.0, c.raised));
            painter.line_segment([a, b], Stroke::new(2.0, c.accent));
            let text = painter.layout_no_wrap(millimetres(from.distance(to)), Type::Value.font(), c.ink);
            let plate = Rect::from_center_size(a.lerp(b, 0.5), text.size() + vec2(14.0, 6.0));
            painter.rect(plate, 4.0, c.raised, Stroke::new(1.0, c.accent), egui::StrokeKind::Inside);
            painter.galley(plate.min + vec2(7.0, 3.0), text, c.ink);
        }
        if let Some(angle) = result.angle {
            let length = angle.arms.iter().map(|[a, b]| a.distance(*b)).fold(f64::INFINITY, f64::min);
            let radius = (length * 0.4).min(15.0);
            let [u, v] = angle.arms.map(|[a, b]| (b - a).normalize_or_zero());
            // From one arm to the other through the plane of both.
            let side = (v - u * u.dot(v)).normalize_or_zero();
            let arc: Vec<Pos2> = (0..=24)
                .filter_map(|i| {
                    let at = angle.radians * f64::from(i) / 24.0;
                    self.project((angle.apex + (u * at.cos() + side * at.sin()) * radius).as_vec3())
                })
                .collect();
            painter.add(Shape::line(arc, Stroke::new(2.0, c.accent)));
        }
    }

    fn draw_feature(&self, painter: &Painter, feature: &Feature, ink: Color32, halo: Color32) {
        let line = |points: &[DVec3]| {
            let shown: Vec<Pos2> = points.iter().filter_map(|p| self.project(p.as_vec3())).collect();
            painter.add(Shape::line(shown.clone(), Stroke::new(5.0, halo)));
            painter.add(Shape::line(shown, Stroke::new(3.0, ink)));
        };
        match feature {
            Feature::Point(p) => {
                if let Some(p) = self.project(p.as_vec3()) {
                    painter.circle(p, 5.0, halo, Stroke::new(2.5, ink));
                }
            }
            Feature::Face { edges, .. } => {
                for ends in edges.iter() {
                    line(ends);
                }
            }
            feature => line(&outline(feature)),
        }
    }

    /// The two features as they count, and what is between them.
    fn measurement(&self) -> Option<(Feature, Feature, Measurement)> {
        let [a, b] = self.viewport.ruler.marks.as_slice() else { return None };
        let of = |mark: &Mark| {
            let feature = self.placed(mark)?;
            let is_middle = matches!(feature, Feature::Circle { .. }) && !self.viewport.ruler.is_exact;
            Some(if is_middle { Feature::Point(feature.centre()) } else { feature })
        };
        let (a, b) = (of(a)?, of(b)?);
        let result = measure(&a, &b);
        Some((a, b, result))
    }

    pub(super) fn measure_panel(&mut self, ui: &mut Ui, slot: Slot) {
        let marks = self.viewport.ruler.marks.clone();
        let features: Vec<Feature> = marks.iter().filter_map(|mark| self.placed(mark)).collect();
        let result = self.measurement();
        let has_circle = features.iter().any(|f| matches!(f, Feature::Circle { .. }));
        // On another object or part, the first face can be moved to the second.
        let can_mate = match (marks.as_slice(), features.as_slice()) {
            ([m, n], [a, b]) => (m.copy, m.part) != (n.copy, n.part) && mate(a, b).is_some(),
            _ => false,
        };
        let (mut clears, mut joins) = (false, false);
        fitted(ui, Id::unique("measure"), slot, WIDTH, |ui| {
            let c = colors(ui);
            ui.horizontal(|ui| {
                label(ui, "Measure", Type::Strong);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    clears = !marks.is_empty() && icon_button(ui, Icon::X, "Start over").clicked();
                });
            });
            if features.is_empty() {
                label_color(
                    ui,
                    "Click a corner, edge, circle or face, then another one.",
                    Type::Small,
                    c.ink_2,
                );
            }
            for feature in &features {
                let (name, facts) = describe(feature);
                label_color(ui, name, Type::Small, c.accent);
                for (name, value) in facts {
                    fact(ui, name, &value);
                }
            }
            let Some((_, _, result)) = &result else { return };
            rslicer_ui::hairline(ui);
            if let Some(span) = result.nearest {
                fact(ui, "Distance", &millimetres(span.length()));
                let by = (span.to - span.from).abs();
                fact(ui, "X  Y  Z", &format!("{:.2}  {:.2}  {:.2}", by.x, by.y, by.z));
            }
            if let Some(span) = result.perpendicular
                && result.nearest.is_none_or(|nearest| (nearest.length() - span.length()).abs() > 5e-3)
            {
                fact(ui, "Straight across", &millimetres(span.length()));
            }
            if let Some(angle) = result.angle {
                fact(ui, "Angle", &format!("{:.2}°", angle.radians.to_degrees()));
            }
            if has_circle {
                ui.horizontal(|ui| {
                    let mut middle = !self.viewport.ruler.is_exact;
                    switch(ui, &mut middle, "Measure from the middle of circles");
                    self.viewport.ruler.is_exact = !middle;
                    label(ui, "From the middle", Type::Body);
                });
            }
            if can_mate {
                let button = Button::new("Put the faces together").min_width(ui.available_width());
                let about = "Moves and turns the first until the faces touch, middle on middle";
                joins = ui.add(button).on_hover_text(about).clicked();
            }
        });
        if joins && let ([mark, _], [a, b]) = (marks.as_slice(), features.as_slice()) {
            let is_one = marks[0].copy == marks[1].copy;
            self.workspace.mate(mark.copy, is_one.then_some(mark.part), a, b);
        }
        if clears || joins {
            self.viewport.ruler.marks.clear();
        }
    }

    // ---- Lay flat ----

    /// Shows the faces that an object can lie on, for the selected one or the one under the pointer.
    // Orca: GLGizmoFlatten.cpp::GLGizmoFlatten::on_render
    pub(super) fn rest_overlay(&mut self, ui: &mut Ui, rect: Rect, is_hovered: bool) {
        if self.workspace.tool != Tool::PlaceOnFace {
            self.viewport.ruler.rest = None;
            return;
        }
        let pointer = ui.input(|i| i.pointer.hover_pos()).filter(|_| is_hovered);
        let hit = pointer.and_then(|at| self.pick(at));
        let selected = self.workspace.selection.copies.iter().next().copied();
        let Some(id) = hit.as_ref().map(|hit| hit.copy).or(selected) else { return };
        let document = self.workspace.document().clone();
        let Some((object, copy)) = document.instance(id) else { return };
        let key = (id, copy.transform);
        if self.viewport.ruler.rest.as_ref().is_none_or(|(of, _)| *of != key) {
            self.viewport.ruler.rest = Some((key, edit::faces(object, &copy.transform)));
        }
        let place = matrix(&self.workspace.placement(copy));
        let turn = place.inverse().transpose();
        let hovered = pointer.and_then(|at| self.rest_at(at)).map(|(_, normal)| normal);
        let c = colors(ui);
        let painter = ui.painter_at(rect);
        let faces = self.viewport.ruler.rest.iter().flat_map(|(_, faces)| faces);
        for face in faces {
            let centre = place.transform_point3(face.centre.as_vec3());
            let Some(at) = self.project(centre) else { continue };
            let towards = self.viewport.view.ray(rect, at).direction;
            if turn.transform_vector3(face.normal.as_vec3()).dot(towards) >= 0.0 {
                continue;
            }
            // A little smaller, so that neighbours can be told apart.
            let shrunk = |p: &DVec3| place.transform_point3(p.lerp(face.centre, 0.06).as_vec3());
            let outline: Vec<Pos2> = face.outline.iter().filter_map(|p| self.project(shrunk(p))).collect();
            let outline = blunt(&outline);
            if outline.len() < 3 {
                continue;
            }
            let is_on = hovered == Some(face.normal);
            let ink = if is_on { c.accent } else { c.ink_2 };
            let fill = ink.gamma_multiply(if is_on { 0.55 } else { 0.16 });
            painter.add(Shape::convex_polygon(outline, fill, Stroke::new(1.5, ink)));
        }
    }

    /// The face to lie on under the pointer, also where the hull spans a hollow. Its normal is the object's.
    fn rest_at(&self, pointer: Pos2) -> Option<(InstanceId, DVec3)> {
        let ((id, _), faces) = self.viewport.ruler.rest.as_ref()?;
        let (_, copy) = self.workspace.document().instance(*id)?;
        let place = self.workspace.placement(copy);
        let ray = self.viewport.view.ray(self.viewport.rect, pointer);
        let back = place.inverse();
        let (origin, direction) =
            (back.transform_point3(ray.origin.as_dvec3()), back.transform_vector3(ray.direction.as_dvec3()));
        let hits = faces.iter().filter_map(|face| {
            let slope = face.normal.dot(direction);
            if slope >= -1e-9 {
                return None;
            }
            let at = origin + direction * ((face.centre - origin).dot(face.normal) / slope);
            let n = face.outline.len();
            let is_inside = (0..n).all(|i| {
                let (a, b) = (face.outline[i], face.outline[(i + 1) % n]);
                (b - a).cross(at - a).dot(face.normal) >= 0.0
            });
            is_inside.then_some((*id, face.normal))
        });
        hits.into_iter().next()
    }

    /// Lays an object down. Returns false if there was nothing to click.
    pub(super) fn rest_click(&mut self, hit: Option<&Pick>, pointer: Pos2) -> bool {
        let chosen = self.rest_at(pointer).or_else(|| {
            // Curved places have no face of their own: what was clicked goes down.
            let hit = hit?;
            let (_, copy) = self.workspace.document().instance(hit.copy)?;
            let normal = matrix(&copy.transform).transpose().transform_vector3(hit.normal);
            Some((hit.copy, normal.as_dvec3().normalize_or(DVec3::NEG_Z)))
        });
        let Some((copy, normal)) = chosen else { return false };
        self.workspace.place_on_face(copy, normal);
        true
    }
}

/// An outline without corners that are too sharp to draw: at the tip of a sliver the painter goes on along the edges for as
/// long as they are close to each other, which can be right across the window.
fn blunt(outline: &[Pos2]) -> Vec<Pos2> {
    /// Points that are closer together, in points of the screen, do not say which way the line goes.
    const CLOSE: f32 = 2.5;
    let mut points: Vec<Pos2> = Vec::with_capacity(outline.len());
    for &point in outline {
        if points.last().is_none_or(|last| last.distance(point) >= CLOSE) {
            points.push(point);
        }
    }
    while points.len() > 1 && points[0].distance(points[points.len() - 1]) < CLOSE {
        points.pop();
    }
    let count = points.len();
    if count < 3 {
        return points;
    }
    let mut blunt = Vec::with_capacity(count + 2);
    for (i, &point) in points.iter().enumerate() {
        let back = (points[(i + count - 1) % count] - point).normalized();
        let on = (points[(i + 1) % count] - point).normalized();
        // Less than 60 degrees between the edges.
        if back.dot(on) > 0.5 {
            blunt.extend([point + back, point + on]);
        } else {
            blunt.push(point);
        }
    }
    blunt
}

/// The line that shows a feature. Nothing for faces and points.
fn outline(feature: &Feature) -> Vec<DVec3> {
    match *feature {
        Feature::Edge { ends, .. } => ends.to_vec(),
        Feature::Circle { centre, normal, radius } => {
            let x = normal.any_orthonormal_vector();
            let y = normal.cross(x);
            let at = |i: usize| i as f64 * TAU / PIECES as f64;
            (0..=PIECES).map(|i| centre + (x * at(i).cos() + y * at(i).sin()) * radius).collect()
        }
        Feature::Point(_) | Feature::Face { .. } => Vec::new(),
    }
}

fn from_line(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let along = b - a;
    let t = ((p - a).dot(along) / along.length_sq().max(1e-6)).clamp(0.0, 1.0);
    p.distance(a + along * t)
}

fn millimetres(length: f64) -> String {
    format!("{length:.2} mm")
}

fn describe(feature: &Feature) -> (&'static str, Vec<(&'static str, String)>) {
    let at = |p: DVec3| {
        let p: Vec3 = p.as_vec3();
        format!("{:.2}  {:.2}  {:.2}", p.x, p.y, p.z)
    };
    match feature {
        Feature::Point(p) => ("Corner", vec![("X  Y  Z", at(*p))]),
        Feature::Edge { ends, .. } => ("Edge", vec![("Length", millimetres(ends[0].distance(ends[1])))]),
        Feature::Circle { radius, .. } => ("Circle", vec![("Diameter", millimetres(radius * 2.0))]),
        Feature::Face { normal, .. } => {
            let tilt = normal.z.clamp(-1.0, 1.0).acos().to_degrees();
            // As people speak of slopes: a floor has 0°, a wall 90°.
            ("Face", vec![("Slope", format!("{:.1}°", tilt.min(180.0 - tilt)))])
        }
    }
}

fn fact(ui: &mut Ui, name: &str, value: &str) {
    ui.horizontal(|ui| {
        label(ui, name, Type::Body);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            label(ui, value, Type::Value);
        });
    });
}

#[cfg(test)]
mod tests {
    use egui::pos2;

    use super::*;

    #[test]
    fn slivers_stay_where_they_are() {
        let slivers = [
            vec![pos2(100.0, 100.0), pos2(140.0, 100.1), pos2(100.0, 100.2)],
            vec![
                pos2(100.0, 100.0),
                pos2(100.01, 100.0),
                pos2(130.0, 101.0),
                pos2(130.0, 101.02),
                pos2(110.0, 100.4),
            ],
            vec![pos2(100.0, 100.0), pos2(400.0, 101.5), pos2(100.0, 103.0)],
            vec![pos2(100.0, 100.0), pos2(120.0, 100.0), pos2(120.0, 120.0), pos2(100.0, 120.0)],
        ];
        for outline in slivers {
            let points = blunt(&outline);
            if points.len() < 3 {
                continue;
            }
            let seen = egui::Rect::from_points(&outline).expand(4.0);
            let shape =
                Shape::convex_polygon(points, egui::Color32::RED, Stroke::new(1.5, egui::Color32::RED));
            let mut tessellator = egui::epaint::Tessellator::new(1.0, Default::default(), [1, 1], Vec::new());
            let mut mesh = egui::Mesh::default();
            tessellator.tessellate_shape(shape, &mut mesh);
            for vertex in mesh.vertices {
                assert!(seen.contains(vertex.pos), "{:?} of {outline:?}", vertex.pos);
            }
        }
    }
}
