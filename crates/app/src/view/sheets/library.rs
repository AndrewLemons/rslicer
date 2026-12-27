//! The library: the user's printers, filaments and qualities, and what the libraries offer. Those of others are among the
//! pages in [`super::pages`].

use egui::{Align, Id, Key, Layout, Rect, Response, Role, Sense, Ui, UiBuilder, WidgetInfo, pos2, vec2};
use rslicer_presets::{Kind, PresetKey};
use rslicer_ui::theme::{Type, colors, focus_ring, radius, row_height, size, space};
use rslicer_ui::{
    Button, Card, Icon, MenuItem, ScrollArea, Segment, Segments, Tone, TreeRow, chip, empty_state,
    icon_button, label, label_color, menu_divider, search_field, section_header, text_field, truncated,
};

use super::pages::import_menu;
use super::{BAR, beside_pages, page_list, page_scroll, scrolled_place, wish};
use crate::state::family::Family;
use crate::state::library::{Entry, LibraryPage, Line, Mistake};
use crate::state::stage::{LibraryTab, Sheet, Surface};
use crate::state::workspace::{Offered, counted, open_text, reveal};
use crate::view::{Shell, SystemRequest, menu_row, menus};

/// Of a line with a picture.
const PICTURED: f32 = 56.0;
/// Of the field that looks through everything, beside the choice of how much is listed.
const SCOPE: f32 = 150.0;

fn icon(tab: LibraryTab) -> Icon {
    match tab {
        LibraryTab::Printers => Icon::Printer,
        LibraryTab::Filaments => Icon::Spool,
        LibraryTab::Quality => Icon::Gauge,
        LibraryTab::Libraries => Icon::BookOpen,
    }
}

impl Shell {
    pub(super) fn library_sheet(&mut self, ui: &mut Ui, tab: LibraryTab) {
        let (mut left, mut right) = beside_pages(ui);
        self.library_pages(&mut left, tab);
        let ui = &mut right;
        ui.spacing_mut().item_spacing.y = space::S;
        if let Some(page) = self.workspace.library.page.clone() {
            return self.library_page(ui, page);
        }
        if tab == LibraryTab::Libraries && self.workspace.library.query.trim().is_empty() {
            return self.libraries_page(ui);
        }
        self.library_head(ui, tab);
        self.mistakes_card(ui);
        self.library_list(ui, tab);
    }

