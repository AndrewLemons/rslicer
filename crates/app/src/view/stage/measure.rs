//! Measuring between features of models, and laying objects on a face: what lights up, and what a click picks.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, Ui, vec2};
use glam::{DAffine3, DVec3, Vec2};
use rslicer_mesh::{Feature, Features, RestingFace, Span};
use rslicer_model::{InstanceId, SharedMesh, edit};
use rslicer_ui::theme::{Type, colors, radius, space};
use rslicer_ui::{Icon, icon_button, label, label_color};

use super::strip::{Item, Strip};
use super::tools::{plain, told};
use super::{Pick, matrix};
use crate::state::hints::Hint;
use crate::state::measuring::{Marked, corner, face_under, meant, outline};
use crate::state::units::millimeters;
use crate::state::workspace::Tool;
use crate::view::Shell;

/// What is known about the meshes under the pointer.
#[derive(Default)]
pub(super) struct Probe {
    /// By version of the mesh. Large ones take a while and are made on a thread.
    features: HashMap<u64, Arc<OnceLock<Features>>>,
    /// Those of the face that the pointer was on last.
    face: Option<((u64, u32), Vec<Feature>)>,
    /// The faces to lie on, of the copy placed like this.
    rest: Option<((InstanceId, DAffine3), Vec<RestingFace>)>,
}

impl Probe {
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
}

impl Shell {
    /// The corner, edge or circle that is close on the screen, else the face.
    fn feature_at(&mut self, ctx: &egui::Context, hit: &Pick, pointer: Pos2) -> Option<Marked> {
        let document = self.workspace.document().clone();
        let (object, _) = document.instance(hit.copy)?;
        let part = object.parts.iter().find(|part| part.id == hit.part)?;
        let version = part.mesh.version();
        let probe = &mut self.viewport.probe;
        let features = probe.features(ctx, &part.mesh)?;
        let face = features.face_of(hit.triangle);
        let known = probe.face.take().filter(|(of, _)| *of == (version, face)).map(|(_, list)| list);
        let list = match known {
            Some(list) => list,
            None => probe.features(ctx, &part.mesh)?.of_face(face),
        };
        let mark = |feature: Feature| Marked { copy: hit.copy, part: hit.part, feature };
        let place = self.workspace.mark_placement(&mark(list.last()?.clone()))?;
        let on_screen =
            |p: DVec3| self.project(place.transform_point3(p).as_vec3()).map(|p| Vec2::new(p.x, p.y));
        let at = Vec2::new(pointer.x, pointer.y);
        let feature = corner(&list, at, on_screen).or_else(|| meant(&list, at, on_screen).cloned());
        self.viewport.probe.face = Some(((version, face), list));
        feature.map(mark)
    }

    pub(super) fn measure_click(&mut self, ctx: &egui::Context, hit: Option<&Pick>, pointer: Pos2) {
        let mark = hit.and_then(|hit| self.feature_at(ctx, hit, pointer));
        self.workspace.mark(mark);
    }

