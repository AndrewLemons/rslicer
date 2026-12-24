use egui::{Response, Ui};

use crate::theme::colors;

/// A handle on a rail, for values where the feel matters more than the number.
pub fn slider(
    ui: &mut Ui,
    name: &str,
    value: &mut f64,
    range: std::ops::RangeInclusive<f64>,
    width: f32,
) -> Response {
    let c = colors(ui);
    ui.scope(|ui| {
        ui.spacing_mut().slider_width = width;
        ui.spacing_mut().slider_rail_height = 4.0;
        let visuals = ui.visuals_mut();
        // The rail and the handle share a colour in egui, except that the handle has a border.
        visuals.widgets.inactive.bg_fill = c.outline;
        visuals.selection.bg_fill = c.accent;
        let slider = egui::Slider::new(value, range).show_value(false).trailing_fill(true);
        let response = ui.add(slider);
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_label(name));
        response
    })
    .inner
}
