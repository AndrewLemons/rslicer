//! What is being printed: plates, objects and, once sliced, the toolpath legend.

use egui::{Id, Popup, Rect, ScrollArea, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2};
use rslicer_model::{Instance, Object, ObjectId, PartId, PartKind, PlateId};
use rslicer_render::{ColorMode, Feature, Kind};
use rslicer_ui::theme::{CONTROL_HEIGHT, RADIUS, colors, focus_ring, readable_on};
use rslicer_ui::{
    Button, Icon, Select, SelectItem, TreeRow, Type, hairline, icon_button, label, label_color, text_field,
};

use super::{Shell, command_button, duration, menu_item, menu_row, region_title, rgb};
use crate::engine::{FilamentUse, Shape, Sliced};
use crate::state::command::Command;
use crate::state::workspace::{HELPERS, kind_label};

const MARGIN: f32 = 10.0;
/// Rows that objects may have below them and still start open: of one, and of all on the plate.
const FEW: [usize; 2] = [5, 12];

#[derive(Default)]
pub struct LeftPanel {
    /// Whether the rows of an object are shown. Decided when it gets some, and after that by the user.
    open: std::collections::HashMap<ObjectId, bool>,
    renaming: Option<(ObjectId, String, bool)>,
    /// Height of all rows of the object list, from the last frame.
    list_height: f32,
}

impl LeftPanel {
    /// Objects start closed where their rows would hide everything else.
    fn begin(&mut self, objects: &rslicer_model::List<Object>, plate: Option<PlateId>) {
        let rows = |object: &Object| rows_below(object, plate);
        if objects.iter().all(|object| rows(object) == 0 || self.open.contains_key(&object.id)) {
            return;
        }
        let is_calm = objects.iter().map(|object| rows(object)).sum::<usize>() <= FEW[1];
        for object in objects.iter().filter(|object| rows(object) > 0) {
            self.open.entry(object.id).or_insert(is_calm && rows(object) <= FEW[0]);
        }
    }

    pub fn close_editor(&mut self) {
        self.renaming = None;
        self.open.clear();
    }
}

