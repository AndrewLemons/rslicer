//! Which settings the panel lists, and what each row says.

use rslicer_config::variants::is_filament_override;
use rslicer_config::{DynamicConfig, Lookup, OptionId, Value, keys};
use rslicer_model::{Document, ObjectId, PartId, Setup};
use rslicer_ui::fuzzy;

use super::catalogue::{self, Catalogue, Level, Scope, Setting, Variant};
use super::guide;
use super::resolved::Resolved;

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
    pub document: &'a Document,
    pub presets: &'a Resolved,
    /// The nozzle to show where a preset has values for several, counted from zero.
    pub tool: usize,
    pub catalogue: &'static Catalogue,
}

impl<'a> Editor<'a> {
    /// Settings of the preset behind the target, with its changes.
    fn settings(&self, target: &Target) -> Option<&'a DynamicConfig> {
        Some(&self.presets.part(target.scope(), target.slot())?.settings)
    }

    pub fn variant(&self, target: &Target) -> Variant {
        self.presets.variant(target.scope(), target.slot(), self.tool)
    }

    /// The configs in which the target keeps its own values.
    fn own(&self, target: &Target) -> Vec<&'a DynamicConfig> {
        let document = self.document;
        match target {
            Target::Objects(ids) => {
                ids.iter().filter_map(|id| Some(&document.object(*id)?.settings)).collect()
            }
            Target::Part(id) => document.part(*id).map(|(_, p)| &p.settings).into_iter().collect(),
            Target::Range(id, index) => {
                let range = document.object(*id).and_then(|object| object.height_ranges.get(*index));
                range.map(|range| &range.settings).into_iter().collect()
            }
            _ => document.setup.as_ref().and_then(|setup| edits(setup, target)).into_iter().collect(),
        }
    }

    /// What reverting would restore.
    pub(super) fn base(&self, target: &Target, id: OptionId) -> &'a Value {
        let print = || self.settings(target)?.value(id);
        let value = match target {
            Target::Objects(_) => print(),
            Target::Part(part) => {
                let object = self.document.part(*part).and_then(|(o, _)| o.settings.value(id));
                object.or_else(print)
            }
            Target::Range(object, _) => {
                let object = self.document.object(*object).and_then(|o| o.settings.value(id));
                object.or_else(print)
            }
            _ => self.presets.saved(target.scope(), target.slot()).and_then(|saved| saved.value(id)),
        };
        value.unwrap_or_else(|| id.default_value())
    }

    /// The value in force for the target; for several objects that of the first.
    pub fn value(&self, target: &Target, id: OptionId) -> &'a Value {
        let own = match target.is_override() {
            true => self.own(target).first().and_then(|config| config.value(id)),
            false => self.settings(target).and_then(|settings| settings.value(id)),
        };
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
        let value = self.value(target, id);
        let variant = self.variant(target);
        let read = |value| catalogue::read(def, value, variant);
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

    /// The names of the nozzles that the presets of the target can have different values for. Empty if there is just one.
    pub fn tools(&self, target: &Target) -> Vec<String> {
        let count = if target.scope() == Scope::Filament { 1 } else { self.presets.tool_count() };
        if count < 2 { Vec::new() } else { (1..=count).map(|tool| format!("Nozzle {tool}")).collect() }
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
                let Some(index) =
                    self.catalogue.index_in(target.scope(), essential.name).filter(|&i| offered(i))
                else {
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
            Level::Essentials => guide::essentials(setting.scope).iter().all(|e| e.name != setting.name),
            level => setting.level > level,
        };
        hidden.then_some(setting.level.max(Level::Standard))
    }

    /// Settings that match, best first. Knows labels, names, what OrcaSlicer calls them, explanations and everyday words.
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
                let named = fuzzy::score_with(
                    query,
                    &s.title,
                    &format!("{} {}", s.name, s.id.orca_name().unwrap_or_default()),
                );
                let known = everyday.iter().find(|(name, _)| *name == s.name).map(|(_, score)| *score);
                let told = (words.len() > 3 && s.tip.to_lowercase().contains(&words)).then_some(1);
                let useful = if guide::plain(s.name).is_some() { 25 } else { 20 - 10 * s.level as i32 };
                // What a filament replaces of the printer has the same name, and is seldom what somebody means.
                let useful = if OptionId::from_name(s.name) == Some(s.id) { useful } else { useful - 5 };
                named.max(known).max(told).map(|score| (i, score + useful))
            })
            .collect();
        found.sort_by_key(|&(i, score)| (std::cmp::Reverse(score), i));
        found
    }
}

