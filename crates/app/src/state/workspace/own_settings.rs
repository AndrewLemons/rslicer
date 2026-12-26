//! What plates, objects and parts have set for themselves, apart from the settings of the whole print. The panel only shows
//! it for what is selected, so there is a list of everything.

use std::borrow::Cow;
use std::collections::BTreeMap;

use rslicer_config::enums::BedType;
use rslicer_config::names::visible;
use rslicer_config::{Value, text};

use super::risks::is_risky;
use super::*;

/// Nobody reads more lines.
const MOST: usize = 400;
/// So much of a text is shown.
const LONGEST: usize = 60;

/// A setting that something has for itself.
#[derive(Clone, PartialEq, Debug)]
pub struct OwnSetting {
    pub id: OptionId,
    /// "Nozzle temperature: 300 °C".
    pub text: String,
}

/// Something with settings of its own.
#[derive(Clone, PartialEq, Debug)]
pub struct Owner {
    /// `None` for the plate itself.
    pub name: Option<String>,
    /// Those that can do harm come first.
    pub settings: Vec<OwnSetting>,
}

/// Everything on a plate that differs from the settings of the print.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct OwnSettings {
    pub owners: Vec<Owner>,
    /// How many are missing, because there are too many to read.
    pub left_out: usize,
}

impl OwnSettings {
    pub fn is_empty(&self) -> bool {
        self.owners.is_empty()
    }

    /// Those of the plate itself.
    pub fn of_plate(&self) -> &[OwnSetting] {
        self.owners.iter().find(|owner| owner.name.is_none()).map_or(&[], |owner| &owner.settings)
    }

    /// In a line, how much of it is for objects: "Cube has 1 setting of its own".
    pub fn of_objects(&self) -> String {
        let named: Vec<_> = self.owners.iter().filter_map(|one| Some((one.name.as_ref()?, one))).collect();
        let count: usize = named.iter().map(|(_, one)| one.settings.len()).sum::<usize>() + self.left_out;
        let settings = counted(count, "setting");
        match &named[..] {
            [(name, _)] if self.left_out == 0 => format!("{name} has {settings} of its own"),
            _ => format!("Objects have {settings} of their own"),
        }
    }

    /// How many can do harm.
    pub fn risky(&self) -> usize {
        self.owners.iter().flat_map(|owner| &owner.settings).filter(|setting| is_risky(setting.id)).count()
    }

    /// Every one with what it is for, those that can do harm first.
    pub fn lines(&self) -> Vec<String> {
        let mut lines: Vec<(bool, String)> = Vec::new();
        for Owner { name, settings } in &self.owners {
            for setting in settings {
                let text = match name {
                    Some(name) => format!("{name}: {}", setting.text),
                    None => setting.text.clone(),
                };
                lines.push((!is_risky(setting.id), text));
            }
        }
        lines.sort_by_key(|(is_harmless, _)| *is_harmless);
        let mut lines: Vec<String> = lines.into_iter().map(|(_, text)| text).collect();
        if self.left_out > 0 {
            lines.push(format!("And {} more", self.left_out));
        }
        lines
    }

    /// The same with a heading. If it is about one object, that has its name.
    pub fn told(&self) -> (String, Vec<String>) {
        if let [Owner { name: Some(name), settings }] = &self.owners[..]
            && self.left_out == 0
        {
            let lines = settings.iter().map(|setting| setting.text.clone()).collect();
            return (format!("{name} has its own settings:"), lines);
        }
        ("Not as in the settings of the whole print:".into(), self.lines())
    }

    pub fn details(&self) -> Details {
        Details {
            title: "Settings of their own".into(),
            sections: vec![("Everything else is as in the settings of the whole print".into(), self.lines())],
        }
    }
}

/// Text of a file, cut to what a line has room for.
pub fn short(text: &str) -> String {
    let mut chars = text.chars();
    let start: String = chars.by_ref().take(LONGEST).collect();
    let rest = if chars.next().is_some() { "…" } else { "" };
    visible(start.trim()) + rest
}

/// A value as a person reads it. Of a list that says different things for each nozzle or filament, all of it: the first
/// alone would hide the others.
pub(super) fn value_text(id: OptionId, value: &Value) -> String {
    let setting = catalogue::catalogue().find(id);
    // Outlines are told in full too, not by how many corners they have.
    let setting = setting.filter(|setting| !setting.is_outline());
    let display = |value: &str| setting.map_or_else(|| value.to_owned(), |setting| setting.display(value));
    let Some(mut items) = text::list_items(value) else {
        let text = match value {
            Value::Str(text) => text.to_string(),
            _ => text::format_value(value),
        };
        return short(&display(&text));
    };
    items.dedup();
    let numbers: Vec<f64> = items.iter().filter_map(|item| catalogue::number(item)).collect();
    if items.len() > 1 && numbers.len() == items.len() && !matches!(value, Value::Points(_)) {
        let by_size = |a: &&String, b: &&String| {
            let number = |text: &str| catalogue::number(text).unwrap_or_default();
            number(a).total_cmp(&number(b))
        };
        let (low, high) = (items.iter().min_by(by_size), items.iter().max_by(by_size));
        let end = |item: Option<&String>| display(item.map_or("", |item| item));
        let (low, high) = (end(low), end(high));
        return if low == high { low } else { format!("{low} to {high}") };
    }
    short(&items.iter().map(|item| display(item)).collect::<Vec<_>>().join(", "))
}

