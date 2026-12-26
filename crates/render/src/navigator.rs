use egui::{Align2, Color32, Id, Pos2, Rect, Role, Sense, Stroke, Ui, WidgetInfo, vec2};
use glam::{Vec2, Vec3};

use crate::{Camera, GizmoStyle, View};

/// What somebody wants of the axes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Navigation {
    /// To look along an axis.
    Look(View),
    /// To turn the view by so many points of dragging.
    Orbit(Vec2),
}

/// The axes: show where they point, turn the view when dragged, and look along one when its end is clicked.
pub fn navigator(
    ui: &mut Ui,
    id: Id,
    center: Pos2,
    radius: f32,
    camera: &Camera,
    style: &GizmoStyle,
) -> Option<Navigation> {
    let (right, up, back) = (camera.right(), camera.up(), camera.backward());
    let ends = [
        (Vec3::X, View::Right, "X", 0),
        (Vec3::NEG_X, View::Left, "", 0),
        (Vec3::Y, View::Back, "Y", 1),
        (Vec3::NEG_Y, View::Front, "", 1),
        (Vec3::Z, View::Top, "Z", 2),
        (Vec3::NEG_Z, View::Bottom, "", 2),
    ];
    let mut wish = None;
    let around = Rect::from_center_size(center, vec2(2.7, 2.7) * radius);
    let ball = ui.interact(around, id, Sense::drag() - Sense::FOCUSABLE);
    if ball.dragged() {
        let by = ball.drag_delta();
        wish = Some(Navigation::Orbit(Vec2::new(by.x, by.y)));
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    }
    // Whatever is behind it, a model of any color as well.
    let is_hovered = ball.contains_pointer() || ball.dragged();
    ui.painter().circle_filled(
        center,
        radius * 1.45,
        style.plate.gamma_multiply(if is_hovered { 0.95 } else { 0.7 }),
    );
    let mut order: Vec<_> = ends.iter().map(|end| (end.0.dot(back), end)).collect();
    order.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (depth, &(axis, view, name, color)) in order {
        let at = center + vec2(axis.dot(right), -axis.dot(up)) * radius;
        // As large as targets have to be, but at most half the way to the next one.
        let hit = Rect::from_center_size(at, vec2(24.0, 24.0));
        let response = ui.interact(hit, id.with(view as usize), Sense::click() - Sense::FOCUSABLE);
        let spoken = format!("View from {}", described(view));
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &spoken));
        // Ends that point away recede towards the backdrop.
        let tint = style.axes[color].gamma_multiply(if depth < -0.2 { 0.5 } else { 1.0 });
        let is_hovered = response.hovered();
        if name.is_empty() {
            let fill = if is_hovered { tint } else { Color32::TRANSPARENT };
            ui.painter().circle(at, 3.5, fill, Stroke::new(1.25, tint));
        } else {
            ui.painter().line_segment([center, at], Stroke::new(1.5, tint));
            ui.painter().circle_filled(at, if is_hovered { 9.0 } else { 7.5 }, tint);
            ui.painter().text(at, Align2::CENTER_CENTER, name, style.font.clone(), style.plate);
        }
        if response.on_hover_text(spoken).clicked() {
            wish = Some(Navigation::Look(view));
        }
    }
    wish
}

fn described(view: View) -> &'static str {
    match view {
        View::Default => "the front and above",
        View::Beneath => "the front and below",
        View::Top => "top",
        View::Bottom => "below",
        View::Front => "front",
        View::Back => "back",
        View::Left => "left",
        View::Right => "right",
    }
}
