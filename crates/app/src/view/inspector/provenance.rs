//! Where the value of a setting comes from: which preset says it, when, and what that replaced.

use std::path::PathBuf;

use egui::{Sense, Stroke, Ui, vec2};
use rslicer_presets::OwnLibrary;
use rslicer_ui::theme::{Type, colors};
use rslicer_ui::{Icon, icon_button, label, truncated};

use rslicer_config::OptionId;

use crate::state::catalogue::Setting;
use crate::state::origins::Origin;
use crate::state::settings_list::Target;
use crate::state::workspace::{open_text, reveal};
use crate::view::Shell;

pub const WIDTH: f32 = 306.0;

/// What to do with the file a value comes from.
pub enum FileAction {
    /// Show it in the file manager.
    Show(PathBuf),
    /// Open it in the editor for text.
    Open(PathBuf),
}

impl FileAction {
    pub fn run(&self) {
        match self {
            Self::Show(path) => reveal(path),
            Self::Open(path) => open_text(path),
        }
    }
}

impl Shell {
    pub(super) fn provenance(&mut self, ui: &mut Ui, target: &Target, id: OptionId) {
        let w = &self.workspace;
        let Some(setting) = w.catalogue.find(id) else { return };
        let file = |origin: &Origin| {
            let file = origin.file.as_ref()?;
            w.file_of(file.kind, &file.key)
        };
        if let Some(action) = chain(ui, setting, &w.origins(target, id), file) {
            action.run();
        }
    }
}

/// `Standard, for 0.4 mm nozzles`.
pub fn in_short(origin: &Origin) -> String {
    if origin.when.is_empty() { origin.what.clone() } else { format!("{}, {}", origin.what, origin.when) }
}

/// The whole chain. `file` finds the files on this computer. Those of the user can be opened, others only be looked at.
pub fn chain(
    ui: &mut Ui,
    setting: &Setting,
    origins: &[Origin],
    file: impl Fn(&Origin) -> Option<PathBuf>,
) -> Option<FileAction> {
    let c = colors(ui);
    let mut action = None;
    let width = WIDTH.min(ui.available_width());
    ui.set_width(width);
    ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
    label(ui, &setting.title, Type::Strong);
    ui.add_space(6.0);
    for (i, origin) in origins.iter().enumerate() {
        let is_last = i + 1 == origins.len();
        let path = file(origin);
        let is_own = origin.file.as_ref().is_some_and(|file| file.key.library == OwnLibrary::id());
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
                ui.set_width(width - if is_own { 86.0 } else { 56.0 });
                let value = setting.display(&origin.value);
                let (style, ink) = if i == 0 { (Type::Strong, c.ink) } else { (Type::Body, c.ink_3) };
                truncated(ui, &value, style, ink);
                truncated(ui, &in_short(origin), Type::Small, if i == 0 { c.ink_2 } else { c.ink_3 });
            });
            let Some(path) = path else { return };
            if is_own && icon_button(ui, Icon::ExternalLink, "Open the file").clicked() {
                action = Some(FileAction::Open(path.clone()));
            }
            if icon_button(ui, Icon::FolderOpen, "Show the file").clicked() {
                action = Some(FileAction::Show(path));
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
    action
}
