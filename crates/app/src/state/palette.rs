//! What the command palette finds, and in which order.

use std::ops::Range;
use std::path::PathBuf;

use rslicer_config::OptionId;
use rslicer_model::{ObjectId, PlateId};
use rslicer_presets::PresetKey;
use rslicer_ui::{Icon, fuzzy};

use super::catalogue::Scope;
use super::command::Command;
use super::resolved::offer_name;
use super::settings_list::Target;
use super::stage::{InspectorPage, PrinterPage, Surface};
use super::workspace::{PrinterEntry, Request, Workspace, counted, file_name};
use crate::state::units::layer_height;

/// Where something in the palette leads.
#[derive(Clone, PartialEq, Debug)]
pub enum Destination {
    Command(Command),
    /// What keeps the plate from being sliced.
    Problems,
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
            Self::Problems | Self::Setting(_) | Self::Object(_) | Self::Plate(_) | Self::Printer(_) => "Show",
            Self::Quality(_) | Self::Filament(..) | Self::UsePrinter(_) => "Use",
            Self::File(_) => "Open",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Section {
    /// What can be done with the selection.
    Selection,
    /// The next step.
    Now,
    Recent,
    Actions,
    Settings,
    Objects,
    Plates,
    Presets,
    Printers,
    Files,
    /// Where to look when nothing was found.
    Otherwise,
}

impl Section {
    const ALL: [Self; 11] = [
        Self::Selection,
        Self::Now,
        Self::Recent,
        Self::Actions,
        Self::Settings,
        Self::Objects,
        Self::Plates,
        Self::Presets,
        Self::Printers,
        Self::Files,
        Self::Otherwise,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Selection => "For the selection",
            Self::Now => "Now",
            Self::Recent => "Last used",
            Self::Actions => "Actions",
            Self::Settings => "Settings",
            Self::Objects => "Objects",
            Self::Plates => "Plates",
            Self::Presets => "Presets",
            Self::Printers => "Printers",
            Self::Files => "Recent files",
            Self::Otherwise => "Nothing found. Try another word, or go to",
        }
    }

    /// How many are listed at most, without a query and with one.
    fn most(self) -> [usize; 2] {
        match self {
            Self::Selection => [5, 0],
            Self::Now => [3, 0],
            Self::Recent => [REMEMBERED, 0],
            Self::Actions => [0, 6],
            Self::Settings => [0, 12],
            Self::Objects | Self::Presets => [0, 8],
            Self::Plates | Self::Printers => [0, 5],
            Self::Files => [3, 5],
            Self::Otherwise => [0, 3],
        }
    }
}

/// So many actions stand above the settings that a query finds as well.
const FEW_ACTIONS: usize = 3;
/// So many commands are offered again.
const REMEMBERED: usize = 5;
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
    pub heading: Option<String>,
    /// The bytes of the title that the query matches.
    pub matches: Vec<Range<usize>>,
}