/// A setting by a name that stands on its own.
pub(super) fn label(id: OptionId) -> Cow<'static, str> {
    let Some(setting) = catalogue::catalogue().find(id).filter(|setting| !setting.label.is_empty()) else {
        // "nozzle.height" is in no list, but files can have it.
        return sentence(id.name().replace(['.', '_'], " ")).into();
    };
    match setting.title.split_once(": ") {
        // "Filament start G-code: Start G-code"
        Some((group, name)) if group.to_lowercase().ends_with(&name.to_lowercase()) => group.into(),
        _ => setting.title.as_str().into(),
    }
}

fn owner(name: Option<String>, settings: BTreeMap<OptionId, Vec<&Value>>) -> Owner {
    let mut settings: Vec<_> = settings
        .into_iter()
        .map(|(id, values)| {
            let mut texts: Vec<_> = values.iter().map(|value| value_text(id, value)).collect();
            texts.sort_unstable();
            texts.dedup();
            let text = match &texts[..] {
                [first, .., last] if texts.len() > 3 => format!("{first} to {last}"),
                _ => texts.join(", "),
            };
            OwnSetting { id, text: format!("{}: {text}", label(id)) }
        })
        .collect();
    settings.sort_by_key(|setting| (!is_risky(setting.id), setting.id.name()));
    Owner { name, settings }
}

/// Everything that is set for less than the whole print on a plate.
pub(super) fn own_settings(document: &Document, print: &DynamicConfig, plate: PlateId) -> OwnSettings {
    fn all(config: &DynamicConfig) -> BTreeMap<OptionId, Vec<&Value>> {
        // Which filament it has is shown beside it.
        let others = config.iter().filter(|(id, _)| *id != keys::FILAMENT_FOR_OBJECT.id);
        others.map(|(id, value)| (id, vec![value])).collect()
    }
    let has_one_nozzle = print.get_or_default(keys::NOZZLE_DIAMETER).len() < 2;
    // Projects say these for every plate, also where they change nothing.
    let changes_nothing = |id: OptionId, value: &Value| {
        let maps = [
            keys::PROJECT_FILAMENT_ASSIGNMENT.id,
            keys::PROJECT_FILAMENT_TO_EXTRUDER.id,
            keys::PROJECT_FILAMENT_TO_NOZZLE_FLOW.id,
        ];
        print.value(id).unwrap_or_else(|| id.default_value()) == value || has_one_nozzle && maps.contains(&id)
    };
    let mut found = OwnSettings::default();
    let mut lines = 0;
    let mut add = |name: Option<String>, settings: BTreeMap<OptionId, Vec<&Value>>| {
        if settings.is_empty() {
            return;
        }
        // Beyond that, only what can do harm still finds a place.
        if lines >= MOST && !settings.keys().any(|id| is_risky(*id)) {
            found.left_out += settings.len();
            return;
        }
        lines += settings.len();
        found.owners.push(owner(name, settings));
    };
    if let Some(plate) = document.plate(plate) {
        let mut own = all(&plate.settings);
        own.retain(|id, values| !values.iter().all(|value| changes_nothing(*id, value)));
        if plate.settings.get(keys::BED_TYPE) == Some(BedType::Default) {
            own.remove(&keys::BED_TYPE.id);
        }
        add(None, own);
    }
    let mut last = None;
    for (object, _) in document.on_plate(plate) {
        if last.replace(object.id) == Some(object.id) {
            continue;
        }
        let name = format!("“{}”", short(&object.name));
        add(Some(name.clone()), all(&object.settings));
        for part in object.parts.iter().filter(|part| !part.settings.is_empty()) {
            add(Some(format!("“{}” in {name}", short(&part.name))), all(&part.settings));
        }
        // There can be hundreds of them with a layer height each.
        let mut ranges: BTreeMap<OptionId, Vec<&Value>> = BTreeMap::new();
        for (id, value) in object.height_ranges.iter().flat_map(|range| range.settings.iter()) {
            let known = ranges.entry(id).or_default();
            if known.last().is_none_or(|last| *last != value) {
                known.push(value);
            }
        }
        let count = object.height_ranges.len();
        add(Some(format!("{} of {name}", counted(count, "height range"))), ranges);
    }
    found
}

impl Workspace {
    /// What on the open plate differs from the settings of the print.
    pub fn own_settings(&mut self) -> Arc<OwnSettings> {
        let of = (self.number, self.history.revision(), self.plate);
        if let Some((known, settings)) = &self.own_settings
            && *known == of
        {
            return settings.clone();
        }
        let settings = Arc::new(own_settings(self.document(), self.config(), self.plate));
        self.own_settings = Some((of, settings.clone()));
        settings
    }

    /// Goes back to the setting of the print on the open plate.
    pub fn drop_plate_setting(&mut self, id: OptionId) {
        let plate = self.plate;
        self.edit(&format!("Reset {} of the plate", label(id).to_lowercase()), None, |document| {
            if let Some(plate) = document.plates.get_mut(plate) {
                plate.settings.remove(id);
            }
        });
    }
}
