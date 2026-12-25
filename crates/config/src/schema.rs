//! The version of the preset format, and how files of earlier versions are brought up to date.
//!
//! Each step from one schema to the next is a file in `crates/config/migrations/`, whose `README.md` describes them.
//! [`upgrade`] runs the steps that a file needs on the settings in it. What a step does not mention, and what this program
//! does not know at all, stays in the file.
//!
//! This is about our own files. What older versions of Orca wrote is the business of [`legacy`](crate::legacy).

use std::collections::BTreeMap;
use std::fmt;
use std::sync::OnceLock;

use serde::Deserialize;
use toml_edit::{Decor, InlineTable, Item, RawString, Table, TableLike, Value as Toml};

use crate::option::{OptionId, PresetKind};

/// The schema of the files that this program writes.
pub const SCHEMA: u32 = 1;

include!(concat!(env!("OUT_DIR"), "/migrations.rs"));

const _: () = assert!(MIGRATIONS.len() as u32 + 1 == SCHEMA, "each schema after the first has a migration");

/// Code for what cannot be said in a file, by the name that the file uses.
type Hook = fn(PresetKind, &mut dyn TableLike, &mut Vec<Change>);

const HOOKS: &[(&str, Hook)] = &[];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Migration {
    #[expect(dead_code, reason = "for people who read the file")]
    summary: String,
    #[serde(default)]
    rename: Vec<Rename>,
    #[serde(default)]
    values: Vec<Values>,
    #[serde(default)]
    remove: Vec<Remove>,
    #[serde(default)]
    hook: Vec<Named>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rename {
    from: String,
    to: String,
    kinds: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Values {
    setting: String,
    /// By the text of the old value.
    map: BTreeMap<String, NewValue>,
    kinds: Option<Vec<String>>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
enum NewValue {
    Bool(bool),
    Integer(i64),
    Float(f64),
    Text(String),
}

impl NewValue {
    fn to_toml(&self) -> Toml {
        match self {
            Self::Bool(v) => (*v).into(),
            Self::Integer(v) => (*v).into(),
            Self::Float(v) => (*v).into(),
            Self::Text(v) => v.as_str().into(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Remove {
    setting: String,
    reason: String,
    kinds: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Named {
    name: String,
}

/// What an upgrade did to a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Renamed { from: String, to: String },
    Value { setting: String, from: String, to: String },
    Removed { setting: String, value: String, reason: String },
}

impl fmt::Display for Change {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Renamed { from, to } => write!(f, "`{from}` is now `{to}`"),
            Self::Value { setting, from, to } => write!(f, "`{setting} = {from}` is now `{to}`"),
            Self::Removed { setting, value, reason } => {
                write!(f, "`{setting} = {value}` was taken out: {reason}")
            }
        }
    }
}

/// Something among the settings of a file that presets of its kind do not have. It stays in the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotUnderstood {
    /// The name of a setting or of a whole group.
    pub name: String,
    /// The kinds of presets that do have it; empty if this program does not know it.
    pub belongs_to: Vec<PresetKind>,
}

impl fmt::Display for NotUnderstood {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.belongs_to.split_first() {
            None => write!(f, "`{}` is not known to this version", self.name),
            Some((first, others)) => {
                write!(f, "`{}` is a setting for a {first}", self.name)?;
                others.iter().try_for_each(|kind| write!(f, " or a {kind}"))
            }
        }
    }
}

/// The outcome of [`upgrade`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Upgrade {
    pub changes: Vec<Change>,
    pub not_understood: Vec<NotUnderstood>,
}

/// Brings the settings of a preset of schema `from` to [`SCHEMA`].
///
/// `settings` is one `[settings]` or `[when.settings]` table; a file has several, each to be upgraded. Comments move with
/// what they are about. The settings of a file with a newer schema stay as they are, and what they contain that is not known
/// yet is reported.
pub fn upgrade(kind: PresetKind, from: u32, settings: &mut dyn TableLike) -> Upgrade {
    static PARSED: OnceLock<Vec<Migration>> = OnceLock::new();
    let migrations = PARSED.get_or_init(|| parse(MIGRATIONS).expect("a test reads all migrations"));
    let changes = run(migrations, HOOKS, kind, from, settings);
    Upgrade { changes, not_understood: not_understood(kind, settings) }
}

fn parse(files: &[&str]) -> Result<Vec<Migration>, toml_edit::de::Error> {
    files.iter().map(|text| toml_edit::de::from_str(text)).collect()
}

fn run(
    migrations: &[Migration],
    hooks: &[(&str, Hook)],
    kind: PresetKind,
    from: u32,
    settings: &mut dyn TableLike,
) -> Vec<Change> {
    let mut changes = Vec::new();
    let suits = |kinds: &Option<Vec<String>>| {
        kinds.as_ref().is_none_or(|kinds| kinds.iter().any(|name| name == kind.name()))
    };
    let steps_done = usize::try_from(from).unwrap_or(usize::MAX).saturating_sub(1);
    for migration in migrations.iter().skip(steps_done) {
        for step in migration.rename.iter().filter(|step| suits(&step.kinds)) {
            changes.extend(rename(settings, &step.from, &step.to));
        }
        for step in migration.values.iter().filter(|step| suits(&step.kinds)) {
            let Some(value) = find_mut(settings, &step.setting).and_then(Item::as_value_mut) else {
                continue;
            };
            let old = bare(value);
            let new = step.map.get(value.as_str().unwrap_or(&old)).map(NewValue::to_toml);
            if let Some(mut new) = new {
                let to = bare(&new);
                *new.decor_mut() = value.decor().clone();
                *value = new;
                changes.push(Change::Value { setting: step.setting.clone(), from: old, to });
            }
        }
        for step in migration.remove.iter().filter(|step| suits(&step.kinds)) {
            if let Some((_, item)) = take(settings, &step.setting) {
                let (setting, reason) = (step.setting.clone(), step.reason.clone());
                changes.push(Change::Removed { setting, value: item_text(&item), reason });
            }
        }
        for step in &migration.hook {
            let hook = hooks.iter().find(|(name, _)| *name == step.name).map(|(_, hook)| hook);
            hook.expect("a test looks up all hooks")(kind, settings, &mut changes);
        }
    }
    changes
}

/// A value without the blanks and comments around it.
fn bare(value: &Toml) -> String {
    let mut value = value.clone();
    value.decor_mut().clear();
    value.to_string()
}

fn item_text(item: &Item) -> String {
    item.clone().into_value().map_or_else(|_| String::new(), |value| bare(&value))
}

fn find_mut<'a>(settings: &'a mut dyn TableLike, name: &str) -> Option<&'a mut Item> {
    let (group, rest) = match name.split_once('.') {
        None => return settings.get_mut(name),
        Some(parts) => parts,
    };
    find_mut(settings.get_mut(group)?.as_table_like_mut()?, rest)
}

