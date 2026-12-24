//! Transform handles, drawn with egui on top of the viewport so they stay crisp and a constant size.

use std::f32::consts::{PI, TAU};

use egui::{Align2, Color32, CursorIcon, FontId, Id, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2};
use glam::{Quat, Vec2, Vec3};

use crate::{Camera, Ray};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GizmoMode {
    Move,
    Rotate,
    Scale,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Axis {
    X,
    Y,
    Z,
    /// The plate for moving, all axes for scaling.
    Free,
}

impl Axis {
    pub fn vector(self) -> Vec3 {
        match self {
            Axis::X => Vec3::X,
            Axis::Y => Vec3::Y,
            Axis::Z => Vec3::Z,
            Axis::Free => Vec3::ONE,
        }
    }
}

/// The change since the drag began.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum GizmoDrag {
    Translate(Vec3),
    /// Axis and angle in radians.
    Rotate(Vec3, f32),
    /// Factors per axis.
    Scale(Vec3),
}

pub struct GizmoStyle {
    pub axes: [Color32; 3],
    pub ink: Color32,
    pub plate: Color32,
    pub highlight: Color32,
    pub font: FontId,
}

/// Handles around `center`.
pub struct Gizmo<'a> {
    pub mode: GizmoMode,
    pub center: Vec3,
    /// Half the size of the selection; scaling handles sit on its edges.
    pub half_size: Vec3,
    pub camera: &'a Camera,
    pub style: &'a GizmoStyle,
}

#[derive(Clone, Copy)]
struct Grab {
    axis: Axis,
    /// Distance along the axis, angle, or (for `Free`) plane position when the drag began.
    from: Vec3,
    center: Vec3,
    half_size: Vec3,
}

pub struct GizmoResponse {
    /// Set on every frame of a drag, measured from its start.
    pub drag: Option<GizmoDrag>,
    pub started: bool,
    pub finished: bool,
    pub hovered: bool,
}

const LENGTH: f32 = 78.0;
const RING: f32 = 72.0;
const SNAP_MM: f32 = 1.0;
const SNAP_ANGLE: f32 = PI / 12.0;
const SNAP_SCALE: f32 = 0.05;

