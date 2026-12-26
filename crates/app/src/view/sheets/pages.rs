//! Pages of the library that lie over its lists: what an import brought, and what a library of somebody else does.

use egui::{Align, Frame, Id, Key, Layout, Margin, RichText, ScrollArea, Ui, vec2};
use rslicer_presets::LibraryId;
use rslicer_presets::sources::NewLibrary;
use rslicer_presets::trust::Place;
use rslicer_ui::theme::{Type, colors, radius, size, space};
use rslicer_ui::{
    Button, Card, Icon, MenuItem, Section, Tone, label, label_color, menu_divider, section_header,
    text_field, truncated,
};

use super::adding::wrapped;
use super::library::back_row;
use crate::state::library::{LibraryPage, Report};
use crate::state::shelf::{Review, library_id, place_of};
use crate::state::workspace::in_words;
use crate::view::{Shell, SystemRequest, menu_row};

/// Of the buttons below a page that scrolls.
const FOOTER: f32 = size::PRIMARY + space::L;
/// Of fields for names.
const FIELD: f32 = 360.0;

impl Shell {
    pub(super) fn library_page(&mut self, ui: &mut Ui, page: LibraryPage) {
        match page {
            LibraryPage::Mistakes => self.mistakes_page(ui),
            LibraryPage::Report(report) => self.report_page(ui, &report),
            LibraryPage::Review(id, is_open) => self.review_page(ui, &id, is_open),
            LibraryPage::Create { name, author } => self.create_page(ui, name, author),
            LibraryPage::Share { name } => self.share_page(ui, name),
        }
    }

    // ---- Imports ----

    fn report_page(&mut self, ui: &mut Ui, report: &Report) {
        let mut is_done = back_row(ui, &format!("Import from {}", report.from));
        let c = colors(ui);
        label_color(ui, &report.summary, Type::Body, c.ink_2);
        above_footer(ui, "report", |ui| {
            for section in &report.sections {
                ui.push_id(section.title, |ui| {
                    if section.is_warning {
                        let card = Card::new(Tone::Warning, section.title);
                        _ = card.detail(section.about).show(ui);
                    } else {
                        section_header(ui, section.title, None, |_| {});
                        label_color(ui, section.about, Type::Small, c.ink_2);
                    }
                    for (name, lines) in &section.entries {
                        entry(ui, name, lines);
                    }
                });
                ui.add_space(space::M);
            }
        });
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            is_done |= ui.add(Button::primary("Done").height(size::PRIMARY)).clicked();
        });
        if is_done {
            self.workspace.library.page = None;
        }
    }

    // ---- What a library does ----

    /// What a new library or version is, and what in it can do harm. Nothing of it is used before the user agrees.
    fn review_page(&mut self, ui: &mut Ui, id: &LibraryId, is_open: bool) {
        let reviews = &self.workspace.shelf.reviews;
        let Some(review) = reviews.iter().find(|review| review.pending.id == *id).cloned() else {
            // Somebody else answered.
            self.workspace.library.page = None;
            return;
        };
        if back_row(ui, &review.title()) {
            self.workspace.library.page = None;
        }
        let c = colors(ui);
        let about = review.about();
        if !about.trim().is_empty() {
            label_color(ui, &about, Type::Body, c.ink_2);
        }
        if let Some(source) = &review.pending.source {
            truncated(ui, &place_of(source), Type::Small, c.ink_3).on_hover_text(source.to_string());
        }
        ui.add_space(space::XS);
        above_footer(ui, "review", |ui| {
            self.risks(ui, &review, is_open);
            for (title, names) in review.contents() {
                let section = Section::new(&title, Id::unique(("review", id, &title))).default_open(false);
                section.show(ui, |ui| {
                    for name in names {
                        label(ui, name, Type::Body);
                    }
                });
            }
        });
        let is_busy = self.workspace.library_task().is_some();
        ui.add_space(space::L);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::M;
            let agree = Button::primary(review.action()).height(size::PRIMARY);
            if ui.add_enabled(!is_busy, agree).clicked() {
                self.workspace.agree(&review);
            }
            let refuse = Button::new("Do not use it").height(size::PRIMARY);
            if ui.add_enabled(!is_busy, refuse).on_hover_text("Forgets it. You can fetch it again").clicked()
            {
                self.workspace.refuse(&review);
            }
        });
    }

    fn risks(&mut self, ui: &mut Ui, review: &Review, is_open: bool) {
        if review.risks.is_empty() {
            let text = "No hotter, no faster and no larger than what is known, and no commands of its own.";
            _ = Card::new(Tone::Success, "Nothing in it is unusual").detail(text).show(ui);
            return;
        }
        let text = "It can all be right. Use it if you trust whoever made it.";
        _ = Card::new(Tone::Warning, "This is what could do harm").detail(text).show(ui);
        let shown = review.shown_risks(is_open);
        let mut last = "";
        for risk in &review.risks[..shown] {
            let name = match &risk.place {
                Place::File { name, .. } => name.as_str(),
                _ => "",
            };
            let (text, code) = in_words(&self.workspace.shelf.libraries, risk);
            // A number and its unit stay together.
            let text = text.replace(" °C", "\u{a0}°C");
            if name == last {
                wrapped(ui, &text, Type::Body);
            } else {
                entry(ui, name, &[text]);
                last = name;
            }
            if !code.is_empty() {
                commands(ui, &code);
            }
        }
        let hidden = review.risks.len() - shown;
        if hidden > 0 && ui.add(Button::new(&format!("Show {hidden} more"))).clicked() {
            self.workspace.library.page = Some(LibraryPage::Review(review.pending.id.clone(), true));
        }
        ui.add_space(space::S);
    }

    // ---- Libraries for others ----

    fn create_page(&mut self, ui: &mut Ui, mut name: String, mut author: String) {
        let goes_back = back_row(ui, "Begin a library");
        let text = "A library is a folder of small text files, for presets that you keep apart from your own or make for others.";
        wide_text(ui, text);
        ui.add_space(space::M);
        caption(ui, "Name of the library");
        let field = Id::unique("library-name");
        let response =
            text_field(ui, field, "Name of the library", &mut name, "Such as Kim’s filaments", FIELD);
        if self.workspace.library.page == Some(empty_library()) && ui.memory(|m| m.focused() != Some(field)) {
            response.request_focus();
        }
        ui.add_space(space::S);
        caption(ui, "Who makes it");
        text_field(ui, Id::unique("library-author"), "Who makes it", &mut author, "", FIELD);
        ui.add_space(space::L);
        let id = library_id(&name);
        let is_entered = ui.input(|i| i.key_pressed(Key::Enter)) && ui.ctx().text_edit_focused();
        let button = ui.add_enabled(id.is_some(), Button::primary("Choose a folder…").height(size::PRIMARY));
        self.workspace.library.page = if (button.clicked() || is_entered)
            && let Some(id) = id
        {
            let authors = Some(author.trim().to_owned()).filter(|author| !author.is_empty());
            self.system.push(SystemRequest::CreateLibrary(NewLibrary {
                id,
                name: name.trim().to_owned(),
                authors: authors.into_iter().collect(),
            }));
            None
        } else {
            (!goes_back).then_some(LibraryPage::Create { name, author })
        };
    }

    fn share_page(&mut self, ui: &mut Ui, mut name: String) {
        let goes_back = back_row(ui, "Pack your presets for others");
        let text = "You get two files. Put them on GitHub or any web server: others add the library by its address, and get \
                    each new version that you put there.";
        wide_text(ui, text);
        ui.add_space(space::M);
        caption(ui, "What others know it as");
        let field = Id::unique("published-name");
        let response =
            text_field(ui, field, "What others know it as", &mut name, "Such as Kim’s filaments", FIELD);
        if name.is_empty() && ui.memory(|m| m.focused().is_none()) {
            response.request_focus();
        }
        ui.add_space(space::L);
        let id = library_id(&name);
        let button = ui.add_enabled(id.is_some(), Button::primary("Choose a folder…").height(size::PRIMARY));
        let is_done = button.clicked();
        if is_done {
            let folder = self.workspace.shelf.own_folder();
            self.system.push(SystemRequest::PublishLibrary(folder, id));
        }
        self.workspace.library.page = (!goes_back && !is_done).then_some(LibraryPage::Share { name });
    }
}

