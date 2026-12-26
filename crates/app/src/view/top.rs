//! The top row: the project, the places, and what comes next.

use egui::{Align, Id, RectAlign, Sense, Ui, WidgetInfo, vec2};
use rslicer_ui::theme::{Type, colors, focus_ring, radius, size, space};
use rslicer_ui::{
    Button, DIVIDER, Icon, MenuItem, PrimaryButton, PrimaryState, Segment, Segments, Status, StatusChip,
    Surface, divider, icon_button, icon_toggle, label, menu_divider, paint_name, search_button,
    shortcut_text, text_field, text_width,
};

use super::shell::{Needs, Words};
use super::{Layout, Region, Shell, command_button, menu_item, menus, tip};
use crate::state::command::Command;
use crate::state::primary::{MenuEntry, Press, Primary};
use crate::state::printer::Mood;
use crate::state::stage::{Place, PrinterPage, Side, Surface as Goal};
use crate::state::workspace::PrinterEntry;

/// How many recent files the menu of the project lists.
const RECENT: usize = 8;

/// Of the name of the project: the least in a window as small as it gets, the least elsewhere, and what there should be room
/// for.
const NAME: [f32; 3] = [28.0, 80.0, 112.0];
/// How many letters of the name of a printer are always there.
const LETTERS: usize = 6;
/// The time after the primary button turned into another one in which it ignores clicks, in seconds. They were meant for what
/// it was before.
const GUARD: f64 = 0.4;
/// Narrower windows are only on screens that have no more room.
const SMALL: f32 = 640.0;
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
            capsule.named("Project").show_in(ui, layout.project, |ui| self.project_capsule(ui, layout.steps));
            let margin = egui::Margin::symmetric(PLACES_MARGIN as i8, 0);
            capsule
                .named("Places")
                .margin(margin)
                .show_in(ui, layout.places, |ui| self.places_capsule(ui, layout.words));
        }
        capsule.named("Printer and next step").show_in(ui, layout.next, |ui| self.next_capsule(ui));
        self.job_pill(ui, layout);
    }

    pub(super) fn top_needs(&self, ui: &Ui) -> Needs {
        let is_at_printers = self.workspace.stage().place() == Place::Printers;
        let (natural, least) = self.primary_widths(ui);
        let rest = 2.0 * MARGIN + if self.offers_inspector(ui) { size::TARGET + space::XS } else { 0.0 };
        let [short, named, stated, whole] = self.chip_widths(ui).map(|width| width + rest + space::XS);
        Needs {
            project: NAME.map(|most| self.project_width(ui, most).ceil()),
            step: size::TARGET + space::HAIR,
            // They are about the plate.
            steps: if is_at_printers { 0 } else { 2 },
            places: [Words::Places, Words::None].map(|words| self.places_width(ui, words).ceil()),
            next: [short, named, stated].map(|width| (width + least).ceil()),
            state: (stated + natural).ceil(),
            whole: (whole + natural).ceil(),
        }
    }

    // ---- The project ----

    /// Without undo and redo.
    fn project_width(&self, ui: &Ui, most: f32) -> f32 {
        let icons = if self.menu_button { 2.0 } else { 1.0 };
        let mark = if self.shows_unsaved() { size::DOT + space::S } else { 0.0 };
        let name = text_width(ui, &self.workspace.name(), Type::Strong).min(most);
        let around = 2.0 * MARGIN + (self.title_inset - MARGIN).max(0.0);
        around + icons * (size::TARGET + space::HAIR) + space::HAIR + space::S + name + mark + ARROW
    }

    fn shows_unsaved(&self) -> bool {
        self.workspace.has_unsaved_work() && !self.workspace.is_viewing()
    }

    fn project_capsule(&mut self, ui: &mut Ui, steps: usize) {
        ui.spacing_mut().item_spacing.x = space::HAIR;
        ui.add_space((self.title_inset - MARGIN).max(0.0));
        if self.menu_button {
            let button = icon_button(ui, Icon::Menu, "Menu");
            rslicer_ui::menu(&button).show(|ui| menus::show(ui, &mut self.workspace));
        }
        command_button(ui, &mut self.workspace, Command::LeftPanel);
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            let shown = [Command::Undo, Command::Redo];
            for command in shown.into_iter().take(steps).rev() {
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

    /// A click changes the name in place.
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
        // What is at hand in Printers is a printer.
        let is_aside = self.workspace.stage().place() == Place::Printers;
        let name = self.workspace.name();
        let is_modified = self.shows_unsaved();
        let room = ui.available_rect_before_wrap();
        let place = room.with_min_y(room.center().y - size::PRIMARY / 2.0);
        let place = place.with_max_y(place.top() + size::PRIMARY);
        let response = ui.interact(place, Id::unique("project-name-button"), Sense::click());
        let spoken = if is_modified { format!("{name}, not saved yet") } else { name.clone() };
        response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, &spoken));
        let arrow = place.with_min_x(place.right() - ARROW);
        let menu = ui.interact(arrow, Id::unique("project-menu"), Sense::click());
        menu.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, "Project menu"));
        for (half, part) in [(&response, place.with_max_x(arrow.left())), (&menu, arrow)] {
            if half.hovered() {
                ui.painter().rect_filled(part, radius::CONTROL, c.hover);
            }
        }
        let mut inside = place.with_min_x(place.left() + space::S).with_max_x(arrow.left());
        if is_modified {
            inside.max.x -= size::DOT + space::S;
        }
        let end = paint_name(ui, inside, &name, Type::Strong, if is_aside { c.ink_2 } else { c.ink });
        if is_modified {
            let at = egui::pos2(end + space::S + size::DOT / 2.0, inside.center().y);
            ui.painter().circle_filled(at, size::DOT / 2.0, c.ink_3);
        }
        Icon::ChevronDown.paint(ui.painter(), arrow.center(), size::ICON_SMALL, c.ink_3);
        focus_ring(ui, &response, place.with_max_x(arrow.left()));
        focus_ring(ui, &menu, arrow);
        let hint = match (self.workspace.is_viewing(), is_modified) {
            (true, _) => "",
            (_, true) => "Click to rename. Changes are not saved yet",
            _ => "Click to rename",
        };
        if response.clicked() && !self.workspace.is_viewing() {
            self.renaming = Some((name.clone(), true));
        }
        rslicer_ui::menu(&menu).align(RectAlign::BOTTOM_END).show(|ui| self.project_menu(ui));
        menu.on_hover_text("Project menu");
        rslicer_ui::context_menu(&response).show(|ui| self.project_menu(ui));
        let is_cut = text_width(ui, &name, Type::Strong) > inside.width();
        let whole = if is_cut { format!("{name}\n{hint}") } else { hint.into() };
        if !whole.is_empty() {
            response.on_hover_text(whole.trim_end());
        }
    }

    fn project_menu(&mut self, ui: &mut Ui) {
        for command in [Command::New, Command::Open] {
            menu_item(ui, &mut self.workspace, command);
        }
        let recent = self.workspace.recent_files(RECENT);
        if !recent.is_empty() {
            let row = MenuItem::new("Open recent").icon(Icon::History);
            row.menu(ui, |ui| {
                for path in recent {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    let row = MenuItem::new(&name).icon(Icon::File).show(ui);
                    if row.on_hover_text(path.display().to_string()).clicked() {
                        self.workspace.open(&path, None);
                        ui.close();
                    }
                }
            });
        }
        menu_divider(ui);
        for command in [Command::Save, Command::SaveAs] {
            menu_item(ui, &mut self.workspace, command);
        }
        menu_divider(ui);
        let can_rename = !self.workspace.is_viewing();
        let rename = ui.add_enabled_ui(can_rename, |ui| MenuItem::new("Rename").icon(Icon::Pencil).show(ui));
        if rename.inner.clicked() {
            self.renaming = Some((self.workspace.name(), true));
            ui.close();
        }
        if let Some(path) = self.workspace.file.clone() {
            let name = if ui.ctx().os().is_mac() { "Reveal in Finder" } else { "Show in folder" };
            if MenuItem::new(name).icon(Icon::Folder).show(ui).clicked() {
                crate::state::workspace::reveal(&path);
                ui.close();
            }
        }
    }

    // ---- The places ----

    /// Everything but the field for the search.
    fn places_width(&self, ui: &Ui, words: Words) -> f32 {
        let names = self.place_names(ui);
        let places = segments(&places(words, &names)).natural_width(ui);
        2.0 * PLACES_MARGIN + places + DIVIDER + 2.0 * space::S + size::PRIMARY
    }

    fn place_names(&self, ui: &Ui) -> [String; 3] {
        [Command::Prepare, Command::Preview, Command::Printers].map(|place| tip(ui, &self.workspace, place))
    }

    fn places_capsule(&mut self, ui: &mut Ui, words: Words) {
        ui.spacing_mut().item_spacing.x = space::S;
        let place = self.workspace.stage().place();
        let names = self.place_names(ui);
        let items = places(words, &names);
        if let Some(index) = segments(&items).show(ui, PLACES.iter().position(|one| *one == place)) {
            self.workspace.show(Goal::Place(PLACES[index]));
        }
        let keys = self.workspace.shortcuts.keys(Command::Palette).to_owned();
        let is_asked = if words == Words::All {
            let room = ui.available_width();
            search_button(ui, Id::unique("search-anything"), "Search anything", &keys, room).clicked()
        } else {
            divider(ui, 20.0);
            icon_toggle(ui, Icon::Search, "Search anything", None, size::PRIMARY).clicked()
        };
        if is_asked {
            self.workspace.run(Command::Palette);
        }
    }

    // ---- What comes next ----

    /// Finds out what comes next, once for a frame: its button is measured before it is drawn.
    pub(super) fn follow_next(&mut self, ui: &Ui) {
        let next = self.workspace.primary(&mut self.printers);
        if self.next.as_ref().is_none_or(|last| last.press != next.press) {
            let is_first = self.next.is_none();
            self.next_since = if is_first { f64::NEG_INFINITY } else { ui.input(|i| i.time) };
        }
        self.next = Some(next);
    }

    /// Of the primary button: as wide as it should be, and at least.
    fn primary_widths(&self, ui: &Ui) -> (f32, f32) {
        let Some(primary) = &self.next else { return (0.0, 0.0) };
        let (look, has_menu) = (primary_look(primary), !primary.menu.is_empty());
        (look.natural_width(ui, has_menu), look.least_width(ui, has_menu))
    }

    /// Of the printer: with a few letters of its name, with all of it, and with its state in the fewest and in more words.
    fn chip_widths(&self, ui: &Ui) -> [f32; 4] {
        match self.chip_entry() {
            Some(entry) => {
                let chip = StatusChip::new(Id::unique("printer-chip"), &entry.name, "", Status::Unknown);
                let is_short = entry.name.chars().count() <= LETTERS + 2;
                let start: String = entry.name.chars().take(LETTERS + 1).chain(['…']).collect();
                let most = if is_short { f32::INFINITY } else { text_width(ui, &start, Type::Strong) };
                let named = chip.width_of_name(ui, f32::INFINITY);
                let with = |words: Option<&String>| {
                    named + words.map_or(0.0, |words| text_width(ui, words, Type::Value) + space::M)
                };
                [chip.width_of_name(ui, most), named, with(entry.brief.last()), with(entry.brief.first())]
            }
            // The button beside it does the same.
            None if self.workspace.stage().place() == Place::Printers => [0.0; 4],
            None => [add_printer().natural_width(ui); 4],
        }
    }

    fn chip_entry(&self) -> Option<PrinterEntry> {
        self.workspace.printer_chip(&self.printers)
    }

    /// The button that brings the folded inspector back. On the smallest of screens the edge of the window does it alone.
    fn offers_inspector(&self, ui: &Ui) -> bool {
        let w = &self.workspace;
        let is_folded = w.panel(Side::Inspector).is_none() && w.has_inspector() && !w.stage().is_focused();
        is_folded && ui.ctx().content_rect().width() >= SMALL
    }

    fn next_capsule(&mut self, ui: &mut Ui) {
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = space::XS;
            let fold = if self.offers_inspector(ui) { size::TARGET + space::XS } else { 0.0 };
            // The padding of the button gives way to words.
            let (natural, least) = self.primary_widths(ui);
            let chip = self.chip_widths(ui)[2];
            let room = ui.available_width() - fold - space::XS - chip;
            // Without a printer beside it the button has all of the room.
            let wanted = if chip > 0.0 { natural.min(room) } else { ui.available_width() - fold };
            self.primary_button(ui, wanted.max(least));
            if self.offers_inspector(ui) {
                command_button(ui, &mut self.workspace, Command::RightPanel);
            }
            ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| self.printer_chip(ui));
        });
    }

    fn primary_button(&mut self, ui: &mut Ui, width: f32) {
        let Some(primary) = self.next.clone() else { return };
        self.begins(Region::Next, Id::unique("next-step"));
        let button = primary_look(&primary).width(width);
        let mut chosen = None;
        let entries = (!primary.menu.is_empty()).then_some(|ui: &mut Ui| {
            for entry in &primary.menu {
                match entry {
                    MenuEntry::Run(command) => _ = menu_item(ui, &mut self.workspace, *command),
                    MenuEntry::Check(command, is_on) => {
                        let item = MenuItem::new(command.title()).icon(command.icon()).checked(*is_on);
                        if item.show(ui).clicked() {
                            self.workspace.run(*command);
                            ui.close();
                        }
                    }
                    MenuEntry::Step(step) => {
                        let item = MenuItem::new(&step.label).icon(step.icon);
                        let row = ui.add_enabled_ui(step.obstacle.is_none(), |ui| item.show(ui)).inner;
                        let row = row.on_disabled_hover_text(step.obstacle.unwrap_or_default());
                        if row.clicked() {
                            chosen = Some(Press::Printer(step.act.clone()));
                            ui.close();
                        }
                    }
                }
            }
        });
        let response = button.show(ui, entries);
        let is_new = ui.input(|i| i.time) - self.next_since < GUARD;
        if response.is_cancelled || response.is_clicked && !is_new {
            chosen = Some(primary.press.clone());
        }
        if primary_state(&primary) == PrimaryState::Ready
            && let Some(command) = primary.command()
        {
            response.button.on_hover_text(tip(ui, &self.workspace, command));
        }
        if let Some(press) = chosen {
            self.workspace.press(&mut self.printers, press);
        }
    }

    fn printer_chip(&mut self, ui: &mut Ui) {
        let Some(entry) = self.chip_entry() else {
            let is_said = self.workspace.stage().place() == Place::Printers;
            if !is_said && ui.add(add_printer()).clicked() {
                self.add_connection();
            }
            return;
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
        let chip = StatusChip::new(Id::unique("printer-chip"), &entry.name, &entry.text, status_of(&entry));
        let chip = chip.brief(&entry.brief);
        let about = format!("{}: {}", entry.name, entry.whole_state());
        let response = chip.show(ui, Some(menu)).on_hover_text(about);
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
            let margin = egui::Margin { left: 12, right: 6, top: 2, bottom: 2 };
            let can_slice = self.workspace.can(Command::Slice);
            slot.show(ui, Id::unique("out-of-date"), Surface::bar().margin(margin), |ui| {
                let c = colors(ui);
                let (rect, _) = ui.allocate_exact_size(vec2(size::ICON, size::ICON), Sense::hover());
                Icon::TriangleAlert.paint(ui.painter(), rect.center(), size::ICON, c.warning);
                label(ui, "Out of date", Type::Small);
                if can_slice && ui.add(Button::quiet("Slice again").compact()).clicked() {
                    self.workspace.run(Command::Slice);
                }
            });
        }
    }
}