    fn library_pages(&mut self, ui: &mut Ui, tab: LibraryTab) {
        let pages = LibraryTab::ALL.map(|tab| (icon(tab), tab.label()));
        let now = LibraryTab::ALL.iter().position(|one| *one == tab).unwrap_or(0);
        if let Some(chosen) = page_list(ui, "library", &pages, now) {
            (self.workspace.library.page, self.workspace.library.renaming) = (None, None);
            self.workspace.library.query.clear();
            self.workspace.show(Surface::Sheet(Sheet::Library(LibraryTab::ALL[chosen])));
        }
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            let import = ui.add(Button::quiet("Import").icon(Icon::Import).trailing(Icon::ChevronDown));
            rslicer_ui::menu(&import).show(|ui| {
                import_menu(ui, &mut self.system);
                menu_divider(ui);
                if menu_row(ui, Some(Icon::Folder), "Show the folder of your presets", "", true) {
                    reveal(&self.workspace.shelf.own_folder());
                }
            });
        });
    }

    /// What is listed, and looking for something in all of it.
    fn library_head(&mut self, ui: &mut Ui, tab: LibraryTab) {
        title_row(ui, tab.label(), |ui| {
            if tab == LibraryTab::Printers && ui.add(Button::new("Add a printer…").icon(Icon::Plus)).clicked()
            {
                self.workspace.begin_adding();
            }
        });
        let can_hide = self.workspace.can_hide_presets(tab);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::M;
            let room = if can_hide { SCOPE + space::M } else { 0.0 };
            let query = &mut self.workspace.library.query;
            let hint = "Search printers, filaments and quality";
            let width = ui.available_width() - room;
            let field =
                search_field(ui, Id::unique("library-search"), "Search the library", query, hint, width);
            if can_hide {
                let items = [Segment::new("Mine"), Segment::new("All")];
                let segments = Segments::new(Id::unique("library-scope"), "How much is listed", &items);
                let now = usize::from(self.workspace.library.shows_all);
                if let Some(chosen) = segments.width(SCOPE).height(field.rect.height()).show(ui, Some(now)) {
                    self.workspace.library.shows_all = chosen == 1;
                }
            }
        });
        self.library_families(ui, tab);
        ui.add_space(space::XS);
    }

    /// Asks for one kind of material, which people choose before the maker.
    fn library_families(&mut self, ui: &mut Ui, tab: LibraryTab) {
        let families = self.workspace.library_families(tab);
        if families.is_empty() {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(space::S, space::S);
            for family in families {
                let mut is_on = self.workspace.library.family == Some(family);
                if chip(ui, &mut is_on, family.label(), None).changed() {
                    self.workspace.library.family = is_on.then_some(family);
                }
            }
        });
    }

    fn mistakes_card(&mut self, ui: &mut Ui) {
        let mistakes = self.workspace.mistakes();
        let serious = mistakes.iter().filter(|one| one.is_serious).count();
        if serious == 0 {
            return;
        }
        let title = format!("{} to look at in the files of your presets", counted(mistakes.len(), "thing"));
        let card = Card::new(Tone::Warning, &title)
            .detail("The settings that they are about are left out, or not as you wrote them.");
        if card.actions(&["Show"]).show(ui).is_some() {
            self.workspace.library.page = Some(LibraryPage::Mistakes);
        }
    }

    fn library_list(&mut self, ui: &mut Ui, tab: LibraryTab) {
        let lines = self.workspace.library_lines(tab);
        if lines.is_empty() {
            return self.empty_library(ui, tab);
        }
        let is_search = !self.workspace.library.query.trim().is_empty();
        let is_pictured = tab == LibraryTab::Printers && !is_search;
        let height = if is_pictured { PICTURED } else { row_height(ui) };
        ui.spacing_mut().item_spacing.y = 0.0;
        let shown = &self.workspace.library;
        let salt = ("library", tab, shown.shows_all, is_search, shown.family.map(Family::label));
        let ui =
            &mut ui.new_child(UiBuilder::new().max_rect(scrolled_place(ui.available_rect_before_wrap())));
        let scroll = ScrollArea::vertical().id_salt(salt).auto_shrink([false, false]);
        // While somebody types, the sheet stays as it is.
        if !is_search {
            wish(ui, lines.len() as f32 * height, ui.max_rect().height());
        }
        scroll.show_rows(ui, height, lines.len(), |ui, rows| {
            // The fill of rows reaches out as far at the right as at the left.
            ui.set_max_width(ui.available_width() - BAR + space::M);
            for line in &lines[rows] {
                match line {
                    Line::Heading(text) => {
                        let margin = egui::Margin::symmetric(space::M as i8, 0);
                        egui::Frame::new().inner_margin(margin).show(ui, |ui| {
                            section_header(ui, text, None, |_| {});
                        });
                    }
                    Line::Preset(entry) if self.rename_line(ui, entry, height) => {}
                    Line::Preset(entry) if is_pictured => self.own_printer(ui, entry),
                    Line::Preset(entry) => self.preset_line(ui, entry),
                    Line::Model(key, name) => self.model_line(ui, key, name),
                    Line::More(count) => self.more_line(ui, tab, *count),
                }
            }
        });
    }

    fn empty_library(&mut self, ui: &mut Ui, tab: LibraryTab) {
        ui.add_space(space::XXXL);
        if !self.workspace.library.query.trim().is_empty() {
            let text = "Neither among your presets nor among those for the printer in use. Try another word.";
            return empty_state(ui, Icon::Search, "Nothing found", text, |ui| {
                if ui.add(Button::new("Clear search")).clicked() {
                    self.workspace.library.query.clear();
                }
            });
        }
        match tab {
            LibraryTab::Printers => {
                let text = "Add each printer that you have, with the nozzle that is in it.";
                empty_state(ui, Icon::Printer, "No printer yet", text, |ui| {
                    if ui.add(Button::primary("Add a printer…").height(size::PRIMARY)).clicked() {
                        self.workspace.begin_adding();
                    }
                });
            }
            _ => {
                let text = "What can be used depends on the printer.";
                empty_state(ui, icon(tab), "Choose a printer first", text, |ui| {
                    if ui.add(Button::primary("Choose a printer…").height(size::PRIMARY)).clicked() {
                        self.workspace.begin_adding();
                    }
                });
            }
        }
    }

    fn preset_line(&mut self, ui: &mut Ui, entry: &Entry) {
        let is_star = entry.is_favorite;
        let detail = entry.detail();
        let id = Id::unique(("library", entry.kind, &entry.key));
        // The buttons come up below the pointer, with a menu for everybody else.
        let hovers = is_active(ui, id);
        // The menu, the star and the mark of a tested one have their columns, so that lines end alike.
        let shown = if hovers { 4.0 } else { 3.0 };
        let c = colors(ui);
        let row = TreeRow::new(id, &entry.name)
            .flat()
            .selected(entry.is_in_use)
            .muted(!entry.does_fit)
            .detail(&detail)
            .trailing(shown * (size::TARGET + space::HAIR));
        let row = row.icon(kind_icon(entry.kind), c.ink_3).show(ui);
        let tip = self.preset_tip(entry);
        let response = row.row.clone().on_hover_text(tip);
        row.buttons(ui, |ui| {
            self.preset_buttons(ui, entry, is_star, hovers);
        });
        self.use_or_open(entry, &response);
    }

    /// The row behind a line was used.
    fn use_or_open(&mut self, entry: &Entry, response: &Response) {
        if response.clicked() && entry.does_fit && !entry.is_in_use {
            let slot = self.workspace.shown_filament();
            self.workspace.use_preset(entry.kind, &entry.key, slot);
        }
        if response.double_clicked() && entry.does_fit {
            self.workspace.edit_preset(entry.kind, &entry.key);
        }
        rslicer_ui::context_menu(response).show(|ui| self.preset_menu(ui, entry));
    }

    fn preset_tip(&self, entry: &Entry) -> String {
        let model = self.workspace.model_label();
        let lines = [
            (!entry.does_fit).then(|| "Made for other printers than the one in use".to_owned()),
            entry.is_tuned.then(|| tuned_for(&model)),
            entry.is_in_use.then(|| "In use".to_owned()),
            (entry.does_fit && !entry.is_in_use)
                .then(|| "Click to use it, double-click for its settings".into()),
        ];
        lines.into_iter().flatten().collect::<Vec<_>>().join("\n")
    }

    /// From right to left.
    fn preset_buttons(&mut self, ui: &mut Ui, entry: &Entry, has_star: bool, is_active: bool) {
        let menu = icon_button(ui, Icon::Ellipsis, &format!("Actions for {}", entry.name));
        rslicer_ui::menu(&menu).show(|ui| self.preset_menu(ui, entry));
        if entry.kind == Kind::Printer {
            // They have neither.
        } else if has_star || is_active {
            let (icon, text) = if entry.is_favorite {
                (Icon::StarFilled, "Remove from favorites")
            } else {
                (Icon::Star, "Add to favorites")
            };
            if icon_button(ui, icon, text).clicked() {
                self.workspace.mark_favorite(entry.kind, &entry.key, !entry.is_favorite);
            }
        } else {
            ui.add_space(size::TARGET + ui.spacing().item_spacing.x);
        }
        if entry.is_tuned {
            let (rect, mark) = ui.allocate_exact_size(vec2(size::TARGET, size::TARGET), Sense::hover());
            Icon::BadgeCheck.paint(ui.painter(), rect.center(), size::ICON, colors(ui).ink_3);
            mark.on_hover_text(tuned_for(&self.workspace.model_label()));
        } else if entry.kind != Kind::Printer {
            ui.add_space(size::TARGET + ui.spacing().item_spacing.x);
        }
        if is_active
            && entry.does_fit
            && icon_button(ui, Icon::SlidersHorizontal, "Use it and show its settings").clicked()
        {
            self.workspace.edit_preset(entry.kind, &entry.key);
        }
    }

    /// All that can be done with a preset.
    fn preset_menu(&mut self, ui: &mut Ui, entry: &Entry) {
        let (kind, key, is_own) = (entry.kind, &entry.key, entry.is_own);
        ui.spacing_mut().item_spacing.y = 0.0;
        if entry.does_fit {
            if kind == Kind::Filament && self.workspace.document().filament_count() > 1 {
                MenuItem::new("Replace filament").icon(Icon::Spool).menu(ui, |ui| {
                    let supplies = self.workspace.supplies(&self.printers);
                    if let Some(slot) = menus::filaments(ui, &self.workspace, &supplies, None) {
                        self.workspace.use_preset(kind, key, slot);
                    }
                });
            } else if menu_row(ui, Some(Icon::Check), "Use it", "", !entry.is_in_use) {
                self.workspace.use_preset(kind, key, 0);
            }
            if menu_row(ui, Some(Icon::SlidersHorizontal), "Use it and show its settings", "", true) {
                self.workspace.edit_preset(kind, key);
            }
        }
        if kind != Kind::Printer {
            let text = if entry.is_favorite { "Remove from favorites" } else { "Add to favorites" };
            if menu_row(ui, Some(Icon::Star), text, "", true) {
                self.workspace.mark_favorite(kind, key, !entry.is_favorite);
            }
        }
        menu_divider(ui);
        if is_own && menu_row(ui, Some(Icon::Pencil), "Rename…", "", true) {
            self.workspace.begin_naming(kind, key);
        }
        let copy = if is_own { "Duplicate" } else { "Make a copy of my own" };
        if menu_row(ui, Some(Icon::CopyPlus), copy, "", true) {
            self.workspace.copy_and_name(kind, key);
        }
        if is_own && kind != Kind::Printer {
            self.offer_menu(ui, kind, key);
        }
        menu_divider(ui);
        MenuItem::new("Export").icon(Icon::Download).menu(ui, |ui| {
            for (text, is_whole) in [("This preset alone…", false), ("With all it builds on…", true)] {
                if menu_row(ui, None, text, "", true) {
                    self.system.push(SystemRequest::ExportPreset(kind, key.clone(), is_whole));
                }
            }
        });
        if !is_own {
            return;
        }
        if let Some(path) = self.workspace.file_of(kind, key) {
            if menu_row(ui, Some(Icon::ExternalLink), "Open file", "", true) {
                open_text(&path);
            }
            if menu_row(ui, Some(Icon::Folder), show_name(ui), "", true) {
                reveal(&path);
            }
        }
        menu_divider(ui);
        if kind != Kind::Printer
            && let Some(parent) = &entry.follows
            && menu_row(ui, Some(Icon::Unlink), &format!("Detach from {parent}"), "", true)
        {
            self.workspace.detach_preset(kind, key);
        }
        if MenuItem::new("Delete").icon(Icon::Trash2).danger().show(ui).clicked() {
            self.workspace.delete_preset(kind, key);
            ui.close();
        }
    }

    fn offer_menu(&mut self, ui: &mut Ui, kind: Kind, key: &PresetKey) {
        let model = self.workspace.model_label();
        let model = if model.is_empty() {
            "Every printer of this model".to_owned()
        } else {
            format!("Every {model}")
        };
        MenuItem::new("Show for printers").icon(Icon::ListFilter).menu(ui, |ui| {
            for (offered, text) in [
                (Offered::Printer, "This printer"),
                (Offered::Model, model.as_str()),
                (Offered::Anywhere, "Any printer"),
            ] {
                if menu_row(ui, None, text, "", true) {
                    self.workspace.offer_preset(kind, key, offered);
                }
            }
        });
    }

    /// The field for a new name in the place of the line. Returns false if this preset is not being renamed.
    fn rename_line(&mut self, ui: &mut Ui, entry: &Entry, height: f32) -> bool {
        let renaming = self.workspace.library.renaming.as_mut();
        let Some(renaming) = renaming.filter(|one| one.kind == entry.kind && one.key == entry.key) else {
            return false;
        };
        let mut done = None;
        let line = vec2(ui.available_width(), height);
        ui.allocate_ui_with_layout(line, Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_height(height);
            ui.spacing_mut().item_spacing.x = space::S;
            let field = Id::unique("rename-preset");
            let width = ui.available_width() - 160.0;
            let response = text_field(ui, field, "New name", &mut renaming.name, "New name", width);
            if std::mem::take(&mut renaming.is_new) {
                response.request_focus();
                response.scroll_to_me(None);
            }
            let is_left = response.lost_focus();
            let has = |key| ui.input(|i| i.key_pressed(key));
            let (is_entered, is_given_up) = (is_left && has(Key::Enter), is_left && has(Key::Escape));
            if ui.add(Button::primary("Rename")).clicked() || is_entered {
                done = Some(true);
            }
            if ui.add(Button::new("Cancel")).clicked() || is_given_up {
                done = Some(false);
            }
        });
        match done {
            Some(true) => self.workspace.finish_naming(),
            Some(false) => self.workspace.library.renaming = None,
            None => {}
        }
        true
    }

    /// One of the user's printers, with its picture.
    fn own_printer(&mut self, ui: &mut Ui, entry: &Entry) {
        let c = colors(ui);
        let libraries = &self.workspace.shelf.libraries;
        let line = libraries.find(Kind::Printer, &entry.key).and_then(|found| libraries.ancestry(found).ok());
        let models = self.workspace.shelf.models();
        let picture =
            line.iter().flatten().find_map(|one| models.get(&one.key())).map(|model| model.key.clone());
        let id = Id::unique(("library", entry.kind, &entry.key));
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), PICTURED));
        let response = ui.interact(rect, id, Sense::click());
        let detail = entry.detail();
        response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, entry.is_in_use, &entry.name));
        ui.ctx().accesskit_node_builder(id, |node| node.set_description(&*detail));
        let is_active = is_active(ui, id);
        let fill = match (entry.is_in_use, is_active) {
            (true, _) => c.accent_soft,
            (_, true) => c.hover,
            _ => egui::Color32::TRANSPARENT,
        };
        ui.painter().rect_filled(rect.shrink2(vec2(0.0, 1.0)), radius::CARD, fill);
        let place = Rect::from_min_size(rect.min + vec2(space::M, space::S), vec2(44.0, 44.0));
        self.portrait(ui, picture.as_ref(), place);
        let end = Rect::from_min_max(pos2(rect.right() - 80.0, rect.top()), rect.max - vec2(space::M, 0.0));
        let lines = Rect::from_min_max(
            pos2(place.right() + space::L, rect.center().y - 18.0),
            pos2(end.left() - space::M, rect.center().y + 18.0),
        );
        let mut child = ui.new_child(UiBuilder::new().max_rect(lines));
        child.spacing_mut().item_spacing.y = 0.0;
        truncated(&mut child, &entry.name, Type::Strong, c.ink);
        truncated(&mut child, &detail, Type::Small, c.ink_2);
        focus_ring(ui, &response, rect.shrink(1.0));
        let layout = Layout::right_to_left(Align::Center);
        let mut buttons = ui.new_child(UiBuilder::new().max_rect(end).layout(layout));
        buttons.spacing_mut().item_spacing.x = space::HAIR;
        self.preset_buttons(&mut buttons, entry, false, is_active);
        let tip = self.preset_tip(entry);
        self.use_or_open(entry, &response.on_hover_text(tip));
    }

    /// A printer that the user does not have yet.
    fn model_line(&mut self, ui: &mut Ui, key: &PresetKey, name: &str) {
        let row = TreeRow::new(Id::unique(("library model", key)), name).flat();
        let row = row.icon(Icon::Plus, colors(ui).ink_3).detail("Add it").show(ui);
        if row.row.clicked()
            && let Some(model) = self.workspace.shelf.models().get(key).cloned()
        {
            self.workspace.begin_adding_model(&model);
        }
    }

    /// What is not on show, and the way to it.
    fn more_line(&mut self, ui: &mut Ui, tab: LibraryTab, count: usize) {
        let what = match (tab, self.workspace.library.family) {
            (LibraryTab::Filaments, Some(family)) if family != Family::Other => {
                format!("{} filaments", family.label())
            }
            (LibraryTab::Filaments, _) => "filaments".to_owned(),
            _ => "quality presets".to_owned(),
        };
        let text = format!("{count} more {what} for this printer");
        ui.horizontal(|ui| {
            ui.set_min_height(row_height(ui));
            ui.spacing_mut().item_spacing.x = space::S;
            ui.add_space(space::M);
            label_color(ui, &text, Type::Body, colors(ui).ink_2);
            if ui.add(Button::link("Show all")).clicked() {
                self.workspace.library.shows_all = true;
            }
        });
    }

    /// What is wrong with the user's files, and what can be done about it.
    pub(super) fn mistakes_page(&mut self, ui: &mut Ui) {
        if back_row(ui, "Files to look at") {
            self.workspace.library.page = None;
        }
        let mistakes = self.workspace.mistakes();
        let c = colors(ui);
        let about = "Edit and save a file, and come back here: rslicer reads it again.";
        label_color(ui, about, Type::Body, c.ink_2);
        page_scroll(ui, "mistakes", |ui| {
            ui.spacing_mut().item_spacing.y = space::S;
            if mistakes.is_empty() {
                ui.add_space(space::XXXL);
                empty_state(ui, Icon::CircleCheck, "All of them can be used", "", |_| {});
            }
            for (index, mistake) in mistakes.iter().enumerate() {
                ui.push_id(index, |ui| self.mistake(ui, mistake));
            }
        });
    }

    fn mistake(&mut self, ui: &mut Ui, mistake: &Mistake) {
        let detail = match mistake.line {
            0 => mistake.file.clone(),
            line => format!("{}, line {line}", mistake.file),
        };
        let tone = if mistake.is_serious { Tone::Warning } else { Tone::Suggestion };
        let card = Card::new(tone, &mistake.text).detail(&detail);
        let actions: &[&str] =
            if mistake.belongs_at.is_some() { &["Move", "Open file"] } else { &["Open file"] };
        match card.actions(actions).show(ui) {
            Some(0) if mistake.belongs_at.is_some() => self.workspace.put_in_place(mistake),
            Some(_) => open_text(&mistake.path),
            None => {}
        }
    }
}

