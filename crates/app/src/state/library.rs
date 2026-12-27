//! What the Library lists: the user's own presets first, then what the libraries offer for the printer in use. And what is
//! wrong with files that somebody edited, what an import brought, and which library waits for a look.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use rslicer_presets::check::{Finding, FindingKind, Severity, check_library};
use rslicer_presets::{Kind, Libraries, LibraryId, Offers, OwnLibrary, PresetKey};
use rslicer_ui::fuzzy;

use super::catalogue::Scope;
use super::family::Family;
use super::guide::quality::by_height;
use super::resolved::{name_of, offer_name};
use super::shelf::{Imported, Review, Task, finding_text};
use super::stage::{InspectorPage, LibraryTab, Sheet, Surface};
use super::workspace::{NoteKind, Workspace, counted, printer_detail};
use crate::state::units::layer_height;

/// Lists up to this long show everything: hiding a few saves nobody any time.
const SHORT: usize = 20;
/// So many printers that can be added are among the results of a search.
const MODELS: usize = 6;
/// So many things that could do harm are told before the user asks for all of them.
const RISKS: usize = 40;

/// What is on show in the library, besides the tab.
#[derive(Default)]
pub struct LibraryView {
    /// Looks through all tabs.
    pub query: String,
    /// Also lists what the user neither made nor used.
    pub shows_all: bool,
    /// Lists only filaments of these materials.
    pub family: Option<Family>,
    pub renaming: Option<Renaming>,
    pub page: Option<LibraryPage>,
    /// Where a library to be added is.
    pub address: String,
    /// For the version of the presets that they were looked for in.
    pub(super) mistakes: Option<(u64, Arc<Vec<Mistake>>)>,
    lines: Option<(Basis, Arc<Vec<Line>>)>,
}

impl LibraryView {
    /// Forgets what was open and looked for, but not what was found out about files.
    pub fn close(&mut self) {
        let (shows_all, mistakes) = (self.shows_all, self.mistakes.take());
        *self = Self { shows_all, mistakes, ..Self::default() };
    }
}

/// The preset that is getting another name.
#[derive(Clone, PartialEq, Debug)]
pub struct Renaming {
    pub kind: Kind,
    pub key: PresetKey,
    pub name: String,
    /// The field has yet to get the focus.
    pub is_new: bool,
}

/// What covers the lists for now.
#[derive(Clone, PartialEq, Debug)]
pub enum LibraryPage {
    Mistakes,
    Report(Arc<Report>),
    /// Something of a library that waits for the user to agree. All risks are on show once asked for.
    Review(LibraryId, bool),
    /// A new library for others.
    Create {
        name: String,
        author: String,
    },
    /// The user's own presets, packed for others under this name.
    Share {
        name: String,
    },
}

/// What a list depends on.
#[derive(Clone, PartialEq)]
struct Basis {
    version: u64,
    /// By where they are in memory, which they keep as long as they are the same.
    offers: usize,
    tab: LibraryTab,
    query: String,
    shows_all: bool,
    family: Option<Family>,
    in_use: Vec<(Option<PresetKey>, usize)>,
}

/// A line of a list. All are equally high, so that only what is in view costs anything.
#[derive(Clone, PartialEq, Debug)]
pub enum Line {
    Heading(String),
    Preset(Entry),
    /// A printer that the user could add.
    Model(PresetKey, String),
    /// So many are not listed.
    More(usize),
}

#[derive(Clone, PartialEq, Debug)]
pub struct Entry {
    pub kind: Kind,
    pub key: PresetKey,
    pub name: String,
    /// What it is made of, how thick its layers are, or which nozzle is in it.
    pub facts: String,
    /// The preset that it follows, for those of the user.
    pub follows: Option<String>,
    pub is_own: bool,
    pub is_in_use: bool,
    /// How many settings the project changes in it.
    pub changed: usize,
    /// Made for the printer in use.
    pub is_tuned: bool,
    pub is_favorite: bool,
    /// The printer in use can print it.
    pub does_fit: bool,
}

impl Entry {
    /// Beside its name, without what every line of its kind has.
    pub fn detail(&self) -> String {
        let changed = (self.changed > 0).then(|| format!("{} changed", self.changed));
        let in_use = self.is_in_use.then(|| "In use".to_owned());
        // A copy that kept its name follows something of the same name, which says nothing.
        let follows = self.follows.as_ref().filter(|name| **name != self.name);
        let follows = follows.map(|name| format!("Built on {name}"));
        let fits = (!self.does_fit).then(|| "For other printers".to_owned());
        let facts = Some(self.facts.clone()).filter(|facts| !facts.is_empty());
        [in_use, changed, follows, fits, facts].into_iter().flatten().collect::<Vec<_>>().join(" · ")
    }
}