/// Everything that can be found, as it was when the palette opened.
#[derive(Default)]
pub struct Palette {
    pub entries: Vec<Entry>,
    /// What is selected, by its name.
    selection: Option<String>,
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
        let problems = w.obstacle_count();
        if problems > 0 {
            let title = format!("Show {}", counted(problems, "problem"));
            add(Section::Now, Icon::OctagonX, &title, String::new(), String::new(), Destination::Problems);
        }
        let mut offered = Vec::new();
        let sections = [
            (Section::Selection, w.for_selection()),
            (Section::Now, w.next_steps()),
            (Section::Recent, w.last_run.clone()),
            (Section::Actions, Command::ALL.to_vec()),
            (Section::Otherwise, vec![Command::FindSetting, Command::Shortcuts, Command::Library]),
        ];
        for (section, commands) in sections {
            let is_short = matches!(section, Section::Selection | Section::Now | Section::Recent);
            for command in commands.into_iter().filter(is_offered) {
                // The short list that is there before anything is asked says nothing twice.
                if is_short && offered.contains(&command) {
                    continue;
                }
                offered.extend(is_short.then_some(command));
                let detail = if section == Section::Actions { command.group().title() } else { "" };
                let (words, target) = (other_words(command).into(), Destination::Command(command));
                let title = if is_short { w.title_of(command) } else { command.title().into() };
                add(section, command.icon(), &title, detail.into(), words, target);
            }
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
            let height = one.layer_height.map(layer_height).unwrap_or_default();
            let target = Destination::Quality(one.key.clone());
            let title = format!("Use quality {}", one.name);
            add(Section::Presets, Icon::Gauge, &title, height, "process preset".into(), target);
        }
        let count = document.filament_count();
        let slot = w.selected_filament().unwrap_or(w.shown_filament()).min(count.saturating_sub(1));
        let filaments =
            offers.brands.iter().flat_map(|brand| &brand.materials).flat_map(|one| &one.filaments);
        for one in filaments {
            let detail = if count > 1 { format!("For filament {}", slot + 1) } else { one.material.clone() };
            let words = format!("{} {} preset", one.brand, one.material);
            let title = format!("Use filament {}", offer_name(one));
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
        Self { entries, selection: w.selection_name() }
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
            let is_asked = |entry: &Entry| entry.section.most()[1] > 0 && entry.section != Section::Otherwise;
            let others = self.entries.iter().enumerate();
            for (index, entry) in others.filter(|(_, e)| e.section != Section::Settings && is_asked(e)) {
                if let Some(score) = fuzzy::score_with(query, &entry.title, &entry.keywords) {
                    found[at(entry.section)].1.push((score, index));
                }
            }
            // As where settings are listed: by all the words that they are known by.
            let first = self.entries.iter().position(|entry| entry.section == Section::Settings).unwrap_or(0);
            let settings = w.editor().search(query).into_iter();
            // Who asks for a command by its name does not mean settings that are known by the same word besides.
            let is_named = found[at(Section::Actions)].1.iter().any(|(_, e)| self.says(*e, query));
            let settings = settings.map(|(setting, score)| (score, first + setting));
            found[at(Section::Settings)].1 =
                settings.filter(|(_, index)| !is_named || self.says(*index, query)).collect();
            for (_, hits) in &mut found {
                hits.sort_by_key(|&(score, index)| (-score, index));
            }
            found.sort_by_key(|(_, hits)| hits.first().map_or(0, |(score, _)| -score));
            // There are many settings and few actions: one that is asked for by its name must not end up below them.
            if is_named
                && let Some(actions) = found.iter().position(|(section, _)| *section == Section::Actions)
            {
                found[..=actions].rotate_right(1);
                if found.iter().any(|(section, hits)| *section == Section::Settings && !hits.is_empty()) {
                    found[0].1.sort_by_key(|&(_, index)| !self.says(index, query));
                    found[0].1.truncate(FEW_ACTIONS);
                }
            }
            if found.iter().all(|(_, hits)| hits.is_empty()) {
                let others = self.entries.iter().enumerate();
                let others = others.filter(|(_, entry)| entry.section == Section::Otherwise);
                found = vec![(Section::Otherwise, others.map(|(index, _)| (0, index)).collect())];
            }
        }
        let mut all = Vec::new();
        for (section, hits) in found {
            let most = section.most()[usize::from(!query.is_empty())];
            for (place, (_, entry)) in hits.into_iter().take(most).enumerate() {
                let matches = fuzzy::matches(query, &self.entries[entry].title);
                all.push(Found { entry, heading: (place == 0).then(|| self.heading(section)), matches });
            }
        }
        all
    }

    fn heading(&self, section: Section) -> String {
        match &self.selection {
            Some(name) if section == Section::Selection => format!("For {name}"),
            _ => section.label().to_owned(),
        }
    }

    /// Whether all the words of a query are in the title, each at the beginning of a word.
    fn says(&self, entry: usize, query: &str) -> bool {
        let title = self.entries[entry].title.to_lowercase();
        let mut words = title.split(|c: char| !c.is_alphanumeric());
        query.to_lowercase().split_whitespace().all(|asked| words.clone().any(|word| word.starts_with(asked)))
            && words.next().is_some()
    }
}

/// What else a command is called, elsewhere or in other words.
fn other_words(command: Command) -> &'static str {
    match command {
        Command::PlaceOnFace => "place on face bottom",
        Command::Orient => "auto orient rotate",
        Command::Arrange => "auto arrange nest layout",
        Command::Duplicate => "clone copy",
        Command::Import => "import stl step 3mf part object",
        Command::ExportGcode => "save gcode file",
        Command::SendFile => "upload",
        Command::Frame => "zoom to fit",
        Command::Preferences => "options settings",
        Command::Combine => "boolean union difference intersection",
        Command::Carve => "negative part",
        Command::Simplify => "decimate reduce triangles",
        Command::Repair => "fix mesh",
        Command::Cut => "split plane",
        Command::LayerHeights => "variable adaptive layer height",
        Command::BrimEars => "mouse ears",
        Command::Section => "clipping cross-section",
        Command::Calibrate => "flow pressure advance temperature tower test",
        Command::AddPrinter => "connect device machine",
        Command::Shortcuts => "keys hotkeys",
        _ => "",
    }
}

