//! What the command palette finds, and in which order.

use std::ops::Range;
use std::path::PathBuf;

use rslicer_config::OptionId;
use rslicer_model::{ObjectId, PlateId};
use rslicer_presets::PresetKey;
use rslicer_ui::{Icon, fuzzy};

use super::catalogue::Scope;
use super::command::Command;
use super::settings_list::Target;
use super::stage::{PrinterPage, Surface};
use super::workspace::{PrinterEntry, Request, Workspace, counted, file_name};

/// Where something in the palette leads.
#[derive(Clone, PartialEq, Debug)]
pub enum Destination {
    Command(Command),
    Setting(OptionId),
    Object(ObjectId),
    Plate(PlateId),
    Quality(PresetKey),
    /// For a slot.
    Filament(usize, PresetKey),
    /// The page of a connection, or of all printers.
    Printer(Option<String>),
    /// To print this project with.
    UsePrinter(PresetKey),
    File(PathBuf),
}

impl Destination {
    /// What choosing it does.
    pub fn verb(&self) -> &'static str {
        match self {
            Self::Command(_) => "Run",
            Self::Setting(_) | Self::Object(_) | Self::Plate(_) | Self::Printer(_) => "Show",
            Self::Quality(_) | Self::Filament(..) | Self::UsePrinter(_) => "Use",
            Self::File(_) => "Open",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Section {
    Recent,
    Actions,
    Settings,
    Objects,
    Plates,
    Presets,
    Printers,
    Files,
}

impl Section {
    const ALL: [Self; 8] = [
        Self::Recent,
        Self::Actions,
        Self::Settings,
        Self::Objects,
        Self::Plates,
        Self::Presets,
        Self::Printers,
        Self::Files,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Recent => "Last used",
            Self::Actions => "Actions",
            Self::Settings => "Settings",
            Self::Objects => "Objects",
            Self::Plates => "Plates",
            Self::Presets => "Presets",
            Self::Printers => "Printers",
            Self::Files => "Recent files",
        }
    }

    /// How many are listed at most, without a query and with one.
    fn most(self) -> [usize; 2] {
        match self {
            Self::Recent => [REMEMBERED, 0],
            Self::Actions => [8, 6],
            Self::Settings => [0, 12],
            Self::Objects => [5, 8],
            Self::Plates => [5, 5],
            Self::Presets => [0, 8],
            Self::Printers => [3, 5],
            Self::Files => [5, 5],
        }
    }
}

/// So many commands are offered again.
const REMEMBERED: usize = 3;
/// A value longer than this says nothing in a line.
const LONGEST: usize = 32;

#[derive(Clone, PartialEq, Debug)]
pub struct Entry {
    pub section: Section,
    pub icon: Icon,
    pub title: String,
    /// Where it lives or what it is now: "15% · Whole print".
    pub detail: String,
    /// Other words that find it.
    keywords: String,
    pub target: Destination,
}

/// Something that was found.
#[derive(Clone, PartialEq, Debug)]
pub struct Found {
    pub entry: usize,
    /// The first one of a section says which.
    pub heading: Option<&'static str>,
    /// The bytes of the title that the query matches.
    pub matches: Vec<Range<usize>>,
}

/// Everything that can be found, as it was when the palette opened.
#[derive(Default)]
pub struct Palette {
    pub entries: Vec<Entry>,
}

impl Palette {
    pub fn new(w: &mut Workspace, printers: &[PrinterEntry]) -> Self {
        let offers = w.offers();
        let mut entries = Vec::new();
        let mut add = |section, icon, title: &str, detail: String, keywords: String, target| {
            entries.push(Entry { section, icon, title: title.into(), detail, keywords, target });
        };
        let w = &*w;
        let is_offered = |command: &Command| *command != Command::Palette && w.can(*command);
        let recent = w.last_run.iter().map(|command| (Section::Recent, *command));
        let all = Command::ALL.iter().map(|command| (Section::Actions, *command));
        for (section, command) in recent.chain(all).filter(|(_, command)| is_offered(command)) {
            let detail = command.group().title().to_owned();
            add(
                section,
                command.icon(),
                command.title(),
                detail,
                String::new(),
                Destination::Command(command),
            );
        }
        let document = w.document();
        for object in &document.objects {
            let plate = object.instances.first().and_then(|copy| copy.plate);
            let plate = plate.map(|plate| document.plate_name(plate)).unwrap_or_default();
            let target = Destination::Object(object.id);
            add(Section::Objects, Icon::Box, &object.name, plate, "object".into(), target);
        }
        for plate in document.plates.iter().filter(|_| document.plates.len() > 1) {
            let detail = counted(document.on_plate(plate.id).count(), "object");
            let (name, target) = (document.plate_name(plate.id), Destination::Plate(plate.id));
            add(Section::Plates, Icon::Plate, &name, detail, "plate".into(), target);
        }
        for setting in &w.catalogue.settings {
            let icon = match setting.scope {
                Scope::Print => Icon::SlidersHorizontal,
                Scope::Filament => Icon::Spool,
                Scope::Printer => Icon::Printer,
            };
            let detail = String::new();
            add(
                Section::Settings,
                icon,
                &setting.title,
                detail,
                String::new(),
                Destination::Setting(setting.id),
            );
        }
        for one in &offers.processes {
            let height = one.layer_height.map(|height| format!("{height:.2} mm")).unwrap_or_default();
            let target = Destination::Quality(one.key.clone());
            let title = format!("Use quality {}", one.name);
            add(Section::Presets, Icon::Layers2, &title, height, "process preset".into(), target);
        }
        let count = document.filament_count();
        let slot = w.selected_filament().unwrap_or(w.shown_filament()).min(count.saturating_sub(1));
        let filaments =
            offers.brands.iter().flat_map(|brand| &brand.materials).flat_map(|one| &one.filaments);
        for one in filaments {
            let detail = if count > 1 { format!("For filament {}", slot + 1) } else { one.brand.clone() };
            let words = format!("{} {} preset", one.brand, one.material);
            let title = format!("Use filament {}", one.name);
            let target = Destination::Filament(slot, one.key.clone());
            add(Section::Presets, Icon::Spool, &title, detail, words, target);
        }
        for printer in printers {
            let title = format!("Show {}", printer.name);
            let target = Destination::Printer(printer.connection.clone());
            add(
                Section::Printers,
                Icon::Printer,
                &title,
                printer.text.clone(),
                printer.model.clone(),
                target,
            );
            if let Some(preset) = printer.preset.clone().filter(|_| !printer.is_in_use) {
                let title = format!("Print with {}", printer.name);
                let (detail, target) = (printer.model.clone(), Destination::UsePrinter(preset));
                add(Section::Printers, Icon::Printer, &title, detail, "use".into(), target);
            }
        }
        for path in w.recent_files(Section::Files.most()[1]) {
            let folder = path.parent().map(|folder| folder.display().to_string()).unwrap_or_default();
            let target = Destination::File(path.clone());
            add(Section::Files, Icon::File, &file_name(&path), folder, "open recent file".into(), target);
        }
        Self { entries }
    }