/// Something wrong with a file of the user's presets.
#[derive(Clone, PartialEq, Debug)]
pub struct Mistake {
    /// As the folder of the presets has it.
    pub file: String,
    pub path: PathBuf,
    /// Counted from 1, or 0 for the file as a whole.
    pub line: u32,
    pub text: String,
    /// The preset cannot be used because of it.
    pub is_serious: bool,
    /// Where the file has to go, if that is all.
    pub belongs_at: Option<PathBuf>,
}

/// What came of an import, for as long as there is something to know about it.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Report {
    pub from: String,
    pub summary: String,
    pub sections: Vec<ReportSection>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ReportSection {
    pub title: &'static str,
    pub about: &'static str,
    /// Something in it needs a look before printing.
    pub is_warning: bool,
    /// By preset, or without a name.
    pub entries: Vec<(String, Vec<String>)>,
}

impl Report {
    /// `None` if everything is as it was.
    pub fn of(imported: &Imported) -> Option<Self> {
        let left_out = (!imported.left_out.is_empty()).then(|| (String::new(), imported.left_out.clone()));
        let section =
            |title, about, is_warning, entries: Vec<_>| ReportSection { title, about, is_warning, entries };
        let sections = [
            section(
                "Check before you print",
                "This is not usual. It can be right, but it could also harm the printer.",
                true,
                imported.unusual.clone(),
            ),
            section(
                "Left out",
                "The files are still where they were.",
                false,
                left_out.into_iter().collect(),
            ),
            section(
                "Not exactly as before",
                "Imported, with something close in place of what does not exist here.",
                false,
                imported.notes.clone(),
            ),
        ];
        let sections: Vec<_> = sections.into_iter().filter(|one| !one.entries.is_empty()).collect();
        (!sections.is_empty()).then(|| Self {
            from: imported.from.clone(),
            summary: match imported.count {
                0 => "Nothing was imported.".into(),
                count => format!("{} imported.", counted(count, "preset")),
            },
            sections,
        })
    }
}

/// Looks through the user's files. For workers: it reads all of them again.
fn mistakes(folder: &Path, libraries: &Libraries) -> Vec<Mistake> {
    if !folder.is_dir() {
        return Vec::new();
    }
    let found = check_library(folder, libraries).unwrap_or_else(|error| {
        tracing::warn!(%error, "could not check the user's presets");
        Vec::new()
    });
    let is_worth_it = |one: &Finding| one.severity() >= Severity::Warning;
    let mut found: Vec<Mistake> =
        found.into_iter().filter(is_worth_it).map(|one| mistake(folder, one)).collect();
    // Of one file, they stay in their order.
    found.sort_by_key(|one| !one.is_serious);
    found
}

fn mistake(folder: &Path, found: Finding) -> Mistake {
    let path = folder.join(&found.file);
    let file = path.strip_prefix(folder).unwrap_or(&path).display().to_string();
    let belongs_at = match &found.kind {
        FindingKind::Misplaced { expected } => {
            let is_inside = Path::new(expected).components().all(|part| matches!(part, Component::Normal(_)));
            Some(folder.join(expected)).filter(|to| is_inside && !to.exists())
        }
        _ => None,
    };
    Mistake {
        text: finding_text(&found.kind),
        is_serious: found.severity() == Severity::Error,
        file,
        line: found.line,
        path,
        belongs_at,
    }
}

/// Files that can only be presets, or an archive of them.
fn is_preset_file(path: &Path) -> bool {
    let ending = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    ["toml", "orca_printer", "orca_filament", "orca_bundle", "bbscfg", "bbsflmt"].contains(&&*ending)
}

/// Files that are presets if they are dropped on a list of presets.
fn can_be_presets(path: &Path) -> bool {
    let ending = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    is_preset_file(path) || ["json", "zip"].contains(&&*ending)
}

/// Orders by how well each fits what is looked for, and leaves out what does not.
fn matching(entries: Vec<(String, Entry)>, query: &str) -> Vec<Entry> {
    let score = |group: &str, one: &Entry| {
        fuzzy::score_with(
            query,
            &one.name,
            &format!("{group} {} {}", one.facts, one.follows.as_deref().unwrap_or("")),
        )
    };
    let mut found: Vec<(i32, Entry)> = entries
        .into_iter()
        .filter_map(|(group, one)| Some((score(&group, &one)?, with_group(&group, one))))
        .collect();
    // The user's own come first: there are few of them, and hundreds of others.
    found.sort_by_key(|(score, one)| (!one.is_own, std::cmp::Reverse(*score)));
    found.into_iter().map(|(_, one)| one).collect()
}

