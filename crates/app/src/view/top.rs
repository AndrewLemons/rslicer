//! The top row: the project, the places, and what comes next.

use egui::{Align, Id, Popup, RectAlign, Response, Sense, Ui, UiBuilder, WidgetInfo, vec2};
use rslicer_ui::theme::{Type, colors, focus_ring, radius, size, space};
use rslicer_ui::{
    Button, Icon, MenuItem, PrimaryButton, PrimaryState, Segment, Segments, Status, StatusChip, Surface,
    divider, icon_button, icon_toggle, label, menu_divider, search_button, shortcut_text, text_field,
    truncated,
};

use super::shell::SHORT_SEARCH;
use super::{Layout, Region, Shell, command_button, menu_item, menus, tip};
use crate::state::command::Command;
use crate::state::primary::Press;
use crate::state::printer::Mood;
use crate::state::stage::{Place, PrinterPage, Side, Surface as Goal};

/// How many recent files the menu of the project lists.
const RECENT: usize = 8;

/// Below this width the way to the printers is only an icon.
const SHORT_NAMES: f32 = 288.0;

impl Shell {
    /// The empty parts of the top row do what a title bar would. Everything else there is drawn over it.
    pub(super) fn title_bar(&mut self, ui: &mut Ui, layout: &Layout) {
        let bar = layout.window.with_max_y(layout.next.bottom());
        let grip = ui.interact(bar, Id::unique("title-bar"), Sense::click_and_drag() - Sense::FOCUSABLE);
        if grip.drag_started() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if grip.double_clicked() {
            let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
        }
    }

    pub(super) fn top_row(&mut self, ui: &mut Ui, layout: &Layout) {
        let capsule = Surface::capsule().backdrop(layout.backdrop);
        if layout.project.bottom() > layout.window.top() {
            capsule.show_in(ui, layout.project, |ui| self.project_capsule(ui));
            let margin = egui::Margin::symmetric(6, 0);
            capsule.margin(margin).show_in(ui, layout.places, |ui| self.places_capsule(ui));
        }
        capsule.show_in(ui, layout.next, |ui| self.next_capsule(ui));
        self.job_pill(ui, layout);
    }

    // ---- The project ----

