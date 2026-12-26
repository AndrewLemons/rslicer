//! The sheet for libraries of presets: those that are here, what of others waits for a look, and how to share one's own.

use std::path::Path;

use egui::{Id, Popup, Ui, vec2};
use rslicer_presets::sources::{NewLibrary, Source};
use rslicer_presets::{LibraryId, OwnLibrary};
use rslicer_ui::theme::{RADIUS, Type, colors};
use rslicer_ui::{
    Button, Icon, badge, hairline, icon_button, label, label_color, progress_bar, text_field, truncated,
};

use super::{Shell, SystemRequest, menu_row};
use crate::state::shelf::{Listed, Review, Task};
use crate::state::workspace::{Details, Request, counted, file_name, in_words, reveal};

/// How many risks are told before the user asks for all of them.
const FEW: usize = 6;

#[derive(Default)]
pub struct LibrarySheet {
    /// The address or folder of a library to add.
    address: String,
    creating: Option<Creating>,
    /// The user's own presets are about to be packed under this name.
    publishing: Option<String>,
    /// Those of which all risks are on show.
    open: Vec<LibraryId>,
}

#[derive(Default)]
struct Creating {
    name: String,
    author: String,
}

/// `Kim's filaments` is known as `kim-s-filaments`.
fn id_of(name: &str) -> Option<LibraryId> {
    let mut id = String::new();
    for c in name.trim().to_lowercase().chars() {
        match c {
            'a'..='z' | '0'..='9' => id.push(c),
            _ if !id.is_empty() && !id.ends_with('-') => id.push('-'),
            _ => {}
        }
    }
    id.trim_end_matches('-').parse::<LibraryId>().ok().filter(|id| !id.is_reserved())
}