/// Where no heading says what it is made for, the line has to. Filaments have their maker in the name.
fn with_group(group: &str, entry: Entry) -> Entry {
    if entry.kind == Kind::Filament {
        return entry;
    }
    let facts = [group, &entry.facts].into_iter().filter(|one| !one.is_empty()).collect::<Vec<_>>();
    Entry { facts: facts.join(" · "), ..entry }
}

fn heading(kind: Kind) -> &'static str {
    match kind {
        Kind::Printer => "My printers",
        Kind::Filament => "Filaments",
        Kind::Process => "Quality",
    }
}

impl Workspace {
    fn scope_of(kind: Kind) -> Scope {
        match kind {
            Kind::Printer => Scope::Printer,
            Kind::Filament => Scope::Filament,
            Kind::Process => Scope::Print,
        }
    }

    /// The presets in use of a kind, with how many settings are changed in each.
    fn in_use(&self, kind: Kind) -> Vec<(Option<PresetKey>, usize)> {
        let scope = Self::scope_of(kind);
        let slots = if kind == Kind::Filament { self.document().filament_count() } else { 1 };
        (0..slots).map(|slot| (self.key(scope, slot).cloned(), self.change_count(scope, slot))).collect()
    }

    /// What the open tab lists, or what matches the search in all of them.
    pub fn library_lines(&mut self, tab: LibraryTab) -> Arc<Vec<Line>> {
        let offers = self.offers();
        let basis = Basis {
            version: self.shelf.version(),
            offers: Arc::as_ptr(&offers) as usize,
            tab,
            query: self.library.query.trim().into(),
            shows_all: self.library.shows_all,
            family: self.library.family,
            in_use: Kind::ALL.into_iter().flat_map(|kind| self.in_use(kind)).collect(),
        };
        if let Some((of, lines)) = &self.library.lines
            && *of == basis
        {
            return lines.clone();
        }
        let lines = if basis.query.is_empty() {
            tab.scope().map(|scope| self.list(scope.kind(), &offers)).unwrap_or_default()
        } else {
            self.search(tab, &basis.query, &offers)
        };
        let lines = Arc::new(lines);
        self.library.lines = Some((basis, lines.clone()));
        lines
    }

    /// Whether the open tab has more than the user's own, so that there is something to hide.
    pub fn can_hide_presets(&mut self, tab: LibraryTab) -> bool {
        let offers = self.offers();
        let count = match tab.scope() {
            Some(Scope::Filament) => offered_filaments(&offers).count(),
            Some(Scope::Print) => offers.processes.len(),
            _ => 0,
        };
        self.library.query.trim().is_empty() && count > SHORT
    }

    /// The families of materials to choose from, if it is worth asking for one.
    pub fn library_families(&mut self, tab: LibraryTab) -> Vec<Family> {
        if tab != LibraryTab::Filaments || !self.library.query.trim().is_empty() {
            return Vec::new();
        }
        let offers = self.offers();
        let has =
            |family: &Family| offered_filaments(&offers).any(|one| Family::of(&one.material) == *family);
        let families: Vec<_> = Family::ALL.into_iter().filter(has).collect();
        let is_worth_it = families.len() > 1 && offered_filaments(&offers).count() > SHORT;
        // Another printer may not have what was asked for.
        if self.library.family.is_some_and(|family| !is_worth_it || !families.contains(&family)) {
            self.library.family = None;
        }
        if is_worth_it { families } else { Vec::new() }
    }

    fn search(&self, tab: LibraryTab, query: &str, offers: &Offers) -> Vec<Line> {
        let mut kinds = [Kind::Filament, Kind::Process, Kind::Printer];
        kinds.sort_by_key(|kind| tab.scope().map(Scope::kind) != Some(*kind));
        let mut lines = Vec::new();
        for kind in kinds {
            let mut entries: Vec<_> =
                self.own_entries(kind, offers).into_iter().map(|one| (String::new(), one)).collect();
            entries.extend(self.offered_entries(kind, offers));
            let found = matching(entries, query);
            if !found.is_empty() {
                lines.push(Line::Heading(heading(kind).into()));
                lines.extend(found.into_iter().map(Line::Preset));
            }
        }
        let score = |name: &str, maker: &str| fuzzy::score_with(query, name, maker);
        let models = self.shelf.models().iter();
        let mut models: Vec<_> =
            models.filter_map(|model| Some((score(&model.name, &model.maker)?, model))).collect();
        models.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        if !models.is_empty() {
            lines.push(Line::Heading("Printers to add".into()));
            let models = models.into_iter().take(MODELS);
            lines.extend(models.map(|(_, model)| Line::Model(model.key.clone(), model.full_name())));
        }
        lines
    }

