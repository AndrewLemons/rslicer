//! Turning text from files into configs: migration, tolerance for foreign values, and a report of what was lost.

use std::borrow::Cow;

use crate::dynamic::{DynamicConfig, Lookup};
use crate::enums::{SupportStyle, ThumbnailFormat};
use crate::legacy::{Migrated, migrate, migrate_key};
use crate::names::{clean_name, clean_value, is_clean};
use crate::option::{Kind, OptionDef, OptionId};
use crate::text::{self, NIL};
use crate::thumbnails::{format_thumbnails, parse_thumbnails};
use crate::value::{List, Value};
use crate::{keys, variants};

/// Unknown options that are listed. A damaged or hostile file can have any number.
const MAX_UNKNOWN: usize = 1000;

/// What could not be taken over from a file as written.
///
/// Loading never fails because of a single setting: files come from other versions and other slicers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LoadReport {
    /// Keys that are neither options nor known leftovers of older versions.
    pub unknown: Vec<String>,
    /// Values replaced by something close, for example a pattern added in a newer version by the default pattern.
    pub substituted: Vec<Problem>,
    /// Values that made no sense; the options were left unset.
    pub invalid: Vec<Problem>,
}

/// A setting and the beginning of its text in the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub id: OptionId,
    pub text: String,
}

impl LoadReport {
    pub fn is_clean(&self) -> bool {
        self.unknown.is_empty() && self.substituted.is_empty() && self.invalid.is_empty()
    }

    fn unknown(&mut self, key: &str) {
        let key = &*clean_name(key);
        if self.unknown.len() < MAX_UNKNOWN && !self.unknown.iter().any(|k| k == key) {
            self.unknown.push(key.to_owned());
        }
    }
}

/// Builds a [`DynamicConfig`] from keys and texts, then settles what depends on several of them.
#[derive(Default)]
pub struct Loader {
    config: DynamicConfig,
    report: LoadReport,
    is_project: bool,
    hybrid_support: bool,
    infill_first: bool,
    outer_wall_first: bool,
}

impl Loader {
    pub fn new() -> Self {
        Self::default()
    }

    /// For the settings of a project, which record how they differ from the system presets.
    pub fn for_project() -> Self {
        Self { is_project: true, ..Self::default() }
    }

    /// Adds a setting in its one-line text form.
    pub fn add(&mut self, key: &str, text: &str) {
        self.note_split_options(key, text);
        let Some((id, text)) = self.resolve(key, text) else { return };
        let value = text::parse_orca(id.def(), &text);
        self.store(id, value, || text.into_owned());
    }

    /// Adds a setting whose elements are already separated.
    pub fn add_list(&mut self, key: &str, items: &[Cow<'_, str>]) {
        let id = migrate_key(key);
        match id.map(|id| (id, id.def())) {
            // Strings may contain any separator, so they must not take the detour over one line of text.
            Some((id, def)) if def.is_list && matches!(def.kind, Kind::String) => {
                let items = items.iter().map(|item| match migrate(key, item) {
                    Migrated::Current(_, text) => text.as_ref().into(),
                    Migrated::Dropped | Migrated::Unknown => item.as_ref().into(),
                });
                self.insert(id, text::parse_orca_items(def, items));
            }
            Some((_, def)) if matches!(def.kind, Kind::Points) => self.add(key, &items.join("#")),
            _ => self.add(key, &items.join(",")),
        }
    }

    /// Migrates a setting and looks up its option.
    fn resolve<'a>(&mut self, key: &str, text: &'a str) -> Option<(OptionId, Cow<'a, str>)> {
        match migrate(key, text) {
            Migrated::Current(id, text) => Some((id, text)),
            Migrated::Dropped => None,
            Migrated::Unknown => {
                let id = OptionId::all().find(|id| id.def().aliases.contains(&key));
                if id.is_none() {
                    self.report.unknown(key);
                }
                Some((id?, text.into()))
            }
        }
    }

    fn store(&mut self, id: OptionId, value: Option<Value>, text: impl FnOnce() -> String) {
        if let Some(value) = value {
            self.insert(id, value);
            return;
        }
        let text = text();
        let value = substitute(id, &text);
        // A message can do without the rest.
        let problem = Problem { id, text: if is_clean(&text) { text } else { clean_name(&text) } };
        match value {
            Some(value) => {
                self.config.insert(id, value);
                self.report.substituted.push(problem);
            }
            None => self.report.invalid.push(problem),
        }
    }

    fn insert(&mut self, id: OptionId, mut value: Value) {
        clean_value(id, &mut value);
        self.config.insert(id, value);
    }

    /// Remembers values that stood for two of today's options.
    fn note_split_options(&mut self, key: &str, text: &str) {
        match key {
            "support_type" => self.hybrid_support = text == "hybrid(auto)",
            "wall_infill_order" => {
                self.infill_first = text.starts_with("infill/");
                self.outer_wall_first =
                    !matches!(text, "inner wall/outer wall/infill" | "infill/inner wall/outer wall");
            }
            _ => {}
        }
    }

