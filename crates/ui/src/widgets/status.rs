use egui::{Color32, Rect, Response, Role, Sense, Ui, WidgetInfo, pos2, vec2};

use super::paint;
use super::text::{label, label_color};
use crate::Icon;
use crate::theme::{Type, colors, radius, space};

/// How thick what fills up is.
const HEIGHT: f32 = 4.0;

/// Progress from 0 to 1, or `None` while the length is unknown.
pub fn progress_bar(ui: &mut Ui, fraction: Option<f32>, width: f32, name: &str) -> Response {
    let c = colors(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(width, HEIGHT + 2.0), Sense::hover());
    response.widget_info(|| WidgetInfo {
        label: Some(name.into()),
        value: fraction.map(|f| (f * 100.0) as f64),
        ..WidgetInfo::new(Role::ProgressIndicator)
    });
    let rail = rect.shrink2(vec2(0.0, 1.0));
    ui.painter().rect_filled(rail, HEIGHT / 2.0, c.press);
    let mut fill = rail;
    match fraction {
        Some(f) => fill.set_width((rail.width() * f.clamp(0.0, 1.0)).max(HEIGHT)),
        None if crate::theme::reduced_motion(ui.ctx()) => fill.set_width(rail.width() * 0.5),
        None => {
            let t = (ui.input(|i| i.time) * 0.8).fract() as f32;
            let length = rail.width() * 0.3;
            let start = rail.left() - length + t * (rail.width() + length);
            fill = Rect::from_min_size(pos2(start, rail.top()), vec2(length, HEIGHT)).intersect(rail);
            ui.ctx().request_repaint();
        }
    }
    ui.painter().rect_filled(fill, HEIGHT / 2.0, c.ink_2);
    response
}

/// Progress as a small ring, for a chip or a row.
pub fn paint_ring(ui: &Ui, center: egui::Pos2, radius: f32, fraction: f32, ink: Color32) {
    paint_arc(ui, center, radius, fraction, 2.0, ink);
}

/// Progress as the main thing to see, with room for words in the middle.
pub fn paint_dial(ui: &Ui, center: egui::Pos2, radius: f32, fraction: f32) {
    paint_arc(ui, center, radius, fraction, HEIGHT, colors(ui).ink_2);
}

fn paint_arc(ui: &Ui, center: egui::Pos2, radius: f32, fraction: f32, width: f32, ink: Color32) {
    use egui::{Shape, Stroke, epaint::PathShape};
    let points = |fraction: f32| {
        let parts = (fraction * radius.max(8.0) * 3.0).ceil() as usize;
        let at = move |i: usize| {
            let angle = std::f32::consts::TAU * fraction * i as f32 / parts as f32;
            center + vec2(angle.sin(), -angle.cos()) * radius
        };
        (0..=parts).map(at).collect::<Vec<_>>()
    };
    let painter = ui.painter();
    // A circle of the painter has its stroke elsewhere than a line, so both are lines.
    let mut whole = points(1.0);
    whole.pop();
    painter.add(Shape::Path(PathShape::closed_line(whole, Stroke::new(width, colors(ui).press))));
    let fraction = fraction.clamp(0.0, 1.0);
    if fraction > 0.0 {
        painter.add(Shape::Path(PathShape::line(points(fraction), Stroke::new(width, ink))));
    }
}

/// A small count or word on a tinted ground.
pub fn badge(ui: &mut Ui, text: &str, ink: Color32, fill: Color32) -> Response {
    let text = &*crate::line(text);
    let galley = paint::text(ui, text, Type::Caption);
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + 12.0, 18.0), Sense::hover());
    ui.painter().rect_filled(rect, radius::MARK, fill);
    paint::put_center(ui.painter(), galley, rect.center(), ink);
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
    response
}

/// Fills an empty region: what it is for, in one line, and the one action that fills it.
pub fn empty_state<R>(
    ui: &mut Ui,
    icon: Icon,
    title: &str,
    body: &str,
    actions: impl FnOnce(&mut Ui) -> R,
) -> R {
    let c = colors(ui);
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = space::XS;
        let (rect, _) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::hover());
        ui.painter().rect_filled(rect, radius::PANEL, c.sunken);
        icon.paint(ui.painter(), rect.center(), 22.0, c.ink_2);
        ui.add_space(space::XS);
        label(ui, title, Type::Strong);
        ui.scope(|ui| {
            ui.set_max_width(ui.available_width().min(320.0));
            label_color(ui, body, Type::Body, c.ink_2);
        });
        ui.add_space(space::M);
        actions(ui)
    })
    .inner
}