    fn list(&self, kind: Kind, offers: &Offers) -> Vec<Line> {
        let family = self.library.family.filter(|_| kind == Kind::Filament);
        let is_wanted = |one: &Entry| family.is_none_or(|family| Family::of(&one.facts) == family);
        let mut own = self.own_entries(kind, offers);
        own.retain(is_wanted);
        let mut lines = Vec::new();
        if kind == Kind::Printer {
            return own.into_iter().map(Line::Preset).collect();
        }
        if !own.is_empty() {
            lines.push(Line::Heading("Yours".into()));
            lines.extend(own.into_iter().map(Line::Preset));
        }
        let mut offered = self.offered_entries(kind, offers);
        offered.retain(|(_, one)| is_wanted(one));
        let count = offered.len();
        if self.library.shows_all || count <= SHORT {
            let mut last = None;
            for (group, one) in offered {
                if last.as_ref() != Some(&group) {
                    lines.push(Line::Heading(group.clone()));
                    last = Some(group);
                }
                lines.push(Line::Preset(one));
            }
            return lines;
        }
        let first = if kind == Kind::Filament { &offers.first_filaments } else { &offers.first_processes };
        let mut used: Vec<_> =
            offered.into_iter().filter(|(_, one)| one.is_in_use || first.contains(&one.key)).collect();
        used.sort_by_key(|(_, one)| {
            (!one.is_in_use, first.iter().position(|key| *key == one.key).unwrap_or(usize::MAX))
        });
        let hidden = count - used.len();
        if !used.is_empty() {
            lines.push(Line::Heading("Favorites and last used".into()));
            lines.extend(used.into_iter().map(|(group, one)| Line::Preset(with_group(&group, one))));
        }
        if hidden > 0 {
            lines.push(Line::More(hidden));
        }
        lines
    }

    /// The user's own, also those that do not fit the printer in use.
    fn own_entries(&self, kind: Kind, offers: &Offers) -> Vec<Entry> {
        let in_use = self.in_use(kind);
        let changed = |key: &PresetKey| {
            in_use.iter().find(|(used, _)| used.as_ref() == Some(key)).map(|(_, changed)| *changed)
        };
        let libraries = &self.shelf.libraries;
        let follows = |key: &PresetKey| {
            let line = libraries.ancestry(libraries.find(kind, key)?).ok()?;
            let parent = line.iter().skip(1).find(|one| !one.entry().is_abstract)?.key();
            // As the list calls it: qualities have names of their own here.
            let quality = offers.processes.iter().find(|one| kind == Kind::Process && one.key == parent);
            Some(quality.map_or_else(|| name_of(libraries, kind, &parent), |one| one.name.to_string()))
        };
        if kind == Kind::Printer {
            let printers = self.my_printers().into_iter();
            return printers
                .map(|printer| Entry {
                    kind,
                    facts: printer_detail(&printer),
                    follows: None,
                    is_own: true,
                    is_in_use: changed(&printer.key).is_some(),
                    changed: changed(&printer.key).unwrap_or(0),
                    is_tuned: false,
                    is_favorite: false,
                    does_fit: printer.details.is_ok(),
                    key: printer.key,
                    name: printer.name,
                })
                .collect();
        }
        let home = OwnLibrary::id();
        let mine = libraries.all(kind).filter(|one| *one.library.id() == home && !one.entry().is_abstract);
        let mut mine: Vec<Entry> = mine
            .map(|found| {
                let key = found.key();
                let shown = libraries.summary(found).map(|summary| summary.shown).unwrap_or_default();
                let height = shown.layer_height.map(layer_height);
                let (does_fit, is_favorite) = match kind {
                    Kind::Filament => {
                        let offer = offered_filaments(offers).find(|one| one.key == key);
                        (offer.is_some(), offer.is_some_and(|one| one.is_favorite))
                    }
                    _ => {
                        let offer = offers.processes.iter().find(|one| one.key == key);
                        (offer.is_some(), offer.is_some_and(|one| one.is_favorite))
                    }
                };
                Entry {
                    kind,
                    name: found.entry().name.to_string(),
                    facts: shown.material.map(String::from).or(height).unwrap_or_default(),
                    follows: follows(&key),
                    is_own: true,
                    is_in_use: changed(&key).is_some(),
                    changed: changed(&key).unwrap_or(0),
                    is_tuned: false,
                    is_favorite,
                    does_fit,
                    key,
                }
            })
            .collect();
        mine.sort_by_cached_key(|one| one.name.to_lowercase());
        mine
    }