/// A library about which nothing is said yet.
pub(super) fn empty_library() -> LibraryPage {
    LibraryPage::Create { name: String::new(), author: String::new() }
}

/// What to take over, from where. Nothing is looked at before it is chosen.
pub(super) fn import_menu(ui: &mut Ui, system: &mut Vec<SystemRequest>) {
    ui.spacing_mut().item_spacing.y = 0.0;
    if menu_row(ui, Some(Icon::File), "Presets from a file…", "", true) {
        system.push(SystemRequest::ImportPresets);
    }
    menu_divider(ui);
    for (name, folder) in [("OrcaSlicer", "OrcaSlicer"), ("Bambu Studio", "BambuStudio")] {
        let text = format!("All of {name}");
        if MenuItem::new(&text).icon(Icon::Import).show(ui).clicked() {
            system.push(SystemRequest::ImportInstallation(Some(folder)));
            ui.close();
        }
    }
    if menu_row(ui, Some(Icon::Folder), "All of another folder…", "", true) {
        system.push(SystemRequest::ImportInstallation(None));
    }
}

/// A page that scrolls, with room for buttons below it.
fn above_footer(ui: &mut Ui, salt: &str, add: impl FnOnce(&mut Ui)) {
    let height = (ui.available_height() - FOOTER - space::S).max(80.0);
    let scroll = ScrollArea::vertical().id_salt(salt).auto_shrink([false, false]).max_height(height);
    scroll.show(ui, |ui| {
        ui.set_max_width(ui.available_width() - size::ICON_SMALL);
        ui.spacing_mut().item_spacing.y = space::XS;
        add(ui);
    });
}

/// What there is to say about a preset, as it is and not cut like other labels.
fn entry(ui: &mut Ui, name: &str, lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    ui.add_space(space::S);
    if !name.is_empty() {
        label(ui, name, Type::Strong);
    }
    for line in lines {
        wrapped(ui, line, Type::Body);
    }
}

/// Commands, as they would run.
fn commands(ui: &mut Ui, lines: &[String]) {
    let c = colors(ui);
    let frame = Frame::new().fill(c.sunken).corner_radius(radius::CONTROL).inner_margin(Margin::same(8));
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        for line in lines {
            let text = RichText::new(line).font(Type::Code.font()).color(c.ink);
            ui.add(egui::Label::new(text).wrap());
        }
    });
}

pub(super) fn caption(ui: &mut Ui, text: &str) {
    label_color(ui, text, Type::Heading, colors(ui).ink_2);
}

/// An explanation that is not wider than it is good to read.
pub(super) fn wide_text(ui: &mut Ui, text: &str) {
    ui.scope(|ui| {
        ui.set_max_width(ui.available_width().min(520.0));
        label_color(ui, text, Type::Body, colors(ui).ink_2);
    });
}

/// A line of a field and what goes with it.
pub(super) fn field_line(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let line = vec2(ui.available_width(), size::PRIMARY);
    ui.allocate_ui_with_layout(line, Layout::left_to_right(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = space::M;
        add(ui);
    });
}