/// Whether a line is pointed at, or it or one of its buttons has the focus, as of the last frame.
fn is_active(ui: &Ui, id: Id) -> bool {
    let Some(line) = ui.ctx().read_response(id) else { return false };
    let focused = ui.memory(|m| m.focused()).and_then(|focused| ui.ctx().read_response(focused));
    line.contains_pointer() || focused.is_some_and(|one| line.rect.contains_rect(one.rect))
}

/// What the mark of a preset says that was made for the printer in use.
fn tuned_for(model: &str) -> String {
    if model.is_empty() { "Tuned for your printer".into() } else { format!("Tuned for the {model}") }
}

fn kind_icon(kind: Kind) -> Icon {
    match kind {
        Kind::Printer => Icon::Printer,
        Kind::Filament => Icon::Spool,
        Kind::Process => Icon::Gauge,
    }
}

/// What the system calls showing where a file is.
pub(super) fn show_name(ui: &Ui) -> &'static str {
    if ui.ctx().os().is_mac() { "Show in Finder" } else { "Show in folder" }
}

/// The title of a page, and what can be done about all of it at its end.
pub(super) fn title_row(ui: &mut Ui, title: &str, trailing: impl FnOnce(&mut Ui)) {
    let line = vec2(ui.available_width(), row_height(ui));
    ui.allocate_ui_with_layout(line, Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_height(line.y);
        label(ui, title, Type::Title);
        ui.with_layout(Layout::right_to_left(Align::Center), trailing);
    });
}

/// The title of a page that lies over another. Returns whether to go back.
pub(super) fn back_row(ui: &mut Ui, title: &str) -> bool {
    ui.horizontal(|ui| {
        ui.set_min_height(row_height(ui));
        ui.spacing_mut().item_spacing.x = space::S;
        let back = icon_button(ui, Icon::ArrowLeft, "Back");
        truncated(ui, title, Type::Title, colors(ui).ink);
        back.clicked()
    })
    .inner
}