    /// What the libraries have for the printer in use, each with the heading that it belongs to.
    fn offered_entries(&self, kind: Kind, offers: &Offers) -> Vec<(String, Entry)> {
        let in_use = self.in_use(kind);
        let model = self.model_label();
        let entry = |key: &PresetKey, name: &str, facts: String, is_tuned, is_favorite| {
            let used = in_use.iter().find(|(used, _)| used.as_ref() == Some(key));
            Entry {
                kind,
                key: key.clone(),
                name: name.into(),
                facts,
                follows: None,
                is_own: false,
                is_in_use: used.is_some(),
                changed: used.map_or(0, |(_, changed)| *changed),
                is_tuned,
                is_favorite,
                does_fit: true,
            }
        };
        match kind {
            Kind::Printer => Vec::new(),
            Kind::Filament => offered_filaments(offers)
                .filter(|one| !one.is_own)
                .map(|one| {
                    let group = if one.brand.is_empty() { "Without a maker" } else { &one.brand };
                    let entry = entry(
                        &one.key,
                        &offer_name(one),
                        one.material.clone(),
                        one.is_tuned,
                        one.is_favorite,
                    );
                    (group.to_owned(), entry)
                })
                .collect(),
            Kind::Process => {
                let mut all: Vec<_> = offers.processes.iter().filter(|one| !one.is_own).collect();
                all.sort_by_key(|one| (!one.is_makers, by_height(one)));
                let of = |one: &rslicer_presets::ProcessOffer| match (one.is_makers, model.is_empty()) {
                    (true, true) => "By its maker".to_owned(),
                    (true, false) => format!("Made for the {model}"),
                    (false, _) => "For printers in general".to_owned(),
                };
                let height = |one: &rslicer_presets::ProcessOffer| {
                    one.layer_height.map(layer_height).unwrap_or_default()
                };
                // Their heading says already what is made for the printer.
                all.into_iter()
                    .map(|one| (of(one), entry(&one.key, &one.name, height(one), false, one.is_favorite)))
                    .collect()
            }
        }
    }

    // ---- What can be done with a preset ----

    /// Prints with a preset from now on. `slot` is for filaments.
    pub fn use_preset(&mut self, kind: Kind, key: &PresetKey, slot: usize) {
        match kind {
            Kind::Printer => self.choose_printer(key),
            Kind::Filament => self.choose_filament(slot, key),
            Kind::Process => self.choose_quality(key),
        }
    }

    /// Uses a preset and shows all of its settings.
    pub fn edit_preset(&mut self, kind: Kind, key: &PresetKey) {
        let scope = Self::scope_of(kind);
        let slots = 0..self.document().filament_count();
        let used = slots.into_iter().find(|slot| self.key(scope, *slot) == Some(key));
        let slot = used.unwrap_or_else(|| self.shown_filament());
        if used.is_none() {
            self.use_preset(kind, key, slot);
        }
        self.show(Surface::Page(InspectorPage::Settings));
        self.show_scope(scope, slot);
    }

    /// Makes a copy that belongs to the user, and lets them give it a name.
    pub fn copy_and_name(&mut self, kind: Kind, key: &PresetKey) {
        if let Some(copy) = self.copy_preset(kind, key) {
            self.begin_naming(kind, &copy);
        }
    }

    pub fn begin_naming(&mut self, kind: Kind, key: &PresetKey) {
        let name = self.presets().name_of(kind, key);
        self.library.renaming = Some(Renaming { kind, key: key.clone(), name, is_new: true });
    }

    pub fn finish_naming(&mut self) {
        if let Some(Renaming { kind, key, name, .. }) = self.library.renaming.take() {
            self.rename_preset(kind, &key, &name);
        }
    }

    // ---- Mistakes ----

    /// What is wrong with files that somebody edited. They are looked through in the background; until then there is nothing.
    pub fn mistakes(&mut self) -> Arc<Vec<Mistake>> {
        let version = self.shelf.version();
        match &self.library.mistakes {
            Some((of, found)) if *of == version => return found.clone(),
            _ => {}
        }
        self.look_for_mistakes(version, mistakes);
        self.library.mistakes.as_ref().map(|(_, found)| found.clone()).unwrap_or_default()
    }

