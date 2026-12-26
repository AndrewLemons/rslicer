//! Settings under their names, as tables of TOML.
//!
//! Values are written as in preset files. What a project changes can have several slots, though, of which some stay as they
//! are, and preset files have no form for that. Such a value is `{ each = [0.8, "unchanged", 1.2] }`.
//!
//! A setting of the printer and what a filament has instead of it have one name. So those of printers and filaments have
//! tables of their own next to the usual one, and migrations learn what kind of preset a setting is of.

use rslicer_config::file_value::{decode, decode_value, encode};
use rslicer_config::names::clean_name;
use rslicer_config::{DynamicConfig, LoadReport, OptionId, PresetKind, Problem, Value, schema};
use toml_edit::{Array, InlineTable, Item, Table, TableLike, Value as Toml};

const EACH: &str = "each";
const UNCHANGED: &str = "unchanged";
/// Slots of a value. No printer has as many, with all nozzles and modes of all filaments.
const MAX_SLOTS: usize = 1000;
/// Names and values that messages list.
pub(super) const MAX_LISTED: usize = 1000;

/// The tables for the settings of a project, a plate, an object and so on.
const TABLES: [(&str, PresetKind); 3] =
    [("settings", PresetKind::Process), ("printer", PresetKind::Printer), ("filament", PresetKind::Filament)];

/// Writes the settings of one kind of preset.
pub(crate) fn of_kind(kind: PresetKind, config: &DynamicConfig) -> Table {
    write(config.iter().filter(|(id, _)| OptionId::from_name_in(kind, id.name()) == Some(*id)))
}

/// Reads what [`of_kind`] wrote, in a file of an earlier or the current `schema`.
pub(crate) fn read_kind(
    kind: PresetKind,
    item: Option<&Item>,
    schema: u32,
    report: &mut LoadReport,
) -> DynamicConfig {
    read(kind, item, schema, |name| OptionId::from_name_in(kind, name), report)
}

/// Adds the settings of any kind to `table`. Options that are no settings are left out: they have no names.
pub(crate) fn put_all(table: &mut Table, config: &DynamicConfig) {
    for (name, kind) in TABLES {
        let own = write(config.iter().filter(|(id, _)| id.is_setting() && kind_of(*id) == kind));
        if !own.is_empty() {
            table.insert(name, Item::Table(own));
        }
    }
}

/// Reads what [`put_all`] wrote.
pub(crate) fn read_all(table: &dyn TableLike, schema: u32, report: &mut LoadReport) -> DynamicConfig {
    let mut all = DynamicConfig::new();
    for (name, kind) in TABLES {
        let find = |name: &str| {
            let of_kind = OptionId::from_name_in(kind, name);
            of_kind.or_else(|| OptionId::from_name(name).filter(|id| kind_of(*id) == kind))
        };
        all.apply(&read(kind, table.get(name), schema, find, report));
    }
    all
}

/// The table that a setting belongs in. Those that only projects have are with those of processes.
fn kind_of(id: OptionId) -> PresetKind {
    let has = |kind: &PresetKind| OptionId::from_name_in(*kind, id.name()) == Some(id);
    [PresetKind::Process, PresetKind::Printer, PresetKind::Filament]
        .into_iter()
        .find(has)
        .unwrap_or(PresetKind::Process)
}

fn write<'a>(settings: impl Iterator<Item = (OptionId, &'a Value)>) -> Table {
    let mut root = Table::new();
    root.set_implicit(true);
    for (id, value) in settings {
        let Some(value) = to_toml(id, value) else { continue };
        let mut table = &mut root;
        let (groups, name) = id.name().rsplit_once('.').unwrap_or(("", id.name()));
        for group in groups.split('.').filter(|group| !group.is_empty()) {
            let inner = table.entry(group).or_insert_with(|| {
                let mut inner = Table::new();
                // Only tables with something in them get a head.
                inner.set_implicit(true);
                Item::Table(inner)
            });
            table = inner.as_table_mut().expect("no setting has the name of a group");
        }
        table.insert(name, Item::Value(value));
    }
    root
}