/// The changes to the preset of a target.
pub fn edits<'a>(setup: &'a Setup, target: &Target) -> Option<&'a DynamicConfig> {
    match target.scope() {
        Scope::Print => Some(&setup.process.edits),
        Scope::Printer => Some(&setup.printer.edits),
        Scope::Filament => setup.filaments.get(target.slot()).map(|filament| &filament.edits),
    }
}

pub fn edits_mut<'a>(setup: &'a mut Setup, target: &Target) -> Option<&'a mut DynamicConfig> {
    match target.scope() {
        Scope::Print => Some(&mut setup.process.edits),
        Scope::Printer => Some(&mut setup.printer.edits),
        Scope::Filament => setup.filaments.get_mut(target.slot()).map(|filament| &mut filament.edits),
    }
}

/// Applies `value` to every member of the target; `None` reverts. Returns whether the value could be used.
pub fn write(
    document: &mut Document,
    presets: &Resolved,
    target: &Target,
    id: OptionId,
    value: Option<&str>,
    tool: usize,
) -> bool {
    let editor = Editor { document, presets, tool, catalogue: catalogue::catalogue() };
    let value = match value {
        Some(text) => {
            match catalogue::write(id.def(), editor.value(target, id), editor.variant(target), text) {
                Some(value) => Some(value),
                None => return false,
            }
        }
        None => None,
    };
    put(document, presets, target, id, value)
}

/// Gives every member of the target a whole value, of all nozzles; `None` reverts.
pub(super) fn put(
    document: &mut Document,
    presets: &Resolved,
    target: &Target,
    id: OptionId,
    value: Option<Value>,
) -> bool {
    let apply = |config: &mut DynamicConfig, value: &Option<Value>| match value {
        Some(value) => config.set_value(id, value.clone()).is_ok(),
        None => {
            config.remove(id);
            true
        }
    };
    match target {
        Target::Objects(ids) => {
            let mut done = true;
            for object in ids {
                done &= document.object_mut(*object).is_none_or(|o| apply(&mut o.settings, &value));
            }
            done
        }
        Target::Part(id) => document.part_mut(*id).is_none_or(|p| apply(&mut p.settings, &value)),
        Target::Range(object, index) => {
            let Some(object) = document.object_mut(*object) else { return true };
            if id == keys::LAYER_HEIGHT.id {
                // A curve that was drawn would hide the change.
                object.layer_heights = Default::default();
            }
            object.height_ranges.get_mut(*index).is_none_or(|range| apply(&mut range.settings, &value))
        }
        Target::Print | Target::Printer | Target::Filament(_) => {
            let saved = presets.saved(target.scope(), target.slot()).and_then(|saved| saved.value(id));
            let value = value.and_then(|value| change_of(id, value, saved));
            let Some(setup) = &mut document.setup else { return false };
            let setup = setup.edit();
            // Or it would win.
            setup.project.remove(id);
            edits_mut(setup, target).is_some_and(|edits| apply(edits, &value))
        }
    }
}