impl Gizmo<'_> {
    fn project(&self, rect: Rect, p: Vec3) -> Option<Pos2> {
        let v = self.camera.project(p, Vec2::new(rect.width(), rect.height()))?;
        Some(pos2(rect.left() + v.x, rect.top() + v.y))
    }

    fn ray(&self, rect: Rect, at: Pos2) -> Ray {
        self.camera
            .ray(Vec2::new(at.x - rect.left(), at.y - rect.top()), Vec2::new(rect.width(), rect.height()))
    }

    /// Draws the handles and handles dragging. Holding Shift snaps.
    pub fn show(&self, ui: &mut Ui, id: Id, rect: Rect) -> GizmoResponse {
        let grab: Option<Grab> = ui.data(|d| d.get_temp(id));
        let mm = self.camera.mm_per_point(self.center, rect.height());
        let pointer = ui.input(|i| i.pointer.latest_pos());
        let over_viewport =
            pointer.is_some_and(|p| rect.contains(p) && ui.ctx().layer_id_at(p) == Some(ui.layer_id()));
        let hot = grab
            .map(|g| g.axis)
            .or_else(|| pointer.filter(|_| over_viewport).and_then(|p| self.pick(rect, p, mm)));

        let mut result =
            GizmoResponse { drag: None, started: false, finished: false, hovered: hot.is_some() };
        if let (Some(axis), Some(pointer)) = (hot, pointer) {
            // Only claims the pointer while over a handle, so the rest of the viewport keeps its own drags.
            let response = ui.interact(
                Rect::from_center_size(pointer, egui::vec2(8.0, 8.0)),
                id,
                Sense::drag() - Sense::FOCUSABLE,
            );
            ui.ctx().set_cursor_icon(if grab.is_some() { CursorIcon::Grabbing } else { CursorIcon::Grab });
            if response.drag_started() {
                let at = ui.input(|i| i.pointer.press_origin()).unwrap_or(pointer);
                if let Some(from) = self.measure(&self.ray(rect, at), axis, self.center) {
                    let grab = Grab { axis, from, center: self.center, half_size: self.half_size };
                    ui.data_mut(|d| d.insert_temp(id, grab));
                    result.started = true;
                }
            } else if let Some(grab) = grab {
                if response.dragged() || response.drag_stopped() {
                    let snap = ui.input(|i| i.modifiers.shift);
                    let to = self.measure(&self.ray(rect, pointer), axis, grab.center);
                    result.drag = to.map(|to| self.delta(&grab, to, snap));
                }
                if !response.dragged() {
                    ui.data_mut(|d| d.remove::<Grab>(id));
                    result.finished = true;
                }
            }
        }
        self.paint(ui, rect, mm, hot, result.drag, grab.as_ref());
        result
    }

    /// Where `ray` meets the handle's line or plane, in coordinates suited to `delta`.
    fn measure(&self, ray: &Ray, axis: Axis, center: Vec3) -> Option<Vec3> {
        match (self.mode, axis) {
            (GizmoMode::Rotate, _) => ray.plane(center, axis.vector()).map(|p| p - center),
            (GizmoMode::Move, Axis::Free) => ray.plane(center, Vec3::Z).map(|p| p - center),
            (GizmoMode::Scale, Axis::Free) => ray.plane(center, self.camera.backward()).map(|p| p - center),
            _ => {
                // Slide in the plane that contains the axis and faces the viewer best.
                let direction = axis.vector();
                let normal = direction.cross(self.camera.backward().cross(direction)).normalize_or_zero();
                ray.plane(center, normal).map(|p| direction * (p - center).dot(direction))
            }
        }
    }

    fn delta(&self, grab: &Grab, to: Vec3, snap: bool) -> GizmoDrag {
        let round = |v: f32, step: f32| if snap { (v / step).round() * step } else { v };
        match (self.mode, grab.axis) {
            (GizmoMode::Move, _) => GizmoDrag::Translate((to - grab.from).map(|v| round(v, SNAP_MM))),
            (GizmoMode::Rotate, axis) => {
                let v = axis.vector();
                let angle = grab.from.cross(to).dot(v).atan2(grab.from.dot(to));
                GizmoDrag::Rotate(v, round(angle, SNAP_ANGLE))
            }
            (GizmoMode::Scale, Axis::Free) => {
                let factor = (to.length() / grab.from.length().max(1e-3)).clamp(0.01, 100.0);
                GizmoDrag::Scale(Vec3::splat(round(factor, SNAP_SCALE).max(0.01)))
            }
            (GizmoMode::Scale, axis) => {
                let v = axis.vector();
                let half = grab.half_size.dot(v).max(0.01);
                let factor = (1.0 + (to - grab.from).dot(v) / half).clamp(0.01, 100.0);
                GizmoDrag::Scale(Vec3::ONE + v * (round(factor, SNAP_SCALE).max(0.01) - 1.0))
            }
        }
    }

    fn handle(&self, axis: Axis, mm: f32) -> Vec3 {
        let v = axis.vector();
        // Handles clear the object but never leave it far behind.
        let reach =
            (LENGTH * mm).max(if self.mode == GizmoMode::Scale { self.half_size.dot(v) } else { 0.0 });
        self.center + v * reach
    }

    fn ring(&self, rect: Rect, axis: Axis, mm: f32) -> Vec<Option<Pos2>> {
        let v = axis.vector();
        let start = v.any_orthonormal_vector() * RING * mm;
        (0..=72)
            .map(|i| {
                self.project(rect, self.center + Quat::from_axis_angle(v, i as f32 / 72.0 * TAU) * start)
            })
            .collect()
    }

    fn pick(&self, rect: Rect, at: Pos2, mm: f32) -> Option<Axis> {
        let distance = |axis: Axis| -> f32 {
            match (self.mode, axis) {
                (GizmoMode::Rotate, Axis::Free) => f32::INFINITY,
                (GizmoMode::Rotate, _) => self
                    .ring(rect, axis, mm)
                    .windows(2)
                    .filter_map(|w| Some(to_segment(at, w[0]?, w[1]?)))
                    .fold(f32::INFINITY, f32::min),
                (_, Axis::Free) => {
                    self.project(rect, self.center).map_or(f32::INFINITY, |c| (c.distance(at) - 6.0).max(0.0))
                }
                _ => match (self.project(rect, self.center), self.project(rect, self.handle(axis, mm))) {
                    // The inner third belongs to the free handle.
                    (Some(a), Some(b)) if a.distance(b) > 14.0 => to_segment(at, a.lerp(b, 0.3), b),
                    _ => f32::INFINITY,
                },
            }
        };
        [Axis::Free, Axis::X, Axis::Y, Axis::Z]
            .into_iter()
            .map(|axis| (distance(axis), axis))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .filter(|(d, _)| *d < 8.0)
            .map(|(_, axis)| axis)
    }

    fn paint(
        &self,
        ui: &Ui,
        rect: Rect,
        mm: f32,
        hot: Option<Axis>,
        drag: Option<GizmoDrag>,
        grab: Option<&Grab>,
    ) {
        let painter = ui.painter_at(rect);
        let color = |axis: Axis| match axis {
            _ if hot == Some(axis) => self.style.highlight,
            Axis::X => self.style.axes[0],
            Axis::Y => self.style.axes[1],
            Axis::Z => self.style.axes[2],
            Axis::Free => self.style.ink,
        };
        let width = |axis: Axis| if hot == Some(axis) { 4.0 } else { 2.5 };
        let Some(center) = self.project(rect, self.center) else { return };
        for (axis, name) in [(Axis::X, "X"), (Axis::Y, "Y"), (Axis::Z, "Z")] {
            // While dragging, only the active handle stays.
            if grab.is_some_and(|g| g.axis != axis && g.axis != Axis::Free) {
                continue;
            }
            let ink = color(axis);
            if self.mode == GizmoMode::Rotate {
                let points: Vec<Pos2> = self.ring(rect, axis, mm).into_iter().flatten().collect();
                painter.add(Shape::line(points, Stroke::new(width(axis), ink)));
                continue;
            }
            let Some(tip) = self.project(rect, self.handle(axis, mm)) else { continue };
            let along = tip - center;
            if along.length() < 14.0 {
                continue;
            }
            let direction = along.normalized();
            painter.line_segment([center + direction * 9.0, tip], Stroke::new(width(axis), ink));
            if self.mode == GizmoMode::Move {
                let side = direction.rot90() * 6.0;
                let points = vec![tip + direction * 13.0, tip + side, tip - side];
                painter.add(Shape::convex_polygon(points, ink, Stroke::NONE));
            } else {
                painter.rect_filled(Rect::from_center_size(tip, egui::vec2(12.0, 12.0)), 2.0, ink);
            }
            let label = tip + direction * 24.0;
            painter.circle_filled(label, 8.5, self.style.plate);
            painter.text(label, Align2::CENTER_CENTER, name, self.style.font.clone(), self.style.ink);
        }
        if self.mode != GizmoMode::Rotate {
            painter.circle(center, 6.0, self.style.plate, Stroke::new(2.5, color(Axis::Free)));
        }
        if let Some(drag) = drag {
            let text = match drag {
                GizmoDrag::Translate(d) => {
                    let parts =
                        [("X", d.x), ("Y", d.y), ("Z", d.z)].into_iter().filter(|(_, v)| v.abs() > 0.005);
                    parts.map(|(n, v)| format!("{n} {v:+.2}")).collect::<Vec<_>>().join("  ") + " mm"
                }
                GizmoDrag::Rotate(_, angle) => format!("{:+.1}°", angle.to_degrees()),
                GizmoDrag::Scale(s) if s.x == s.y && s.y == s.z => format!("{:.0}%", s.x * 100.0),
                GizmoDrag::Scale(s) => {
                    format!("{:.0} × {:.0} × {:.0}%", s.x * 100.0, s.y * 100.0, s.z * 100.0)
                }
            };
            let galley = painter.layout_no_wrap(text, self.style.font.clone(), self.style.ink);
            let plate =
                Rect::from_center_size(center + egui::vec2(0.0, 30.0), galley.size() + egui::vec2(14.0, 8.0));
            painter.rect_filled(plate, 4.0, self.style.plate);
            painter.galley(plate.center() - galley.size() / 2.0, galley, self.style.ink);
        }
    }
}

