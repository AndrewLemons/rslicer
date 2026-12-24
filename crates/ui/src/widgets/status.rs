use egui::{Align, Color32, Frame, Layout, Margin, Response, Role, Sense, Stroke, Ui, WidgetInfo, vec2};

use super::text::{label, label_color};
use crate::Icon;
use crate::theme::{RADIUS, Type, colors};

/// Progress from 0 to 1, or `None` while the length is unknown.
pub fn progress_bar(ui: &mut Ui, fraction: Option<f32>, width: f32, name: &str) -> Response {
    let c = colors(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 6.0), Sense::hover());
    response.widget_info(|| WidgetInfo {
        label: Some(name.into()),
        value: fraction.map(|f| (f * 100.0) as f64),
        ..WidgetInfo::new(Role::ProgressIndicator)
    });
    ui.painter().rect_filled(rect, 3.0, c.press);
    let mut fill = rect;
    match fraction {
        Some(f) => fill.set_width((rect.width() * f.clamp(0.0, 1.0)).max(6.0)),
        None if crate::theme::reduced_motion(ui.ctx()) => fill.set_width(rect.width() * 0.5),
        None => {
            let t = (ui.input(|i| i.time) * 0.8).fract() as f32;
            fill = egui::Rect::from_min_size(
                rect.min + vec2(t * rect.width() * 0.7, 0.0),
                vec2(rect.width() * 0.3, 6.0),
            );
            ui.ctx().request_repaint();
        }
    }
    ui.painter().rect_filled(fill, 3.0, c.ink_2);
    response
}

/// A small count or word on a tinted ground.
pub fn badge(ui: &mut Ui, text: &str, ink: Color32, fill: Color32) -> Response {
    let text = &*crate::line(text);
    let galley = ui.painter().layout_no_wrap(text.into(), Type::Small.font(), ink);
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + 10.0, 18.0), Sense::hover());
    ui.painter().rect_filled(rect, 3.0, fill);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, ink);
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
    response
}

/// Fills an empty region: what belongs here and how to get it.
pub fn empty_state<R>(
    ui: &mut Ui,
    icon: Icon,
    title: &str,
    body: &str,
    actions: impl FnOnce(&mut Ui) -> R,
) -> R {
    let c = colors(ui);
    ui.vertical_centered(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
        icon.paint(ui.painter(), rect.center(), 32.0, c.ink_3);
        ui.add_space(4.0);
        label(ui, title, Type::Heading);
        ui.scope(|ui| {
            ui.set_max_width(320.0);
            label_color(ui, body, Type::Body, c.ink_2);
        });
        ui.add_space(8.0);
        actions(ui)
    })
    .inner
}

/// An inline message with an icon, tinted by severity, and room for actions.
pub fn notice<R>(
    ui: &mut Ui,
    icon: Icon,
    ink: Color32,
    fill: Color32,
    text: &str,
    actions: impl FnOnce(&mut Ui) -> R,
) -> R {
    let c = colors(ui);
    Frame::new()
        .fill(fill)
        .corner_radius(RADIUS)
        .inner_margin(Margin::symmetric(10, 8))
        .stroke(Stroke::NONE)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(16.0, 18.0), Sense::hover());
                icon.paint(ui.painter(), rect.center(), 16.0, ink);
                ui.vertical(|ui| {
                    label_color(ui, text, Type::Body, c.ink);
                    actions(ui)
                })
                .inner
            })
            .inner
        })
        .inner
}