    fn project_capsule(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.x = space::HAIR;
        ui.add_space((self.title_inset - space::M).max(0.0));
        if self.menu_button {
            let button = icon_button(ui, Icon::GripHorizontal, "Menu");
            Popup::menu(&button).show(|ui| menus::show(ui, &mut self.workspace));
        }
        command_button(ui, &mut self.workspace, Command::LeftPanel);
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            for command in [Command::Redo, Command::Undo] {
                self.step_button(ui, command);
            }
            ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| self.project_name(ui));
        });
    }

    /// Undo and redo say what they would change.
    fn step_button(&mut self, ui: &mut Ui, command: Command) {
        let w = &self.workspace;
        let step = if command == Command::Undo { w.undo_label() } else { w.redo_label() };
        let hint = step.map(|step| {
            let keys = shortcut_text(ui.ctx(), w.shortcuts.keys(command));
            format!("{}: {step}  {keys}", command.title())
        });
        let button = ui.add_enabled_ui(w.can(command), |ui| {
            let (rect, response) = ui.allocate_exact_size(vec2(size::TARGET, size::TARGET), Sense::click());
            response
                .widget_info(|| WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), command.title()));
            let c = colors(ui);
            if response.hovered() && ui.is_enabled() {
                ui.painter().rect_filled(rect, radius::CONTROL, c.hover);
            }
            let ink = if ui.is_enabled() { c.ink } else { c.outline };
            command.icon().paint(ui.painter(), rect.center(), size::ICON, ink);
            focus_ring(ui, &response, rect);
            response
        });
        let response = button.inner.on_hover_text(hint.as_deref().unwrap_or(command.title()));
        if response.clicked() {
            self.workspace.run(command);
        }
    }

    /// A click changes the name in place. The arrow for the menu shows under the pointer, so that the name has the room.
    fn project_name(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.x = 0.0;
        if let Some((name, needs_focus)) = &mut self.renaming {
            let id = Id::unique("project-name");
            let response = text_field(ui, id, "Name of the project", name, "Name", ui.available_width());
            if std::mem::take(needs_focus) {
                response.request_focus();
            }
            if response.lost_focus() {
                let name = self.renaming.take().map(|(name, _)| name).unwrap_or_default();
                if !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.workspace.rename_project(&name);
                }
            }
            return;
        }
        let c = colors(ui);
        let name = self.workspace.name();
        let is_modified = self.workspace.has_unsaved_work() && !self.workspace.is_viewing();
        let room = ui.available_rect_before_wrap();
        let place = room.with_min_y(room.center().y - size::PRIMARY / 2.0);
        let place = place.with_max_y(place.top() + size::PRIMARY);
        let response = ui.interact(place, Id::unique("project-name-button"), Sense::click());
        let spoken = if is_modified { format!("{name}, not saved yet") } else { name.clone() };
        response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, &spoken));
        let arrow = place.with_min_x(place.right() - size::TARGET);
        let menu = ui.interact(arrow, Id::unique("project-menu"), Sense::click());
        menu.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, "Project menu"));
        let has_arrow =
            response.contains_pointer() || menu.has_focus() || Popup::is_id_open(ui.ctx(), menu.id);
        if has_arrow {
            ui.painter().rect_filled(place, radius::CONTROL, c.hover);
        }
        let mut inside = place.shrink2(vec2(space::S, 0.0));
        if has_arrow {
            inside.max.x = arrow.left();
        }
        if is_modified {
            inside.max.x -= size::DOT + space::S;
        }
        let row = egui::Layout::left_to_right(Align::Center);
        let mut child = ui.new_child(UiBuilder::new().max_rect(inside).layout(row));
        let text = truncated(&mut child, &name, Type::Strong, c.ink);
        if is_modified {
            let at = text.rect.right_center() + vec2(space::S + size::DOT / 2.0, 0.0);
            ui.painter().circle_filled(at, size::DOT / 2.0, c.ink_3);
        }
        if has_arrow {
            Icon::ChevronDown.paint(ui.painter(), arrow.center(), size::ICON_SMALL, c.ink_2);
        }
        focus_ring(ui, &response, place);
        focus_ring(ui, &menu, arrow);
        let hint = if is_modified { "Click to rename. Changes are not saved yet" } else { "Click to rename" };
        if response.clicked() && !self.workspace.is_viewing() {
            self.renaming = Some((name, true));
        }
        Popup::menu(&menu).align(RectAlign::BOTTOM_END).show(|ui| self.project_menu(ui));
        Popup::context_menu(&response).show(|ui| self.project_menu(ui));
        response.on_hover_text(hint);
    }

    fn project_menu(&mut self, ui: &mut Ui) {
        for command in [Command::New, Command::Open, Command::Save, Command::SaveAs] {
            menu_item(ui, &mut self.workspace, command);
        }
        if let Some(path) = self.workspace.file.clone() {
            menu_divider(ui);
            let name = if ui.ctx().os().is_mac() { "Reveal in Finder" } else { "Show in folder" };
            if MenuItem::new(name).icon(Icon::FolderOpen).show(ui).clicked() {
                crate::state::workspace::reveal(&path);
                ui.close();
            }
        }
        let recent = self.workspace.recent_files(RECENT);
        if recent.is_empty() {
            return;
        }
        menu_divider(ui);
        for path in recent {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let row = MenuItem::new(&name).icon(Icon::File).show(ui);
            if row.on_hover_text(path.display().to_string()).clicked() {
                self.workspace.open(&path, None);
                ui.close();
            }
        }
    }

    // ---- The places ----

    fn places_capsule(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.x = space::XS;
        let width = ui.max_rect().width() + 2.0 * space::S;
        let place = self.workspace.stage().place();
        let views = [Place::Prepare, Place::Preview];
        let items = views.map(|view| Segment::new(view.label()));
        let is_tight = width < SHORT_NAMES;
        let room = if is_tight { 140.0 } else { 172.0 };
        let segments = Segments::new(Id::unique("places"), "View of the project", &items);
        let chosen = views.iter().position(|view| *view == place);
        if let Some(index) = segments.width(room).height(size::PRIMARY).show(ui, chosen) {
            self.workspace.show(Goal::Place(views[index]));
        }
        divider(ui, 20.0);
        let is_here = place == Place::Printers;
        let name = tip(ui, &self.workspace, Command::Printers);
        let clicked = if is_tight {
            icon_toggle(ui, Icon::Printer, "Printers", is_here, size::PRIMARY)
        } else {
            place_button(ui, Place::Printers.label(), is_here)
        };
        if clicked.on_hover_text(name).clicked() {
            self.workspace.show(Goal::Place(Place::Printers));
        }
        let keys = self.workspace.shortcuts.keys(Command::Palette).to_owned();
        let is_asked = if width >= SHORT_SEARCH {
            let room = ui.available_width();
            search_button(ui, Id::unique("search-anything"), "Search anything", &keys, room).clicked()
        } else {
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                icon_toggle(ui, Icon::Search, "Search anything", false, size::PRIMARY).clicked()
            })
            .inner
        };
        if is_asked {
            self.workspace.run(Command::Palette);
        }
    }

    // ---- What comes next ----

    fn next_capsule(&mut self, ui: &mut Ui) {
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = space::XS;
            self.primary_button(ui);
            let is_folded = self.workspace.panel(Side::Inspector).is_none() && self.workspace.has_inspector();
            if is_folded && !self.workspace.stage().is_focused() {
                command_button(ui, &mut self.workspace, Command::RightPanel);
            }
            ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| self.printer_chip(ui));
        });
    }

    fn primary_button(&mut self, ui: &mut Ui) {
        let primary = self.workspace.primary();
        let state = match (&primary.progress, primary.obstacle) {
            (Some(progress), _) => PrimaryState::Busy(progress.fraction),
            (_, Some(why)) => PrimaryState::Unavailable(why),
            _ if primary.press == Press::Fix => PrimaryState::Problem,
            _ => PrimaryState::Ready,
        };
        let id = Id::unique("next-step");
        self.begins(Region::Next, id);
        let button = PrimaryButton::new(id, &primary.label).icon(primary.icon).state(state);
        let entries = (!primary.menu.is_empty()).then_some(|ui: &mut Ui| {
            for entry in &primary.menu {
                let Some(is_on) = entry.is_on else {
                    menu_item(ui, &mut self.workspace, entry.command);
                    continue;
                };
                if MenuItem::new(entry.command.title()).checked(is_on).show(ui).clicked() {
                    self.workspace.run(entry.command);
                    ui.close();
                }
            }
        });
        let response = button.show(ui, entries);
        if response.is_clicked || response.is_cancelled {
            self.workspace.press_primary();
        }
        if state == PrimaryState::Ready
            && let Some(command) = primary.command()
        {
            response.button.on_hover_text(tip(ui, &self.workspace, command));
        }
    }

    fn printer_chip(&mut self, ui: &mut Ui) {
        let Some(entry) = self.workspace.printer_chip(&self.printers) else {
            if ui.add(Button::quiet("Add printer").icon(Icon::Plus).height(size::PRIMARY)).clicked() {
                self.add_connection();
            }
            return;
        };
        let done = entry.job.as_ref().and_then(|(_, done)| *done);
        let status = match entry.mood {
            _ if entry.sending.is_some() => Status::Busy(entry.sending.unwrap_or_default()),
            Mood::Ready | Mood::Finished => Status::Good,
            Mood::Printing | Mood::GettingReady => Status::Busy(done.unwrap_or(0.0)),
            Mood::Paused | Mood::Stopped => Status::Attention,
            Mood::Blocked => Status::Failed,
            Mood::NotConnected | Mood::Connecting | Mood::Offline | Mood::Online => Status::Unknown,
        };
        let mut chosen = None;
        let mut is_adding = false;
        let menu = |ui: &mut Ui| {
            for entry in self.workspace.printer_entries(&self.printers) {
                let item = MenuItem::new(&entry.name).checked(entry.is_in_use).detail(&entry.text);
                if item.show(ui).clicked() {
                    chosen = Some(entry.id);
                    ui.close();
                }
            }
            menu_divider(ui);
            is_adding = MenuItem::new("Add a printer…").icon(Icon::Plus).show(ui).clicked();
            if is_adding {
                ui.close();
            }
        };
        let chip = StatusChip::new(Id::unique("printer-chip"), &entry.name, &entry.text, status);
        let chip = chip.brief(&entry.brief);
        let response = chip.show(ui, Some(menu)).on_hover_text(format!("{}: {}", entry.name, entry.text));
        if response.clicked() {
            chosen = Some(entry.id);
        }
        if is_adding {
            self.add_connection();
        } else if let Some(id) = chosen {
            self.show_printer(&id);
        }
    }

    /// Goes to a printer, whether it is connected yet or not. See `PrinterEntry::id`.
    pub(super) fn show_printer(&mut self, id: &str) {
        self.workspace.show(Goal::Printer(PrinterPage::One(id.into())));
    }

    // ---- Below the places ----

    /// A job that has no other place to be seen, or that the toolpaths on show are those of an earlier version.
    fn job_pill(&mut self, ui: &mut Ui, layout: &Layout) {
        let slot = layout.job();
        if let Some(job) = self.workspace.job_on_show() {
            let pill =
                slot.float(ui, Id::unique("job"), |ui| rslicer_ui::job_pill(ui, &job.text, job.fraction));
            if pill.inner {
                self.workspace.stop_job(job.id);
            }
        } else if self.workspace.shows_old_toolpaths() {
            let margin = egui::Margin::symmetric(12, 0);
            slot.show(ui, Id::unique("out-of-date"), Surface::bar().margin(margin), |ui| {
                let c = colors(ui);
                let (rect, _) = ui.allocate_exact_size(vec2(size::ICON, size::ICON), Sense::hover());
                Icon::TriangleAlert.paint(ui.painter(), rect.center(), size::ICON, c.warning);
                label(ui, "Out of date: slice again to update", Type::Small);
            });
        }
    }
}

/// Reads like a segment, but stands alone: this place is not a view of the project.
fn place_button(ui: &mut Ui, name: &str, is_here: bool) -> Response {
    let button = if is_here { Button::new(name) } else { Button::quiet(name) };
    let response = ui.add(button.height(size::PRIMARY));
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_selected(is_here));
    response
}
