//! Which settings the panel lists, and what each row says.

use std::sync::Arc;

use rslicer_config::{DynamicConfig, Lookup, OptionId, Value, keys};
use rslicer_model::{ObjectId, PartId};
use rslicer_presets::Choice;
use rslicer_ui::fuzzy;

use super::catalogue::{self, Catalogue, Level, Scope, Setting, Variant};
use super::guide;
use super::project::Project;

/// Whose settings are being edited.
#[derive(Clone, PartialEq, Eq, Debug, Hash)]
pub enum Target {
    Print,
    Filament(usize),
    Printer,
    Objects(Vec<ObjectId>),
    Part(PartId),
    /// A height range of an object, by position.
    Range(ObjectId, usize),
}

impl Target {
    pub fn scope(&self) -> Scope {
        match self {
            Self::Filament(_) => Scope::Filament,
            Self::Printer => Scope::Printer,
            Self::Print | Self::Objects(_) | Self::Part(_) | Self::Range(..) => Scope::Print,
        }
    }

    pub fn slot(&self) -> usize {
        if let Self::Filament(slot) = self { *slot } else { 0 }
    }

    /// Overrides of objects are listed per object rather than against a preset.
    pub fn is_override(&self) -> bool {
        matches!(self, Self::Objects(_) | Self::Part(_) | Self::Range(..))
    }
}

/// What a row shows.
#[derive(Clone, PartialEq, Debug)]
pub struct Row {
    pub value: String,
    /// What *Revert* restores: the preset's value, or for objects the print's.
    pub base: String,
    pub changed: bool,
    /// The selected objects disagree.
    pub mixed: bool,
    /// Another nozzle has another value.
    pub varies: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Line {
    /// Page or group title, with its depth (0 or 1) and how many of its settings are changed.
    Heading { title: String, depth: usize, changed: usize },
    /// Index into [`Catalogue::settings`]; `level` is set if the setting is hidden at the current level.
    Setting { index: usize, level: Option<Level> },
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Filter {
    pub query: String,
    pub level: Level,
    pub changed_only: bool,
}

/// Reads settings of a target.
pub struct Editor<'a> {
    pub project: &'a Project,
    /// The nozzle variant to show where a preset has values for several.
    pub variant: Variant,
    pub catalogue: &'static Catalogue,
}

impl<'a> Editor<'a> {
    fn choice(&self, target: &Target) -> Option<&'a Choice> {
        let presets = &self.project.presets;
        match target.scope() {
            Scope::Print => Some(&presets.process),
            Scope::Filament => presets.filaments.get(target.slot()),
            Scope::Printer => Some(&presets.printer),
        }
    }