impl Workspace {
    /// What is likely to be done with the selection.
    fn for_selection(&self) -> Vec<Command> {
        use Command::*;
        if self.selection.is_empty() {
            Vec::new()
        } else if self.selection.part.is_some() || self.selection.range.is_some() {
            vec![EditLettering, OwnSettings, Rename, Delete]
        } else if self.selection.copies.len() > 1 {
            vec![Arrange, Orient, Duplicate, Merge, OwnSettings]
        } else {
            vec![EditLettering, PlaceOnFace, Orient, Duplicate, OwnSettings]
        }
    }

    /// What leads from here to a print, the next step first.
    fn next_steps(&self) -> Vec<Command> {
        use Command::*;
        let plate = self.plate();
        if self.is_viewing() {
            vec![Print, SendFile, CloseFile]
        } else if self.slicing_progress(plate).is_some() {
            vec![StopSlicing]
        } else if !self.has_printable(plate) {
            vec![Open, Import, Printers]
        } else if !self.is_sliced(plate) {
            let has_more = self.document().plates.len() > 1;
            [Slice, SliceAnyway].into_iter().chain(has_more.then_some(SliceAll)).collect()
        } else if self.prefs.connections.is_empty() {
            vec![ExportGcode, Preview, AddPrinter]
        } else {
            vec![Print, Preview, ExportGcode]
        }
    }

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
            Destination::Problems => self.show(Surface::Page(InspectorPage::Problems)),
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

    fn titles(w: &mut Workspace, query: &str) -> Vec<(Option<String>, String)> {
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
    fn before_anything_is_asked_there_is_what_is_likely() {
        let mut w = workspace();
        let empty = titles(&mut w, "");
        assert_eq!(empty[0], (Some("Now".into()), "Open project or model…".into()));
        w.run(Command::AddCube);
        let likely = titles(&mut w, "");
        assert_eq!(likely[0], (Some("For Cube".into()), "Lay flat".into()));
        assert!(likely.contains(&(Some("Now".into()), "Slice plate".into())), "{likely:?}");
        for command in [Command::Duplicate, Command::Overhangs, Command::NewPlate, Command::Overhangs] {
            w.go_to(Destination::Command(command));
        }
        w.run(Command::Deselect);
        let used = titles(&mut w, "");
        let at = used.iter().position(|(heading, _)| heading.as_deref() == Some("Last used")).unwrap();
        assert_eq!([&*used[at].1, &*used[at + 1].1], ["Highlight overhangs", "Add plate"]);
        w.run(Command::SelectAll);
        let all = titles(&mut w, "");
        let names: std::collections::HashSet<_> = all.iter().map(|(_, title)| title).collect();
        assert_eq!(names.len(), all.len(), "nothing is there twice");
    }

    #[test]
    fn the_name_of_a_command_finds_no_settings_by_their_other_words() {
        let mut w = workspace();
        w.run(Command::AddCube);
        let found = titles(&mut w, "arrange");
        assert!(found.iter().all(|(_, title)| title.to_lowercase().contains("arrange")), "{found:?}");
        assert_eq!(titles(&mut w, "place on face")[0].1, "Lay flat");
    }

    #[test]
    fn the_section_with_the_best_match_comes_first() {
        let mut w = workspace();
        w.run(Command::AddCube);
        let infill = titles(&mut w, "infill");
        assert_eq!(infill[0].0.as_deref(), Some("Settings"), "{infill:?}");
        assert!(infill[0].1.to_lowercase().contains("infill"));
        assert_eq!(titles(&mut w, "add sphere")[0], (Some("Actions".into()), "Add sphere".into()));
        assert!(titles(&mut w, "cube").iter().any(|(heading, _)| heading.as_deref() == Some("Objects")));
        let nothing = titles(&mut w, "qqqqq");
        assert!(nothing[0].0.as_ref().unwrap().starts_with("Nothing found"), "{nothing:?}");
        assert_eq!(nothing[0].1, "Find a setting", "a way on");
    }

    #[test]
    fn a_few_actions_stand_above_the_settings() {
        let mut w = workspace();
        w.run(Command::AddCube);
        let found = titles(&mut w, "la");
        assert_eq!(found[0].0.as_deref(), Some("Actions"), "{found:?}");
        let settings = found.iter().position(|(heading, _)| heading.as_deref() == Some("Settings")).unwrap();
        assert!(settings <= FEW_ACTIONS);
        let actions: Vec<_> = found[..settings].iter().map(|(_, title)| title.as_str()).collect();
        assert!(actions.contains(&"Lay flat") && actions.contains(&"Layer heights"), "{actions:?}");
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
