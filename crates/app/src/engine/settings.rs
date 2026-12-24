//! The setting catalogue: what exists, how it is edited and where it is listed.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

/// Settings that differ from something, by key, in the notation of the project files.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Values(BTreeMap<String, String>);

impl Values {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(String::as_str)
    }

    pub fn set(&mut self, key: &str, value: impl Into<String>) {
        self.0.insert(key.to_owned(), value.into());
    }

    pub fn remove(&mut self, key: &str) {
        self.0.remove(key);
    }

    pub fn contains(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Adds `other`, whose values win.
    pub fn extend(&mut self, other: &Values) {
        self.0.extend(other.0.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
}

impl<K: Into<String>, V: Into<String>> FromIterator<(K, V)> for Values {
    fn from_iter<T: IntoIterator<Item = (K, V)>>(iter: T) -> Self {
        Self(iter.into_iter().map(|(k, v)| (k.into(), v.into())).collect())
    }
}

/// Reads "0.2", "15%" or "215,220" (the first of a list).
pub fn number(value: &str) -> Option<f64> {
    value.split(',').next()?.trim().trim_end_matches('%').parse().ok()
}

pub fn is_on(value: &str) -> bool {
    value.split(',').next().is_some_and(|v| matches!(v.trim(), "1" | "true"))
}

/// Which preset a setting belongs to.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum Scope {
    Print,
    Filament,
    Printer,
}

/// How much experience a setting asks for.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default, Serialize, Deserialize)]
pub enum Level {
    #[default]
    Essentials,
    Standard,
    Advanced,
    Expert,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ValueKind {
    Bool,
    Integer,
    Number,
    Percent,
    /// A length, or a percentage of something else.
    NumberOrPercent,
    Choice,
    Text,
    /// Text over several lines, such as G-code.
    Block,
}

#[derive(Debug)]
pub struct Setting {
    pub key: String,
    /// Orca's label. May only make sense under its heading: "Length".
    pub label: String,
    /// A label that stands on its own: "Retraction length".
    pub title: String,
    pub tip: String,
    pub unit: String,
    pub kind: ValueKind,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub level: Level,
    /// Value and label.
    pub choices: Vec<(String, String)>,
    pub default: String,
    pub scope: Scope,
    /// Objects and parts may have a value of their own.
    pub per_object: bool,
    /// Indices into [`Catalogue::pages`] and its groups.
    pub place: (usize, usize),
}

impl Setting {
    /// The value as a person reads it: with its unit, or the choice's label.
    pub fn display(&self, value: &str) -> String {
        match self.kind {
            ValueKind::Bool => (if is_on(value) { "On" } else { "Off" }).to_owned(),
            ValueKind::Choice => self
                .choices
                .iter()
                .find(|(v, _)| v == value)
                .map_or_else(|| value.to_owned(), |(_, label)| label.clone()),
            ValueKind::Text if value.is_empty() => "Empty".to_owned(),
            ValueKind::Block => match value.lines().count() {
                0 => "Empty".to_owned(),
                1 => "1 line".to_owned(),
                n => format!("{n} lines"),
            },
            ValueKind::Text => value.to_owned(),
            _ => match number(value) {
                Some(v) if value.trim().ends_with('%') => format!("{}%", rslicer_ui::expr::format(v, 3)),
                Some(v) if self.unit == "%" || self.unit == "°" => {
                    format!("{}{}", rslicer_ui::expr::format(v, 3), self.unit)
                }
                Some(v) if !self.unit.is_empty() => {
                    format!("{} {}", rslicer_ui::expr::format(v, 3), self.unit)
                }
                Some(v) => rslicer_ui::expr::format(v, 3),
                None => value.to_owned(),
            },
        }
    }

    /// Whether two notations mean the same: "0.20" and "0.2".
    pub fn same(&self, a: &str, b: &str) -> bool {
        a == b
            || match self.kind {
                ValueKind::Bool => is_on(a) == is_on(b),
                ValueKind::Choice | ValueKind::Text | ValueKind::Block => false,
                _ => number(a).is_some() && number(a) == number(b) && a.contains('%') == b.contains('%'),
            }
    }
}

#[derive(Debug)]
pub struct Page {
    pub scope: Scope,
    pub title: String,
    pub groups: Vec<Group>,
}

#[derive(Debug)]
pub struct Group {
    pub title: String,
    /// Indices into [`Catalogue::settings`].
    pub settings: Vec<usize>,
}

/// Every setting there is, in the order it is listed.
#[derive(Debug)]
pub struct Catalogue {
    pub settings: Vec<Setting>,
    pub pages: Vec<Page>,
    by_key: HashMap<String, usize>,
}

/// Names for settings whose label only works under its heading.
const TITLES: &[(&str, &str)] = &[
    ("nozzle_temperature", "Nozzle temperature"),
    ("nozzle_temperature_initial_layer", "Nozzle temperature, first layer"),
    ("hot_plate_temp", "Bed temperature"),
    ("hot_plate_temp_initial_layer", "Bed temperature, first layer"),
    ("textured_plate_temp", "Bed temperature, textured plate"),
    ("textured_plate_temp_initial_layer", "Bed temperature, textured plate, first layer"),
    ("fan_min_speed", "Slowest fan speed"),
    ("fan_max_speed", "Fastest fan speed"),
    ("slow_down_layer_time", "Minimum layer time"),
    ("fan_cooling_layer_time", "Layer time for fan"),
    ("retraction_length", "Retraction length"),
    ("filament_retraction_length", "Retraction length for this filament"),
    ("support_type", "Support type"),
    ("support_style", "Support style"),
    ("support_threshold_angle", "Support overhang angle"),
    ("support_on_build_plate_only", "Supports on plate only"),
    ("enable_support", "Supports"),
    ("enable_prime_tower", "Prime tower"),
    ("brim_type", "Brim"),
    ("ironing_type", "Ironing"),
    ("spiral_mode", "Vase mode"),
    ("sparse_infill_density", "Infill density"),
    ("sparse_infill_pattern", "Infill pattern"),
    ("line_width", "Line width"),
    ("outer_wall_speed", "Outer wall speed"),
    ("inner_wall_speed", "Inner wall speed"),
    ("sparse_infill_speed", "Infill speed"),
    ("top_surface_speed", "Top surface speed"),
    ("travel_speed", "Travel speed"),
    ("initial_layer_speed", "First layer speed"),
    ("default_acceleration", "Acceleration"),
    ("elefant_foot_compensation", "Elephant foot compensation"),
    ("filament_type", "Material"),
    ("filament_cost", "Filament price"),
    ("filament_density", "Filament density"),
    ("filament_max_volumetric_speed", "Maximum flow"),
];

#[derive(Deserialize)]
struct File {
    options: HashMap<String, Entry>,
    pages: Pages,
}

#[derive(Deserialize)]
struct Pages {
    print: Vec<FilePage>,
    filament: Vec<FilePage>,
    printer: Vec<FilePage>,
}

#[derive(Deserialize)]
struct FilePage {
    title: String,
    groups: Vec<FileGroup>,
}

#[derive(Deserialize)]
struct FileGroup {
    title: String,
    options: Vec<String>,
}

#[derive(Deserialize)]
struct Entry {
    r#type: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    tip: String,
    #[serde(default)]
    unit: String,
    min: Option<f64>,
    max: Option<f64>,
    mode: u8,
    #[serde(default, rename = "enum")]
    choices: Vec<(String, String)>,
    #[serde(default)]
    default: String,
    #[serde(default)]
    object: bool,
}

impl Catalogue {
    /// The catalogue extracted from OrcaSlicer by `tools/extract_reference_data.py`.
    pub fn reference() -> Result<Self, serde_json::Error> {
        let File { mut options, pages } = serde_json::from_str(include_str!("../../assets/settings.json"))?;
        let titles: HashMap<_, _> = TITLES.iter().copied().collect();
        let mut uses: HashMap<String, usize> = HashMap::new();
        for entry in options.values() {
            *uses.entry(entry.label.clone()).or_default() += 1;
        }
        let mut result = Catalogue { settings: Vec::new(), pages: Vec::new(), by_key: HashMap::new() };
        for (scope, pages) in
            [(Scope::Print, pages.print), (Scope::Filament, pages.filament), (Scope::Printer, pages.printer)]
        {
            for page in pages {
                let mut groups = Vec::new();
                for group in page.groups {
                    let mut settings = Vec::new();
                    for key in group.options {
                        let Some(entry) = options.remove(&key) else { continue };
                        let label = if entry.label.is_empty() { group.title.clone() } else { entry.label };
                        let title = match titles.get(key.as_str()) {
                            Some(title) => (*title).to_owned(),
                            None if uses.get(&label).is_some_and(|n| *n > 1) => {
                                format!("{}: {}", group.title, label)
                            }
                            None => label.clone(),
                        };
                        result.by_key.insert(key.clone(), result.settings.len());
                        settings.push(result.settings.len());
                        result.settings.push(Setting {
                            kind: kind(&entry.r#type, &key, &entry.default),
                            label,
                            title,
                            tip: entry.tip,
                            unit: entry.unit.replace('℃', "°C"),
                            min: entry.min,
                            max: entry.max,
                            level: match entry.mode {
                                0 => Level::Standard,
                                1 => Level::Advanced,
                                _ => Level::Expert,
                            },
                            choices: entry.choices,
                            default: entry.default,
                            scope,
                            per_object: entry.object && scope == Scope::Print,
                            place: (result.pages.len(), groups.len()),
                            key,
                        });
                    }
                    if !settings.is_empty() {
                        groups.push(Group { title: group.title, settings });
                    }
                }
                result.pages.push(Page { scope, title: page.title, groups });
            }
        }
        Ok(result)
    }

    pub fn index(&self, key: &str) -> Option<usize> {
        self.by_key.get(key).copied()
    }

    pub fn get(&self, key: &str) -> Option<&Setting> {
        self.index(key).map(|i| &self.settings[i])
    }
}

fn kind(name: &str, key: &str, default: &str) -> ValueKind {
    match name {
        "Bool" | "Bools" => ValueKind::Bool,
        "Int" | "Ints" => ValueKind::Integer,
        "Float" | "Floats" => ValueKind::Number,
        "Percent" | "Percents" => ValueKind::Percent,
        "FloatOrPercent" | "FloatsOrPercents" => ValueKind::NumberOrPercent,
        "Enum" | "Enums" => ValueKind::Choice,
        _ if key.ends_with("gcode") || key.ends_with("notes") || default.contains('\n') => ValueKind::Block,
        _ => ValueKind::Text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalogue_is_complete_and_named() {
        let c = Catalogue::reference().unwrap();
        assert!(c.settings.len() > 600);
        for s in &c.settings {
            assert!(!s.label.is_empty() && !s.title.is_empty(), "{}", s.key);
            assert!(s.kind != ValueKind::Choice || !s.choices.is_empty(), "{} has no choices", s.key);
            let group = &c.pages[s.place.0].groups[s.place.1];
            assert!(group.settings.iter().any(|&i| c.settings[i].key == s.key));
        }
        for (key, _) in TITLES {
            assert!(c.get(key).is_some(), "{key}");
        }
    }

    #[test]
    fn values_read_and_compare_by_meaning() {
        let c = Catalogue::reference().unwrap();
        let density = c.get("sparse_infill_density").unwrap();
        assert_eq!(density.display("15%"), "15%");
        assert!(density.same("15%", "15.0%"));
        assert_eq!(c.get("layer_height").unwrap().display("0.20"), "0.2 mm");
        assert_eq!(c.get("enable_support").unwrap().display("1"), "On");
        assert_eq!(number("215,220"), Some(215.0));
    }
}