fn read(
    kind: PresetKind,
    item: Option<&Item>,
    schema: u32,
    find: impl Fn(&str) -> Option<OptionId>,
    report: &mut LoadReport,
) -> DynamicConfig {
    let mut config = DynamicConfig::new();
    let Some(item) = item else { return config };
    let mut item = item.clone();
    let Some(table) = item.as_table_like_mut() else {
        unknown(report, kind.name());
        return config;
    };
    if schema < rslicer_config::SCHEMA {
        schema::upgrade(kind, schema, table);
    }
    let mut open: Vec<(String, &dyn TableLike)> = vec![(String::new(), table)];
    while let Some((prefix, table)) = open.pop() {
        for (key, item) in table.iter() {
            let name = format!("{prefix}{key}");
            if let Some(id) = find(&name) {
                // Some lists cannot have slots without a value.
                let is_set = from_toml(id, item).is_some_and(|value| config.set_value(id, value).is_ok());
                if !is_set && report.invalid.len() < MAX_LISTED {
                    report.invalid.push(Problem { id, text: clean_name(item.to_string().trim()) });
                }
            } else if let Some(group) = item.as_table_like().filter(|_| OptionId::is_group(&name)) {
                open.push((format!("{name}."), group));
            } else {
                unknown(report, &name);
            }
        }
    }
    config
}

fn unknown(report: &mut LoadReport, name: &str) {
    let name = clean_name(name);
    if report.unknown.len() < MAX_LISTED && !report.unknown.contains(&name) {
        report.unknown.push(name);
    }
}

/// The value as a file has it, or `None` if there is no form for it.
pub(super) fn to_toml(id: OptionId, value: &Value) -> Option<Toml> {
    if let Ok(value) = encode(id, value) {
        return Some(value);
    }
    let count = value.list_len()?;
    let slot = |slot: usize| {
        let one = value.select([slot]);
        if one.is_nil() && id.def().left_to().is_none() {
            return Some(UNCHANGED.into());
        }
        encode(id, &one).ok()
    };
    let slots = (0..count).map(slot).collect::<Option<Array>>()?;
    Some(Toml::InlineTable(InlineTable::from_iter([(EACH, Toml::Array(slots))])))
}

fn from_toml(id: OptionId, item: &Item) -> Option<Value> {
    let each = item.as_table_like().filter(|table| table.len() == 1).and_then(|table| table.get(EACH));
    let Some(each) = each else { return decode(id, item).ok() };
    let slots = each.as_array().filter(|slots| slots.len() <= MAX_SLOTS)?;
    let slot = |value: &Toml| match nil(id).filter(|_| value.as_str() == Some(UNCHANGED)) {
        Some(nil) => Some(nil),
        None => decode_value(id, value).ok(),
    };
    let slots = slots.iter().map(slot).collect::<Option<Vec<_>>>()?;
    match slots.is_empty() {
        true => empty(id),
        false => Value::concat(&slots),
    }
}

/// One slot without a value, for lists that can have such slots.
fn nil(id: OptionId) -> Option<Value> {
    Some(match id.default_value() {
        Value::Bools(_) => Value::Bools([None].into_iter().collect()),
        Value::Ints(_) => Value::Ints([None].into_iter().collect()),
        Value::Floats(_) => Value::Floats([None].into_iter().collect()),
        Value::Percents(_) => Value::Percents([None].into_iter().collect()),
        Value::FloatsOrPercents(_) => Value::FloatsOrPercents([None].into_iter().collect()),
        Value::Enums(_) => Value::Enums([None].into_iter().collect()),
        _ => return None,
    })
}

fn empty(id: OptionId) -> Option<Value> {
    let default = id.default_value();
    default.list_len()?;
    default.assemble(default, [])
}