    /// Draws what is under the pointer and what was chosen.
    pub(super) fn measure_overlay(&mut self, ui: &mut Ui, rect: Rect, is_hovered: bool) {
        if self.workspace.tool != Tool::Measure {
            self.viewport.probe.features.clear();
            self.viewport.probe.face = None;
            return;
        }
        let pointer = ui.input(|i| i.pointer.hover_pos()).filter(|_| is_hovered);
        let hovered = pointer.and_then(|at| {
            let hit = self.pick(at)?;
            self.feature_at(&ui.ctx().clone(), &hit, at)
        });
        let w = &self.workspace;
        let c = colors(ui);
        let painter = ui.painter_at(rect);
        if let Some(feature) = hovered.as_ref().and_then(|mark| w.placed_mark(mark)) {
            self.draw_feature(&painter, &feature, c.ink, c.raised);
        }
        for feature in w.marks().iter().filter_map(|mark| w.placed_mark(mark)) {
            self.draw_feature(&painter, &feature, c.accent, c.raised);
        }
        let Some(result) = w.measurement() else { return };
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
            painter.add(Shape::line(arc, Stroke::new(1.5, c.accent)));
        }
        if let Some(Span { from, to }) = result.nearest.or(result.perpendicular)
            && let (Some(a), Some(b)) = (self.project(from.as_vec3()), self.project(to.as_vec3()))
        {
            // The ends can be in the air, in the plane of a face or in the middle of a circle.
            for (end, mark) in [a, b].into_iter().zip(w.marks()) {
                let points = w.placed_mark(mark).map(|feature| corners(&feature)).unwrap_or_default();
                let points = points.iter().filter_map(|p| self.project(p.as_vec3()));
                let near = points.min_by(|p, q| p.distance(end).total_cmp(&q.distance(end)));
                if let Some(near) = near.filter(|near| near.distance(end) > space::S) {
                    painter.add(Shape::dashed_line(&[end, near], Stroke::new(1.0, c.accent), 4.0, 3.0));
                }
            }
            let along = (b - a).normalized();
            let across = if along == egui::Vec2::ZERO { vec2(1.0, 0.0) } else { along.rot90() };
            if a.distance(b) < 2.0 * space::S {
                // Too short for a line with two ends: that would be a blot.
                painter.circle(a.lerp(b, 0.5), space::XS, c.raised, Stroke::new(1.5, c.accent));
            } else {
                let mut parts = vec![[a, b]];
                parts.extend([a, b].map(|end| [end - across * 5.0, end + across * 5.0]));
                for (width, ink) in [(3.5, c.raised), (1.5, c.accent)] {
                    parts.iter().for_each(|part| _ = painter.line_segment(*part, Stroke::new(width, ink)));
                }
            }
            let text = painter.layout_no_wrap(millimeters(from.distance(to)), Type::Value.font(), c.ink);
            let size = text.size() + 2.0 * vec2(space::M, space::XS);
            // Beside the middle, on the side with more room, so that it hides neither the line nor what it measures.
            let middle = a.lerp(b, 0.5);
            let reach = (across.x.abs() * size.x + across.y.abs() * size.y) / 2.0 + space::M;
            let side = if (rect.center() - middle).dot(across) < 0.0 { -across } else { across };
            let plate = Rect::from_center_size(middle + side * reach, size);
            painter.add(c.resting.as_shape(plate, radius::CONTROL));
            let rim = Stroke::new(1.0, c.accent);
            painter.rect(plate, radius::CONTROL, c.raised, rim, egui::StrokeKind::Inside);
            painter.galley(plate.min + vec2(space::M, space::XS), text, c.ink);
        }
    }

    fn draw_feature(&self, painter: &Painter, feature: &Feature, ink: Color32, halo: Color32) {
        let line = |points: &[DVec3]| {
            let shown: Vec<Pos2> = points.iter().filter_map(|p| self.project(p.as_vec3())).collect();
            painter.add(Shape::line(shown.clone(), Stroke::new(4.5, halo)));
            painter.add(Shape::line(shown, Stroke::new(2.5, ink)));
        };
        match feature {
            Feature::Point(p) => {
                if let Some(p) = self.project(p.as_vec3()) {
                    painter.circle(p, 5.0, halo, Stroke::new(2.5, ink));
                }
            }
            Feature::Face { edges, .. } => edges.iter().for_each(|ends| line(ends)),
            feature => line(&outline(feature)),
        }
    }

    pub(super) fn measure_strip(&self, hint: Hint) -> Strip {
        let readings = self.workspace.readings();
        if readings.picked.is_empty() {
            return plain("measure", hint);
        }
        let mut options = Vec::new();
        // What was picked matters until there is something between two of them.
        let picked = readings.picked.into_iter().zip(["first", "second"]);
        let picked: Vec<Item> = picked.map(|(text, key)| told(key, vec![(Type::Value, text)])).collect();
        const KEYS: [&str; 6] = ["result 1", "result 2", "result 3", "result 4", "result 5", "result 6"];
        for ((name, value), key) in readings.between.into_iter().zip(KEYS) {
            options.push(Item::new(key, move |_, ui, _| {
                label_color(ui, name, Type::Body, colors(ui).ink_2);
                label(ui, &value, Type::ValueStrong);
            }));
        }
        if readings.can_join {
            let about = "Moves and turns the first until the faces touch, middle on middle";
            options.push(Item::button("join", "Put together", Icon::Merge, about, |shell| {
                shell.workspace.join_marked();
            }));
        }
        if let Some(is_on) = readings.from_middle {
            options.push(Item::switch("middle", "From the middle of circles", is_on, |shell, is_on| {
                shell.workspace.measure_from_middle(is_on);
            }));
        }
        options.extend(picked);
        let clear = Item::new("clear", |shell, ui, _| {
            if icon_button(ui, Icon::RotateCcw, "Start over").clicked() {
                shell.workspace.mark(None);
            }
        });
        Strip { id: "measure", hint, options, more: Vec::new(), actions: vec![clear] }
    }

    // ---- Lay flat ----

    /// Shows the faces that an object can lie on, for the selected one or the one under the pointer.
    // Orca: GLGizmoFlatten.cpp::GLGizmoFlatten::on_render
    pub(super) fn rest_overlay(&mut self, ui: &mut Ui, rect: Rect, is_hovered: bool) {
        if self.workspace.tool != Tool::PlaceOnFace {
            self.viewport.probe.rest = None;
            return;
        }
        let pointer = ui.input(|i| i.pointer.hover_pos()).filter(|_| is_hovered);
        let hit = pointer.and_then(|at| self.pick(at));
        let selected = self.workspace.selection.copies.iter().next().copied();
        let Some(id) = hit.as_ref().map(|hit| hit.copy).or(selected) else { return };
        let document = self.workspace.document().clone();
        let Some((object, copy)) = document.instance(id) else { return };
        let key = (id, copy.transform);
        if self.viewport.probe.rest.as_ref().is_none_or(|(of, _)| *of != key) {
            self.viewport.probe.rest = Some((key, edit::faces(object, &copy.transform)));
        }
        let place = matrix(&self.workspace.placement(copy));
        let turn = place.inverse().transpose();
        let hovered = pointer.and_then(|at| self.rest_at(at)).map(|(_, normal)| normal);
        let c = colors(ui);
        let painter = ui.painter_at(rect);
        let faces = self.viewport.probe.rest.iter().flat_map(|(_, faces)| faces);
        for face in faces {
            let center = place.transform_point3(face.centre.as_vec3());
            let Some(at) = self.project(center) else { continue };
            let towards = self.viewport.view.ray(rect, at).direction;
            if turn.transform_vector3(face.normal.as_vec3()).dot(towards) >= 0.0 {
                continue;
            }
            // A little smaller, so that neighbors can be told apart.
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

    /// The face to lie on under the pointer. Its normal is the object's.
    fn rest_at(&self, pointer: Pos2) -> Option<(InstanceId, DVec3)> {
        let ((id, _), faces) = self.viewport.probe.rest.as_ref()?;
        let (_, copy) = self.workspace.document().instance(*id)?;
        let back = self.workspace.placement(copy).inverse();
        let ray = self.viewport.view.ray(self.viewport.rect, pointer);
        let (origin, direction) =
            (back.transform_point3(ray.origin.as_dvec3()), back.transform_vector3(ray.direction.as_dvec3()));
        Some((*id, face_under(faces, origin, direction)?))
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

/// Points on a feature, close enough together for a line to end at one of them.
fn corners(feature: &Feature) -> Vec<DVec3> {
    match feature {
        Feature::Point(at) => vec![*at],
        Feature::Face { edges, .. } => {
            edges.iter().flat_map(|[a, b]| (0..=8).map(|i| a.lerp(*b, f64::from(i) / 8.0))).collect()
        }
        feature => {
            let mut points = outline(feature);
            points.push(feature.centre());
            points
        }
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