    /// Puts a file where presets of its kind are.
    pub fn put_in_place(&mut self, mistake: &Mistake) {
        let Some(to) = &mistake.belongs_at else { return };
        let moved = to.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| {
            // Something may have come there since.
            if to.exists() {
                Err(std::io::ErrorKind::AlreadyExists.into())
            } else {
                std::fs::rename(&mistake.path, to)
            }
        });
        match moved {
            Ok(()) => self.arrange_libraries(Task::Look),
            Err(error) => self.fail(format!("“{}” stays where it is: {error}", mistake.file)),
        }
    }

    // ---- Files ----

    /// Takes in what was dropped on the window: presets into the library, everything else into the project.
    pub fn take_dropped(&mut self, paths: &[PathBuf], at: Option<glam::Vec2>) {
        // Like the menu, it waits for the answer.
        if self.is_asking() {
            return;
        }
        let is_listing = matches!(self.stage().sheet(), Some(Sheet::Library(_)));
        let (presets, others): (Vec<_>, Vec<_>) =
            paths.iter().partition(|path| is_preset_file(path) || is_listing && can_be_presets(path));
        if !presets.is_empty() && !is_listing && !self.needs_printer() {
            self.show(Surface::Sheet(Sheet::Library(LibraryTab::Filaments)));
        }
        for path in presets {
            self.import_presets(path);
        }
        if others.is_empty() {
            return;
        }
        // What was opened is behind it. The first run still needs its answer.
        if !self.needs_printer() {
            self.close_sheet();
        }
        others.into_iter().for_each(|path| self.open(path, at));
    }

    /// What dropping files with these paths on the window would do now.
    pub fn drop_hint(&self, paths: &[PathBuf]) -> String {
        if self.is_asking() {
            return "Answer the question first".into();
        }
        if matches!(self.stage().sheet(), Some(Sheet::Library(_))) {
            return "Let go to import presets, or to open a model".into();
        }
        let what = match paths {
            [] => "it".into(),
            [one] => one.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            many => format!("{} files", many.len()),
        };
        let has_ending = |path: &PathBuf, all: &[&str]| {
            all.iter().any(|one| path.extension().is_some_and(|e| e.eq_ignore_ascii_case(one)))
        };
        if paths.iter().any(|path| is_preset_file(path)) {
            format!("Import {what}")
        } else if self.document().objects.is_empty()
            || !self.stage().place().is_of_project()
            || paths.iter().any(|path| has_ending(path, &["3mf", "gcode"]))
        {
            format!("Open {what}")
        } else {
            format!("Add {what} to {}", self.document().plate_name(self.plate()))
        }
    }

    /// Shows what an import lost, if the user is looking at the library. Returns whether that is the case.
    pub(super) fn show_report(&mut self, imported: &Imported) -> bool {
        let is_listing = matches!(self.stage().sheet(), Some(Sheet::Library(_)));
        let report = Report::of(imported).filter(|_| is_listing);
        let is_shown = report.is_some();
        if let Some(report) = report {
            self.library.page = Some(LibraryPage::Report(report.into()));
        }
        is_shown
    }

    // ---- Libraries of others ----

    /// Shows what a library that was just fetched does, if the user is waiting for that. `before` are those that waited already.
    pub(super) fn show_new_review(&mut self, before: &[LibraryId]) {
        let is_waiting = self.stage().sheet() == Some(Sheet::Library(LibraryTab::Libraries));
        let new = self.shelf.reviews.iter().find(|review| !before.contains(&review.pending.id));
        if let Some(review) = new.filter(|_| is_waiting && self.library.page.is_none()) {
            self.library.page = Some(LibraryPage::Review(review.pending.id.clone(), false));
        }
    }

    /// Agrees to what was looked through, and nothing else: another content has another hash.
    pub fn agree(&mut self, review: &Review) {
        self.library.page = None;
        self.arrange_libraries(Task::Agree(review.pending.id.clone(), review.pending.content.hash));
    }

    pub fn refuse(&mut self, review: &Review) {
        self.library.page = None;
        self.arrange_libraries(Task::Refuse(review.pending.id.clone()));
    }

    /// Fetches the library whose address was typed.
    pub fn add_library(&mut self) {
        let address = std::mem::take(&mut self.library.address);
        if !address.trim().is_empty() {
            self.arrange_libraries(Task::Add(address.trim().to_owned()));
        }
    }

    /// Whether nothing went on in the library that the user would miss.
    pub fn say_offline(&mut self, hosts: &[String]) {
        if let Some(host) = hosts.first() {
            let text = format!("{host} cannot be reached now. Your libraries work without it.");
            self.note(NoteKind::Info, text, None);
        }
    }
}