#[cfg(test)]
mod tests {
    use rslicer_config::{Lookup, Percent};
    use toml_edit::DocumentMut;

    use super::*;

    fn there_and_back(config: &DynamicConfig) -> (String, DynamicConfig) {
        let mut document = DocumentMut::new();
        put_all(document.as_table_mut(), config);
        let text = document.to_string();
        let document: DocumentMut = text.parse().unwrap_or_else(|error| panic!("{error}\n{text}"));
        let mut report = LoadReport::default();
        let read = read_all(document.as_table(), rslicer_config::SCHEMA, &mut report);
        assert!(report.is_clean(), "{report:?}\n{text}");
        (text, read)
    }

    #[track_caller]
    fn check(config: &DynamicConfig) {
        let (text, read) = there_and_back(config);
        assert_eq!(read.ids().collect::<Vec<_>>(), config.ids().collect::<Vec<_>>());
        for (id, value) in config.iter() {
            // Text that stands for something else can have other blanks.
            let text_of = |value: &Value| to_toml(id, value).map(|value| value.to_string());
            let read = read.value(id).unwrap();
            let is_same = read == value || text_of(read) == text_of(value);
            assert!(is_same, "{id}: {value:?} {read:?}\n{text}");
        }
    }

    #[test]
    fn every_setting_can_be_stored() {
        let settings = || OptionId::all().filter(|id| id.is_setting());
        check(&settings().map(|id| (id, id.default_value().clone())).collect());
        // Every kind of slots: none, several, and some that stay as they are.
        let lists = |make: fn(OptionId, &Value) -> Option<Value>| -> DynamicConfig {
            let lists = settings().filter(|id| id.default_value().list_len().is_some_and(|len| len > 0));
            let mut config = DynamicConfig::new();
            for id in lists {
                // Not every list can have slots without a value.
                make(id, &id.default_value().select([0])).map(|value| config.set_value(id, value).ok());
            }
            config
        };
        check(&lists(|id, _| empty(id)));
        check(&lists(|_, one| Some(one.select([0, 0, 0]))));
        check(&lists(|id, one| Value::concat([one, &nil(id)?, one])));
        check(&lists(|id, _| nil(id)));
    }

    #[test]
    fn a_name_can_be_of_a_printer_and_of_a_filament() {
        use rslicer_config::keys;
        let mut config = DynamicConfig::new();
        config.set(keys::RETRACTION_LENGTH, [0.5].into());
        let lengths = Value::Floats([Some(0.7), None].into());
        config.set_value(keys::FILAMENT_RETRACTION_LENGTH.id, lengths).unwrap();
        config.set(keys::SPARSE_INFILL_DENSITY, Percent(20.0));
        config.set(keys::PROJECT_FILAMENT_COLORS, ["#FF0000".into()].into());
        config.set(keys::BOOKKEEPING_PRINTER_PRESET, "no setting".into());
        let (text, read) = there_and_back(&config);
        assert!(text.contains("[printer.retraction]\nlength = 0.5\n"), "{text}");
        assert!(text.contains("length = { each = [0.7, \"printer\"] }"), "{text}");
        config.remove(keys::BOOKKEEPING_PRINTER_PRESET);
        assert_eq!(read, config);
    }

    #[test]
    fn what_cannot_be_used_is_told() {
        let text = "settings.wall.colour = 5\nprinter = 3\n[settings.layer]\nheight = \"thick\"\n[filament.flow]\n\
                    ratio = { each = [\"unchanged\", \"x\"] }\n";
        let document: DocumentMut = text.parse().unwrap();
        let mut report = LoadReport::default();
        let config = read_all(document.as_table(), 1, &mut report);
        assert!(config.is_empty());
        assert_eq!(report.unknown, ["wall.colour", "printer"]);
        assert_eq!(report.invalid.len(), 2, "{report:?}");
    }
}
