//! The objects of the plate, as a tree.

use egui::{Id, Popup, Rect, ScrollArea, Sense, Stroke, StrokeKind, Ui, vec2};
use rslicer_model::{Instance, Object, ObjectId, PartId, PartKind, PlateId};
use rslicer_ui::theme::{CONTROL_HEIGHT, RADIUS, colors, readable_on};
use rslicer_ui::{Button, Icon, TreeRow, Type, icon_button, label_color, text_field};

use super::region_id;
use crate::engine::Shape;
use crate::state::command::Command;
use crate::state::workspace::{HELPERS, kind_label};
use crate::view::{Shell, command_button, menu_item, menu_row, region_title, rgb};

/// Rows that objects may have below them and still start open: of one, and of all on the plate.
pub(super) const FEW: [usize; 2] = [5, 12];

/// How many rows an object has below its own.
pub(super) fn rows_below(object: &Object, plate: Option<PlateId>) -> usize {
    let several = |count: usize| if count > 1 { count } else { 0 };
    let copies = object.instances.iter().filter(|copy| copy.plate == plate).count();
    several(object.parts.len()) + several(copies) + object.height_ranges.len()
}

/// Draws only the rows of a list that can be seen, and leaves room for the others: files can bring hundreds of thousands.
fn in_view(ui: &mut Ui, count: usize, mut row: impl FnMut(&mut Ui, usize)) {
    // Some more, so that the keyboard finds the next one.
    const MORE: f32 = 4.0;
    let (top, seen) = (ui.cursor().top(), ui.clip_rect());
    let first = (((seen.top() - top) / CONTROL_HEIGHT - MORE).max(0.0) as usize).min(count);
    let end = (((seen.bottom() - top) / CONTROL_HEIGHT + MORE).max(0.0) as usize).clamp(first, count);
    let skip = |ui: &mut Ui, rows: usize| {
        if rows > 0 {
            ui.allocate_space(vec2(ui.available_width(), rows as f32 * CONTROL_HEIGHT));
        }
    };
    skip(ui, first);
    for index in first..end {
        row(ui, index);
    }
    skip(ui, count - end);
}

/// What a menu of the object list asks for.
enum Ask {
    Command(Command),
    Rename(ObjectId, String),
    Filament(usize),
    Part(ObjectId, PartKind, Shape),
    Plate(PlateId),
    Letter(PartId),
}

