//! Where the value of a setting comes from: which preset says it, when, and what that replaced.

use std::path::PathBuf;

use egui::{Sense, Stroke, Ui, vec2};
use rslicer_ui::theme::{Type, colors};
use rslicer_ui::{Icon, icon_button, label, truncated};

use crate::state::catalogue::Setting;
use crate::state::origins::Origin;

pub const WIDTH: f32 = 306.0;

/// `Standard, for 0.4 mm nozzles`.
pub fn in_short(origin: &Origin) -> String {
    if origin.when.is_empty() { origin.what.clone() } else { format!("{}, {}", origin.what, origin.when) }
}

/// The whole chain. `file` finds what can be shown in the file manager. Returns the file to show.
pub fn chain(
    ui: &mut Ui,
    setting: &Setting,
    origins: &[Origin],
    file: impl Fn(&Origin) -> Option<PathBuf>,
) -> Option<PathBuf> {
    let c = colors(ui);
    let mut shown = None;
    ui.set_width(WIDTH);
    ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
    label(ui, &setting.title, Type::Strong);
    ui.add_space(6.0);
    for (i, origin) in origins.iter().enumerate() {
        let is_last = i + 1 == origins.len();
        let row = ui.horizontal(|ui| {
            // A line from what counts down to what it all began with.
            let (rect, _) = ui.allocate_exact_size(vec2(16.0, 40.0), Sense::hover());
            let at = rect.left_top() + vec2(7.0, 12.0);
            if !is_last {
                let next = at + vec2(0.0, 40.0);
                ui.painter().line_segment([at, next], Stroke::new(1.0, c.outline));
            }
            if i == 0 {
                ui.painter().circle_filled(at, 4.0, c.accent);
            } else {
                ui.painter().circle(at, 3.5, c.raised, Stroke::new(1.0, c.outline));
            }
            ui.vertical(|ui| {
                ui.add_space(3.0);
                ui.set_width(WIDTH - 56.0);
                let value = setting.display(&origin.value);
                let (style, ink) = if i == 0 { (Type::Strong, c.ink) } else { (Type::Body, c.ink_3) };
                truncated(ui, &value, style, ink);
                truncated(ui, &in_short(origin), Type::Small, if i == 0 { c.ink_2 } else { c.ink_3 });
            });
            if let Some(path) = file(origin)
                && icon_button(ui, Icon::FolderOpen, "Show the file").clicked()
            {
                shown = Some(path);
            }
        });
        if let Some(file) = &origin.file {
            let mut text = format!("{}\n{}", file.library, file.file);
            if file.line > 0 {
                text += &format!(", line {}", file.line);
            }
            row.response.on_hover_text(text);
        }
    }
    shown
}