    /// The configs in which the target keeps its own values.
    fn own(&self, target: &Target) -> Vec<&'a DynamicConfig> {
        let document = &self.project.document;
        match target {
            Target::Objects(ids) => {
                ids.iter().filter_map(|id| Some(&document.object(*id)?.settings)).collect()
            }
            Target::Part(id) => document.part(*id).map(|(_, p)| &p.settings).into_iter().collect(),
            Target::Range(id, index) => {
                let range = document.object(*id).and_then(|object| object.height_ranges.get(*index));
                range.map(|range| &range.settings).into_iter().collect()
            }
            _ => self.choice(target).map(|c| &c.edits).into_iter().collect(),
        }
    }

    /// What reverting would restore.
    fn base(&self, target: &Target, id: OptionId) -> &'a Value {
        let choice = self.choice(target);
        let saved = || choice.and_then(|c| c.preset.config.value(id));
        let value = match target {
            Target::Objects(_) => choice.and_then(|c| c.value(id)),
            Target::Part(part) => {
                let object = self.project.document.part(*part).and_then(|(o, _)| o.settings.value(id));
                object.or_else(|| choice.and_then(|c| c.value(id)))
            }
            Target::Range(object, _) => {
                let object = self.project.document.object(*object).and_then(|o| o.settings.value(id));
                object.or_else(|| choice.and_then(|c| c.value(id)))
            }
            _ => saved(),
        };
        value.unwrap_or_else(|| id.default_value())
    }

    /// The value in force for the target; for several objects that of the first.
    pub fn value(&self, target: &Target, id: OptionId) -> &'a Value {
        let own = self.own(target).first().and_then(|config| config.value(id));
        own.unwrap_or_else(|| self.base(target, id))
    }

    pub fn row(&self, target: &Target, setting: &Setting) -> Row {
        let (id, def) = (setting.id, setting.def());
        let base = self.base(target, id);
        let own = self.own(target);
        let mut values = own.iter().map(|config| config.value(id));
        let first = values.next().flatten();
        let mixed = values.any(|v| match (v, first) {
            (Some(a), Some(b)) => !a.is_close(b),
            (a, b) => a.is_some() != b.is_some(),
        });
        let any = own.iter().any(|config| config.value(id).is_some());
        let value = first.unwrap_or(base);
        let read = |value| catalogue::read(def, value, self.variant);
        // With another nozzle on show, a change to the other one is no news here.
        let changed = any && (target.is_override() || mixed || read(value) != read(base));
        Row { value: read(value), base: read(base), changed, mixed, varies: catalogue::varies(def, value) }
    }

    /// Settings with a value of the target's own.
    pub fn changed(&self, target: &Target) -> Vec<usize> {
        let ids = self.own(target).into_iter().flat_map(DynamicConfig::ids);
        let mut result: Vec<usize> = ids.filter_map(|id| self.catalogue.index_of(id)).collect();
        result.sort_unstable();
        result.dedup();
        result
    }

    /// The nozzle variants for which the presets of the target have values, with names. Empty if there is just one.
    pub fn variants(&self, target: &Target) -> Vec<(Variant, String)> {
        let (ids, names) = match target.scope() {
            Scope::Print => (Some(keys::PRINT_EXTRUDER_ID), keys::PRINT_EXTRUDER_VARIANT),
            Scope::Filament => (None, keys::FILAMENT_EXTRUDER_VARIANT),
            Scope::Printer => (Some(keys::PRINTER_EXTRUDER_ID), keys::PRINTER_EXTRUDER_VARIANT),
        };
        let presets = &self.project.presets;
        let Some(choice) = self.choice(target) else { return Vec::new() };
        let names = choice.get(names).unwrap_or_default();
        let ids = ids.and_then(|key| choice.get(key)).unwrap_or_default();
        let nozzles = presets.nozzle_count();
        if names.len() < 2 {
            return Vec::new();
        }
        let name = |(index, name): (usize, &Arc<str>)| {
            let extruder = ids.get(index).map_or(0, |id| usize::try_from(*id - 1).unwrap_or(0));
            let kind = name.trim_start_matches("Direct Drive ").trim_start_matches("Bowden ");
            let text = match nozzles {
                2.. if !ids.is_empty() => format!("Nozzle {}, {}", extruder + 1, kind.to_lowercase()),
                _ => kind.to_owned(),
            };
            (Variant { index, extruder }, text)
        };
        names.iter().enumerate().map(name).collect()
    }

    /// Whether the nozzle variants differ in anything the panel lists for the target.
    pub fn any_varies(&self, target: &Target) -> bool {
        let settings = self.catalogue.settings.iter().filter(|s| s.scope == target.scope());
        settings.into_iter().any(|s| catalogue::varies(s.def(), self.value(target, s.id)))
    }

    /// The panel's lines, in order.
    pub fn list(&self, target: &Target, filter: &Filter) -> Vec<Line> {
        let changed = self.changed(target);
        let offered = |i: usize| {
            let s = &self.catalogue.settings[i];
            s.scope == target.scope()
                && (!target.is_override() || s.per_object)
                && (!filter.changed_only || changed.binary_search(&i).is_ok())
        };
        let query = filter.query.trim();
        if !query.is_empty() {
            return self
                .search(query)
                .into_iter()
                .filter(|(i, _)| offered(*i))
                .take(60)
                .map(|(index, _)| Line::Setting { index, level: self.hidden(index, filter.level) })
                .collect();
        }
        let mut lines = Vec::new();
        if filter.level == Level::Essentials && !filter.changed_only {
            let mut group = "";
            for essential in guide::essentials(target.scope()) {
                let Some(index) = self.catalogue.index(essential.key).filter(|&i| offered(i)) else {
                    continue;
                };
                if group != essential.group {
                    group = essential.group;
                    lines.push(Line::Heading { title: group.into(), depth: 1, changed: 0 });
                }
                lines.push(Line::Setting { index, level: None });
            }
            return lines;
        }
        for page in self.catalogue.pages.iter().filter(|p| p.scope == target.scope()) {
            let page_at = lines.len();
            for group in &page.groups {
                let shown: Vec<usize> = group
                    .settings
                    .iter()
                    .copied()
                    .filter(|&i| offered(i))
                    .filter(|&i| filter.changed_only || self.hidden(i, filter.level).is_none())
                    .collect();
                if shown.is_empty() {
                    continue;
                }
                if lines.len() == page_at {
                    let count = changed.iter().filter(|&&i| {
                        std::ptr::eq(&self.catalogue.pages[self.catalogue.settings[i].place.0], page)
                    });
                    lines.push(Line::Heading { title: page.title.into(), depth: 0, changed: count.count() });
                }
                let count = shown.iter().filter(|i| changed.binary_search(i).is_ok()).count();
                lines.push(Line::Heading { title: group.title.into(), depth: 1, changed: count });
                lines.extend(shown.into_iter().map(|index| Line::Setting { index, level: None }));
            }
        }
        lines
    }

    /// The setting's level if a panel at `level` would not list it.
    fn hidden(&self, index: usize, level: Level) -> Option<Level> {
        let setting = &self.catalogue.settings[index];
        let hidden = match level {
            Level::Essentials => guide::essentials(setting.scope).iter().all(|e| e.key != setting.key),
            level => setting.level > level,
        };
        hidden.then_some(setting.level.max(Level::Standard))
    }

    /// Settings that match, best first. Knows labels, keys, explanations and everyday words.
    pub fn search(&self, query: &str) -> Vec<(usize, i32)> {
        let words = query.to_lowercase();
        // The order in which the guide lists settings is their order of usefulness.
        let everyday: Vec<(&str, i32)> = guide::EVERYDAY
            .iter()
            .filter(|(phrases, _)| {
                words
                    .split_whitespace()
                    .all(|w| w.len() > 2 && phrases.split_whitespace().any(|p| p.starts_with(w)))
            })
            .flat_map(|(_, keys)| keys.iter().enumerate().map(|(i, key)| (*key, 990 - 10 * i as i32)))
            .collect();
        let mut found: Vec<(usize, i32)> = self
            .catalogue
            .settings
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                let named = fuzzy::score_with(query, &s.title, s.key);
                let known = everyday.iter().find(|(key, _)| *key == s.key).map(|(_, score)| *score);
                let told = (words.len() > 3 && s.tip.to_lowercase().contains(&words)).then_some(1);
                let useful = if guide::plain(s.key).is_some() { 25 } else { 20 - 10 * s.level as i32 };
                named.max(known).max(told).map(|score| (i, score + useful))
            })
            .collect();
        found.sort_by_key(|&(i, score)| (std::cmp::Reverse(score), i));
        found
    }
}

