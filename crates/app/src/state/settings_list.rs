//! Which settings the panel lists, and what each row says.

use rslicer_ui::fuzzy;

use super::document::{Document, Id};
use super::guide;
use crate::engine::{Catalogue, Level, Library, Scope, Setting, Values};

/// Whose settings are being edited.
#[derive(Clone, PartialEq, Eq, Debug, Hash)]
pub enum Target {
    Print,
    Filament(usize),
    Printer,
    Objects(Vec<Id>),
    Part(Id),
}

impl Target {
    pub fn scope(&self) -> Scope {
        match self {
            Self::Filament(_) => Scope::Filament,
            Self::Printer => Scope::Printer,
            Self::Print | Self::Objects(_) | Self::Part(_) => Scope::Print,
        }
    }

    pub fn slot(&self) -> usize {
        if let Self::Filament(slot) = self { *slot } else { 0 }
    }

    /// Overrides of objects are listed per object rather than against a preset.
    pub fn is_override(&self) -> bool {
        matches!(self, Self::Objects(_) | Self::Part(_))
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

/// Reads and writes settings of a target.
pub struct Editor<'a> {
    pub document: &'a Document,
    pub library: &'a Library,
    pub catalogue: &'a Catalogue,
}

impl Editor<'_> {
    fn own<'a>(&'a self, target: &'a Target) -> Vec<&'a Values> {
        match target {
            Target::Objects(ids) => {
                ids.iter().filter_map(|id| Some(&self.document.object(*id)?.changes)).collect()
            }
            Target::Part(id) => self.document.part(*id).map(|(_, p)| &p.changes).into_iter().collect(),
            _ => vec![self.document.changes(target.scope(), target.slot())],
        }
    }

    pub fn row(&self, target: &Target, setting: &Setting) -> Row {
        let key = setting.key.as_str();
        let (scope, slot) = (target.scope(), target.slot());
        let print = || self.document.value(self.library, self.catalogue, scope, slot, key);
        let base = match target {
            Target::Objects(_) => print(),
            Target::Part(id) => {
                let object = self.document.part(*id).and_then(|(o, _)| o.changes.get(key));
                object.map_or_else(print, str::to_owned)
            }
            _ => self.document.preset_value(self.library, self.catalogue, scope, slot, key),
        };
        let own = self.own(target);
        let mut values = own.iter().map(|v| v.get(key));
        let first = values.next().flatten();
        let mixed = values.any(|v| match (v, first) {
            (Some(a), Some(b)) => !setting.same(a, b),
            (a, b) => a.is_some() != b.is_some(),
        });
        let any = own.iter().any(|v| v.contains(key));
        let changed = any && (target.is_override() || mixed || !setting.same(first.unwrap_or(&base), &base));
        Row { value: first.map_or_else(|| base.clone(), str::to_owned), base, changed, mixed }
    }

    /// Settings of the target that differ from their base.
    pub fn changed(&self, target: &Target) -> Vec<usize> {
        let mut result: Vec<usize> = self
            .own(target)
            .iter()
            .flat_map(|values| values.iter())
            .filter_map(|(key, _)| self.catalogue.index(key))
            .filter(|&i| self.row(target, &self.catalogue.settings[i]).changed)
            .collect();
        result.sort_unstable();
        result.dedup();
        result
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
                    lines.push(Line::Heading { title: page.title.clone(), depth: 0, changed: count.count() });
                }
                let count = shown.iter().filter(|i| changed.binary_search(i).is_ok()).count();
                lines.push(Line::Heading { title: group.title.clone(), depth: 1, changed: count });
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
                let named = fuzzy::score_with(query, &s.title, &s.key);
                let known = everyday.iter().find(|(key, _)| *key == s.key).map(|(_, score)| *score);
                let told = (words.len() > 3 && s.tip.to_lowercase().contains(&words)).then_some(1);
                let useful = if guide::plain(&s.key).is_some() { 25 } else { 20 - 10 * s.level as i32 };
                named.max(known).max(told).map(|score| (i, score + useful))
            })
            .collect();
        found.sort_by_key(|&(i, score)| (std::cmp::Reverse(score), i));
        found
    }
}

/// Applies `value` to every member of the target; `None` reverts.
pub fn write(document: &mut Document, target: &Target, key: &str, value: Option<&str>) {
    let apply = |values: &mut Values| match value {
        Some(value) => values.set(key, value),
        None => values.remove(key),
    };
    match target {
        Target::Objects(ids) => {
            for id in ids {
                if let Some(object) = document.object_mut(*id) {
                    apply(&mut object.changes);
                }
            }
        }
        Target::Part(id) => {
            if let Some(part) = document.part_mut(*id) {
                apply(&mut part.changes);
            }
        }
        _ => {
            if let Some(values) = document.changes_mut(target.scope(), target.slot()) {
                apply(values);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::document::tests::document;

    struct Fixture(Document, Library, Catalogue);

    impl Fixture {
        fn new() -> Self {
            Self(document(), Library::reference().unwrap(), Catalogue::reference().unwrap())
        }

        fn editor(&self) -> Editor<'_> {
            Editor { document: &self.0, library: &self.1, catalogue: &self.2 }
        }

        fn row(&self, target: &Target, key: &str) -> Row {
            self.editor().row(target, self.2.get(key).unwrap())
        }

        fn keys(&self, target: &Target, filter: &Filter) -> Vec<String> {
            let lines = self.editor().list(target, filter);
            let settings = lines.iter().filter_map(|l| match l {
                Line::Setting { index, .. } => Some(self.2.settings[*index].key.clone()),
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
        write(&mut f.0, &Target::Print, "layer_height", Some("0.24"));
        let row = f.row(&Target::Print, "layer_height");
        assert_eq!((row.value.as_str(), row.base.as_str(), row.changed), ("0.24", "0.2", true));
        write(&mut f.0, &Target::Print, "layer_height", Some("0.20"));
        assert!(!f.row(&Target::Print, "layer_height").changed, "the same value is no change");
        write(&mut f.0, &Target::Print, "layer_height", None);
        assert!(f.0.changes.is_empty());
    }

    #[test]
    fn objects_override_the_print() {
        let mut f = Fixture::new();
        let target = Target::Objects(vec![f.0.objects[0].id]);
        write(&mut f.0, &Target::Print, "wall_loops", Some("3"));
        assert_eq!(f.row(&target, "wall_loops").value, "3");
        write(&mut f.0, &target, "wall_loops", Some("6"));
        let row = f.row(&target, "wall_loops");
        assert_eq!((row.value.as_str(), row.base.as_str(), row.changed), ("6", "3", true));
        assert_eq!(f.keys(&target, &Filter { changed_only: true, ..Filter::default() }), ["wall_loops"]);
        assert!(!f.keys(&target, &Filter::default()).contains(&"print_sequence".into()));
    }

    #[test]
    fn everyday_words_find_settings() {
        let f = Fixture::new();
        let first = |query: &str| {
            let (index, _) = f.editor().search(query)[0];
            f.2.settings[index].key.clone()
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