/// How many rows an object has below its own.
fn rows_below(object: &Object, plate: Option<PlateId>) -> usize {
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

pub fn region_id() -> Id {
    Id::unique("region-left")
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
    pub(super) fn left_panel(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let frame = egui::Frame::new().inner_margin(egui::Margin::symmetric(MARGIN as i8, 6));
        if self.workspace.is_viewing() {
            frame.show(ui, |ui| {
                let name = self.workspace.name();
                region_title(ui, "G-code file", |_| {});
                rslicer_ui::truncated(ui, &name, Type::Strong, colors(ui).ink);
                ui.add_space(8.0);
                if let Some((plates, shown)) = self.workspace.viewed_plates() {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                        for plate in plates.iter() {
                            let mut on = *plate == shown;
                            if rslicer_ui::chip(ui, &mut on, &format!("Plate {plate}"), None).clicked() {
                                self.workspace.view_plate(*plate);
                            }
                        }
                    });
                    ui.add_space(8.0);
                }
                if ui.add(Button::new("Close file").icon(Icon::X)).clicked() {
                    self.workspace.close_view();
                }
                ui.add_space(8.0);
            });
            hairline(ui);
            // It may just have been closed.
            if self.workspace.is_viewing() {
                frame.show(ui, |ui| self.legend(ui));
            }
            return;
        }
        frame.show(ui, |ui| self.plates(ui));
        hairline(ui);
        let legend = self.workspace.show_toolpaths && self.workspace.result(self.workspace.plate()).is_some();
        let height = ui.available_height();
        // The list takes what it needs before the legend, up to half.
        let objects = if legend {
            (self.left.list_height + 46.0).clamp(110.0, (height * 0.5).max(110.0))
        } else {
            height
        };
        ui.allocate_ui(vec2(ui.available_width(), objects), |ui| {
            ui.set_min_height(objects);
            frame.show(ui, |ui| self.objects(ui));
        });
        if legend {
            hairline(ui);
            frame.show(ui, |ui| self.legend(ui));
        }
    }

    fn plates(&mut self, ui: &mut Ui) {
        region_title(ui, "Plates", |ui| {
            let add = icon_button(ui, Icon::Plus, "Add plate");
            if add.clicked() {
                self.workspace.run(Command::NewPlate);
            }
        });
        let document = self.workspace.document().clone();
        let gap = 8.0;
        let width = ((ui.available_width() - gap) / 2.0).floor();
        let size = vec2(width, 92.0);
        let rows = document.plates.len().div_ceil(2);
        let height = rows as f32 * (size.y + gap);
        ScrollArea::vertical().id_salt("plates").max_height(height.min(2.35 * (size.y + gap))).show(
            ui,
            |ui| {
                ui.spacing_mut().item_spacing = vec2(gap, gap);
                let plates: Vec<PlateId> = document.plates.iter().map(|p| p.id).collect();
                for pair in plates.chunks(2) {
                    ui.horizontal(|ui| {
                        for plate in pair {
                            self.plate_card(ui, *plate, size);
                        }
                    });
                }
            },
        );
    }

    fn plate_card(&mut self, ui: &mut Ui, id: PlateId, size: egui::Vec2) {
        let c = colors(ui);
        let document = self.workspace.document().clone();
        let (name, active) = (document.plate_name(id), self.workspace.plate() == id);
        let (_, rect) = ui.allocate_space(size);
        let response = ui.interact(rect, Id::unique(("plate", id)), Sense::click());
        response.widget_info(|| WidgetInfo::selected(egui::Role::Button, true, active, &name));
        let picture = Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - 22.0));
        ui.painter().rect_filled(picture, RADIUS, c.scene[1]);
        if let Some(texture) = self.viewport.thumbnail(ui, &self.workspace, id) {
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            egui::Image::new((texture, picture.size()))
                .uv(uv)
                .corner_radius(RADIUS)
                .alt_text(&name)
                .paint_at(ui, picture);
        }
        let stroke = match (active, response.hovered()) {
            (true, _) => Stroke::new(2.0, c.accent),
            (_, true) => Stroke::new(1.0, c.outline),
            _ => Stroke::new(1.0, c.line),
        };
        ui.painter().rect_stroke(picture, RADIUS, stroke, StrokeKind::Inside);
        focus_ring(ui, &response, rect);

        let slicing = self.workspace.is_slicing(id);
        let (icon, ink, state) = if slicing {
            (Some(Icon::Hourglass), c.ink_3, "Slicing")
        } else if self.workspace.is_stale(id) {
            (Some(Icon::History), c.changed, "Toolpaths are out of date")
        } else if self.workspace.is_sliced(id) {
            (Some(Icon::CircleCheck), c.success, "Sliced")
        } else {
            (None, c.ink_3, "Not sliced yet")
        };
        let mut right = rect.right() - 2.0;
        if let Some(icon) = icon {
            icon.paint(ui.painter(), pos2(right - 8.0, rect.bottom() - 10.0), 14.0, ink);
            right -= 20.0;
        }
        if document.plate(id).is_some_and(|p| p.locked) {
            Icon::Lock.paint(ui.painter(), pos2(right - 8.0, rect.bottom() - 10.0), 13.0, c.ink_3);
            right -= 18.0;
        }
        let text =
            Rect::from_min_max(pos2(rect.left() + 2.0, rect.bottom() - 21.0), pos2(right, rect.bottom()));
        let builder =
            egui::UiBuilder::new().max_rect(text).layout(egui::Layout::left_to_right(egui::Align::Center));
        // A separate child, because a scope would move the cursor of the row back to the end of the name.
        let (style, ink) = if active { (Type::Strong, c.ink) } else { (Type::Body, c.ink_2) };
        rslicer_ui::truncated(&mut ui.new_child(builder), &name, style, ink);
        if response.clicked() || response.secondary_clicked() {
            self.workspace.set_plate(id);
        }
        if response.double_clicked() {
            self.workspace
                .requests
                .push(crate::state::workspace::Request::Frame(self.workspace.plate_bounds(id)));
        }
        Popup::context_menu(&response).show(|ui| {
            for command in
                [Command::DuplicatePlate, Command::LockPlate, Command::Arrange, Command::DeletePlate]
            {
                menu_item(ui, &mut self.workspace, command);
            }
        });
        response.on_hover_text(state);
    }

    /// Ways to begin, in place of the empty list.
    fn start(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let width = ui.available_width();
        ui.add_space(4.0);
        let open = Button::primary("Open…").icon(Icon::FolderOpen).min_width(width);
        if ui.add(open).on_hover_text(super::tip(ui, &self.workspace, Command::Open)).clicked() {
            self.workspace.run(Command::Open);
        }
        ui.add_space(12.0);
        label_color(ui, "Or start with a shape", Type::Small, c.ink_2);
        ui.add_space(2.0);
        for pair in super::viewport::SHAPES.chunks(2) {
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

    fn objects(&mut self, ui: &mut Ui) {
        region_title(ui, "Objects", |ui| {
            let add = icon_button(ui, Icon::Plus, "Add object");
            Popup::menu(&add).show(|ui| {
                menu_item(ui, &mut self.workspace, Command::Import);
                ui.separator();
                for command in super::viewport::SHAPES {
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
        let several = self.workspace.presets().filaments.len() > 1;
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
            let filaments = self.workspace.presets().filaments.clone();
            if filaments.len() > 1 {
                ui.menu_button("Filament", |ui| {
                    for (slot, filament) in filaments.iter().enumerate() {
                        if menu_row(
                            ui,
                            None,
                            &format!("{}  {}", slot + 1, rslicer_presets::alias(&filament.preset.name)),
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

    fn filament_dot(&self, ui: &mut Ui, slot: usize) {
        let color = rgb(self.workspace.project().color(slot));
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

    fn legend(&mut self, ui: &mut Ui) {
        let plate = self.workspace.plate();
        let Some(sliced) = self.workspace.result(plate).map(|r| r.sliced.clone()) else { return };
        region_title(ui, "Toolpaths", |ui| {
            if self.viewport.visibility != Default::default()
                && icon_button(ui, Icon::RotateCcw, "Show the default lines").clicked()
            {
                self.viewport.visibility = Default::default();
            }
        });
        let items: Vec<SelectItem> = ColorMode::ALL.iter().map(|m| SelectItem::new(m.label().0)).collect();
        let current = ColorMode::ALL.iter().position(|m| *m == self.viewport.color_mode);
        ui.horizontal(|ui| {
            label(ui, "Colour by", Type::Body);
            ui.add_space(6.0);
            let select =
                Select::new("Colour toolpaths by", Id::unique("color-mode")).width(ui.available_width());
            if let (_, Some(picked)) = select.show(ui, &items, current) {
                self.viewport.color_mode = ColorMode::ALL[picked];
            }
        });
        ui.add_space(6.0);
        if !self.viewport.color_mode.is_categorical() {
            self.ramp_legend(ui);
            ui.add_space(6.0);
        }
        let path = &sliced.toolpath;
        let share = |seconds: f32| format!("{:.0}%", seconds / sliced.seconds.max(0.01) * 100.0);
        let palette = self.workspace.prefs.feature_palette();
        let colored = self.viewport.color_mode == ColorMode::Feature;
        // With several colours most of the time can go there, which nobody expects who has not seen it.
        let changing = path.kind_seconds(Kind::ToolChange);
        let is_mostly_changing = Feature::ALL.iter().all(|f| path.usage(*f).seconds < changing);
        ScrollArea::vertical().id_salt("legend").auto_shrink([false, false]).show(ui, |ui| {
            if self.viewport.color_mode == ColorMode::Filament {
                self.filament_legend(ui, &sliced.filaments);
                ui.add_space(6.0);
            }
            if is_mostly_changing {
                self.legend_kind(ui, &sliced, Kind::ToolChange);
            }
            for feature in Feature::ALL {
                let usage = path.usage(feature);
                if usage.volume <= 0.0 {
                    continue;
                }
                let on = self.viewport.visibility.feature(feature);
                let color = colored.then(|| rgb(palette.color(feature)));
                let detail = duration(usage.seconds);
                let response =
                    legend_row(ui, color, feature.label(), [&detail, &share(usage.seconds)], on, on);
                if response.clicked() {
                    // Alt picks one line type and hides the rest.
                    if ui.input(|i| i.modifiers.alt) {
                        self.viewport.visibility = rslicer_render::Visibility::only(feature);
                    } else {
                        self.viewport.visibility.set_feature(feature, !on);
                    }
                }
                response.on_hover_text("Click to show or hide. Alt-click shows only this.");
            }
            ui.add_space(4.0);
            hairline(ui);
            ui.add_space(4.0);
            for kind in Kind::ALL.into_iter().skip(1).filter(|k| path.has_kind(*k)) {
                if kind != Kind::ToolChange || !is_mostly_changing {
                    self.legend_kind(ui, &sliced, kind);
                }
            }
            // Without it the times above would not add up to that of the print.
            let waiting = sliced.waiting();
            if waiting >= 0.5 {
                legend_time(ui, "Waiting", waiting, &share(waiting))
                    .on_hover_text("Heating, probing and other times without moves.");
            }
        });
    }

    /// A line of the legend about something other than extruded lines.
    fn legend_kind(&mut self, ui: &mut Ui, sliced: &Sliced, kind: Kind) {
        let on = self.viewport.visibility.kind(kind);
        let seconds = sliced.toolpath.kind_seconds(kind);
        let (detail, share) = if seconds >= 0.5 {
            (duration(seconds), format!("{:.0}%", seconds / sliced.seconds.max(0.01) * 100.0))
        } else {
            Default::default()
        };
        let text = match (kind, sliced.changes) {
            (Kind::ToolChange, 1) => "1 change".into(),
            (Kind::ToolChange, changes @ 2..) => format!("{changes} changes"),
            _ => kind.label().to_owned(),
        };
        let response =
            legend_row(ui, Some(rgb(super::viewport::kind_color(kind))), &text, [&detail, &share], on, true);
        if response.clicked() {
            self.viewport.visibility.set_kind(kind, !on);
        }
        response.on_hover_text(match kind {
            Kind::ToolChange => {
                "Changes of filament, with loading and unloading. Click to show or hide where it happens."
            }
            // Flushing consists of moves of the filament alone.
            Kind::Unretract => "Includes pushing out the previous filament. Click to show or hide.",
            _ => "Click to show or hide.",
        });
    }

    fn filament_legend(&mut self, ui: &mut Ui, used: &[FilamentUse]) {
        for used in used {
            ui.horizontal(|ui| {
                self.filament_dot(ui, used.slot);
                let name = self
                    .workspace
                    .presets()
                    .filaments
                    .get(used.slot)
                    .map(|f| rslicer_presets::alias(&f.preset.name).to_owned());
                ui.add_space(4.0);
                label(ui, &name.unwrap_or_default(), Type::Body);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    label(ui, &format!("{:.1} g", used.grams), Type::ValueSmall);
                });
            });
        }
    }

    fn ramp_legend(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let Some(range) = self.viewport.value_range() else { return };
        let (_, unit) = self.viewport.color_mode.label();
        let ramp = self.workspace.prefs.ramp();
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 14.0), Sense::hover());
        let steps = 48;
        for i in 0..steps {
            let x = |i: usize| rect.left() + rect.width() * i as f32 / steps as f32;
            let cell = Rect::from_min_max(pos2(x(i), rect.top()), pos2(x(i + 1) + 0.5, rect.bottom()));
            ui.painter().rect_filled(cell, 0.0, rgb(ramp.color(i as f32 / (steps - 1) as f32)));
        }
        ui.painter().rect_stroke(rect, 0.0, Stroke::new(1.0, c.outline), StrokeKind::Inside);
        response.widget_info(|| {
            WidgetInfo::labeled(
                egui::Role::Image,
                true,
                format!("From {:.2} to {:.2} {unit}", range.min, range.max),
            )
        });
        let decimals = if range.max - range.min < 5.0 { 2 } else { 0 };
        ui.add_space(3.0);
        ui.horizontal(|ui| {
            label(ui, &format!("{:.*}", decimals, range.min), Type::ValueSmall);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                label(ui, &format!("{:.*} {unit}", decimals, range.max), Type::ValueSmall);
            });
        });
    }
}

/// Whether there are settings that the panel would show.
fn has_settings(config: &rslicer_config::DynamicConfig) -> bool {
    config.ids().any(|id| crate::state::catalogue::catalogue().find(id).is_some())
}

/// A line of the legend about time in which nothing is drawn.
fn legend_time(ui: &mut Ui, text: &str, seconds: f32, share: &str) -> egui::Response {
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 24.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.add_space(26.0);
            label(ui, text, Type::Body);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(4.0);
                // Lined up with the rows above.
                ui.scope(|ui| {
                    ui.set_width(32.0);
                    label_color(ui, share, Type::ValueSmall, colors(ui).ink_3);
                });
                label(ui, &duration(seconds), Type::ValueSmall);
            });
        },
    )
    .response
}

/// A line of the legend that shows or hides something. Hidden ones lose their colour, not their place. Those that
/// are usually hidden are `is_strong` all the same: how long they take matters either way.
fn legend_row(
    ui: &mut Ui,
    color: Option<egui::Color32>,
    text: &str,
    [detail, share]: [&str; 2],
    on: bool,
    is_strong: bool,
) -> egui::Response {
    let c = colors(ui);
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 24.0));
    let response = ui.interact(rect, Id::unique(("legend", text)), Sense::click());
    response.widget_info(|| WidgetInfo::selected(egui::Role::CheckBox, true, on, text));
    if response.hovered() {
        ui.painter().rect_filled(rect, RADIUS, c.hover);
    }
    let y = rect.center().y;
    let mark = Rect::from_center_size(pos2(rect.left() + 11.0, y), vec2(12.0, 12.0));
    match color {
        Some(color) if on => {
            ui.painter().rect(mark, 2.0, color, Stroke::new(1.0, c.outline), StrokeKind::Inside);
        }
        _ => {
            ui.painter().rect_stroke(mark, 2.0, Stroke::new(1.0, c.outline), StrokeKind::Inside);
            if on {
                Icon::Check.paint(ui.painter(), mark.center(), 11.0, c.ink);
            }
        }
    }
    let ink = if is_strong { c.ink } else { c.ink_3 };
    let painter = ui.painter();
    let share = painter.text(
        pos2(rect.right() - 4.0, y),
        egui::Align2::RIGHT_CENTER,
        share,
        Type::ValueSmall.font(),
        c.ink_3,
    );
    let detail_right = if share.width() > 0.0 { rect.right() - 40.0 } else { rect.right() - 4.0 };
    let detail = painter.text(
        pos2(detail_right, y),
        egui::Align2::RIGHT_CENTER,
        detail,
        Type::ValueSmall.font(),
        if is_strong { c.ink_2 } else { c.ink_3 },
    );
    let room = Rect::from_min_max(rect.min, pos2(detail.left() - 4.0, rect.bottom()));
    painter.with_clip_rect(room).text(
        pos2(rect.left() + 26.0, y),
        egui::Align2::LEFT_CENTER,
        text,
        Type::Body.font(),
        ink,
    );
    focus_ring(ui, &response, rect);
    response
}
