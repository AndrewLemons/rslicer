//! What the inspector lists of the settings: whose they are, which of them, and in which order. Views draw [`Line`]s.

use std::collections::BTreeSet;
use std::sync::Arc;

use rslicer_config::{Lookup, OptionId};
use rslicer_model::{Document, ObjectId};
use rslicer_presets::PresetKey;
use serde::{Deserialize, Serialize};

use super::catalogue::{Scope, Setting, ValueKind, catalogue};
use super::guide::dials::{Dial, Reading};
use super::guide::hardware::Missing;
use super::guide::idle::Idle;
use super::guide::topics::{Remedy, Topic, diagnosis};
use super::resolved::Resolved;
use super::settings_list::{Editor, Row, Target};
use super::stage::{InspectorPage, Surface};
use super::workspace::{Moment, NoteAction, NoteKind, Offered, Selection, Workspace, counted, lower_first};
use crate::state::units::{height_range, layer_height};

/// Texts can be edited up to so many bytes.
pub const LONGEST_TEXT: usize = 200_000;

/// How much the list shows.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
pub enum Tier {
    /// What the user pinned, and the dials.
    #[default]
    Essentials,
    All,
}

impl Tier {
    pub const ALL: [Self; 2] = [Self::Essentials, Self::All];

    pub fn label(self) -> &'static str {
        match self {
            Self::Essentials => "Essentials",
            Self::All => "All",
        }
    }
}

/// A page of settings, or a group on it. By position in the catalogue.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Section {
    pub page: usize,
    pub group: Option<usize>,
}