fn to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gizmo<'a>(mode: GizmoMode, camera: &'a Camera, style: &'a GizmoStyle) -> Gizmo<'a> {
        Gizmo { mode, center: Vec3::new(10.0, 5.0, 8.0), half_size: Vec3::splat(20.0), camera, style }
    }

    fn style() -> GizmoStyle {
        let c = Color32::WHITE;
        GizmoStyle { axes: [c; 3], ink: c, plate: c, highlight: c, font: FontId::default() }
    }

    fn dragged(mode: GizmoMode, axis: Axis, world_from: Vec3, world_to: Vec3, snap: bool) -> GizmoDrag {
        let camera = Camera { target: Vec3::ZERO, ..Camera::default() };
        let style = style();
        let g = gizmo(mode, &camera, &style);
        let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(900.0, 700.0));
        let measure = |p| g.measure(&g.ray(rect, g.project(rect, p).unwrap()), axis, g.center).unwrap();
        let grab = Grab { axis, from: measure(world_from), center: g.center, half_size: g.half_size };
        g.delta(&grab, measure(world_to), snap)
    }

    #[test]
    fn moves_follow_the_pointer_along_the_axis() {
        let c = Vec3::new(10.0, 5.0, 8.0);
        for (axis, v) in [(Axis::X, Vec3::X), (Axis::Y, Vec3::Y), (Axis::Z, Vec3::Z)] {
            let GizmoDrag::Translate(d) = dragged(GizmoMode::Move, axis, c + v * 20.0, c + v * 47.3, false)
            else {
                panic!()
            };
            assert!(d.distance(v * 27.3) < 0.05, "{axis:?}: {d}");
            let GizmoDrag::Translate(d) = dragged(GizmoMode::Move, axis, c + v * 20.0, c + v * 47.3, true)
            else {
                panic!()
            };
            assert_eq!(d, v * 27.0);
        }
    }

    #[test]
    fn rotates_and_scales() {
        let c = Vec3::new(10.0, 5.0, 8.0);
        let GizmoDrag::Rotate(axis, angle) =
            dragged(GizmoMode::Rotate, Axis::Z, c + Vec3::X * 30.0, c + Vec3::Y * 30.0, false)
        else {
            panic!()
        };
        assert!(axis == Vec3::Z && (angle - PI / 2.0).abs() < 1e-3);
        let GizmoDrag::Scale(s) =
            dragged(GizmoMode::Scale, Axis::X, c + Vec3::X * 20.0, c + Vec3::X * 40.0, false)
        else {
            panic!()
        };
        assert!(s.distance(Vec3::new(2.0, 1.0, 1.0)) < 1e-2, "{s}");
    }
}