    /// What matches, by section. The section with the best match comes first, and in it the best match.
    pub fn find(&self, w: &Workspace, query: &str) -> Vec<Found> {
        let query = query.trim();
        let mut found: Vec<(Section, Vec<(i32, usize)>)> =
            Section::ALL.map(|section| (section, Vec::new())).into();
        let at = |section| Section::ALL.iter().position(|one| *one == section).unwrap_or(0);
        if query.is_empty() {
            for (index, entry) in self.entries.iter().enumerate() {
                found[at(entry.section)].1.push((0, index));
            }
        } else {
            for (index, entry) in
                self.entries.iter().enumerate().filter(|(_, e)| e.section != Section::Settings)
            {
                if let Some(score) = fuzzy::score_with(query, &entry.title, &entry.keywords) {
                    found[at(entry.section)].1.push((score, index));
                }
            }
            // As where settings are listed: by all the words that they are known by.
            let first = self.entries.iter().position(|entry| entry.section == Section::Settings).unwrap_or(0);
            let settings = w.editor().search(query);
            found[at(Section::Settings)].1 =
                settings.into_iter().map(|(setting, score)| (score, first + setting)).collect();
            for (_, hits) in &mut found {
                hits.sort_by_key(|&(score, index)| (-score, index));
            }
            found.sort_by_key(|(_, hits)| hits.first().map_or(0, |(score, _)| -score));
        }
        let mut all = Vec::new();
        for (section, hits) in found {
            let most = section.most()[usize::from(!query.is_empty())];
            for (place, (_, entry)) in hits.into_iter().take(most).enumerate() {
                let matches = fuzzy::matches(query, &self.entries[entry].title);
                all.push(Found { entry, heading: (place == 0).then_some(section.label()), matches });
            }
        }
        all
    }
}

impl Workspace {
    /// What the palette says about an entry at the right. Values of settings are looked up only for those on show.
    pub fn palette_detail(&self, entry: &Entry) -> String {
        let Destination::Setting(id) = entry.target else { return entry.detail.clone() };
        let Some(setting) = self.catalogue.find(id) else { return String::new() };
        let target = self.target_of(setting);
        let scope = match &target {
            Target::Print => "Whole print".to_owned(),
            Target::Printer => "Printer".to_owned(),
            Target::Filament(_) if self.document().filament_count() < 2 => "Filament".to_owned(),
            Target::Filament(slot) => format!("Filament {}", slot + 1),
            _ => self.subjects().map(|[_, own]| own.label).unwrap_or_default(),
        };
        let value = setting.display(&self.editor().row(&target, setting).value);
        if value.is_empty() || value.chars().count() > LONGEST {
            scope
        } else {
            format!("{value} · {scope}")
        }
    }