    /// Settles what depends on several options and returns the result. How to reach a printer is left out: files travel, and
    /// neither should the user's passwords travel with them nor should a stranger's file choose where prints go.
    ///
    /// Orca: PrintConfig.cpp::handle_legacy_composite, Config.cpp::ConfigBase::load_from_json
    pub fn finish(mut self) -> (DynamicConfig, LoadReport) {
        if self.hybrid_support {
            self.config.set(keys::SUPPORT_STYLE, SupportStyle::TreeHybrid);
        }
        if self.infill_first {
            self.config.set(keys::WALL_INFILL_FIRST, true);
        }
        self.config.retain(|id, _| !id.is_connection());
        self.update_differences();
        self.normalize_thumbnails();
        variants::normalize_filament_values_to_variants(&mut self.config);
        self.config.shrink();
        (self.config, self.report)
    }

    /// Keeps `different_settings_to_system` in step with migrated keys. Its entries are lists of Orca's names: the first for
    /// the process preset, the last for the printer, one per filament in between.
    fn update_differences(&mut self) {
        let mut entries: Vec<Vec<String>> = self
            .config
            .get(keys::BOOKKEEPING_CHANGED_SETTINGS)
            .map(|list| {
                let split =
                    |entry: &str| entry.split(';').map(|k| k.trim_matches(['"', ' ']).to_owned()).collect();
                list.iter().map(|entry| split(entry)).collect()
            })
            .unwrap_or_default();
        for keys in &mut entries {
            let mut seen = Vec::<String>::with_capacity(keys.len());
            for key in keys.iter().filter(|k| !k.is_empty()).filter_map(|k| current_name(k)) {
                if !seen.iter().any(|k| *k == key) {
                    seen.push(key.into_owned());
                }
            }
            *keys = seen;
        }
        if self.is_project && (self.hybrid_support || self.infill_first) {
            if entries.is_empty() {
                let filaments =
                    self.config.get(keys::BOOKKEEPING_FILAMENT_PRESETS).map_or(0, |ids| ids.len());
                entries.resize(filaments + 2, Vec::new());
            }
            if !self.outer_wall_first {
                let order = keys::WALL_ORDER.id.orca_name();
                entries.iter_mut().for_each(|keys| keys.retain(|k| Some(k.as_str()) != order));
            }
            let hybrid = [keys::SUPPORT_TYPE.id, keys::SUPPORT_STYLE.id].map(|id| (self.hybrid_support, id));
            for (is_new, id) in hybrid.into_iter().chain([(self.infill_first, keys::WALL_INFILL_FIRST.id)]) {
                let Some(name) = id.orca_name().filter(|_| is_new) else { continue };
                if !entries[0].iter().any(|k| k == name) {
                    entries[0].push(name.to_owned());
                }
            }
        }
        if !entries.is_empty() {
            let entries = entries.iter().map(|keys| keys.join(";").into()).collect::<List<_>>();
            self.config.set(keys::BOOKKEEPING_CHANGED_SETTINGS, entries);
        }
    }

    /// Merges `thumbnails_format` into the entries of `thumbnails`.
    fn normalize_thumbnails(&mut self) {
        let Some(list) = self.config.get(keys::OUTPUT_THUMBNAILS) else { return };
        let format = self.config.get(keys::OUTPUT_THUMBNAIL_FORMAT).unwrap_or(ThumbnailFormat::Png);
        match parse_thumbnails(&list, format) {
            Ok(items) if items.is_empty() => {}
            Ok(items) => self.config.set(keys::OUTPUT_THUMBNAILS, format_thumbnails(&items).into()),
            Err(error) => {
                tracing::warn!(%error, "ignoring the thumbnails of a config");
                self.config.remove(keys::OUTPUT_THUMBNAILS);
                self.report.invalid.push(Problem { id: keys::OUTPUT_THUMBNAILS.id, text: clean_name(&list) });
            }
        }
    }
}

/// What Orca calls the option today that a key stands for, or the key itself if it is not known. `None` for options that are
/// gone.
fn current_name(key: &str) -> Option<Cow<'_, str>> {
    match migrate(key, "") {
        Migrated::Current(id, _) => id.orca_name().map(Cow::Borrowed),
        Migrated::Dropped => None,
        Migrated::Unknown => Some(key.into()),
    }
}

/// Finds a value for text that a newer version or another slicer wrote: options turn from booleans into enumerations,
/// and enumerations gain names.
///
/// Orca: Config.cpp::ConfigBase::set_deserialize_raw
fn substitute(id: OptionId, text: &str) -> Option<Value> {
    let def: &OptionDef = id.def();
    let on = |text: &str| ["enabled", "on"].iter().any(|t| text.trim().eq_ignore_ascii_case(t));
    let is_word = |text: &str| text.trim().starts_with(|c: char| c.is_ascii_alphabetic());
    match (def.kind, def.is_list) {
        (Kind::Enum(_), _) => Some(id.default_value().clone()),
        (Kind::Bool, false) => Some(Value::Bool(on(text))),
        (Kind::Bool, true) => {
            let default = matches!(id.default_value(), Value::Bools(l) if l.first() == Some(&Some(true)));
            let item = |item: &str| match item.trim() {
                "1" => Some(Some(true)),
                "0" => Some(Some(false)),
                NIL if def.nullable => Some(None),
                word if is_word(word) && word != NIL => Some(Some(on(word) || default)),
                _ => None,
            };
            text.split(',').map(item).collect::<Option<Vec<_>>>().map(|v| Value::Bools(v.into()))
        }
        _ => None,
    }
}