fn offered_filaments(offers: &Offers) -> impl Iterator<Item = &rslicer_presets::FilamentOffer> {
    offers.brands.iter().flat_map(|brand| &brand.materials).flat_map(|material| &material.filaments)
}

impl Review {
    /// The question that it asks.
    pub fn title(&self) -> String {
        let (name, version) = (&self.manifest.name, &self.manifest.version);
        match &self.current {
            Some(_) if self.is_older() => format!("Go back to version {version} of “{name}”?"),
            Some(_) => format!("Use version {version} of “{name}”?"),
            None => format!("Use the presets of “{name}”?"),
        }
    }

    /// The same as news in a list.
    pub fn news(&self) -> String {
        match &self.current {
            Some(_) => format!("Version {} of “{}” is ready", self.manifest.version, self.manifest.name),
            None => format!("“{}” is ready", self.manifest.name),
        }
    }

    /// Who made it and what for.
    pub fn about(&self) -> String {
        let by = match self.manifest.authors.as_slice() {
            [] => String::new(),
            authors => format!("By {}. ", authors.join(", ")),
        };
        format!("{by}{}", self.manifest.description)
    }

    pub fn action(&self) -> &'static str {
        if self.current.is_some() { "Use this version" } else { "Use this library" }
    }

    /// What it brings, takes away and changes: a heading and the names. Nothing of the sort is left out.
    pub fn contents(&self) -> Vec<(String, &[String])> {
        let groups = [("New", &self.new), ("Changed", &self.changed), ("Gone", &self.gone)];
        groups
            .into_iter()
            .filter(|(_, names)| !names.is_empty())
            .map(|(title, names)| (format!("{title}: {}", counted(names.len(), "preset")), names.as_slice()))
            .collect()
    }

    /// How many of the risks are shown before the user asks for all.
    pub fn shown_risks(&self, is_open: bool) -> usize {
        if is_open || self.risks.len() <= RISKS { self.risks.len() } else { RISKS }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::project::tests::key;
    use crate::state::workspace::tests::{settle, workspace};
    use crate::state::workspace::{Offered, Pending};

    fn entries(lines: &[Line]) -> Vec<&Entry> {
        lines.iter().filter_map(|line| if let Line::Preset(one) = line { Some(one) } else { None }).collect()
    }

    fn headings(lines: &[Line]) -> Vec<&str> {
        lines
            .iter()
            .filter_map(|line| if let Line::Heading(text) = line { Some(&**text) } else { None })
            .collect()
    }

    #[test]
    fn only_what_the_user_has_is_listed_until_they_ask_for_more() {
        let mut w = workspace();
        let hf = key("rslicer:bambu/petg-hf");
        w.save_preset(Scope::Filament, 0, Some(("My PLA", Offered::Model)));
        w.mark_favorite(Kind::Filament, &hf, true);
        settle(&mut w);
        let lines = w.library_lines(LibraryTab::Filaments);
        assert_eq!(headings(&lines), ["Yours", "Favorites and last used"]);
        let found = entries(&lines);
        let mine = found[0];
        assert!(mine.is_own && mine.is_in_use && mine.does_fit);
        assert!(
            mine.name == "My PLA" && mine.detail().starts_with("In use · Built on Bambu "),
            "{}",
            mine.detail()
        );
        assert!(found.iter().any(|one| one.key == hf
            && one.is_favorite
            && one.facts == "PETG"
            && one.name == "Bambu PETG HF"));
        let Some(Line::More(hidden)) = lines.last().cloned() else { panic!("{:?}", lines.last()) };
        assert!(hidden > 100 && w.can_hide_presets(LibraryTab::Filaments));

        let few = found.len();
        w.library.shows_all = true;
        let lines = w.library_lines(LibraryTab::Filaments);
        assert!(entries(&lines).len() > few + 100 && headings(&lines).contains(&"Bambu Lab"));
        assert!(!lines.iter().any(|line| matches!(line, Line::More(_))));
        assert!(Arc::ptr_eq(&lines, &w.library_lines(LibraryTab::Filaments)), "made once");
    }

    #[test]
    fn filaments_are_chosen_by_material_before_the_maker() {
        let mut w = workspace();
        let families = w.library_families(LibraryTab::Filaments);
        assert!(families.contains(&Family::Pla) && families.contains(&Family::Petg), "{families:?}");
        assert!(w.library_families(LibraryTab::Quality).is_empty());
        w.library.shows_all = true;
        w.library.family = Some(Family::Petg);
        let lines = w.library_lines(LibraryTab::Filaments);
        assert!(entries(&lines).iter().all(|one| Family::of(&one.facts) == Family::Petg));
        assert!(entries(&lines).iter().any(|one| one.key == key("rslicer:bambu/petg-hf")));
        // What is looked for by name is found in all of them.
        w.library.query = "pla basic".into();
        assert!(w.library_families(LibraryTab::Filaments).is_empty());
        assert!(!w.library_lines(LibraryTab::Filaments).is_empty());
        assert!(!w.library_lines(LibraryTab::Quality).is_empty());
    }

    #[test]
    fn a_search_looks_everywhere_and_begins_with_the_open_tab() {
        let mut w = workspace();
        w.library.query = "petg hf".into();
        let lines = w.library_lines(LibraryTab::Quality);
        assert!(entries(&lines).iter().any(|one| one.key == key("rslicer:bambu/petg-hf")));
        w.library.query = "p1s".into();
        let lines = w.library_lines(LibraryTab::Printers);
        assert!(lines.contains(&Line::Model(key("rslicer:bambu/p1s"), "Bambu Lab P1S".into())));
        w.library.query = "s".into();
        assert_eq!(headings(&w.library_lines(LibraryTab::Quality))[0], "Quality");
        w.library.query = "qqqzzz".into();
        assert!(w.library_lines(LibraryTab::Quality).is_empty());
    }

    #[test]
    fn editing_a_preset_uses_it_and_lists_its_settings() {
        let mut w = workspace();
        w.show(Surface::Sheet(Sheet::Library(LibraryTab::Filaments)));
        let petg = key("rslicer:bambu/petg-hf");
        w.edit_preset(Kind::Filament, &petg);
        assert_eq!((w.key(Scope::Filament, 0), w.stage().sheet()), (Some(&petg), None));
        assert_eq!(w.settings_scope(), Scope::Filament);
    }

    #[test]
    fn a_misplaced_file_can_be_put_right() {
        let mut w = workspace();
        w.save_preset(Scope::Filament, 0, Some(("My PLA", Offered::Model)));
        let folder = w.shelf.own_folder();
        let from = w.file_of(Kind::Filament, w.key(Scope::Filament, 0).unwrap()).unwrap();
        let to = folder.join("filaments/elsewhere/other.toml");
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::rename(&from, &to).unwrap();
        w.arrange_libraries(Task::Look);
        settle(&mut w);
        w.mistakes();
        settle(&mut w);
        let found = w.mistakes();
        let one = found.iter().find(|one| one.belongs_at.is_some()).unwrap_or_else(|| panic!("{found:?}"));
        assert!(one.is_serious && !one.text.contains('`'));
        w.put_in_place(one);
        settle(&mut w);
        assert!(from.is_file() && !to.exists());
        w.mistakes();
        settle(&mut w);
        assert!(w.mistakes().is_empty(), "{:?}", w.mistakes());
    }

    #[test]
    fn what_is_dropped_goes_where_it_belongs() {
        let mut w = workspace();
        let folder = tempfile::tempdir().unwrap();
        let file = |name: &str| folder.path().join(name);
        w.show(Surface::Sheet(Sheet::Library(LibraryTab::Quality)));
        w.take_dropped(&[file("a.json")], None);
        assert!(matches!(w.library_task(), Some(Task::Import { .. })));
        assert!(w.stage().sheet().is_some(), "the list shows what comes");
        w.take_dropped(&[file("a.stl")], None);
        assert_eq!(w.stage().sheet(), None, "or the model would be behind it");
        settle(&mut w);
        w.take_dropped(&[file("a.bbscfg")], None);
        assert!(matches!(w.stage().sheet(), Some(Sheet::Library(_))));
        settle(&mut w);
        w.ask(Pending::Quit);
        w.take_dropped(&[file("a.bbscfg")], None);
        assert!(w.library_task().is_none(), "one thing after the other");
    }

    #[test]
    fn a_report_names_what_was_lost_and_harm_first() {
        assert_eq!(Report::of(&Imported { count: 3, ..Imported::default() }), None);
        let report = Report::of(&Imported {
            from: "Kim".into(),
            count: 2,
            left_out: vec!["old.json: it is damaged".into()],
            unusual: vec![("Hot PLA".into(), vec!["Nozzle at 330 °C".into()])],
            ..Imported::default()
        })
        .unwrap();
        assert_eq!(report.summary, "2 presets imported.");
        let titles: Vec<_> = report.sections.iter().map(|one| one.title).collect();
        assert_eq!(titles, ["Check before you print", "Left out"]);
    }
}
