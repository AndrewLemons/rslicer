//! Libraries of presets: those that are here, what of others waits for a look, and how to share one's own.

use egui::{Align, Id, Key, Layout, Popup, Rect, ScrollArea, Sense, Ui, vec2};
use rslicer_presets::sources::Source;
use rslicer_presets::{LibraryId, OwnLibrary};
use rslicer_ui::theme::{Type, colors, radius, size, space};
use rslicer_ui::{
    Button, Card, Icon, MenuItem, Tone, badge, icon_button, label_color, menu_divider, section_header,
    text_field, truncated,
};

use super::library::{show_name, title_row};
use super::pages::{empty_library, field_line, wide_text};
use crate::state::library::LibraryPage;
use crate::state::shelf::{Listed, Task, place_of};
use crate::state::workspace::{counted, reveal};
use crate::view::{Shell, SystemRequest, menu_row};

/// Of a library in the list.
const LINE: f32 = 52.0;

impl Shell {
    pub(super) fn libraries_page(&mut self, ui: &mut Ui) {
        let list = self.workspace.shelf.list.clone();
        let task = self.workspace.library_task().filter(|task| !matches!(task, Task::Look));
        let task = task.map(Task::label);
        title_row(ui, "Libraries", |ui| {
            let c = colors(ui);
            if let Some(task) = task {
                label_color(ui, task, Type::Small, c.ink_2);
                ui.add(egui::Spinner::new().size(size::ICON_SMALL).color(c.ink_3));
            } else if list.iter().any(|one| matches!(one.source, Some(Source::Address(_))))
                && ui.add(Button::new("Look for updates").icon(Icon::RefreshCw)).clicked()
            {
                self.workspace.arrange_libraries(Task::UpdateAll(false));
            }
        });
        ScrollArea::vertical().id_salt("libraries").auto_shrink([false, false]).show(ui, |ui| {
            ui.set_max_width(ui.available_width() - size::ICON_SMALL);
            ui.spacing_mut().item_spacing.y = space::S;
            for review in self.workspace.shelf.reviews.clone() {
                let detail = match review.risks.len() {
                    0 => "Nothing in it is unusual".to_owned(),
                    count => format!("{} in it could do harm", counted(count, "thing")),
                };
                let title = review.news();
                let card = Card::new(Tone::Suggestion, &title).icon(Icon::BookOpen).detail(&detail);
                if ui.push_id(&review.pending.id, |ui| card.actions(&["Look at it"]).show(ui)).inner.is_some()
                {
                    let page = LibraryPage::Review(review.pending.id.clone(), false);
                    self.workspace.library.page = Some(page);
                }
            }
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                list.iter().for_each(|library| self.library_line(ui, library));
            });
            ui.add_space(space::M);
            self.add_library(ui, task.is_some());
            ui.add_space(space::M);
            self.share_library(ui);
        });
    }

    fn library_line(&mut self, ui: &mut Ui, library: &Listed) {
        let c = colors(ui);
        let is_own = library.id == OwnLibrary::id();
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), LINE), Sense::hover());
        let sign = Rect::from_center_size(rect.left_center() + vec2(18.0, 0.0), vec2(36.0, 36.0));
        ui.painter().rect_filled(sign, radius::CARD, c.sunken);
        let icon = if is_own { Icon::Pencil } else { Icon::BookOpen };
        icon.paint(ui.painter(), sign.center(), size::ICON, c.ink_2);
        let layout = Layout::right_to_left(Align::Center);
        let end = rect.with_min_x(rect.right() - 40.0);
        let mut buttons = ui.new_child(egui::UiBuilder::new().max_rect(end).layout(layout));
        self.library_menu(&mut buttons, library);
        let lines = Rect::from_min_max(
            egui::pos2(sign.right() + space::L, rect.center().y - 19.0),
            egui::pos2(end.left(), rect.center().y + 19.0),
        );
        let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(lines));
        ui.spacing_mut().item_spacing = vec2(space::S, 0.0);
        ui.horizontal(|ui| {
            let name = if is_own { "Your presets" } else { &library.name };
            let ink = if library.is_enabled { c.ink } else { c.ink_3 };
            label_color(ui, name, Type::Strong, ink);
            if !library.version.is_empty() && !is_own {
                label_color(ui, &library.version, Type::Small, c.ink_2);
            }
            if !library.is_enabled {
                badge(ui, "Off", c.ink_2, c.sunken);
            } else if library.problem.is_some() {
                badge(ui, "Not usable", c.danger, c.danger_soft);
            } else if library.pin.is_some() {
                badge(ui, "Stays at this version", c.ink_2, c.sunken);
            }
        });
        let place = match &library.source {
            Some(source) => place_of(source),
            None if library.id.as_str() == LibraryId::OFFICIAL => "Comes with rslicer".into(),
            None => String::new(),
        };
        let parts = [counted(library.presets, "preset"), place];
        let text = parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ");
        let shown = truncated(ui, &text, Type::Small, c.ink_2);
        let mut about = vec![library.description.clone()];
        if !library.authors.is_empty() {
            about.push(format!("By {}", library.authors.join(", ")));
        }
        about.extend(library.source.as_ref().map(ToString::to_string));
        about.extend(library.problem.clone());
        about.retain(|line| !line.is_empty());
        if !about.is_empty() {
            shown.on_hover_text(about.join("\n"));
        }
    }

    fn library_menu(&mut self, ui: &mut Ui, library: &Listed) {
        let is_own = library.id == OwnLibrary::id();
        let is_built_in = library.id.as_str() == LibraryId::OFFICIAL;
        if is_built_in && library.source.is_none() && library.previous.is_none() {
            // It is as the program is. There is nothing to arrange.
            return;
        }
        let id = library.id.clone();
        let own_folder = self.workspace.shelf.own_folder();
        let folder = match &library.source {
            Some(Source::Folder(folder)) => Some(folder.as_path()),
            _ if is_own => Some(own_folder.as_path()),
            _ => None,
        };
        let button = icon_button(ui, Icon::Ellipsis, &format!("Actions for {}", library.name));
        let mut task = None;
        Popup::menu(&button).show(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if matches!(library.source, Some(Source::Address(_))) {
                if menu_row(ui, Some(Icon::RefreshCw), "Look for a newer version", "", true) {
                    task = Some(Task::Update(id.clone()));
                }
                let look = MenuItem::new("Look at every start").checked(library.is_automatic);
                if look.show(ui).clicked() {
                    task = Some(Task::Automatic(id.clone(), !library.is_automatic));
                    ui.close();
                }
                let stay = MenuItem::new("Stay at this version").checked(library.pin.is_some());
                if stay.show(ui).clicked() {
                    let version = library.pin.is_none().then(|| library.version.clone());
                    task = Some(Task::Pin(id.clone(), version));
                    ui.close();
                }
            }
            if let Some(previous) = &library.previous {
                let text = format!("Go back to version {previous}");
                if menu_row(ui, Some(Icon::History), &text, "", true) {
                    task = Some(Task::RollBack(id.clone()));
                }
            }
            if let Some(folder) = folder {
                if menu_row(ui, Some(Icon::FolderOpen), show_name(ui), "", true) {
                    reveal(folder);
                }
                if menu_row(ui, Some(Icon::Upload), "Pack it for others…", "", library.presets > 0) {
                    if is_own {
                        self.workspace.library.page = Some(LibraryPage::Share { name: String::new() });
                    } else {
                        self.system.push(SystemRequest::PublishLibrary(folder.to_owned(), None));
                    }
                }
            }
            if !is_own && !is_built_in {
                menu_divider(ui);
                let (icon, text) =
                    if library.is_enabled { (Icon::EyeOff, "Switch off") } else { (Icon::Eye, "Switch on") };
                if menu_row(ui, Some(icon), text, "", true) {
                    task = Some(Task::Enable(id.clone(), !library.is_enabled));
                }
                if MenuItem::new("Remove").icon(Icon::Trash2).danger().show(ui).clicked() {
                    task = Some(Task::Remove(id.clone()));
                    ui.close();
                }
            }
        });
        if let Some(task) = task {
            self.workspace.arrange_libraries(task);
        }
    }

    fn add_library(&mut self, ui: &mut Ui, is_busy: bool) {
        section_header(ui, "Add a library", None, |_| {});
        field_line(ui, |ui| {
            const BUTTONS: f32 = 124.0;
            let name = "Its web address";
            let address = &mut self.workspace.library.address;
            let hint = "https://github.com/someone/presets";
            let width = ui.available_width() - BUTTONS;
            let field = text_field(ui, Id::unique("library-address"), name, address, hint, width);
            let is_entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let can_add = !address.trim().is_empty() && !is_busy;
            let button = ui.add_enabled(can_add, Button::new("Add library"));
            if can_add && (button.clicked() || is_entered) {
                self.workspace.add_library();
            }
            if icon_button(ui, Icon::FolderOpen, "Use a folder on this computer").clicked() {
                self.system.push(SystemRequest::AddLibrary);
            }
        });
        let text = "Nothing in it is used before you have seen what it does.";
        label_color(ui, text, Type::Small, colors(ui).ink_2);
    }

    fn share_library(&mut self, ui: &mut Ui) {
        section_header(ui, "Share your own", None, |_| {});
        wide_text(ui, "Others add your library by its address, and get each new version of it.");
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::M;
            if ui.add(Button::new("Pack your presets…").icon(Icon::Upload)).clicked() {
                self.workspace.library.page = Some(LibraryPage::Share { name: String::new() });
            }
            if ui.add(Button::new("Begin a library…").icon(Icon::Plus)).clicked() {
                self.workspace.library.page = Some(empty_library());
            }
        });
    }
}
