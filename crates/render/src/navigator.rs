use egui::{Align2, Color32, Id, Pos2, Rect, Role, Sense, Stroke, Ui, WidgetInfo, vec2};
use glam::Vec3;

use crate::{Camera, GizmoStyle, View};

/// The axis ball: shows where the axes point; clicking an end looks along it. Returns the chosen view.
pub fn navigator(
    ui: &mut Ui,
    id: Id,
    center: Pos2,
    radius: f32,
    camera: &Camera,
    style: &GizmoStyle,
) -> Option<View> {
    let (right, up, back) = (camera.right(), camera.up(), camera.backward());
    let ends = [
        (Vec3::X, View::Right, "X", 0),
        (Vec3::NEG_X, View::Left, "", 0),
        (Vec3::Y, View::Back, "Y", 1),
        (Vec3::NEG_Y, View::Front, "", 1),
        (Vec3::Z, View::Top, "Z", 2),
        (Vec3::NEG_Z, View::Bottom, "", 2),
    ];
    let mut picked = None;
    let ball = ui.interact(Rect::from_center_size(center, vec2(2.4, 2.4) * radius), id, Sense::hover());
    if ball.contains_pointer() {
        ui.painter().circle_filled(center, radius * 1.25, style.plate.gamma_multiply(0.7));
    }
    let mut order: Vec<_> = ends.iter().map(|end| (end.0.dot(back), end)).collect();
    order.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (depth, &(axis, view, name, color)) in order {
        let at = center + vec2(axis.dot(right), -axis.dot(up)) * radius;
        let hit = Rect::from_center_size(at, vec2(20.0, 20.0));
        let response = ui.interact(hit, id.with(view as usize), Sense::click() - Sense::FOCUSABLE);
        let spoken = format!("View from {}", format!("{view:?}").to_lowercase());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &spoken));
        // Ends that point away recede towards the backdrop.
        let tint = style.axes[color].gamma_multiply(if depth < -0.2 { 0.45 } else { 1.0 });
        if name.is_empty() {
            let fill = if response.hovered() { tint } else { Color32::TRANSPARENT };
            ui.painter().circle(at, 5.0, fill, Stroke::new(1.5, tint));
        } else {
            ui.painter().line_segment([center, at], Stroke::new(2.0, tint));
            ui.painter().circle_filled(at, if response.hovered() { 10.0 } else { 8.5 }, tint);
            ui.painter().text(at, Align2::CENTER_CENTER, name, style.font.clone(), style.plate);
        }
        if response.on_hover_text(spoken).clicked() {
            picked = Some(view);
        }
    }
    picked
}