impl Shell {
    pub(super) fn libraries_sheet(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let task = self.workspace.library_task().map(|task| task.label());
        if let Some(task) = task {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(14.0).color(c.ink_3));
                label_color(ui, task, Type::Body, c.ink_2);
            });
            progress_bar(ui, None, ui.available_width(), task);
        }
        let reviews = self.workspace.shelf.reviews.clone();
        for review in &reviews {
            self.review(ui, review, task.is_some());
        }
        let list = self.workspace.shelf.list.clone();
        for (i, library) in list.iter().enumerate() {
            if i > 0 || !reviews.is_empty() {
                hairline(ui);
            }
            self.library_line(ui, library);
        }
        hairline(ui);
        ui.add_space(4.0);
        if list.iter().any(|one| matches!(one.source, Some(Source::Address(_))))
            && ui.add_enabled(task.is_none(), Button::new("Look for updates").icon(Icon::RefreshCw)).clicked()
        {
            self.workspace.arrange_libraries(Task::UpdateAll(false));
        }
        self.add_library(ui, task.is_some());
        ui.add_space(8.0);
        self.share_library(ui);
    }

    /// What a new library or version is, and what in it can do harm. Nothing of it is used before the user agrees.
    fn review(&mut self, ui: &mut Ui, review: &Review, is_busy: bool) {
        let c = colors(ui);
        let id = &review.pending.id;
        let frame = egui::Frame::new()
            .fill(c.raised)
            .stroke(egui::Stroke::new(1.0, c.outline))
            .corner_radius(RADIUS)
            .inner_margin(12);
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            let (name, version) = (&review.manifest.name, &review.manifest.version);
            let title = match &review.current {
                Some(_) if review.is_older() => format!("Go back to version {version} of “{name}”?"),
                Some(_) => format!("Version {version} of “{name}” is ready"),
                None => format!("Use the presets of “{name}”?"),
            };
            label(ui, &title, Type::Strong);
            let by = match review.manifest.authors.as_slice() {
                [] => String::new(),
                authors => format!("By {}. ", authors.join(", ")),
            };
            let from = review.pending.source.as_ref().map(ToString::to_string).unwrap_or_default();
            let place = review.pending.source.as_ref().map(place_of).unwrap_or_default();
            label_color(ui, &format!("{by}{}", review.manifest.description), Type::Body, c.ink_2);
            truncated(ui, &place, Type::Small, c.ink_3).on_hover_text(&from);
            let counts = [(&review.new, "new"), (&review.changed, "changed"), (&review.gone, "gone")];
            let counts: Vec<_> = counts.into_iter().filter(|(names, _)| !names.is_empty()).collect();
            if !counts.is_empty() {
                let words: Vec<String> =
                    counts.iter().map(|(names, what)| format!("{} {what}", names.len())).collect();
                let sections: Vec<(String, Vec<String>)> =
                    counts.iter().map(|(names, what)| (first_upper(what), (*names).clone())).collect();
                ui.horizontal(|ui| {
                    label_color(ui, &format!("Presets: {}", words.join(", ")), Type::Small, c.ink_2);
                    if ui.add(Button::quiet("Show which").compact()).clicked() {
                        let details = Details { title: format!("Presets of “{name}”"), sections };
                        self.workspace.requests.push(Request::Explain(details));
                    }
                });
            }
            ui.add_space(4.0);
            self.review_risks(ui, review);
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let text = if review.current.is_some() { "Use this version" } else { "Use this library" };
                if ui.add_enabled(!is_busy, Button::primary(text).compact()).clicked() {
                    let hash = review.pending.content.hash;
                    self.workspace.arrange_libraries(Task::Agree(id.clone(), hash));
                }
                if ui.add_enabled(!is_busy, Button::new("Do not use it").compact()).clicked() {
                    self.workspace.arrange_libraries(Task::Refuse(id.clone()));
                }
            });
        });
        ui.add_space(4.0);
    }

    fn review_risks(&mut self, ui: &mut Ui, review: &Review) {
        let c = colors(ui);
        if review.risks.is_empty() {
            let text = "Nothing in it is unusual: no hotter, no faster and no larger than what is known, and no commands of its own.";
            label_color(ui, text, Type::Small, c.ink_2);
            return;
        }
        let id = &review.pending.id;
        let is_open = self.sheets.libraries.open.contains(id);
        let text = "This is what could do harm. It can all be right. Use it if you trust whoever made it.";
        label_color(ui, text, Type::Small, c.ink_2);
        let frame = egui::Frame::new().fill(c.sunken).corner_radius(RADIUS).inner_margin(8);
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            let shown = if is_open || review.risks.len() <= FEW + 1 { review.risks.len() } else { FEW };
            let mut last = String::new();
            for risk in &review.risks[..shown] {
                let place = match &risk.place {
                    rslicer_presets::trust::Place::File { name, .. } => name.clone(),
                    _ => String::new(),
                };
                if place != last {
                    label_color(ui, &place, Type::Strong, c.ink_2);
                    last = place;
                }
                let (text, lines) = in_words(&self.workspace.shelf.libraries, risk);
                let text = text.replace(" °C", "\u{a0}°C");
                // As it is, not cut like other labels.
                ui.add(
                    egui::Label::new(egui::RichText::new(text).font(Type::Body.font()).color(c.ink)).wrap(),
                );
                for line in &lines {
                    let line = egui::RichText::new(line).font(Type::Value.font()).color(c.ink);
                    ui.add(egui::Label::new(line).wrap());
                }
            }
            if shown < review.risks.len()
                && ui
                    .add(Button::new(&format!("Show {} more", review.risks.len() - shown)).compact())
                    .clicked()
            {
                self.sheets.libraries.open.push(id.clone());
            }
        });
    }

    fn library_line(&mut self, ui: &mut Ui, library: &Listed) {
        let c = colors(ui);
        let is_own = library.id == OwnLibrary::id();
        let is_built_in = library.id.as_str() == LibraryId::OFFICIAL;
        ui.horizontal(|ui| {
            ui.set_min_height(52.0);
            let (rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), egui::Sense::hover());
            let icon = if is_own { Icon::Pencil } else { Icon::BookOpen };
            icon.paint(ui.painter(), rect.center(), 17.0, c.ink_2);
            ui.vertical(|ui| {
                ui.set_width(ui.available_width() - 36.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.horizontal(|ui| {
                    let name = if is_own { "Your own presets" } else { &library.name };
                    label_color(ui, name, Type::Strong, if library.is_enabled { c.ink } else { c.ink_3 });
                    if !library.version.is_empty() && !is_own {
                        label_color(ui, &library.version, Type::Small, c.ink_3);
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
                    None if is_built_in => "Comes with rslicer".into(),
                    None => String::new(),
                };
                let parts = [counted(library.presets, "preset"), place];
                let text = parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ");
                let shown = truncated(ui, &text, Type::Small, c.ink_3);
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
            });
            self.library_menu(ui, library);
        });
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
                let icon = if library.is_automatic { Icon::SquareCheck } else { Icon::Square };
                if menu_row(ui, Some(icon), "Look at every start", "", true) {
                    task = Some(Task::Automatic(id.clone(), !library.is_automatic));
                }
                match &library.pin {
                    Some(_) => {
                        if menu_row(ui, Some(Icon::Pin), "Follow newer versions again", "", true) {
                            task = Some(Task::Pin(id.clone(), None));
                        }
                    }
                    None => {
                        if menu_row(ui, Some(Icon::Pin), "Stay at this version", "", true) {
                            task = Some(Task::Pin(id.clone(), Some(library.version.clone())));
                        }
                    }
                }
            }
            if let Some(previous) = &library.previous {
                let text = format!("Go back to version {previous}");
                if menu_row(ui, Some(Icon::History), &text, "", true) {
                    task = Some(Task::RollBack(id.clone()));
                }
            }
            if let Some(folder) = folder {
                if menu_row(ui, Some(Icon::FolderOpen), "Show the folder", "", true) {
                    reveal(folder);
                }
                if menu_row(ui, Some(Icon::Upload), "Pack it for others…", "", library.presets > 0) {
                    if is_own {
                        self.sheets.libraries.publishing = Some(String::new());
                    } else {
                        self.publish(folder, None);
                    }
                }
            }
            if !is_own && !is_built_in {
                hairline(ui);
                let (icon, text) =
                    if library.is_enabled { (Icon::EyeOff, "Switch off") } else { (Icon::Eye, "Switch on") };
                if menu_row(ui, Some(icon), text, "", true) {
                    task = Some(Task::Enable(id.clone(), !library.is_enabled));
                }
                if menu_row(ui, Some(Icon::Trash2), "Remove", "", true) {
                    task = Some(Task::Remove(id.clone()));
                }
            }
        });
        if let Some(task) = task {
            self.workspace.arrange_libraries(task);
        }
    }

    fn publish(&mut self, folder: &Path, id: Option<LibraryId>) {
        self.system.push(SystemRequest::PublishLibrary(folder.to_owned(), id));
    }

    fn add_library(&mut self, ui: &mut Ui, is_busy: bool) {
        let c = colors(ui);
        ui.add_space(8.0);
        label(ui, "Add a library", Type::Strong);
        let sheet = &mut self.sheets.libraries;
        let mut add = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let hint = "Its web address";
            let width = ui.available_width() - 100.0;
            let field = text_field(ui, Id::unique("library-address"), hint, &mut sheet.address, hint, width);
            add = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let can_add = !sheet.address.trim().is_empty() && !is_busy;
            add |= ui.add_enabled(can_add, Button::new("Add")).clicked();
            add &= can_add;
            if icon_button(ui, Icon::FolderOpen, "Use a folder on this computer").clicked() {
                self.system.push(SystemRequest::AddLibrary);
            }
        });
        if add {
            let address = std::mem::take(&mut sheet.address);
            self.workspace.arrange_libraries(Task::Add(address.trim().to_owned()));
        }
        let text = "Such as https://github.com/someone/presets. Nothing in it is used before you have seen what it does.";
        label_color(ui, text, Type::Small, c.ink_3);
    }

    fn share_library(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        label(ui, "Share your own", Type::Strong);
        let text = "A library is a folder of small text files. Pack it, and put the two files that you get on GitHub or any \
                    web server. Others add it by its address, and get each new version that you put there.";
        label_color(ui, text, Type::Small, c.ink_2);
        ui.add_space(2.0);
        if let Some(mut name) = self.sheets.libraries.publishing.take() {
            let hint = "What others know it as";
            let mut is_open = true;
            text_field(ui, Id::unique("published-name"), hint, &mut name, hint, ui.available_width());
            ui.horizontal(|ui| {
                let id = id_of(&name);
                if ui.add_enabled(id.is_some(), Button::primary("Choose a folder…").compact()).clicked() {
                    let folder = self.workspace.shelf.own_folder();
                    self.publish(&folder, id);
                    is_open = false;
                }
                is_open &= !ui.add(Button::quiet("Cancel").compact()).clicked();
            });
            self.sheets.libraries.publishing = is_open.then_some(name);
        } else if let Some(mut new) = self.sheets.libraries.creating.take() {
            let mut is_open = true;
            let width = ui.available_width();
            let hint = "Name of the library";
            text_field(ui, Id::unique("library-name"), hint, &mut new.name, hint, width);
            let hint = "Who makes it";
            text_field(ui, Id::unique("library-author"), hint, &mut new.author, hint, width);
            ui.horizontal(|ui| {
                let id = id_of(&new.name);
                if ui.add_enabled(id.is_some(), Button::primary("Choose a folder…").compact()).clicked()
                    && let Some(id) = id
                {
                    let authors = Some(new.author.trim().to_owned()).filter(|author| !author.is_empty());
                    self.system.push(SystemRequest::CreateLibrary(NewLibrary {
                        id,
                        name: new.name.trim().to_owned(),
                        authors: authors.into_iter().collect(),
                    }));
                    is_open = false;
                }
                is_open &= !ui.add(Button::quiet("Cancel").compact()).clicked();
            });
            self.sheets.libraries.creating = is_open.then_some(new);
        } else {
            ui.horizontal(|ui| {
                if ui.add(Button::new("Pack your presets…").icon(Icon::Upload).compact()).clicked() {
                    self.sheets.libraries.publishing = Some(String::new());
                }
                if ui.add(Button::new("Begin a library…").icon(Icon::Plus).compact()).clicked() {
                    self.sheets.libraries.creating = Some(Creating::default());
                }
            });
        }
    }
}

/// The part of an address or path that tells one from another. All of it is a hover away.
fn place_of(source: &Source) -> String {
    match source {
        Source::Address(address) => {
            format!("{}{}", address.host_str().unwrap_or_default(), address.path().trim_end_matches('/'))
        }
        Source::Folder(folder) => format!("Folder “{}”", file_name(folder)),
    }
}

fn first_upper(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_libraries_become_ids() {
        assert_eq!(id_of("  Kim's Filaments! ").unwrap().as_str(), "kim-s-filaments");
        assert!(id_of("rslicer").is_none(), "that is the one in the program");
        assert!(id_of("my").is_none() && id_of("¿?").is_none());
    }
}