impl Section {
    /// Stays the same between versions, unlike the position.
    fn name(self) -> String {
        let page = &catalogue().pages[self.page];
        match self.group.and_then(|group| page.groups.get(group)) {
            Some(group) => format!("{}/{}/{}", page.scope.key(), page.title, group.title),
            None => format!("{}/{}", page.scope.key(), page.title),
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum Line {
    /// The user pinned what follows.
    Pinned,
    Dial {
        dial: Dial,
        is_open: bool,
    },
    /// The end of an open dial: the way to all its settings, and how many there are. See [`Workspace::show_dial_settings`].
    MoreOf {
        dial: Dial,
        count: usize,
    },
    /// A title that folds what follows, with how many settings in it are changed.
    Section {
        section: Section,
        title: &'static str,
        changed: usize,
        is_folded: bool,
    },
    /// The end of a page: settings that are only for hardware that this printer does not have. They follow if it is open.
    OtherHardware {
        page: usize,
        count: usize,
        is_open: bool,
    },
    /// What follows belongs to this preset. Only where settings of several are listed.
    Preset {
        target: Target,
        title: String,
        changed: usize,
    },
    /// An answer to a problem that somebody described.
    Diagnosis(&'static Topic),
    Setting {
        /// Into [`Catalogue::settings`](super::catalogue::Catalogue::settings).
        index: usize,
        /// Whose value it is, which can be another than that of the list around it.
        target: Target,
        /// It is not below its section, so it needs the title that stands on its own.
        is_alone: bool,
    },
}

/// One of the two things whose settings can be shown while something is selected.
#[derive(Clone, PartialEq, Debug)]
pub struct Subject {
    /// *Whole print*, or the name of what is selected.
    pub label: String,
    /// How many settings it has for itself. 0 for the print.
    pub overrides: usize,
    pub is_current: bool,
}

/// Changes of a preset that can be kept.
#[derive(Clone, PartialEq, Debug)]
pub struct Unsaved {
    pub scope: Scope,
    pub slot: usize,
    /// *Quality · Standard*.
    pub title: String,
    /// The preset is the user's own, so it can take them itself: its name.
    pub own: Option<String>,
}

/// What *Changed* can compare with.
#[derive(Clone, PartialEq, Debug)]
pub enum RivalKey {
    Object(ObjectId),
    /// Another quality.
    Process(PresetKey),
}

struct Rival {
    key: RivalKey,
    name: String,
    /// The print with the other preset.
    print: Option<Arc<Resolved>>,
}

/// What the user looks for in the settings, and where.
pub struct SettingsView {
    pub query: String,
    /// Only what differs from the presets, or from the print.
    pub changed_only: bool,
    /// Of *All*.
    scope: Scope,
    /// The filament.
    slot: usize,
    /// Pages of which the settings for other hardware are listed.
    others_open: BTreeSet<usize>,
    /// What *Changed* compares with instead of the preset or the print.
    rival: Option<Rival>,
    /// The user wants to see the settings of the whole print although this is selected.
    whole: Option<Selection>,
    /// A setting that should be scrolled to.
    wanted: Option<OptionId>,
    insight: Option<(About, Arc<Insight>)>,
}

impl Default for SettingsView {
    fn default() -> Self {
        Self {
            query: String::new(),
            changed_only: false,
            scope: Scope::Print,
            slot: 0,
            others_open: BTreeSet::new(),
            rival: None,
            whole: None,
            wanted: None,
            insight: None,
        }
    }
}

impl SettingsView {
    pub(super) fn forget_project(&mut self) {
        *self = Self::default();
    }
}

/// What takes a look at the whole project to know, for all rows of [`Workspace::print_target`].
#[derive(Debug)]
pub struct Insight {
    pub idle: Idle,
    dials: [Reading; 5],
}

impl Insight {
    pub fn dial(&self, dial: Dial) -> &Reading {
        &self.dials[dial as usize]
    }
}

/// A state of the project, the nozzle on show, and the target.
type About = (Moment, u64, usize, Target);

/// Nobody looks further down.
const MOST_FOUND: usize = 60;

impl Workspace {
    // ---- Whose settings ----

    /// What the panel would edit for the selection.
    fn selected_target(&self) -> Target {
        if self.selection.is_new { Target::Print } else { self.selection_target() }
    }

    fn selection_target(&self) -> Target {
        if let Some(part) = self.selection.part {
            return Target::Part(part);
        }
        if let Some((object, index)) = self.selected_range() {
            return Target::Range(object, index);
        }
        match self.selected_objects() {
            objects if objects.is_empty() => Target::Print,
            objects => Target::Objects(objects),
        }
    }

    /// Whose print settings are on show: those of the whole print, or of what the user selected.
    pub fn print_target(&self) -> Target {
        if self.settings.whole.as_ref() == Some(&self.selection) {
            return Target::Print;
        }
        self.selected_target()
    }

    /// Whose settings are listed.
    pub fn settings_target(&self) -> Target {
        match self.settings_scope() {
            Scope::Print => self.print_target(),
            Scope::Filament => Target::Filament(self.shown_filament()),
            Scope::Printer => Target::Printer,
        }
    }

    /// The scope on show in *All*. Objects have settings of the process only.
    pub fn settings_scope(&self) -> Scope {
        let is_all = self.prefs.tier == Tier::All;
        if is_all && !self.print_target().is_override() { self.settings.scope } else { Scope::Print }
    }

    /// The filament that was last looked at, for all that is about one of them.
    pub fn shown_filament(&self) -> usize {
        self.settings.slot.min(self.document().filament_count().saturating_sub(1))
    }

    /// The filament whose settings are listed, where there are several to choose from.
    pub fn listed_filament(&self) -> Option<usize> {
        let is_all = !self.settings.changed_only && self.settings.query.trim().is_empty();
        match self.settings_target() {
            Target::Filament(slot) if is_all && self.document().filament_count() > 1 => Some(slot),
            _ => None,
        }
    }

    /// Whose value of a setting is meant, wherever it is listed.
    pub fn target_of(&self, setting: &Setting) -> Target {
        match setting.scope {
            Scope::Print => {
                let target = self.print_target();
                if target.is_override() && !setting.per_object { Target::Print } else { target }
            }
            Scope::Filament => Target::Filament(self.shown_filament()),
            Scope::Printer => Target::Printer,
        }
    }

    /// The switch between the whole print and what is selected, if something is.
    pub fn subjects(&self) -> Option<[Subject; 2]> {
        let target = self.selected_target();
        let label = subject(self.document(), &target)?;
        let is_whole = !self.print_target().is_override();
        let overrides = self.editor().changed(&target).len();
        Some([
            Subject { label: "Whole print".into(), overrides: 0, is_current: is_whole },
            Subject { label, overrides, is_current: !is_whole },
        ])
    }

    /// What the selection is called, if anything is selected: a name, or how many there are.
    pub fn selection_name(&self) -> Option<String> {
        subject(self.document(), &self.selection_target())
    }

    /// Chooses the first or the second of [`Self::subjects`]. Selecting something else starts anew.
    pub fn edit_whole_print(&mut self, is_whole: bool) {
        self.settings.whole = is_whole.then(|| self.selection.clone());
    }

    /// Lists all settings of a preset.
    pub fn show_scope(&mut self, scope: Scope, slot: usize) {
        self.prefs.tier = Tier::All;
        self.settings.scope = scope;
        if scope == Scope::Filament {
            self.settings.slot = slot;
        }
        if scope != Scope::Print {
            self.edit_whole_print(true);
        }
    }

    pub fn choose_nozzle(&mut self, tool: usize) {
        self.nozzle = tool.min(self.presets().tool_count().saturating_sub(1));
    }

    // ---- What is changed ----

    /// Everything with changes, for the chip *Changed* and its list: presets, or the one thing that is selected.
    pub fn changes(&self) -> Vec<(Target, usize)> {
        let target = self.print_target();
        let targets = if target.is_override() {
            vec![target]
        } else {
            let filaments = (0..self.document().filament_count()).map(Target::Filament);
            [Target::Print].into_iter().chain(filaments).chain([Target::Printer]).collect()
        };
        let editor = self.editor();
        let counted = targets.into_iter().map(|target| {
            let count = editor.changed(&target).len();
            (target, count)
        });
        counted.filter(|(_, count)| *count > 0).collect()
    }

    /// How many changes a scope has, for its tab.
    pub fn changes_in(&self, scope: Scope) -> usize {
        self.changes().iter().filter(|(target, _)| target.scope() == scope).map(|(_, count)| count).sum()
    }

    /// Takes back the changes of a page or a group.
    pub fn reset_section(&mut self, section: Section) {
        let target = self.settings_target();
        let page = &self.catalogue.pages[section.page];
        let groups = page.groups.iter().enumerate();
        let groups = groups.filter(|(at, _)| section.group.is_none_or(|group| group == *at));
        let listed: BTreeSet<usize> = groups.flat_map(|(_, group)| group.settings.iter().copied()).collect();
        let changed = self.editor().changed(&target).into_iter().filter(|index| listed.contains(index));
        let ids: Vec<OptionId> = changed.map(|index| self.catalogue.settings[index].id).collect();
        let title = section.group.map_or(page.title, |group| page.groups[group].title);
        self.reset_settings(&format!("Reset {}", lower_first(title)), &target, &ids);
        self.note(NoteKind::Info, format!("{title} reset"), Some(NoteAction::Undo));
    }

    /// Takes back everything that *Changed* lists.
    pub fn reset_all_changes(&mut self) {
        let targets: Vec<Target> = self.changes().into_iter().map(|(target, _)| target).collect();
        if targets.is_empty() {
            return;
        }
        self.revert_targets("Reset settings", &targets);
        self.settings.changed_only = false;
        self.note(NoteKind::Info, "Settings reset", Some(NoteAction::Undo));
    }

    /// Other objects that could get the settings of the selected one.
    pub fn override_receivers(&self) -> Vec<ObjectId> {
        match self.selected_target() {
            Target::Objects(ids)
                if ids.len() == 1 && !self.editor().changed(&Target::Objects(ids.clone())).is_empty() =>
            {
                let objects = self.document().objects.iter().map(|object| object.id);
                objects.filter(|id| *id != ids[0]).collect()
            }
            _ => Vec::new(),
        }
    }

    /// Gives other objects the settings that the selected one has for itself. What else they have stays.
    pub fn copy_overrides(&mut self, to: &[ObjectId]) {
        let Target::Objects(from) = self.selected_target() else { return };
        let &[from] = from.as_slice() else { return };
        let Some(own) = self.document().object(from).map(|object| object.settings.clone()) else { return };
        let listed = self.editor().changed(&Target::Objects(vec![from]));
        let ids: Vec<OptionId> = listed.into_iter().map(|index| self.catalogue.settings[index].id).collect();
        self.edit("Copy settings to objects", None, |document| {
            for id in to.iter().filter(|id| **id != from) {
                let Some(object) = document.object_mut(*id) else { continue };
                for id in &ids {
                    if let Some(value) = own.value(*id)
                        && let Err(error) = object.settings.set_value(*id, value.clone())
                    {
                        tracing::warn!(%error, "a setting could not be copied");
                    }
                }
            }
        });
        let text = format!("Copied {} to {}", counted(ids.len(), "setting"), counted(to.len(), "object"));
        self.note(NoteKind::Info, text, Some(NoteAction::Undo));
    }

    // ---- The list ----

    pub fn toggle_section(&mut self, section: Section) {
        let name = section.name();
        if !self.prefs.folded.remove(&name) {
            self.prefs.folded.insert(name);
        }
    }

    fn unfold(&mut self, page: usize, group: usize) {
        for group in [None, Some(group)] {
            self.prefs.folded.remove(&Section { page, group }.name());
        }
    }

    pub fn toggle_dial(&mut self, dial: Dial) {
        if !self.prefs.open_dials.remove(&dial) {
            self.prefs.open_dials.insert(dial);
        }
    }

    /// Everything the list shows, from the top.
    pub fn settings_lines(&self) -> Vec<Line> {
        let view = &self.settings;
        if !view.query.trim().is_empty() {
            return self.found_lines(view.query.trim());
        }
        if view.changed_only {
            return self.changed_lines();
        }
        match self.prefs.tier {
            Tier::Essentials => self.essential_lines(),
            Tier::All => self.all_lines(),
        }
    }

    /// Of all three scopes, best first.
    fn found_lines(&self, query: &str) -> Vec<Line> {
        let editor = self.editor();
        let mut lines: Vec<Line> = diagnosis(query)
            .filter(|_| !self.settings.changed_only)
            .map(Line::Diagnosis)
            .into_iter()
            .collect();
        let found = editor.search(query).into_iter().map(|(index, _)| {
            let target = self.target_of(&self.catalogue.settings[index]);
            (index, target)
        });
        let is_wanted = |(index, target): &(usize, Target)| {
            !self.settings.changed_only || editor.row(target, &self.catalogue.settings[*index]).changed
        };
        let found = found.filter(is_wanted).take(MOST_FOUND);
        lines.extend(found.map(|(index, target)| Line::Setting { index, target, is_alone: true }));
        lines
    }

    /// What *Changed* can compare with besides the preset, with names: other objects, or other qualities.
    pub fn rivals(&mut self) -> Vec<(RivalKey, String)> {
        match self.print_target() {
            Target::Objects(own) => {
                let others = self.document().objects.iter().filter(|object| !own.contains(&object.id));
                others.map(|object| (RivalKey::Object(object.id), object.name.clone())).collect()
            }
            Target::Print => {
                let now = self.key(Scope::Print, 0).cloned();
                let offers = self.offers();
                let others = offers.processes.iter().filter(|offer| Some(&offer.key) != now.as_ref());
                let named = others.map(|offer| {
                    let height = offer.layer_height.map(|height| format!(" · {}", layer_height(height)));
                    let name = format!("{}{}", offer.name, height.unwrap_or_default());
                    (RivalKey::Process(offer.key.clone()), name)
                });
                named.collect()
            }
            _ => Vec::new(),
        }
    }

    /// Compares with something else from now on. `None` for the preset, or the print.
    pub fn compare_with(&mut self, rival: Option<(RivalKey, String)>) {
        self.settings.rival = rival.map(|(key, name)| {
            let print = match &key {
                RivalKey::Object(_) => None,
                RivalKey::Process(preset) => {
                    let mut document = Document::clone(self.document());
                    if let Some(setup) = &mut document.setup {
                        let process = &mut setup.edit().process;
                        process.preset = preset.clone();
                        process.edits = Default::default();
                    }
                    Some(Arc::new(Resolved::new(&document, &self.shelf.libraries)))
                }
            };
            Rival { key, name, print }
        });
    }

    /// The other side of the comparison, as long as it suits what is on show.
    fn rival(&self) -> Option<&Rival> {
        let rival = self.settings.rival.as_ref().filter(|_| self.settings.changed_only)?;
        let suits = match (&rival.key, self.print_target()) {
            (RivalKey::Object(id), Target::Objects(own)) => {
                !own.contains(id) && self.document().object(*id).is_some()
            }
            (RivalKey::Process(_), Target::Print) => true,
            _ => false,
        };
        suits.then_some(rival)
    }

    pub fn rival_name(&self) -> Option<&str> {
        self.rival().map(|rival| rival.name.as_str())
    }

    /// The row of a setting. While something else is compared with, that is what it differs from.
    pub fn row_of(&self, target: &Target, setting: &Setting) -> Row {
        let row = self.editor().row(target, setting);
        let base = match self.rival() {
            Some(rival) if setting.scope == Scope::Print => self.value_there(rival, setting),
            _ => return row,
        };
        Row { changed: base != row.value, base, ..row }
    }

    fn value_there(&self, rival: &Rival, setting: &Setting) -> String {
        match (&rival.key, &rival.print) {
            (RivalKey::Object(id), _) => self.editor().row(&Target::Objects(vec![*id]), setting).value,
            (_, Some(print)) => {
                let editor = Editor { presets: print, ..self.editor() };
                editor.row(&Target::Print, setting).base
            }
            _ => String::new(),
        }
    }

    /// Takes over the value of what is compared with, or that of the preset.
    pub fn take_back(&mut self, target: &Target, id: OptionId) {
        let there = self.catalogue.find(id).filter(|setting| setting.scope == Scope::Print);
        let there = there.and_then(|setting| Some(self.value_there(self.rival()?, setting)));
        self.set_option(target, id, there.as_deref(), None);
    }

    pub fn changed_lines(&self) -> Vec<Line> {
        if self.rival().is_some() {
            let target = self.print_target();
            let settings = self.catalogue.settings.iter().enumerate();
            let settings = settings.filter(|(_, s)| s.scope == Scope::Print && self.is_offered(s));
            let differing = settings.filter(|(_, setting)| self.row_of(&target, setting).changed);
            let line = |(index, _)| Line::Setting { index, target: target.clone(), is_alone: true };
            return differing.map(line).collect();
        }
        let mut lines = Vec::new();
        for (target, changed) in self.changes() {
            let indices = self.editor().changed(&target);
            if !target.is_override() {
                lines.push(Line::Preset {
                    title: self.preset_title(&target),
                    target: target.clone(),
                    changed,
                });
            }
            let row = |index| Line::Setting { index, target: target.clone(), is_alone: true };
            lines.extend(indices.into_iter().map(row));
        }
        lines
    }

    /// *Quality · Standard*.
    fn preset_title(&self, target: &Target) -> String {
        let (scope, slot) = (target.scope(), target.slot());
        let what = match target {
            Target::Filament(slot) if self.document().filament_count() > 1 => {
                format!("Filament {}", slot + 1)
            }
            _ => scope.label().to_owned(),
        };
        let named = self.named(scope, slot);
        // The height of the layers is a setting on its own, and there is no room for it here.
        let name = if scope == Scope::Print { named.name } else { named.text() };
        format!("{what} · {name}")
    }

    /// An object has only settings that it can differ in.
    fn is_offered(&self, setting: &Setting) -> bool {
        !self.print_target().is_override() || setting.per_object
    }

    fn line_of(&self, setting: &Setting) -> Option<Line> {
        let index = self.catalogue.index_of(setting.id)?;
        Some(Line::Setting { index, target: self.target_of(setting), is_alone: true })
    }

    /// What is listed under *Pinned*.
    fn pinned(&self) -> Vec<&'static Setting> {
        self.prefs.pins.settings().filter(|setting| self.is_offered(setting)).collect()
    }

    fn essential_lines(&self) -> Vec<Line> {
        let mut lines = Vec::new();
        let pinned = self.pinned();
        if !pinned.is_empty() {
            lines.push(Line::Pinned);
            lines.extend(pinned.into_iter().filter_map(|setting| self.line_of(setting)));
        }
        for dial in Dial::ALL {
            let is_open = self.prefs.open_dials.contains(&dial);
            lines.push(Line::Dial { dial, is_open });
            if is_open {
                lines.extend(self.dial_lines(dial));
            }
        }
        lines
    }

    /// What a dial opens into.
    pub fn dial_lines(&self, dial: Dial) -> Vec<Line> {
        let settings = dial.settings().iter().filter_map(|id| self.catalogue.find(*id));
        let settings = settings.filter(|setting| self.is_offered(setting));
        let mut lines: Vec<Line> = settings.filter_map(|setting| self.line_of(setting)).collect();
        let all = dial.all_settings().into_iter().map(|index| &self.catalogue.settings[index]);
        lines.push(Line::MoreOf { dial, count: all.filter(|setting| self.is_offered(setting)).count() });
        lines
    }

    // ---- Pins ----

    pub fn toggle_pinned(&mut self, setting: &Setting) {
        self.prefs.pins.toggle(setting);
    }

    /// Where a pinned setting can go from where it is: up, and down.
    pub fn pin_moves(&self, setting: &Setting) -> [bool; 2] {
        let pinned = self.pinned();
        match pinned.iter().position(|one| one.id == setting.id) {
            Some(at) => [at > 0, at + 1 < pinned.len()],
            None => [false; 2],
        }
    }

    /// Puts a pinned setting above the one that is `to` places from the top of those in view.
    pub fn move_pin(&mut self, setting: &Setting, to: usize) {
        let pinned = self.pinned();
        self.prefs.pins.put_before(setting, pinned.get(to).copied());
    }

    /// Moves a pinned setting by one place, past its neighbor in view.
    pub fn nudge_pin(&mut self, setting: &Setting, up: bool) {
        let pinned = self.pinned();
        let Some(at) = pinned.iter().position(|one| one.id == setting.id) else { return };
        if self.pin_moves(setting)[usize::from(!up)] {
            self.move_pin(setting, if up { at - 1 } else { at + 2 });
        }
    }

    fn all_lines(&self) -> Vec<Line> {
        let target = self.settings_target();
        let changed = self.editor().changed(&target);
        let folded =
            |section: Section| !self.prefs.folded.is_empty() && self.prefs.folded.contains(&section.name());
        let missing = Missing::of(self.presets());
        let mut lines = Vec::new();
        for (page, of_page) in self.catalogue.pages.iter().enumerate() {
            if of_page.scope != target.scope() {
                continue;
            }
            let offered =
                |index: &&usize| !target.is_override() || self.catalogue.settings[**index].per_object;
            // What somebody changed stays where they look for it.
            let is_other = |index: &usize| {
                missing.has(&self.catalogue.settings[*index]) && changed.binary_search(index).is_err()
            };
            let mut others: Vec<usize> = Vec::new();
            let groups = of_page.groups.iter().enumerate();
            let groups: Vec<(usize, &str, Vec<usize>)> = groups
                .map(|(at, group)| {
                    let offered = group.settings.iter().filter(offered).copied();
                    let (other, here) = offered.partition::<Vec<_>, _>(is_other);
                    others.extend(other);
                    (at, group.title, here)
                })
                .filter(|(_, _, settings): &(_, _, Vec<usize>)| !settings.is_empty())
                .collect();
            if groups.is_empty() && others.is_empty() {
                continue;
            }
            let count =
                |settings: &[usize]| settings.iter().filter(|i| changed.binary_search(i).is_ok()).count();
            let section = Section { page, group: None };
            let is_folded = folded(section);
            let changed = groups.iter().map(|(_, _, settings)| count(settings)).sum();
            lines.push(Line::Section { section, title: of_page.title, changed, is_folded });
            if is_folded {
                continue;
            }
            // A heading that only repeats that of the page, or the only setting below it, says nothing. What has none
            // stands first, or it would seem to belong to the heading before it.
            let is_named = |(_, title, settings): &(usize, &str, Vec<usize>)| {
                *title != of_page.title && settings.len() > 1
            };
            let (named, plain): (Vec<_>, Vec<_>) = groups.into_iter().partition(is_named);
            for (_, title, settings) in plain {
                let is_alone = title != of_page.title;
                let row = |index| Line::Setting { index, target: target.clone(), is_alone };
                lines.extend(settings.into_iter().map(row));
            }
            for (group, title, settings) in named {
                let section = Section { page, group: Some(group) };
                let (changed, is_folded) = (count(&settings), folded(section));
                lines.push(Line::Section { section, title, changed, is_folded });
                if !is_folded {
                    let row = |index| Line::Setting { index, target: target.clone(), is_alone: false };
                    lines.extend(settings.into_iter().map(row));
                }
            }
            if !others.is_empty() {
                let is_open = self.settings.others_open.contains(&page);
                lines.push(Line::OtherHardware { page, count: others.len(), is_open });
                let row = |index| Line::Setting { index, target: target.clone(), is_alone: true };
                lines.extend(others.into_iter().filter(|_| is_open).map(row));
            }
        }
        lines
    }

    /// Lists the settings for other hardware of a page, or not any more.
    pub fn toggle_other_hardware(&mut self, page: usize) {
        if !self.settings.others_open.remove(&page) {
            self.settings.others_open.insert(page);
        }
    }

    /// Whether this printer lacks what a setting is for.
    pub fn is_for_other_hardware(&self, setting: &Setting) -> bool {
        Missing::of(self.presets()).has(setting)
    }

    /// Does what a diagnosis offers, in one step. What it is now is in the list below.
    pub fn apply_remedy(&mut self, remedy: &Remedy) {
        let Some((setting, value)) = self.remedied(remedy) else { return };
        let (id, title) = (setting.id, lower_first(&setting.title));
        let text = format!("Changed {title} to {}", setting.display(&value));
        let target = self.target_of(setting);
        self.set_option(&target, id, Some(&value), None);
        self.note(NoteKind::Info, text, Some(NoteAction::Undo));
    }

    /// Whether it would change anything.
    pub fn is_remedy(&self, remedy: &Remedy) -> bool {
        self.remedied(remedy).is_some()
    }

    fn remedied(&self, remedy: &Remedy) -> Option<(&'static Setting, String)> {
        let setting = self.catalogue.get(remedy.setting)?;
        let row = self.editor().row(&self.target_of(setting), setting);
        let value = remedy.value(&row.value, setting)?;
        Some((setting, value))
    }

    /// What an empty list says: a title and a hint.
    pub fn nothing_listed(&self) -> (&'static str, &'static str) {
        match (self.settings.query.trim().is_empty(), self.settings.changed_only) {
            (false, _) => {
                ("No setting matches", "Try another word, or what goes wrong: “stringing”, “warping”.")
            }
            (_, true) if self.rival().is_some() => ("No difference", "Both have the same values."),
            (_, true) => ("Nothing changed", "All settings are as the presets have them."),
            _ => ("Nothing to set here", "All settings are in the other lists."),
        }
    }

    /// How the dials stand, and which settings do nothing now.
    pub fn insight(&mut self) -> Arc<Insight> {
        let about = (self.moment(), self.shelf.version(), self.nozzle, self.print_target());
        if let Some((known, insight)) = &self.settings.insight
            && *known == about
        {
            return insight.clone();
        }
        let editor = self.editor();
        let dials = Dial::ALL.map(|dial| editor.dial(&about.3, dial));
        let insight = Arc::new(Insight { idle: editor.idle(&about.3), dials });
        self.settings.insight = Some((about, insight.clone()));
        insight
    }

    // ---- Bringing settings into view ----

    /// Lists a setting wherever it lives, and asks for it to be scrolled to.
    pub fn show_setting(&mut self, id: OptionId) {
        let Some(setting) = self.catalogue.find(id) else { return };
        let ((page, group), scope) = (setting.place, setting.scope);
        self.show(Surface::Page(InspectorPage::Settings));
        self.settings.query.clear();
        self.settings.changed_only = false;
        if scope != Scope::Print || !setting.per_object {
            self.edit_whole_print(true);
        }
        let is_pinned = self.prefs.pins.contains(setting);
        let dial = Dial::ALL.into_iter().find(|dial| dial.settings().contains(&id));
        match dial.filter(|_| self.prefs.tier == Tier::Essentials) {
            _ if is_pinned && self.prefs.tier == Tier::Essentials => {}
            Some(dial) => _ = self.prefs.open_dials.insert(dial),
            None => {
                self.prefs.tier = Tier::All;
                self.settings.scope = scope;
                self.unfold(page, group);
                if self.is_for_other_hardware(setting) {
                    self.settings.others_open.insert(page);
                }
            }
        }
        self.settings.wanted = Some(id);
    }

    /// All settings that belong to a dial, in their place.
    pub fn show_dial_settings(&mut self, dial: Dial) {
        let groups = dial.group();
        let Some(&(page, group)) = groups.first() else { return };
        self.settings.query.clear();
        self.settings.changed_only = false;
        self.prefs.tier = Tier::All;
        self.settings.scope = Scope::Print;
        groups.iter().for_each(|(page, group)| self.unfold(*page, *group));
        let first = catalogue().pages[page].groups[group].settings.first();
        self.settings.wanted = first.map(|index| self.catalogue.settings[*index].id);
    }

    /// The setting to scroll to and to draw attention to, once.
    pub fn take_wanted_setting(&mut self) -> Option<OptionId> {
        self.settings.wanted.take()
    }

    // ---- Rows ----

    /// What a setting that is typed as a number can be chosen from here: the filaments of the project.
    pub fn filament_choices(&self, setting: &Setting) -> Option<Vec<(String, String)>> {
        if setting.def().group != "filament_for" {
            return None;
        }
        let one = |slot: usize| {
            ((slot + 1).to_string(), format!("{} {}", slot + 1, self.named(Scope::Filament, slot).name))
        };
        let own = ("0".to_owned(), "As the object".to_owned());
        Some([own].into_iter().chain((0..self.document().filament_count()).map(one)).collect())
    }

    /// What to say beside a changed setting: what it was, or what the print has.
    pub fn difference(&self, target: &Target, setting: &Setting, row: &Row) -> String {
        if !row.changed || matches!(setting.kind, ValueKind::Block) {
            return String::new();
        }
        let base = setting.display(&row.base);
        match self.rival() {
            Some(_) => format!("there: {base}"),
            None if target.is_override() => format!("print: {base}"),
            None => format!("was {base}"),
        }
    }

    /// Stops following the printer: the filament begins with what it has from it now.
    pub fn give_own_value(&mut self, target: &Target, id: OptionId) {
        let of_printer = id.def().overrides.and_then(|id| self.catalogue.find(id));
        let value = of_printer.map(|setting| self.editor().row(&Target::Printer, setting).value);
        self.set_option(target, id, Some(value.as_deref().unwrap_or("0")), None);
    }

    /// The value of a setting as it is typed.
    pub fn setting_text(&self, target: &Target, id: OptionId) -> String {
        let setting = self.catalogue.find(id);
        setting.map(|setting| self.editor().row(target, setting).value).unwrap_or_default()
    }

    // ---- Keeping changes ----

    /// The presets among [`Self::changes`]. None while an object is on show: its settings belong to no preset.
    pub fn unsaved(&self) -> Vec<Unsaved> {
        let changes = self.changes().into_iter().filter(|(target, _)| !target.is_override());
        let known = changes.filter(|(target, _)| self.key(target.scope(), target.slot()).is_some());
        let one = |(target, _): (Target, usize)| {
            let (scope, slot) = (target.scope(), target.slot());
            let own = self.can_save_preset(scope, slot).then(|| self.named(scope, slot).text());
            Unsaved { scope, slot, title: self.preset_title(&target), own }
        };
        known.map(one).collect()
    }

    /// Why a new preset cannot have this name. `Some("")` as long as nothing was typed.
    pub fn name_problem(&self, scope: Scope, name: &str) -> Option<&'static str> {
        if name.trim().is_empty() {
            return Some("");
        }
        self.has_own_preset(scope.kind(), name).then_some("You have a preset of this name.")
    }

    /// For which printers a new preset can be listed. Empty for printers themselves.
    pub fn offers_for_new(&self, scope: Scope) -> Vec<(Offered, String)> {
        if scope == Scope::Printer {
            return Vec::new();
        }
        let model = self.model_label();
        let model = if model.is_empty() { "This model".to_owned() } else { format!("Every {model}") };
        vec![
            (Offered::Printer, "This printer".into()),
            (Offered::Model, model),
            (Offered::Anywhere, "Any printer".into()),
        ]
    }

    /// Makes a new preset of the changes and closes the page that asked for its name.
    pub fn save_new_preset(&mut self, scope: Scope, slot: usize, name: &str, offered: Offered) {
        if self.name_problem(scope, name).is_some() {
            return;
        }
        self.save_preset(scope, slot, Some((name.trim(), offered)));
        self.show(Surface::Page(InspectorPage::Settings));
    }
}

/// What a target other than a preset is called.
fn subject(document: &Document, target: &Target) -> Option<String> {
    match target {
        Target::Objects(ids) if ids.len() == 1 => Some(document.object(ids[0])?.name.clone()),
        Target::Objects(ids) => Some(counted(ids.len(), "object")),
        Target::Part(id) => Some(document.part(*id)?.1.name.clone()),
        Target::Range(id, index) => {
            let range = document.object(*id)?.height_ranges.get(*index)?;
            Some(height_range(range.from, range.to))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use rslicer_config::keys;

    use super::*;
    use crate::state::command::Command;
    use crate::state::workspace::tests::workspace;

    fn names(w: &Workspace) -> Vec<&'static str> {
        let name = |line: &Line| match line {
            Line::Setting { index, .. } => Some(w.catalogue.settings[*index].name),
            _ => None,
        };
        w.settings_lines().iter().filter_map(name).collect()
    }

    fn sections(w: &Workspace) -> Vec<(&'static str, usize, bool)> {
        let one = |line: &Line| match line {
            Line::Section { section: Section { group: None, .. }, title, changed, is_folded } => {
                Some((*title, *changed, *is_folded))
            }
            _ => None,
        };
        w.settings_lines().iter().filter_map(one).collect()
    }

    fn two_objects(w: &mut Workspace) -> [ObjectId; 2] {
        w.run(Command::AddCube);
        w.run(Command::AddSphere);
        let ids: Vec<_> = w.document().objects.iter().map(|object| object.id).collect();
        [ids[0], ids[1]]
    }

    #[test]
    fn essentials_are_the_pins_and_five_dials() {
        let mut w = workspace();
        let dials = |w: &Workspace| {
            w.settings_lines().iter().filter(|line| matches!(line, Line::Dial { .. })).count()
        };
        assert_eq!((dials(&w), names(&w).len()), (5, 0), "closed, and nothing pinned");
        w.toggle_dial(Dial::Strength);
        assert_eq!(names(&w).len(), Dial::Strength.settings().len());
        assert!(w.settings_lines().iter().any(|line| matches!(line, Line::MoreOf { count: 20.., .. })));
        for name in ["temperature.nozzle", "sequence.mode"] {
            w.prefs.pins.toggle(w.catalogue.get(name).unwrap());
        }
        assert_eq!(names(&w)[..2], ["temperature.nozzle", "sequence.mode"], "in the order of the user");
        assert_eq!(w.settings_lines()[0], Line::Pinned);
        // Objects cannot be printed in an order of their own.
        let [cube, _] = two_objects(&mut w);
        w.select_object(cube, false);
        assert!(!names(&w).contains(&"sequence.mode") && dials(&w) == 5);
    }

    #[test]
    fn pins_move_past_what_is_in_view() {
        let mut w = workspace();
        let [walls, order, infill] = ["wall.loops", "sequence.mode", "sparse_infill.density"]
            .map(|name| w.catalogue.get(name).unwrap());
        [walls, order, infill].into_iter().for_each(|setting| w.toggle_pinned(setting));
        let pinned = |w: &Workspace| names(w).into_iter().take(3).collect::<Vec<_>>();
        w.nudge_pin(infill, true);
        assert_eq!(pinned(&w), [walls.name, infill.name, order.name]);
        w.nudge_pin(infill, false);
        w.nudge_pin(infill, false);
        assert_eq!(pinned(&w), [walls.name, order.name, infill.name], "it stays at the end");
        assert_eq!([w.pin_moves(walls), w.pin_moves(infill)], [[false, true], [true, false]]);
        // One that objects do not have is not in the way.
        let [cube, _] = two_objects(&mut w);
        w.select_object(cube, false);
        w.nudge_pin(infill, true);
        w.run(Command::Deselect);
        assert_eq!(pinned(&w), [infill.name, walls.name, order.name]);
        w.move_pin(infill, 3);
        assert_eq!(pinned(&w), [walls.name, order.name, infill.name]);
    }

    #[test]
    fn filaments_are_chosen_by_name() {
        let mut w = workspace();
        w.add_filament();
        let setting = w.catalogue.get("filament_for.support").unwrap();
        let choices = w.filament_choices(setting).unwrap();
        assert_eq!(choices.len(), 3);
        assert!(choices[0].0 == "0" && choices[2].1.starts_with("2 "));
        assert!(w.filament_choices(w.catalogue.get("wall.loops").unwrap()).is_none());
    }

    #[test]
    fn sections_count_changes_and_remember_being_folded() {
        let mut w = workspace();
        w.show_scope(Scope::Print, 0);
        w.set_setting(&Target::Print, "wall.loops", Some("5"), None);
        let titles: Vec<_> = sections(&w).into_iter().map(|(title, ..)| title).collect();
        assert_eq!(
            titles,
            [
                "Layers and lines",
                "Strength",
                "Speed",
                "Supports",
                "Adhesion",
                "Multimaterial",
                "Special modes",
                "Output"
            ]
        );
        assert_eq!(sections(&w)[1], ("Strength", 1, false));
        let all = names(&w).len();
        let page = w.catalogue.get("wall.loops").unwrap().place.0;
        w.toggle_section(Section { page, group: None });
        assert_eq!(sections(&w)[1], ("Strength", 1, true), "the count stays in view");
        assert!(names(&w).len() < all && !names(&w).contains(&"wall.loops"));
        // It is a preference, and looking for a setting opens its place again.
        assert_eq!(w.prefs.folded.iter().collect::<Vec<_>>(), ["Process/Strength"]);
        w.show_setting(keys::WALL_LOOPS.id);
        assert!(names(&w).contains(&"wall.loops") && w.prefs.folded.is_empty());
        assert_eq!(w.take_wanted_setting(), Some(keys::WALL_LOOPS.id));
        assert_eq!(w.take_wanted_setting(), None);
    }

    #[test]
    fn what_a_printer_does_not_have_is_at_the_end_of_its_page() {
        let mut w = workspace();
        w.show_scope(Scope::Printer, 0);
        assert!(!names(&w).contains(&"belt.tilt_angle"));
        let find = |w: &Workspace| {
            w.settings_lines().into_iter().find_map(|line| match line {
                Line::OtherHardware { page, count, .. } => Some((page, count)),
                _ => None,
            })
        };
        let (page, count) = find(&w).expect("a line that says how many there are");
        assert!(count > 5);
        w.toggle_other_hardware(page);
        assert!(names(&w).contains(&"belt.tilt_angle"));
        w.toggle_other_hardware(page);
        w.show_setting(keys::BELT_TILT_ANGLE.id);
        assert!(names(&w).contains(&"belt.tilt_angle"), "whoever looks for it gets there");
    }

    #[test]
    fn a_section_is_reset_in_one_step() {
        let mut w = workspace();
        w.show_scope(Scope::Print, 0);
        w.set_setting(&Target::Print, "wall.loops", Some("5"), None);
        w.set_setting(&Target::Print, "sparse_infill.density", Some("33%"), None);
        w.set_setting(&Target::Print, "layer.height", Some("0.16"), None);
        let page = w.catalogue.get("wall.loops").unwrap().place.0;
        w.reset_section(Section { page, group: None });
        assert_eq!(w.changes_in(Scope::Print), 1, "only the layer height is left");
        w.run(Command::Undo);
        assert_eq!(w.changes_in(Scope::Print), 3);
    }

    #[test]
    fn objects_can_be_compared_with_each_other() {
        let mut w = workspace();
        let [cube, sphere] = two_objects(&mut w);
        let [one, other] = [cube, sphere].map(|id| Target::Objects(vec![id]));
        w.set_setting(&one, "wall.loops", Some("5"), None);
        w.set_setting(&other, "wall.loops", Some("7"), None);
        w.set_setting(&other, "top_shell.layers", Some("9"), None);
        w.select_object(cube, false);
        w.settings.changed_only = true;
        assert_eq!(names(&w), ["wall.loops"]);
        let rivals = w.rivals();
        assert_eq!(rivals.len(), 1);
        w.compare_with(rivals.into_iter().next());
        assert_eq!(names(&w), ["wall.loops", "top_shell.layers"]);
        let walls = w.catalogue.get("wall.loops").unwrap();
        let row = w.row_of(&one, walls);
        assert_eq!((row.value.as_str(), row.base.as_str()), ("5", "7"));
        assert_eq!(w.difference(&one, walls, &row), "there: 7");
        w.take_back(&one, walls.id);
        assert_eq!(names(&w), ["top_shell.layers"]);
    }

    #[test]
    fn a_quality_can_be_compared_with_another() {
        let mut w = workspace();
        w.settings.changed_only = true;
        let rivals = w.rivals();
        assert!(!rivals.is_empty() && names(&w).is_empty());
        w.compare_with(Some(rivals[0].clone()));
        assert!(names(&w).contains(&"layer.height") || !names(&w).is_empty());
        w.compare_with(None);
        assert!(names(&w).is_empty());
    }

    #[test]
    fn a_diagnosis_offers_what_helps() {
        let mut w = workspace();
        let topic = diagnosis("stringing").unwrap();
        let before = w.editor().row(&Target::Filament(0), w.catalogue.get("temperature.nozzle").unwrap());
        let cooler = topic.remedies.iter().find(|remedy| remedy.setting == "temperature.nozzle").unwrap();
        assert!(w.is_remedy(cooler));
        w.apply_remedy(cooler);
        let after = w.editor().row(&Target::Filament(0), w.catalogue.get("temperature.nozzle").unwrap());
        let number = |text: &str| text.parse::<f64>().unwrap();
        assert_eq!(number(&after.value), number(&before.value) - 5.0);
    }

    #[test]
    fn a_setting_is_shown_where_it_is_with_the_least_change() {
        let mut w = workspace();
        w.show_setting(keys::SPARSE_INFILL_DENSITY.id);
        assert_eq!(w.prefs.tier, Tier::Essentials, "it opens its dial");
        assert!(names(&w).contains(&"sparse_infill.density"));
        w.show_setting(keys::RETRACTION_LENGTH.id);
        assert_eq!((w.prefs.tier, w.settings_target()), (Tier::All, Target::Printer));
        // For the selected object, unless it cannot have the setting.
        let [cube, _] = two_objects(&mut w);
        w.select_object(cube, false);
        w.show_setting(keys::WALL_LOOPS.id);
        assert_eq!(w.settings_target(), Target::Objects(vec![cube]));
        w.show_setting(keys::SEQUENCE_MODE.id);
        assert_eq!(w.settings_target(), Target::Print);
        assert!(names(&w).contains(&"sequence.mode"));
    }

    #[test]
    fn a_search_goes_through_all_scopes_and_explains_problems() {
        let mut w = workspace();
        w.settings.query = "stringing".into();
        let lines = w.settings_lines();
        assert!(matches!(lines[0], Line::Diagnosis(topic) if topic.title == "Strings between parts"));
        assert_eq!(
            names(&w)[..2],
            ["retraction.length", "temperature.nozzle"],
            "of the printer and the filament"
        );
        let scopes: BTreeSet<Scope> = lines
            .iter()
            .filter_map(|line| match line {
                Line::Setting { target, .. } => Some(target.scope()),
                _ => None,
            })
            .collect();
        assert!(scopes.len() > 1);
        w.settings.query = "wall loops".into();
        assert!(matches!(w.settings_lines()[0], Line::Setting { .. }));
        assert_eq!(names(&w)[0], "wall.loops");
        w.settings.query = "xyzzy".into();
        assert!(w.settings_lines().is_empty() && w.nothing_listed().0 == "No setting matches");
    }

    #[test]
    fn changes_are_listed_by_preset_and_taken_back_in_one_step() {
        let mut w = workspace();
        w.add_filament();
        w.set_setting(&Target::Print, "wall.loops", Some("5"), None);
        w.set_setting(&Target::Print, "layer.height", Some("0.24"), None);
        w.set_setting(&Target::Filament(1), "temperature.nozzle", Some("231"), None);
        assert_eq!(w.changes(), [(Target::Print, 2), (Target::Filament(1), 1)]);
        assert_eq!(Scope::ALL.map(|scope| w.changes_in(scope)), [2, 1, 0]);
        w.settings.changed_only = true;
        assert_eq!(names(&w), ["layer.height", "wall.loops", "temperature.nozzle"]);
        let unsaved: Vec<_> = w.unsaved().into_iter().map(|one| (one.scope, one.slot, one.own)).collect();
        assert_eq!(unsaved, [(Scope::Print, 0, None), (Scope::Filament, 1, None)], "makers keep theirs");
        let titles: Vec<String> = w
            .settings_lines()
            .iter()
            .filter_map(|line| if let Line::Preset { title, .. } = line { Some(title.clone()) } else { None })
            .collect();
        assert!(titles[0].starts_with("Quality · ") && titles[1].starts_with("Filament 2 · "), "{titles:?}");
        // The search looks through them only.
        w.settings.query = "wall".into();
        assert_eq!(names(&w), ["wall.loops"]);
        w.settings.query.clear();
        w.reset_all_changes();
        assert!(w.changes().is_empty() && !w.settings.changed_only);
        w.undo();
        assert_eq!(w.changes().len(), 2, "one step");
    }

    #[test]
    fn the_list_follows_what_the_user_selects_on_purpose() {
        let mut w = workspace();
        let [cube, sphere] = two_objects(&mut w);
        assert!(w.subjects().is_none() && w.print_target() == Target::Print, "just added");
        w.select_object(cube, false);
        let [whole, own] = w.subjects().unwrap();
        assert!(own.is_current && !whole.is_current && own.label == w.document().objects[0].name);
        w.edit_whole_print(true);
        assert_eq!(w.print_target(), Target::Print);
        assert!(w.subjects().unwrap()[0].is_current);
        w.select_object(sphere, false);
        assert_eq!(w.print_target(), Target::Objects(vec![sphere]), "another click, another wish");
        // Settings of a filament are those of the whole print.
        w.show_scope(Scope::Filament, 0);
        assert_eq!(w.settings_target(), Target::Filament(0));
        w.edit_whole_print(false);
        assert_eq!(w.settings_target(), Target::Objects(vec![sphere]));
        w.run(Command::Deselect);
        assert_eq!(w.settings_target(), Target::Filament(0));
    }

    #[test]
    fn overrides_can_be_given_to_other_objects() {
        let mut w = workspace();
        let [cube, sphere] = two_objects(&mut w);
        w.set_setting(&Target::Objects(vec![sphere]), "wall.order", Some("outer_inner"), None);
        w.select_object(cube, false);
        assert!(w.override_receivers().is_empty(), "nothing to give");
        w.set_setting(&w.print_target(), "wall.loops", Some("6"), None);
        assert_eq!(w.subjects().unwrap()[1].overrides, 1);
        assert_eq!(w.override_receivers(), [sphere]);
        w.copy_overrides(&[sphere]);
        let settings = &w.document().object(sphere).unwrap().settings;
        assert_eq!(settings.get(keys::WALL_LOOPS), Some(6));
        assert!(settings.contains(keys::WALL_ORDER.id), "its own stay");
        w.undo();
        assert!(!w.document().object(sphere).unwrap().settings.contains(keys::WALL_LOOPS.id));
    }

    #[test]
    fn changes_become_a_preset_after_asking_for_a_name() {
        let mut w = workspace();
        w.set_setting(&Target::Print, "wall.loops", Some("5"), None);
        assert!(!w.can_save_preset(Scope::Print, 0), "it is not of the user");
        w.show(Surface::Page(InspectorPage::SavePreset(Scope::Print, 0)));
        assert_eq!(w.name_problem(Scope::Print, " "), Some(""));
        w.save_new_preset(Scope::Print, 0, " Sturdy ", Offered::Anywhere);
        assert_eq!(
            (w.stage().page(), w.preset_name(Scope::Print, 0).as_str()),
            (&InspectorPage::Settings, "Sturdy")
        );
        assert!(w.name_problem(Scope::Print, "sturdy").is_some_and(|why| !why.is_empty()));
        // From now on one click is enough.
        w.set_setting(&Target::Print, "wall.loops", Some("6"), None);
        assert!(w.can_save_preset(Scope::Print, 0));
        w.save_preset(Scope::Print, 0, None);
        assert_eq!((w.change_count(Scope::Print, 0), w.stage().page()), (0, &InspectorPage::Settings));
    }
}