/// The arrow beside the name of the project.
const ARROW: f32 = 28.0;

const PLACES: [Place; 3] = [Place::Prepare, Place::Preview, Place::Printers];

fn places<'a>(words: Words, names: &'a [String; 3]) -> [Segment<'a>; 3] {
    let icons = [Command::Prepare, Command::Preview, Command::Printers].map(Command::icon);
    [0, 1, 2].map(|i| Segment {
        tip: &names[i],
        ..Segment::new(PLACES[i].label()).icon(icons[i]).sign(words == Words::None)
    })
}

fn segments<'a>(items: &'a [Segment<'a>]) -> Segments<'a> {
    Segments::new(Id::unique("places"), "Place", items).height(size::PRIMARY)
}

fn add_printer() -> Button<'static> {
    Button::quiet("Add a printer").icon(Icon::Plus).height(size::PRIMARY)
}

/// The mark of a printer, the same wherever its name is.
pub(super) fn status_of(entry: &PrinterEntry) -> Status {
    let done = entry.job.as_ref().and_then(|(_, done)| *done);
    match entry.mood {
        _ if entry.sending.is_some() => Status::Busy(entry.sending.unwrap_or_default()),
        Mood::Ready | Mood::Finished => Status::Good,
        Mood::Printing | Mood::GettingReady => Status::Busy(done.unwrap_or(0.0)),
        Mood::Paused | Mood::Stopped => Status::Attention,
        Mood::Blocked => Status::Failed,
        Mood::NotConnected | Mood::Connecting | Mood::Offline | Mood::Online => Status::Unknown,
    }
}

fn primary_state(primary: &Primary) -> PrimaryState<'static> {
    match (&primary.progress, primary.obstacle) {
        (Some(progress), _) => PrimaryState::Busy(*progress),
        (_, Some(why)) => PrimaryState::Unavailable(why),
        _ if primary.press == Press::Fix => PrimaryState::Problem,
        _ => PrimaryState::Ready,
    }
}

fn primary_look(primary: &Primary) -> PrimaryButton<'_> {
    let button = PrimaryButton::new(Id::unique("next-step"), &primary.label);
    button.icon(primary.icon).state(primary_state(primary))
}