    pub fn go_to(&mut self, target: Destination) {
        match target {
            Destination::Command(command) => {
                self.last_run.retain(|known| *known != command);
                self.last_run.insert(0, command);
                self.last_run.truncate(REMEMBERED);
                self.run(command);
            }
            Destination::Object(id) => {
                self.select_object(id, false);
                self.requests.push(Request::Frame(self.selection_bounds()));
            }
            Destination::Plate(id) => {
                self.set_plate(id);
                self.requests.push(Request::Frame(self.plate_bounds(id)));
            }
            Destination::Quality(key) => self.choose_quality(&key),
            Destination::Filament(slot, key) => self.choose_filament(slot, &key),
            Destination::Setting(id) => self.show_setting(id),
            Destination::Printer(connection) => {
                self.show(Surface::Printer(connection.map_or(PrinterPage::Overview, PrinterPage::One)));
            }
            Destination::UsePrinter(key) => self.choose_printer(&key),
            Destination::File(path) => self.open(&path, None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::stage::Place;
    use crate::state::workspace::tests::workspace;

    fn titles(w: &mut Workspace, query: &str) -> Vec<(Option<&'static str>, String)> {
        let palette = Palette::new(w, &[]);
        let found = palette.find(w, query);
        found.into_iter().map(|one| (one.heading, palette.entries[one.entry].title.clone())).collect()
    }

    #[test]
    fn filaments_go_to_the_slot_of_the_selection() {
        let mut w = workspace();
        w.add_filament();
        w.run(Command::AddCube);
        let slot = |w: &mut Workspace, shown| {
            w.show_scope(Scope::Filament, shown);
            let entries = Palette::new(w, &[]).entries;
            entries.into_iter().find_map(|entry| match entry.target {
                Destination::Filament(slot, _) => Some(slot),
                _ => None,
            })
        };
        w.set_filament(1);
        assert_eq!(slot(&mut w, 0), Some(1));
        w.run(Command::Deselect);
        assert_eq!(slot(&mut w, 1), Some(1), "the one on show in the settings");
        assert_eq!(slot(&mut w, 9), Some(1));
        assert_eq!(slot(&mut w, 0), Some(0));
    }

    #[test]
    fn the_last_commands_come_first_as_long_as_nothing_is_asked() {
        let mut w = workspace();
        assert_eq!(titles(&mut w, "")[0], (Some("Actions"), "New project".into()));
        for command in [Command::AddCube, Command::Overhangs, Command::NewPlate, Command::Overhangs] {
            w.go_to(Destination::Command(command));
        }
        let first: Vec<_> = titles(&mut w, "").into_iter().take(4).collect();
        assert_eq!(first[0], (Some("Last used"), "Highlight overhangs".into()));
        assert_eq!([&*first[1].1, &*first[2].1], ["Add plate", "Add cube"]);
        assert_eq!(first[3].0, Some("Actions"));
    }

    #[test]
    fn the_section_with_the_best_match_comes_first() {
        let mut w = workspace();
        w.run(Command::AddCube);
        let infill = titles(&mut w, "infill");
        assert_eq!(infill[0].0, Some("Settings"), "{infill:?}");
        assert!(infill[0].1.to_lowercase().contains("infill"));
        assert_eq!(titles(&mut w, "add sphere")[0], (Some("Actions"), "Add sphere".into()));
        assert!(titles(&mut w, "cube").iter().any(|(heading, _)| *heading == Some("Objects")));
        assert_eq!(titles(&mut w, "qqqqq"), []);
        let headings = titles(&mut w, "la").iter().filter(|(heading, _)| heading.is_some()).count();
        assert!(headings > 1);
    }

    #[test]
    fn settings_say_whose_value_they_show() {
        let mut w = workspace();
        w.run(Command::AddCube);
        w.run(Command::Deselect);
        let id = w.catalogue.get("wall.loops").unwrap().id;
        let entries = Palette::new(&mut w, &[]).entries;
        let entry = entries.iter().find(|entry| entry.target == Destination::Setting(id)).unwrap();
        assert!(w.palette_detail(entry).ends_with(" · Whole print"));
        let cube = w.document().objects[0].id;
        w.pick(crate::state::tree::Node::Object(cube), crate::state::tree::Pick::Only);
        assert!(w.palette_detail(entry).ends_with(" · Cube"));
        w.go_to(entry.target.clone());
        assert_eq!(w.settings_target(), Target::Objects(vec![cube]), "in the scope that it said");
        w.go_to(Destination::Printer(None));
        assert_eq!(w.stage().place(), Place::Printers);
    }
}