impl Shell {
    /// Ways to begin, in place of the empty list.
    fn start(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let width = ui.available_width();
        ui.add_space(4.0);
        let open = Button::primary("Open…").icon(Icon::FolderOpen).min_width(width);
        if ui.add(open).on_hover_text(crate::view::tip(ui, &self.workspace, Command::Open)).clicked() {
            self.workspace.run(Command::Open);
        }
        ui.add_space(12.0);
        label_color(ui, "Or start with a shape", Type::Small, c.ink_2);
        ui.add_space(2.0);
        for pair in crate::view::stage::SHAPES.chunks(2) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                for command in pair {
                    let name = command.title().trim_start_matches("Add ");
                    let name = name[..1].to_uppercase() + &name[1..];
                    let button = Button::quiet(&name).icon(command.icon()).left().min_width(width / 2.0);
                    if ui.add(button).clicked() {
                        self.workspace.run(*command);
                    }
                }
            });
        }
        let recent: Vec<_> =
            self.workspace.prefs.recent.iter().filter(|p| p.exists()).take(6).cloned().collect();
        if recent.is_empty() {
            return;
        }
        ui.add_space(12.0);
        label_color(ui, "Recent", Type::Small, c.ink_2);
        ui.add_space(2.0);
        for path in recent {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let button = Button::quiet(&name).icon(Icon::File).min_width(width).left();
            if ui.add(button).on_hover_text(path.display().to_string()).clicked() {
                self.workspace.open(&path, None);
            }
        }
    }

    pub(super) fn objects(&mut self, ui: &mut Ui) {
        region_title(ui, "Objects", |ui| {
            let add = icon_button(ui, Icon::Plus, "Add object");
            Popup::menu(&add).show(|ui| {
                menu_item(ui, &mut self.workspace, Command::Import);
                ui.separator();
                for command in crate::view::stage::SHAPES {
                    menu_item(ui, &mut self.workspace, command);
                }
            });
            command_button(ui, &mut self.workspace, Command::Arrange);
        });
        let document = self.workspace.document().clone();
        let plate = self.workspace.plate();
        let mut asked = Vec::new();
        let scroll = ScrollArea::vertical().id_salt("objects").auto_shrink([false, false]);
        let output = scroll.show(ui, |ui| {
            if document.objects.is_empty() {
                return self.start(ui);
            }
            self.left.begin(&document.objects, Some(plate));
            let mut empty = true;
            for object in &document.objects {
                if object.instances.iter().any(|c| c.plate == Some(plate)) {
                    empty = false;
                    self.object_rows(ui, object, Some(plate), &mut asked);
                }
            }
            if empty {
                ui.add_space(4.0);
                label_color(ui, "Nothing on this plate yet.", Type::Body, colors(ui).ink_3);
            }
            // Copies whose plate is gone, or that a project keeps beside its plates.
            let mut parked =
                document.objects.iter().filter(|o| o.instances.iter().any(|c| c.plate.is_none()));
            if let Some(first) = parked.next() {
                ui.add_space(10.0);
                label_color(ui, "On no plate", Type::Small, colors(ui).ink_2);
                self.left.begin(&document.objects, None);
                for object in std::iter::once(first).chain(parked) {
                    self.object_rows(ui, object, None, &mut asked);
                }
            }
            let rest = ui.available_rect_before_wrap();
            let space = ui.interact(rest, region_id(), Sense::click());
            ui.ctx().accesskit_node_builder(space.id, |node| {
                node.set_role(egui::accesskit::Role::Group);
                node.set_label("Objects");
            });
            if space.clicked() {
                self.workspace.run(Command::Deselect);
            }
        });
        self.left.list_height = output.content_size.y;
        for ask in asked {
            match ask {
                Ask::Command(command) => self.workspace.run(command),
                Ask::Rename(id, name) => self.left.renaming = Some((id, name, true)),
                Ask::Filament(slot) => self.workspace.set_filament(slot),
                Ask::Part(object, kind, shape) => self.workspace.add_part(object, kind, shape),
                Ask::Plate(plate) => self.workspace.move_to_plate(plate),
                Ask::Letter(part) => _ = self.workspace.edit_lettering(part),
            }
        }
    }

    fn object_rows(
        &mut self,
        ui: &mut Ui,
        object: &std::sync::Arc<Object>,
        plate: Option<PlateId>,
        asked: &mut Vec<Ask>,
    ) {
        let c = colors(ui);
        let here: Vec<_> = object.instances.iter().filter(|x| x.plate == plate).collect();
        let nested = rows_below(object, plate) > 0;
        let open = nested && self.left.open.get(&object.id).is_none_or(|open| *open);
        if let Some((id, name, focus)) = &mut self.left.renaming
            && *id == object.id
        {
            let field = Id::unique(("rename", object.id));
            let response = text_field(ui, field, "Name", name, "Name", ui.available_width());
            if std::mem::take(focus) {
                response.request_focus();
            }
            if response.lost_focus() {
                let (id, name) = (*id, name.clone());
                self.left.renaming = None;
                if !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.workspace.rename_object(id, &name);
                }
            }
            return;
        }
        let extend = ui.input(|i| i.modifiers.command || i.modifiers.shift);
        in_view(ui, 1, |ui, _| self.object_row(ui, object, &here, plate, nested.then_some(open), asked));
        if !open {
            return;
        }
        if object.parts.len() > 1 {
            in_view(ui, object.parts.len(), |ui, index| {
                let part = &object.parts[index];
                let (icon, ink) = match part.kind {
                    PartKind::Solid => (Icon::Shapes, c.ink_3),
                    PartKind::Negative => (Icon::SquareDashed, c.ink_3),
                    PartKind::Modifier => (Icon::SlidersHorizontal, c.accent),
                    PartKind::SupportBlocker => (Icon::Minus, c.danger),
                    PartKind::SupportEnforcer => (Icon::Supports, c.success),
                    PartKind::Seam(_) => (Icon::Droplet, c.ink_3),
                };
                let role = if part.is_solid() { "" } else { kind_label(part.kind) };
                let row = TreeRow::new(Id::unique(("part", part.id)), &part.name)
                    .depth(1)
                    .selected(self.workspace.selection.part == Some(part.id))
                    .icon(icon, ink)
                    .detail(if part.name.starts_with(role) { "" } else { role })
                    .show(ui);
                if row.row.clicked() || row.row.secondary_clicked() {
                    self.workspace.select_part(part.id);
                }
                Popup::context_menu(&row.row).show(|ui| {
                    if part.emboss.is_some()
                        && menu_row(ui, Some(Icon::Type), "Change text or drawing", "", true)
                    {
                        asked.push(Ask::Letter(part.id));
                    }
                    if menu_row(ui, Some(Icon::Trash2), "Delete part", "", true) {
                        asked.push(Ask::Command(Command::Delete));
                    }
                });
            });
        }
        in_view(ui, object.height_ranges.len(), |ui, index| {
            let range = &object.height_ranges[index];
            let name = format!("{:.1} to {:.1} mm", range.from, range.to);
            let row = TreeRow::new(Id::unique(("height range", object.id, index)), &name)
                .depth(1)
                .selected(self.workspace.selected_range() == Some((object.id, index)))
                .icon(Icon::Layers2, c.accent)
                .detail("Height range")
                .show(ui);
            if row.row.clicked() || row.row.secondary_clicked() {
                self.workspace.select_range(object.id, index);
            }
            Popup::context_menu(&row.row).show(|ui| {
                if menu_row(ui, Some(Icon::Trash2), "Remove height range", "", true) {
                    self.workspace.remove_range(object.id, index);
                }
            });
        });
        if here.len() > 1 {
            in_view(ui, here.len(), |ui, i| {
                let copy = here[i];
                let chosen = self.workspace.selection.copies.contains(&copy.id);
                let row = TreeRow::new(Id::unique(("copy", copy.id)), &format!("Copy {}", i + 1))
                    .depth(1)
                    .selected(chosen && self.workspace.selection.part.is_none())
                    .detail(if copy.printable { "" } else { "Skipped" })
                    .muted(!copy.printable)
                    .show(ui);
                if row.row.clicked() || row.row.secondary_clicked() && !chosen {
                    self.workspace.select([copy.id], extend);
                }
                self.object_menu(ui, &row.row, object, asked);
            });
        }
    }

    /// The row of an object itself.
    fn object_row(
        &mut self,
        ui: &mut Ui,
        object: &std::sync::Arc<Object>,
        here: &[&std::sync::Arc<Instance>],
        plate: Option<PlateId>,
        expanded: Option<bool>,
        asked: &mut Vec<Ask>,
    ) {
        let c = colors(ui);
        let selected = here.iter().any(|x| self.workspace.selection.copies.contains(&x.id));
        let open = expanded == Some(true);
        let printable = here.iter().any(|x| x.printable);
        let count = if here.len() > 1 { format!("{} copies", here.len()) } else { String::new() };
        let detail = if printable { count } else { "Skipped".into() };
        let several = self.workspace.document().filament_count() > 1;
        let overridden =
            has_settings(&object.settings) || object.parts.iter().any(|p| has_settings(&p.settings));
        let icon_ink = if overridden { c.accent } else { c.ink_2 };
        let row = TreeRow::new(Id::unique(("object", object.id, plate)), &object.name)
            .expanded(expanded)
            .selected(
                // While its rows are hidden, the object stands for them.
                selected
                    && (!open
                        || self.workspace.selection.part.is_none()
                            && self.workspace.selection.range.is_none()),
            )
            .icon(if overridden { Icon::SlidersHorizontal } else { Icon::Box }, icon_ink)
            .detail(&detail)
            .muted(!printable)
            .trailing(if several { 50.0 } else { 26.0 })
            .show(ui);
        row.buttons(ui, |ui| {
            if several {
                self.filament_dot(ui, object.filament());
            }
            let (icon, name) =
                if printable { (Icon::Eye, "Skip this object") } else { (Icon::EyeOff, "Print this object") };
            if icon_button(ui, icon, name).clicked() {
                self.workspace.select(here.iter().map(|x| x.id), false);
                asked.push(Ask::Command(Command::TogglePrintable));
            }
        });
        if row.toggled {
            self.left.open.insert(object.id, !open);
        }
        let extend = ui.input(|i| i.modifiers.command || i.modifiers.shift);
        let all: Vec<_> = here.iter().map(|x| x.id).collect();
        if row.row.clicked() || row.row.secondary_clicked() && !selected {
            self.workspace.select(all, extend);
        }
        if row.row.double_clicked() {
            asked.push(Ask::Rename(object.id, object.name.clone()));
        }
        self.object_menu(ui, &row.row, object, asked);
    }

    fn object_menu(&mut self, _ui: &Ui, response: &egui::Response, object: &Object, asked: &mut Vec<Ask>) {
        Popup::context_menu(response).show(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if menu_row(ui, Some(Icon::Pencil), "Rename", "", true) {
                asked.push(Ask::Rename(object.id, object.name.clone()));
            }
            if object.parts.len() == 1
                && let Some(part) = object.parts.first().filter(|part| part.emboss.is_some())
                && menu_row(ui, Some(Icon::Type), "Change text or drawing", "", true)
            {
                asked.push(Ask::Letter(part.id));
            }
            for command in [
                Command::Duplicate,
                Command::FillPlate,
                Command::MakeIndependent,
                Command::Split,
                Command::Merge,
            ] {
                if self.workspace.can(command) {
                    menu_item(ui, &mut self.workspace, command);
                }
            }
            ui.separator();
            if menu_row(ui, Some(Icon::Layers2), "Add height range", "", true) {
                self.workspace.add_range(object.id);
            }
            for kind in HELPERS {
                ui.menu_button(format!("Add {}", kind_label(kind).to_lowercase()), |ui| {
                    for shape in Shape::ALL {
                        if menu_row(ui, None, shape.label(), "", true) {
                            asked.push(Ask::Part(object.id, kind, shape));
                        }
                    }
                });
            }
            ui.separator();
            let document = self.workspace.document().clone();
            let presets = self.workspace.presets().clone();
            if document.filament_count() > 1 {
                ui.menu_button("Filament", |ui| {
                    for slot in 0..document.filament_count() {
                        if menu_row(
                            ui,
                            None,
                            &format!("{}  {}", slot + 1, presets.filament_name(slot)),
                            "",
                            true,
                        ) {
                            asked.push(Ask::Filament(slot));
                        }
                    }
                });
            }
            if document.plates.len() > 1 {
                ui.menu_button("Move to", |ui| {
                    for plate in document.plates.iter().filter(|p| p.id != self.workspace.plate()) {
                        if menu_row(ui, None, &document.plate_name(plate.id), "", true) {
                            asked.push(Ask::Plate(plate.id));
                        }
                    }
                });
            }
            menu_item(ui, &mut self.workspace, Command::Delete);
        });
    }

    pub(super) fn filament_dot(&self, ui: &mut Ui, slot: usize) {
        let color = rgb(crate::state::project::color(self.workspace.document(), slot));
        let (rect, response) = ui.allocate_exact_size(vec2(20.0, 24.0), Sense::hover());
        let dot = Rect::from_center_size(rect.center(), vec2(17.0, 17.0));
        ui.painter().rect(dot, RADIUS, color, Stroke::new(1.0, colors(ui).outline), StrokeKind::Inside);
        let text = (slot + 1).to_string();
        ui.painter().text(
            dot.center(),
            egui::Align2::CENTER_CENTER,
            text,
            Type::Small.font(),
            readable_on(color),
        );
        response.on_hover_text(format!("Filament {}", slot + 1));
    }
}

/// Whether there are settings that the panel would show.
fn has_settings(config: &rslicer_config::DynamicConfig) -> bool {
    config.ids().any(|id| crate::state::catalogue::catalogue().find(id).is_some())
}