/// The comments in front of a table or a key.
fn comments(decor: &Decor) -> &str {
    let text = decor.prefix().and_then(RawString::as_str).unwrap_or_default();
    if text.contains('#') { text.trim_start_matches(['\n', '\r']) } else { "" }
}

/// Takes a setting out, with its comments. Groups that are empty afterwards go as well, and leave their comments to it.
fn take(settings: &mut dyn TableLike, name: &str) -> Option<(toml_edit::Key, Item)> {
    let Some((group, rest)) = name.split_once('.') else {
        let key = settings.key(name)?.clone();
        return Some((key, settings.remove(name)?));
    };
    let table = settings.get_mut(group)?.as_table_like_mut()?;
    let (mut key, taken) = take(table, rest)?;
    if table.is_empty()
        && let Some(Item::Table(group)) = settings.remove(group)
        && !comments(group.decor()).is_empty()
    {
        let prefix = format!("{}{}", comments(group.decor()), comments(key.leaf_decor()));
        key.leaf_decor_mut().set_prefix(prefix);
    }
    Some((key, taken))
}

fn rename(settings: &mut dyn TableLike, from: &str, to: &str) -> Option<Change> {
    if find_mut(settings, to).is_some() {
        // Whoever wrote both knew the new name.
        let (_, item) = take(settings, from)?;
        let reason = format!("`{to}` replaces it, and is there as well");
        return Some(Change::Removed { setting: from.to_owned(), value: item_text(&item), reason });
    }
    // A new group looks like the old one: `[settings.a]`, `a.b = 1` or `a = { b = 1 }`.
    let look = from.split('.').next().and_then(|group| settings.get(group)).cloned();
    let (key, item) = take(settings, from)?;
    let value = item_text(&item);
    if put(settings, to, &key, item, look.as_ref()) {
        return Some(Change::Renamed { from: from.to_owned(), to: to.to_owned() });
    }
    let reason = format!("there is no place for its new name, `{to}`");
    Some(Change::Removed { setting: from.to_owned(), value, reason })
}

/// Puts an item where `name` says, unless something else is in the way.
fn put(
    settings: &mut dyn TableLike,
    name: &str,
    old_key: &toml_edit::Key,
    item: Item,
    look: Option<&Item>,
) -> bool {
    let Some((group, rest)) = name.split_once('.') else {
        settings.insert(name, item);
        if let Some(mut key) = settings.key_mut(name) {
            *key.leaf_decor_mut() = old_key.leaf_decor().clone();
        }
        return true;
    };
    if settings.get(group).is_none() {
        settings.insert(group, new_group(look));
    }
    match settings.get_mut(group).and_then(Item::as_table_like_mut) {
        Some(table) => put(table, rest, old_key, item, look),
        None => false,
    }
}