/// What to note down so that the value of a preset becomes another one. `None` if it is that already.
fn change_of(id: OptionId, new: Value, saved: Option<&Value>) -> Option<Value> {
    if saved.is_some_and(|saved| saved.is_close(&new)) {
        return None;
    }
    let len = new.list_len().unwrap_or(0);
    if len < 2 || id.def().per.is_none() {
        return Some(new);
    }
    let first = new.select([0]);
    if (1..len).all(|i| new.select([i]).is_close(&first)) {
        return Some(first);
    }
    // There, nothing is a value too: to leave it to the printer. Most others cannot say that a nozzle stays as it is.
    if is_filament_override(id) || !id.def().nullable {
        return Some(new);
    }
    let is_as_saved = |i: usize| saved.is_some_and(|saved| saved.select([i]).is_close(&new.select([i])));
    Some(new.with_nil(is_as_saved))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::state::project::tests::{project, resolved};

    struct Fixture(Document, Arc<Resolved>);

    impl Fixture {
        fn new() -> Self {
            let document = project();
            let presets = resolved(&document);
            Self(document, presets)
        }

        fn editor(&self) -> Editor<'_> {
            Editor { document: &self.0, presets: &self.1, tool: 0, catalogue: catalogue::catalogue() }
        }

        fn write(&mut self, target: &Target, name: &str, value: Option<&str>) {
            let id = OptionId::from_name_in(target.scope().kind(), name).unwrap();
            assert!(write(&mut self.0, &self.1, target, id, value, 0));
            self.1 = resolved(&self.0);
        }

        fn row(&self, target: &Target, name: &str) -> Row {
            let catalogue = catalogue::catalogue();
            let index = catalogue.index_in(target.scope(), name).unwrap();
            self.editor().row(target, &catalogue.settings[index])
        }

        fn keys(&self, target: &Target, filter: &Filter) -> Vec<&'static str> {
            let lines = self.editor().list(target, filter);
            let settings = lines.iter().filter_map(|l| match l {
                Line::Setting { index, .. } => Some(catalogue::catalogue().settings[*index].name),
                Line::Heading { .. } => None,
            });
            settings.collect()
        }
    }

    #[test]
    fn changes_are_measured_against_the_preset() {
        let mut f = Fixture::new();
        let row = f.row(&Target::Print, "wall.loops");
        assert!(!row.changed && row.value == row.base);
        f.write(&Target::Print, "layer.height", Some("0.24"));
        let row = f.row(&Target::Print, "layer.height");
        assert_eq!((row.value.as_str(), row.base.as_str(), row.changed), ("0.24", "0.2", true));
        f.write(&Target::Print, "layer.height", Some("0.20"));
        assert!(!f.row(&Target::Print, "layer.height").changed, "the same value is no change");
        f.write(&Target::Print, "layer.height", None);
        assert!(f.0.setup.as_ref().unwrap().process.edits.is_empty());
    }

    #[test]
    fn objects_override_the_print() {
        let mut f = Fixture::new();
        let target = Target::Objects(vec![f.0.objects[0].id]);
        f.write(&Target::Print, "wall.loops", Some("3"));
        assert_eq!(f.row(&target, "wall.loops").value, "3");
        f.write(&target, "wall.loops", Some("6"));
        let row = f.row(&target, "wall.loops");
        assert_eq!((row.value.as_str(), row.base.as_str(), row.changed), ("6", "3", true));
        assert_eq!(f.keys(&target, &Filter { changed_only: true, ..Filter::default() }), ["wall.loops"]);
        assert!(!f.keys(&target, &Filter::default()).contains(&"sequence.mode"));
    }

    #[test]
    fn everyday_words_find_settings() {
        let f = Fixture::new();
        let first = |query: &str| {
            let (index, _) = f.editor().search(query)[0];
            catalogue::catalogue().settings[index].name
        };
        assert_eq!(first("stringing"), "retraction.length");
        assert_eq!(first("stronger"), "wall.loops");
        assert_eq!(first("layer height"), "layer.height");
        assert_eq!(first("wall.loops"), "wall.loops");
        assert_eq!(first("wall_loops"), "wall.loops", "what OrcaSlicer calls it");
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
