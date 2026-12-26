//! Where the value of a setting comes from: which preset says it, when, and what that replaced.

use std::path::PathBuf;

use egui::{Sense, Stroke, Ui, vec2};
use rslicer_config::OptionId;
use rslicer_presets::OwnLibrary;
use rslicer_ui::theme::{Type, colors, size, space};
use rslicer_ui::{Icon, icon_button, label, label_color, truncated};

use crate::state::catalogue::Setting;
use crate::state::origins::Origin;
use crate::state::settings_list::Target;
use crate::state::workspace::{open_text, reveal};
use crate::view::Shell;

impl Shell {
    pub(super) fn provenance(&mut self, ui: &mut Ui, target: &Target, id: OptionId) {
        let w = &self.workspace;
        let Some(setting) = w.catalogue.find(id) else { return };
        ui.spacing_mut().item_spacing.y = 0.0;
        label(ui, &setting.title, Type::Strong);
        label_color(ui, &setting.place_text(), Type::Small, colors(ui).ink_2);
        ui.add_space(space::L);
        let origins = w.origins(target, id);
        for (i, origin) in origins.iter().enumerate() {
            let file = origin.file.as_ref().and_then(|file| w.file_of(file.kind, &file.key));
            step(ui, setting, origin, file, i == 0, i + 1 == origins.len());
        }
    }
}

/// One preset that says something. What counts is on top, joined by a line to what it all began with.
fn step(
    ui: &mut Ui,
    setting: &Setting,
    origin: &Origin,
    file: Option<PathBuf>,
    is_first: bool,
    is_last: bool,
) {
    const HEIGHT: f32 = 48.0;
    let c = colors(ui);
    let is_own = origin.file.as_ref().is_some_and(|file| file.key.library == OwnLibrary::id());
    let row = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::S;
        let (rect, _) = ui.allocate_exact_size(vec2(size::ICON, HEIGHT), Sense::hover());
        let at = rect.left_top() + vec2(size::ICON / 2.0, 11.0);
        if !is_last {
            let below = [at + vec2(0.0, 7.0), at + vec2(0.0, HEIGHT - 7.0)];
            ui.painter().line_segment(below, Stroke::new(1.0, c.outline));
        }
        if is_first {
            ui.painter().circle_filled(at, 4.0, c.accent);
        } else {
            ui.painter().circle_stroke(at, 3.5, Stroke::new(1.0, c.outline));
        }
        // The user's own files can be opened, others only be looked at.
        let buttons = match &file {
            Some(_) if is_own => 2.0 * size::TARGET + 2.0 * space::S,
            Some(_) => size::TARGET + space::S,
            None => 0.0,
        };
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.set_width(ui.available_width() - buttons);
            ui.add_space(space::HAIR);
            let (style, ink) = if is_first { (Type::Strong, c.ink) } else { (Type::Body, c.ink_2) };
            truncated(ui, &setting.display(&origin.value), style, ink);
            truncated(ui, &in_short(origin), Type::Small, c.ink_2);
        });
        let Some(path) = file else { return };
        if is_own && icon_button(ui, Icon::ExternalLink, "Open the file").clicked() {
            open_text(&path);
        }
        if icon_button(ui, Icon::FolderOpen, "Show the file").clicked() {
            reveal(&path);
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

/// `Standard, for 0.4 mm nozzles`.
fn in_short(origin: &Origin) -> String {
    if origin.when.is_empty() { origin.what.clone() } else { format!("{}, {}", origin.what, origin.when) }
}