/// Applies `value` to every member of the target; `None` reverts. Returns whether the value could be used.
pub fn write(
    project: &mut Project,
    target: &Target,
    id: OptionId,
    value: Option<&str>,
    variant: Variant,
) -> bool {
    let editor = Editor { project, variant, catalogue: catalogue::catalogue() };
    let value = match value {
        Some(text) => match catalogue::write(id.def(), editor.value(target, id), variant, text) {
            Some(value) => Some(value),
            None => return false,
        },
        None => None,
    };
    let apply = |config: &mut DynamicConfig| match &value {
        Some(value) => config.set_value(id, value.clone()).is_ok(),
        None => {
            config.remove(id);
            true
        }
    };
    let presets = &mut project.presets;
    let choice = match target {
        Target::Objects(ids) => {
            let mut done = true;
            for object in ids {
                done &= project.document.object_mut(*object).is_none_or(|o| apply(&mut o.settings));
            }
            return done;
        }
        Target::Part(id) => return project.document.part_mut(*id).is_none_or(|p| apply(&mut p.settings)),
        Target::Range(object, index) => {
            let Some(object) = project.document.object_mut(*object) else { return true };
            if id == keys::LAYER_HEIGHT.id {
                // A curve that was drawn would hide the change.
                object.layer_heights = Default::default();
            }
            return object.height_ranges.get_mut(*index).is_none_or(|range| apply(&mut range.settings));
        }
        Target::Print => &mut presets.process,
        Target::Printer => &mut presets.printer,
        Target::Filament(slot) => match presets.filaments.get_mut(*slot) {
            Some(choice) => choice,
            None => return false,
        },
    };
    match value {
        Some(value) => choice.set(id, value).is_ok(),
        None => {
            choice.revert(id);
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::project::tests::project;

    struct Fixture(Project);

    impl Fixture {
        fn new() -> Self {
            Self(project())
        }

        fn editor(&self) -> Editor<'_> {
            Editor { project: &self.0, variant: Variant::default(), catalogue: catalogue::catalogue() }
        }

        fn write(&mut self, target: &Target, key: &str, value: Option<&str>) {
            let id = OptionId::from_key(key).unwrap();
            assert!(write(&mut self.0, target, id, value, Variant::default()));
        }

        fn row(&self, target: &Target, key: &str) -> Row {
            self.editor().row(target, catalogue::catalogue().get(key).unwrap())
        }

        fn keys(&self, target: &Target, filter: &Filter) -> Vec<&'static str> {
            let lines = self.editor().list(target, filter);
            let settings = lines.iter().filter_map(|l| match l {
                Line::Setting { index, .. } => Some(catalogue::catalogue().settings[*index].key),
                Line::Heading { .. } => None,
            });
            settings.collect()
        }
    }

    #[test]
    fn changes_are_measured_against_the_preset() {
        let mut f = Fixture::new();
        let row = f.row(&Target::Print, "wall_loops");
        assert!(!row.changed && row.value == row.base);
        f.write(&Target::Print, "layer_height", Some("0.24"));
        let row = f.row(&Target::Print, "layer_height");
        assert_eq!((row.value.as_str(), row.base.as_str(), row.changed), ("0.24", "0.2", true));
        f.write(&Target::Print, "layer_height", Some("0.20"));
        assert!(!f.row(&Target::Print, "layer_height").changed, "the same value is no change");
        f.write(&Target::Print, "layer_height", None);
        assert!(!f.0.presets.process.is_modified());
    }

    #[test]
    fn objects_override_the_print() {
        let mut f = Fixture::new();
        let target = Target::Objects(vec![f.0.document.objects[0].id]);
        f.write(&Target::Print, "wall_loops", Some("3"));
        assert_eq!(f.row(&target, "wall_loops").value, "3");
        f.write(&target, "wall_loops", Some("6"));
        let row = f.row(&target, "wall_loops");
        assert_eq!((row.value.as_str(), row.base.as_str(), row.changed), ("6", "3", true));
        assert_eq!(f.keys(&target, &Filter { changed_only: true, ..Filter::default() }), ["wall_loops"]);
        assert!(!f.keys(&target, &Filter::default()).contains(&"print_sequence"));
    }

    #[test]
    fn everyday_words_find_settings() {
        let f = Fixture::new();
        let first = |query: &str| {
            let (index, _) = f.editor().search(query)[0];
            catalogue::catalogue().settings[index].key
        };
        assert_eq!(first("stringing"), "retraction_length");
        assert_eq!(first("stronger"), "wall_loops");
        assert_eq!(first("layer height"), "layer_height");
        assert_eq!(first("wall_loops"), "wall_loops");
    }

    #[test]
    fn levels_nest_and_search_looks_everywhere() {
        let f = Fixture::new();
        let count = |level| f.keys(&Target::Print, &Filter { level, ..Filter::default() }).len();
        assert_eq!(count(Level::Essentials), guide::essentials(Scope::Print).len());
        assert!(count(Level::Standard) < count(Level::Advanced));
        assert!(count(Level::Advanced) < count(Level::Expert));
        let lines =
            f.editor().list(&Target::Print, &Filter { query: "elephant foot".into(), ..Filter::default() });
        assert!(matches!(lines[0], Line::Setting { level: Some(Level::Advanced), .. }));
    }
}