fn new_group(look: Option<&Item>) -> Item {
    match look {
        Some(Item::Value(Toml::InlineTable(old))) => {
            let mut table = InlineTable::new();
            table.set_dotted(old.is_dotted());
            Item::Value(table.into())
        }
        look => {
            let mut table = Table::new();
            if let Some(old) = look.and_then(Item::as_table) {
                table.set_dotted(old.is_dotted());
                table.set_position(old.position());
                if comments(old.decor()).is_empty() {
                    *table.decor_mut() = old.decor().clone();
                }
            }
            Item::Table(table)
        }
    }
}

/// Finds what presets of this kind do not have.
pub fn not_understood(kind: PresetKind, settings: &dyn TableLike) -> Vec<NotUnderstood> {
    fn search(kind: PresetKind, table: &dyn TableLike, prefix: &str, out: &mut Vec<NotUnderstood>) {
        for (key, item) in table.iter() {
            let name = format!("{prefix}{key}");
            if OptionId::from_name_in(kind, &name).is_some() {
                continue;
            }
            match item.as_table_like() {
                Some(group) if OptionId::is_group(&name) => search(kind, group, &format!("{name}."), out),
                _ => {
                    let has = |kind: &PresetKind| OptionId::from_name_in(*kind, &name).is_some();
                    let belongs_to = PresetKind::ALL.into_iter().filter(has).collect();
                    out.push(NotUnderstood { name, belongs_to });
                }
            }
        }
    }
    let mut out = Vec::new();
    search(kind, settings, "", &mut out);
    out
}

#[cfg(test)]
mod tests {
    use toml_edit::DocumentMut;

    use super::*;

    const FILES: [&str; 2] =
        [include_str!("../tests/data/migrations/2.toml"), include_str!("../tests/data/migrations/3.toml")];

    fn double_line_width(_: PresetKind, settings: &mut dyn TableLike, changes: &mut Vec<Change>) {
        const NAME: &str = "line_width.default";
        let Some(value) = find_mut(settings, NAME).and_then(Item::as_value_mut) else { return };
        if let Some(width) = value.as_float() {
            let from = bare(value);
            *value = (width * 2.0).into();
            changes.push(Change::Value { setting: NAME.into(), from, to: bare(value) });
        }
    }

    const TEST_HOOKS: &[(&str, Hook)] = &[("double_line_width", double_line_width)];

    fn migrate(kind: PresetKind, from: u32, text: &str) -> (String, Vec<String>) {
        let mut document: DocumentMut = text.parse().unwrap();
        let settings = document["settings"].as_table_like_mut().unwrap();
        let changes = run(&parse(&FILES).unwrap(), TEST_HOOKS, kind, from, settings);
        (document.to_string(), changes.iter().map(Change::to_string).collect())
    }

    /// Whether names lead to settings that exist, over all steps.
    fn check(files: &[&str], hooks: &[(&str, Hook)]) {
        let migrations = parse(files).unwrap();
        for (i, migration) in migrations.iter().enumerate() {
            for step in &migration.rename {
                let mut name = step.to.as_str();
                for later in &migrations[i + 1..] {
                    name = later.rename.iter().find(|r| r.from == name).map_or(name, |r| &r.to);
                }
                let is_removed = migrations[i..].iter().any(|m| m.remove.iter().any(|r| r.setting == name));
                assert!(is_removed || OptionId::from_name(name).is_some(), "{} leads to {name}", step.from);
            }
            assert!(migration.hook.iter().all(|step| hooks.iter().any(|(name, _)| *name == step.name)));
            let kinds = migration.rename.iter().map(|s| &s.kinds);
            let kinds = kinds.chain(migration.values.iter().map(|s| &s.kinds));
            let kinds = kinds.chain(migration.remove.iter().map(|s| &s.kinds));
            assert!(kinds.flatten().flatten().all(|name| PresetKind::from_name(name).is_some()));
        }
    }

    #[test]
    fn migrations_are_sound() {
        check(MIGRATIONS, HOOKS);
        check(&FILES, TEST_HOOKS);
    }

