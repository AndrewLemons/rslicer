//! The top row: the project, the places, and what comes next.

use egui::{Align, Id, Popup, RectAlign, Sense, Ui, WidgetInfo, vec2};
use rslicer_ui::theme::{Type, colors, focus_ring, radius, size, space};
use rslicer_ui::{
    Button, DIVIDER, Icon, MenuItem, PrimaryButton, PrimaryState, Segment, Segments, Status, StatusChip,
    Surface, divider, icon_button, icon_toggle, label, menu_divider, paint_name, search_button,
    shortcut_text, text_field, text_width,
};

use super::shell::{Needs, Words};
use super::{Layout, Region, Shell, command_button, menu_item, menus, tip};
use crate::state::command::Command;
use crate::state::primary::{Press, Primary};
use crate::state::printer::Mood;
use crate::state::stage::{Place, PrinterPage, Side, Surface as Goal};

/// How many recent files the menu of the project lists.
const RECENT: usize = 8;

/// Of names that do not fit: the least that still says something, and what there should be room for.
const NAME: [f32; 2] = [48.0, 112.0];
/// Around what is in the Places capsule.
const PLACES_MARGIN: f32 = space::S;
/// Around what is in the others, as [`Surface::capsule`] has it.
const MARGIN: f32 = space::M;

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
            capsule.show_in(ui, layout.project, |ui| self.project_capsule(ui, layout.words));
            let margin = egui::Margin::symmetric(PLACES_MARGIN as i8, 0);
            capsule.margin(margin).show_in(ui, layout.places, |ui| self.places_capsule(ui, layout.words));
        }
        capsule.show_in(ui, layout.next, |ui| self.next_capsule(ui));
        self.job_pill(ui, layout);
    }

    pub(super) fn top_needs(&self, ui: &Ui) -> Needs {
        Needs {
            project: NAME.map(|most| self.project_width(ui, most).ceil()),
            places: [Words::Places, Words::Views, Words::None]
                .map(|words| self.places_width(ui, words).ceil()),
            next: [0.0, NAME[0], f32::INFINITY].map(|most| self.next_width(ui, Some(most)).ceil()),
            state: self.next_width(ui, None).ceil(),
            saved: 2.0 * (size::TARGET + space::HAIR) + NAME[0] - size::ICON,
        }
    }

    // ---- The project ----

    fn project_width(&self, ui: &Ui, most: f32) -> f32 {
        let icons = if self.menu_button { 4.0 } else { 3.0 };
        let mark = if self.shows_unsaved() { size::DOT + space::S } else { 0.0 };
        let name = text_width(ui, &self.workspace.name(), Type::Strong).min(most);
        let around = 2.0 * MARGIN + (self.title_inset - MARGIN).max(0.0);
        around + icons * (size::TARGET + space::HAIR) + space::HAIR + 2.0 * space::S + name + mark
    }

    fn shows_unsaved(&self) -> bool {
        self.workspace.has_unsaved_work() && !self.workspace.is_viewing()
    }

    fn project_capsule(&mut self, ui: &mut Ui, words: Words) {
        ui.spacing_mut().item_spacing.x = space::HAIR;
        ui.add_space((self.title_inset - MARGIN).max(0.0));
        if self.menu_button {
            let button = icon_button(ui, Icon::GripHorizontal, "Menu");
            rslicer_ui::menu(&button).show(|ui| menus::show(ui, &mut self.workspace));
        }
        command_button(ui, &mut self.workspace, Command::LeftPanel);
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            if words != Words::Least {
                for command in [Command::Redo, Command::Undo] {
                    self.step_button(ui, command);
                }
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
        let is_modified = self.shows_unsaved();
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
        let end = paint_name(ui, inside, &name, Type::Strong, c.ink);
        if is_modified {
            let at = egui::pos2(end + space::S + size::DOT / 2.0, inside.center().y);
            ui.painter().circle_filled(at, size::DOT / 2.0, c.ink_3);
        }
        if has_arrow {
            Icon::ChevronDown.paint(ui.painter(), arrow.center(), size::ICON_SMALL, c.ink_2);
        }
        focus_ring(ui, &response, place);
        focus_ring(ui, &menu, arrow);
        let hint = if is_modified { "Click to rename. Changes are not saved yet" } else { "Click to rename" };
        if response.clicked() && !self.workspace.is_viewing() {
            self.renaming = Some((name.clone(), true));
        }
        rslicer_ui::menu(&menu).align(RectAlign::BOTTOM_END).show(|ui| self.project_menu(ui));
        rslicer_ui::context_menu(&response).show(|ui| self.project_menu(ui));
        let is_cut = text_width(ui, &name, Type::Strong) > inside.width();
        let whole = if is_cut { format!("{name}\n{hint}") } else { hint.into() };
        response.on_hover_text(whole);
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

    /// Everything but the field for the search.
    fn places_width(&self, ui: &Ui, words: Words) -> f32 {
        let printers = match words {
            Words::All | Words::Places => place_button(false).natural_width(ui),
            Words::Views | Words::None | Words::Least => size::PRIMARY,
        };
        let views = segments(&views(words)).natural_width(ui);
        2.0 * PLACES_MARGIN + views + DIVIDER + printers + size::PRIMARY + 3.0 * space::XS
    }

    fn places_capsule(&mut self, ui: &mut Ui, words: Words) {
        ui.spacing_mut().item_spacing.x = space::XS;
        let place = self.workspace.stage().place();
        let items = views(words);
        let mut views = segments(&items);
        if words == Words::All {
            views = views.width(172.0);
        }
        if let Some(index) = views.show(ui, VIEWS.iter().position(|view| *view == place)) {
            self.workspace.show(Goal::Place(VIEWS[index]));
        }
        divider(ui, 20.0);
        let is_here = place == Place::Printers;
        let name = tip(ui, &self.workspace, Command::Printers);
        let clicked = if matches!(words, Words::Views | Words::None | Words::Least) {
            icon_toggle(ui, Icon::Printer, Place::Printers.label(), is_here, size::PRIMARY)
        } else {
            let response = ui.add(place_button(is_here));
            ui.ctx().accesskit_node_builder(response.id, |node| node.set_selected(is_here));
            response
        };
        if clicked.on_hover_text(name).clicked() {
            self.workspace.show(Goal::Place(Place::Printers));
        }
        let keys = self.workspace.shortcuts.keys(Command::Palette).to_owned();
        let is_asked = if words == Words::All {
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

    /// With no more than `most` of the name of the printer, or with all of it and how that is doing.
    fn next_width(&self, ui: &Ui, most: Option<f32>) -> f32 {
        let primary = self.workspace.primary();
        let button = primary_look(&primary).natural_width(ui, !primary.menu.is_empty());
        let fold = if self.has_folded_inspector() { size::TARGET + space::XS } else { 0.0 };
        let printer = match self.workspace.printer_chip(&self.printers) {
            Some(entry) => {
                let chip = StatusChip::new(Id::unique("printer-chip"), &entry.name, "", Status::Unknown);
                match most {
                    Some(most) => chip.width_of_name(ui, most),
                    None => chip.brief(&entry.brief).width_with_state(ui),
                }
            }
            None => add_printer().natural_width(ui),
        };
        2.0 * MARGIN + button + space::XS + fold + printer
    }

    fn has_folded_inspector(&self) -> bool {
        let w = &self.workspace;
        w.panel(Side::Inspector).is_none() && w.has_inspector() && !w.stage().is_focused()
    }

    fn next_capsule(&mut self, ui: &mut Ui) {
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = space::XS;
            self.primary_button(ui);
            if self.has_folded_inspector() {
                command_button(ui, &mut self.workspace, Command::RightPanel);
            }
            ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| self.printer_chip(ui));
        });
    }

    fn primary_button(&mut self, ui: &mut Ui) {
        let primary = self.workspace.primary();
        self.begins(Region::Next, Id::unique("next-step"));
        let button = primary_look(&primary);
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
        if primary_state(&primary) == PrimaryState::Ready
            && let Some(command) = primary.command()
        {
            response.button.on_hover_text(tip(ui, &self.workspace, command));
        }
    }

    fn printer_chip(&mut self, ui: &mut Ui) {
        let Some(entry) = self.workspace.printer_chip(&self.printers) else {
            if ui.add(add_printer()).clicked() {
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

const VIEWS: [Place; 2] = [Place::Prepare, Place::Preview];

fn views(words: Words) -> [Segment<'static>; 2] {
    let icons = [Command::Prepare.icon(), Command::Preview.icon()];
    [0, 1].map(|i| {
        let segment = Segment::new(VIEWS[i].label());
        if matches!(words, Words::None | Words::Least) { segment.icon(icons[i]).sign(true) } else { segment }
    })
}

fn segments<'a>(items: &'a [Segment<'a>]) -> Segments<'a> {
    Segments::new(Id::unique("places"), "View of the project", items).height(size::PRIMARY)
}

/// Reads like a segment, but stands alone: this place is not a view of the project.
fn place_button(is_here: bool) -> Button<'static> {
    let name = Place::Printers.label();
    if is_here { Button::new(name) } else { Button::quiet(name) }.height(size::PRIMARY)
}

fn add_printer() -> Button<'static> {
    Button::quiet("Add printer").icon(Icon::Plus).height(size::PRIMARY)
}

fn primary_state(primary: &Primary) -> PrimaryState<'static> {
    match (&primary.progress, primary.obstacle) {
        (Some(progress), _) => PrimaryState::Busy(progress.fraction),
        (_, Some(why)) => PrimaryState::Unavailable(why),
        _ if primary.press == Press::Fix => PrimaryState::Problem,
        _ => PrimaryState::Ready,
    }
}

fn primary_look(primary: &Primary) -> PrimaryButton<'_> {
    let button = PrimaryButton::new(Id::unique("next-step"), &primary.label);
    button.icon(primary.icon).state(primary_state(primary))
}