    #[test]
    fn files_go_through_all_steps() {
        let old = r#"schema = 1

# Settings to be proud of.
[settings.walls]
# Three are enough.
count = 3 # really

[settings.wall]
order = "inside_out" # as always
magic = [1, 2]
generator = "classic"

[settings.speed]
edge = 80
bridge = 25

[settings.support]
type = true

[settings.line_width]
default = 0.5

[settings.dreams]
number = 1
"#;
        let new = r#"schema = 1

[settings.wall]
order = "inner_outer" # as always
generator = "classic"
# Settings to be proud of.
# Three are enough.
loops = 3 # really

[settings.speed]
bridge = 25
outer_wall = 80

[settings.support]
type = "tree_auto"

[settings.line_width]
default = 1.0

[settings.dreams]
number = 1
"#;
        let (text, changes) = migrate(PresetKind::Process, 1, old);
        assert_eq!(text, new);
        assert_eq!(
            changes,
            [
                "`walls.count` is now `wall.loops`",
                "`speed.edge` is now `speed.rim`",
                "`wall.order = \"inside_out\"` is now `\"inner_outer\"`",
                "`support.type = true` is now `\"tree_auto\"`",
                "`wall.magic = [1, 2]` was taken out: it did nothing",
                "`speed.rim` is now `speed.outer_wall`",
                "`line_width.default = 0.5` is now `1.0`",
            ]
        );
    }

    #[test]
    fn only_the_missing_steps_run() {
        let text = "[settings.speed]\nedge = 1\nrim = 2\n";
        assert_eq!(migrate(PresetKind::Process, 2, text).0, "[settings.speed]\nedge = 1\nouter_wall = 2\n");
        for from in [3, 4, u32::MAX] {
            assert_eq!(migrate(PresetKind::Process, from, text), (text.to_owned(), vec![]));
        }
        // The first rename is for processes only.
        assert_eq!(migrate(PresetKind::Printer, 1, "[settings.speed]\nedge = 1\n").1, [""; 0]);
    }

    #[test]
    fn groups_keep_their_look() {
        for (old, new) in [
            ("settings.seam.wipe = 1\n", "settings.wipe.inward.distance = 1\n"),
            ("[settings]\nseam.wipe = 1 # why\n", "[settings]\nwipe.inward.distance = 1 # why\n"),
            ("settings = { seam = { wipe = 1 } }\n", "settings = { wipe = { inward = { distance = 1 } } }\n"),
            (
                "[settings.wipe]\nspeed = 2\n[settings.seam]\nwipe = 1\n",
                "[settings.wipe]\nspeed = 2\n\n[settings.wipe.inward]\ndistance = 1\n",
            ),
        ] {
            let (text, changes) = migrate(PresetKind::Process, 1, old);
            assert_eq!(changes, ["`seam.wipe` is now `wipe.inward.distance`"]);
            let read = |text: &str| text.parse::<DocumentMut>().unwrap().to_string();
            assert_eq!(read(&text).replace("\n\n", "\n"), new.replace("\n\n", "\n"));
        }
    }

    #[test]
    fn both_names_and_things_in_the_way() {
        let (text, changes) =
            migrate(PresetKind::Process, 1, "[settings]\nwalls.count = 3\nwall.loops = 4\n");
        assert_eq!(text, "[settings]\nwall.loops = 4\n");
        assert_eq!(
            changes,
            ["`walls.count = 3` was taken out: `wall.loops` replaces it, and is there as well"]
        );
        let (text, changes) = migrate(PresetKind::Process, 1, "[settings]\nwalls.count = 3\nwall = 4\n");
        assert_eq!(text, "[settings]\nwall = 4\n");
        assert!(changes[0].contains("no place"), "{changes:?}");
        // Nonsense stays.
        let odd = "[settings]\nwalls = 3\nspeed = [1]\nsupport = { type = [true] }\n";
        assert_eq!(migrate(PresetKind::Process, 1, odd), (odd.to_owned(), vec![]));
    }

    #[test]
    fn what_is_not_understood_is_reported_and_kept() {
        let text = r#"
[settings.speed]
bridge = 25
warp = 9
overhang.from_10_percent = 10
overhang.other = 1

[settings.retraction]
length = 0.8

[settings.dreams]
number = 1

[settings.output]
thumbnails = [{ size = [1, 1] }]
"#;
        let mut document: DocumentMut = text.parse().unwrap();
        let settings = document["settings"].as_table_like_mut().unwrap();
        let upgrade = upgrade(PresetKind::Process, SCHEMA, settings);
        assert_eq!(upgrade.changes, []);
        let found: Vec<_> = upgrade.not_understood.iter().map(NotUnderstood::to_string).collect();
        assert_eq!(
            found,
            [
                "`speed.warp` is not known to this version",
                "`speed.overhang.other` is not known to this version",
                "`retraction.length` is a setting for a printer or a filament",
                "`dreams` is not known to this version",
                "`output.thumbnails` is a setting for a printer",
            ]
        );
        assert_eq!(document.to_string(), text);
    }
}
