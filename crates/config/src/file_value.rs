//! Values as our own files write them: TOML with real types.
//!
//! | In the option table | In a file |
//! |-|-|
//! | number, switch, text | `0.8`, `true`, `"text"` |
//! | percentage | `"50%"`; `0.42` or `"105%"` where an amount or a percentage is allowed |
//! | choice | `"gyroid"`, the [canonical](crate::EnumInfo::canonical) name |
//! | point, outline | `[10, 20]`, `[[0, 0], [256, 0], [256, 256], [0, 256]]` |
//! | G-code and other text with several lines | `'''` ... `'''` |
//! | setting of a filament that is up to the printer or the process again | `"printer"`, `"process"`, see [`OptionDef::left_to`] |
//! | text that Orca packs something else into | what it is, see [`Form`]; Orca's text is understood as well |
//!
//! [`decode`] reads and [`encode`] writes them, in the types of [`toml_edit`], because a program that edits people's files has
//! to keep their comments and their order.
//!
//! # Lists
//!
//! Most lists have a slot for each nozzle variant or filament. A preset is one filament, and says with `[[when]]` what
//! differs between nozzles, so that a file has **one** value where the option has a list. [`OptionDef::holds`] tells what to
//! expect. [`decode`] always gives the type of the option: a list with one slot in this case. [`Value::concat`] makes one
//! list out of several, [`Value::select`] gets a slot back out.
//!
//! ```
//! use rslicer_config::file_value::{Holds, decode, encode};
//! use rslicer_config::{List, Percent, Value, keys};
//!
//! let table: toml_edit::Table = "speed = 40\ndensity = '15%'\noffset = [[0, 0], [25, 0]]"
//!     .parse::<toml_edit::DocumentMut>().unwrap().into_table();
//! assert_eq!(keys::RETRACTION_SPEED.id.def().holds(), Holds::One);
//! let speed = decode(keys::RETRACTION_SPEED.id, &table["speed"]).unwrap();
//! assert_eq!(speed, Value::from(vec![40.0]));
//! assert_eq!(encode(keys::RETRACTION_SPEED.id, &speed).unwrap().to_string(), "40");
//!
//! let density = decode(keys::SPARSE_INFILL_DENSITY.id, &table["density"]).unwrap();
//! assert_eq!(density, Value::Percent(Percent(15.0)));
//!
//! assert_eq!(keys::EXTRUDER_OFFSET.id.def().holds(), Holds::PerTool);
//! assert_eq!(decode(keys::EXTRUDER_OFFSET.id, &table["offset"]).unwrap().list_len(), Some(2));
//!
//! let error = decode(keys::RETRACTION_SPEED.id, &table["density"]).unwrap_err();
//! assert_eq!(error.to_string(), "`retraction.speed` must be a number, not '15%'");
//! ```

use std::fmt::Write as _;
use std::sync::Arc;

use toml_edit::{Array, InlineTable, Item, Value as Toml};

use crate::enums::{BedType, ThumbnailFormat};
use crate::names::{clean_name, clean_value, visible};
use crate::option::{Form, Kind, OptionDef, OptionId, Per, PresetKind};
use crate::text::number;
use crate::value::{ConfigEnum, DVec2, EnumValue, FloatOrPercent, List, Percent, Value};
use crate::variants::is_filament_override;
use crate::{MAX_FILAMENTS, limits};

/// Outlines are compared with everything on the plate. That of a round bed has up to 240 points.
const MAX_POINTS: usize = 1000;

/// What a file has for a setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Holds {
    /// One value. If the option is a list, its slots are nozzle variants or filaments, each of which gets the value that
    /// the preset has for it.
    One,
    /// One value for all tools, or a list with one for each. The option is a list.
    PerTool,
    /// All of a list, whose slots have a meaning of their own.
    List,
}

impl OptionDef {
    /// What a file has for this setting.
    pub fn holds(&self) -> Holds {
        let is_in_preset = PresetKind::ALL.iter().any(|kind| self.presets.contains(kind.presets()));
        match self.per {
            _ if !self.is_list => Holds::One,
            _ if self.is_whole_list => Holds::List,
            Some(Per::Extruder) => Holds::PerTool,
            // What a project says about its filaments is about all of them.
            Some(Per::Filament) if !is_in_preset => Holds::List,
            Some(_) => Holds::One,
            None => Holds::List,
        }
    }

    /// The word that takes back what a filament says about a setting of the printer or the process: it names whose value
    /// counts then. `None` for all other settings, which have no value to go back to but the one that can be written.
    ///
    /// In a [`Value`], this is `nil`. No such setting has a choice or a text that could be mistaken for the word.
    pub fn left_to(&self) -> Option<&'static str> {
        let id = OptionId::from_key(self.key)?;
        let is_of_process = self.overrides.is_some_and(|base| base.is_in(PresetKind::Process));
        is_filament_override(id).then_some(if is_of_process { "process" } else { "printer" })
    }

    /// What to write for this setting, in words for people who edit files.
    pub fn expects(&self) -> String {
        let mut one = self.expects_one();
        if let Some(owner) = self.left_to() {
            write!(one, ", or \"{owner}\" for the value of the {owner}").expect("strings take everything");
        }
        match self.holds() {
            Holds::One => one,
            Holds::PerTool => format!("{one}, or a list with one for each tool"),
            Holds::List if matches!(self.kind, Kind::Point) => {
                "an outline such as [[0, 0], [20, 0], [20, 20]]".into()
            }
            Holds::List => format!("a list in [ ], each item {one}"),
        }
    }

    fn expects_one(&self) -> String {
        match self.form {
            Form::Plain => {}
            Form::Thumbnails => return "a list such as [{ size = [48, 48], format = \"png\" }]".into(),
            Form::Volumes => {
                return "a list such as [{ outline = [[0, 0], [20, 0], [20, 20]], min_z = 0, max_z = 10 }]"
                    .into();
            }
            Form::Outline => return "an outline such as [[0, 0], [20, 0], [20, 20]]".into(),
            Form::Ramming => {
                return "a table such as { line_width = \"120%\", line_spacing = \"100%\", flow = [6.6, 7.2], \
                        curve = [[0.05, 6.6], [0.45, 7.2]] }"
                    .into();
            }
            Form::Triples => return "a list such as [[0.04, 3.96, 3000], [0.033, 3.96, 10000]]".into(),
            Form::Pair => return "a pair of numbers such as [0.2, 0.44]".into(),
            Form::Numbers => return "a list of numbers such as [1, 2.5]".into(),
            Form::BedType => return one_of(BedType::INFO.canonical.iter().copied()),
        }
        match self.kind {
            Kind::Bool => "true or false".into(),
            Kind::Int => "a whole number".into(),
            Kind::Float => "a number".into(),
            Kind::Percent => "a percentage such as \"50%\"".into(),
            Kind::FloatOrPercent => "a number, or a percentage such as \"50%\"".into(),
            Kind::Point => "a point such as [10, 20]".into(),
            Kind::Points => "an outline such as [[0, 0], [20, 0], [20, 20]]".into(),
            Kind::String if self.is_gcode => "G-code between ''' and '''".into(),
            Kind::String => "a text in quotes".into(),
            Kind::Enum(info) => {
                let offered = self.choices.iter().filter_map(|c| info.index_of(c.value));
                let offered: Vec<_> = offered.map(|i| info.canonical[i as usize]).collect();
                one_of(if offered.is_empty() {
                    info.canonical.iter().copied()
                } else {
                    offered.iter().copied()
                })
            }
        }
    }
}

fn one_of<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let names: Vec<_> = names.map(|name| format!("\"{name}\"")).collect();
    format!("one of {}", names.join(", "))
}

/// A value in a file does not suit the setting.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum ValueError {
    #[error("`{name}` must be {expected}, not {found}")]
    Wrong { name: &'static str, expected: String, found: String },
    #[error("`{name}` must be from {low} to {high}{unit}, not {found}", low = number(*.low), high = number(*.high))]
    OutOfRange { name: &'static str, low: f64, high: f64, unit: String, found: String },
    #[error("`{name}` has {count} values, but no printer has more than {MAX_FILAMENTS} tools")]
    TooMany { name: &'static str, count: usize },
}

/// A value has no place in a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EncodeError {
    /// A slot of the value is `nil`. Files leave out what is not set, unless they [say whose value counts](OptionDef::left_to).
    #[error("`{0}` is not set")]
    Unset(OptionId),
    /// A file has [one](Holds::One) value for the setting. Pick a slot with [`Value::select`].
    #[error("`{0}` has {1} values, but presets have one")]
    Several(OptionId, usize),
    #[error("the value does not have the type of `{0}`")]
    WrongType(OptionId),
}

/// Reads the value of an option from a file. `[[a.b]]` and `[a.b]` are as good as `b = [{ }]` and `b = { }`.
pub fn decode(id: OptionId, item: &Item) -> Result<Value, ValueError> {
    match item {
        Item::Value(value) => decode_value(id, value),
        item => match item.clone().into_value() {
            Ok(value) => decode_value(id, &value),
            Err(_) => Err(wrong(id.def(), "nothing")),
        },
    }
}

/// As [`decode`], for a value without a place in a document.
pub fn decode_value(id: OptionId, toml: &Toml) -> Result<Value, ValueError> {
    let def = id.def();
    let found = || shorten(&toml.to_string());
    if toml.as_str().is_some_and(|word| def.left_to() == Some(word)) {
        return Ok(id.default_value().select([0]).with_nil(|_| true));
    }
    let value = match def.holds() {
        Holds::One => one(def, toml, 0).map(|v| if def.is_list { list(def.kind, vec![v]) } else { v.0 }),
        Holds::PerTool if !is_list_of_tools(def, toml) => one(def, toml, 0).map(|v| list(def.kind, vec![v])),
        Holds::PerTool | Holds::List => toml.as_array().and_then(|array| {
            let items = array.iter().take(MAX_POINTS + 1).enumerate();
            items.map(|(i, item)| one(def, item, i)).collect::<Option<Vec<_>>>().map(|v| list(def.kind, v))
        }),
    };
    let mut value = value.ok_or_else(|| wrong(def, &found()))?;
    match value.list_len() {
        Some(count) if def.holds() == Holds::PerTool && count > MAX_FILAMENTS => {
            return Err(ValueError::TooMany { name: def.name, count });
        }
        Some(count) if count > MAX_POINTS => return Err(wrong(def, "a list that long")),
        _ => {}
    }
    if let Some((low, high)) = limits::senseless(def, &value, |_| false) {
        let unit = if def.unit.is_empty() { String::new() } else { format!(" {}", def.unit) };
        return Err(ValueError::OutOfRange { name: def.name, low, high, unit, found: found() });
    }
    clean_value(id, &mut value);
    Ok(value)
}

fn wrong(def: &OptionDef, found: &str) -> ValueError {
    ValueError::Wrong { name: def.name, expected: def.expects(), found: found.to_owned() }
}

fn shorten(text: &str) -> String {
    const LONGEST: usize = 60;
    let text = visible(clean_name(text.trim()).trim());
    if text.chars().count() <= LONGEST {
        return text;
    }
    text.chars().take(LONGEST).chain("...".chars()).collect()
}

/// An element of an option's value: a scalar, or a group of points, for which [`Value`] has no scalar.
struct One(Value);

/// Puts elements into the list that the option has.
fn list(kind: Kind, items: Vec<One>) -> Value {
    macro_rules! collect {
        ($list:ident, $item:ident, $wrap:expr) => {
            Value::$list(
                items
                    .into_iter()
                    .filter_map(|One(v)| if let Value::$item(v) = v { Some($wrap(v)) } else { None })
                    .collect(),
            )
        };
    }
    match kind {
        Kind::Bool => collect!(Bools, Bool, Some),
        Kind::Int => collect!(Ints, Int, Some),
        Kind::Float => collect!(Floats, Float, Some),
        Kind::Percent => collect!(Percents, Percent, Some),
        Kind::FloatOrPercent => collect!(FloatsOrPercents, FloatOrPercent, Some),
        Kind::Enum(_) => collect!(Enums, Enum, Some),
        Kind::String => collect!(Strs, Str, std::convert::identity),
        Kind::Point => collect!(Points, Point, std::convert::identity),
        Kind::Points => collect!(PointGroups, Points, |points: List<DVec2>| Arc::from(&*points)),
    }
}

/// How many arrays are around a number of a value. An empty array counts as if it had a number.
fn depth(toml: &Toml) -> usize {
    toml.as_array().map_or(0, |array| 1 + array.get(0).map_or(0, depth))
}

/// Whether this has a value for each tool, rather than one for all.
fn is_list_of_tools(def: &OptionDef, toml: &Toml) -> bool {
    let Some(array) = toml.as_array() else { return false };
    let own_depth = match (def.kind, def.form) {
        (Kind::Point, _) | (_, Form::Volumes) => 1,
        (Kind::Points, _) => 2,
        _ => 0,
    };
    match array.get(0) {
        // No volumes are a value, as no thumbnails would be. Points have to be there.
        None => def.form == Form::Plain,
        // Orca's text for something that would be an array itself.
        Some(Toml::String(_)) => true,
        // Outlines do not begin with a point that has no numbers.
        Some(first) if own_depth == 2 && first.as_array().is_some_and(Array::is_empty) => true,
        Some(_) => depth(toml) > own_depth,
    }
}

/// Reads one element. `index` is its place in the list.
fn one(def: &OptionDef, toml: &Toml, index: usize) -> Option<One> {
    // Fan speeds and the like are whole numbers of percent.
    let plain_number = || match toml.as_str().filter(|_| def.unit == "%") {
        Some(text) => percentage(text),
        None => real(toml),
    };
    Some(One(match def.kind {
        Kind::Bool => Value::Bool(toml.as_bool()?),
        Kind::Int => {
            let v = plain_number()?;
            let fits = v.fract() == 0.0 && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&v);
            Value::Int(fits.then_some(v as i32)?)
        }
        Kind::Float => Value::Float(plain_number()?),
        Kind::Percent => Value::Percent(Percent(percentage(toml.as_str()?)?)),
        Kind::FloatOrPercent => Value::FloatOrPercent(match toml.as_str() {
            Some(text) => FloatOrPercent::Percent(percentage(text)?),
            None => FloatOrPercent::Value(real(toml)?),
        }),
        Kind::Point => Value::Point(point(toml)?),
        Kind::Points => Value::Points(outline(toml)?.into()),
        Kind::Enum(info) => Value::Enum(EnumValue::from_canonical(info, toml.as_str()?)?),
        Kind::String => Value::Str(match (def.form, toml.as_str()) {
            (Form::Plain, text) => text?.into(),
            (Form::BedType, Some("")) => "".into(),
            (Form::BedType, text) => BedType::from_canonical(text?)?.name().into(),
            (_, Some(text)) => text.into(),
            (form, None) => pack(form, toml, index)?.into(),
        }),
    }))
}

fn real(toml: &Toml) -> Option<f64> {
    let v = toml.as_float().or_else(|| toml.as_integer().map(|v| v as f64))?;
    // TOML has infinities and NaN.
    v.is_finite().then_some(v)
}

/// The number in `"50%"`.
fn percentage(text: &str) -> Option<f64> {
    let v: f64 = text.strip_suffix('%')?.trim().parse().ok()?;
    v.is_finite().then_some(v)
}

fn reals(toml: &Toml) -> Option<Vec<f64>> {
    toml.as_array()?.iter().map(real).collect()
}

fn point(toml: &Toml) -> Option<DVec2> {
    let [x, y] = reals(toml)?[..] else { return None };
    Some(DVec2::new(x, y))
}

fn outline(toml: &Toml) -> Option<Vec<DVec2>> {
    let points = toml.as_array().filter(|array| array.len() <= MAX_POINTS)?;
    points.iter().map(point).collect()
}

/// Writes the value of an option for a file. [`decode`] gives it back, except that the text behind a [`Form`] can have
/// other blanks and digits than before.
pub fn encode(id: OptionId, value: &Value) -> Result<Toml, EncodeError> {
    let def = id.def();
    if value.is_nil()
        && value.list_len() == Some(1)
        && let Some(owner) = def.left_to()
    {
        return Ok(owner.into());
    }
    if value.has_nil() {
        return Err(EncodeError::Unset(id));
    }
    if std::mem::discriminant(value) != std::mem::discriminant(id.default_value()) {
        return Err(EncodeError::WrongType(id));
    }
    let Some(mut items) = elements(def, value) else {
        return one_to_toml(def, value).ok_or(EncodeError::WrongType(id));
    };
    match (def.holds(), items.len()) {
        // Without points, there would be nothing to tell an outline from a list of them.
        (Holds::PerTool, 1) if !matches!(value, Value::PointGroups(groups) if groups[0].is_empty()) => {
            Ok(items.remove(0))
        }
        (Holds::One, 1) => Ok(items.remove(0)),
        (Holds::One, 0) => Err(EncodeError::Unset(id)),
        (Holds::One, count) => Err(EncodeError::Several(id, count)),
        _ => Ok(Toml::Array(items.into_iter().collect())),
    }
}

/// The elements of a list without `nil`; `None` for scalars.
fn elements(def: &OptionDef, value: &Value) -> Option<Vec<Toml>> {
    let each = |value: Value| one_to_toml(def, &value).expect("only lists are not elements");
    Some(match value {
        Value::Bools(v) => v.iter().flatten().map(|v| each(Value::Bool(*v))).collect(),
        Value::Ints(v) => v.iter().flatten().map(|v| each(Value::Int(*v))).collect(),
        Value::Floats(v) => v.iter().flatten().map(|v| each(Value::Float(*v))).collect(),
        Value::Percents(v) => v.iter().flatten().map(|v| each(Value::Percent(*v))).collect(),
        Value::FloatsOrPercents(v) => v.iter().flatten().map(|v| each(Value::FloatOrPercent(*v))).collect(),
        Value::Enums(v) => v.iter().flatten().map(|v| each(Value::Enum(*v))).collect(),
        Value::Points(v) => v.iter().map(point_to_toml).collect(),
        Value::Strs(v) => v.iter().map(|v| each(Value::Str(v.clone()))).collect(),
        Value::PointGroups(v) => v.iter().map(|v| outline_to_toml(v)).collect(),
        _ => return None,
    })
}

fn one_to_toml(def: &OptionDef, value: &Value) -> Option<Toml> {
    Some(match value {
        Value::Bool(v) => (*v).into(),
        Value::Int(v) => i64::from(*v).into(),
        Value::Float(v) => real_to_toml(*v),
        Value::Percent(v) => percentage_to_toml(v.0),
        Value::FloatOrPercent(FloatOrPercent::Value(v)) => real_to_toml(*v),
        Value::FloatOrPercent(FloatOrPercent::Percent(v)) => percentage_to_toml(*v),
        Value::Point(v) => point_to_toml(v),
        Value::Enum(v) => v.canonical().into(),
        Value::Str(text) => match unpack(def.form, text) {
            Some(toml) => toml,
            None => text_to_toml(text, def.is_gcode),
        },
        _ => return None,
    })
}

/// Whole numbers without `.0`, the way people write them.
fn real_to_toml(v: f64) -> Toml {
    const EXACT: f64 = 9e15;
    // Without what arithmetic such as 0.1 + 0.2 leaves behind.
    let v: f64 = number(v).parse().unwrap_or(v);
    if v.fract() == 0.0 && v.abs() < EXACT { (v as i64).into() } else { v.into() }
}

fn percentage_to_toml(v: f64) -> Toml {
    format!("{}%", number(v)).into()
}

fn point_to_toml(p: &DVec2) -> Toml {
    Toml::Array(p.to_array().into_iter().map(real_to_toml).collect())
}

fn outline_to_toml(points: &[DVec2]) -> Toml {
    Toml::Array(points.iter().map(point_to_toml).collect())
}

/// Text with several lines, or that always could have, between `'''`, where nothing needs escaping.
fn text_to_toml(text: &str, is_gcode: bool) -> Toml {
    let is_literal = |c: char| c == '\n' || c == '\t' || !c.is_control();
    let suits = !text.contains("'''") && !text.ends_with('\'') && text.chars().all(is_literal);
    if suits && (text.contains('\n') || is_gcode && !text.trim().is_empty()) {
        // The line break after the opening quotes is not part of the text.
        if let Ok(toml) = format!("'''\n{text}'''").parse::<Toml>()
            && toml.as_str() == Some(text)
        {
            return toml;
        }
    }
    text.into()
}

/// Takes apart text that stands for something else. `None` if it is not in the usual format; files then have the text.
fn unpack(form: Form, text: &str) -> Option<Toml> {
    let numbers = |text: &str, separator: fn(char) -> bool| -> Option<Vec<f64>> {
        let words = text.split(separator).map(str::trim).filter(|word| !word.is_empty());
        words.map(|word| word.parse().ok().filter(|v: &f64| v.is_finite())).collect()
    };
    let array = |numbers: Vec<f64>| Toml::Array(numbers.into_iter().map(real_to_toml).collect());
    let outline = |text: &str| -> Option<Toml> {
        let point = |text: &str| {
            let (x, y) = text.trim().split_once('x')?;
            Some(DVec2::new(
                numbers(x, |_| false)?.first().copied()?,
                numbers(y, |_| false)?.first().copied()?,
            ))
        };
        if text.trim().is_empty() {
            return Some(Toml::Array(Array::new()));
        }
        let points = text.split(',').map(point).collect::<Option<Vec<_>>>()?;
        (points.len() <= MAX_POINTS).then(|| outline_to_toml(&points))
    };
    Some(match form {
        Form::Plain => return None,
        Form::BedType => {
            // Old presets count the plates from one, without the default.
            let number = text.parse::<usize>().ok().filter(|i| *i > 0);
            let plate = BedType::from_name(text).or_else(|| BedType::ALL.get(number?).copied());
            plate?.canonical().into()
        }
        Form::Numbers => array(numbers(text, |c| c == ' ' || c == ',')?),
        Form::Pair => {
            let pair = numbers(text, |c| c == ',')?;
            (pair.len() == 2 && text.matches(',').count() == 1).then(|| array(pair))?
        }
        Form::Triples => {
            let lines = text.lines().filter(|line| !line.trim().is_empty());
            let lines = lines.map(|line| numbers(line, |c| c == ',').filter(|v| v.len() == 3).map(array));
            Toml::Array(lines.collect::<Option<Array>>()?)
        }
        Form::Outline => outline(text)?,
        Form::Volumes => {
            let volume = |text: &str| -> Option<Toml> {
                let (range, points) = match text.split_once(';') {
                    Some((range, points)) => (Some(range.trim().split_once("..")?), points),
                    None => (None, text),
                };
                let mut table = InlineTable::new();
                table.insert(
                    "outline",
                    outline(points).filter(|v| !v.as_array().is_some_and(Array::is_empty))?,
                );
                let (from, to) = range.unwrap_or_default();
                for (key, text) in [("min_z", from), ("max_z", to)] {
                    if !text.trim().is_empty() {
                        table.insert(key, real_to_toml(*numbers(text, |_| false)?.first()?));
                    }
                }
                Some(table.into())
            };
            let volumes = text.split(['|', '\n']).filter(|text| !text.trim().is_empty());
            Toml::Array(volumes.map(volume).collect::<Option<Array>>()?)
        }
        Form::Thumbnails => {
            let thumbnail = |text: &str| -> Option<Toml> {
                let (size, format) = text.trim().split_once('/').map_or((text, None), |(a, b)| (a, Some(b)));
                let (width, height) = size.trim().split_once('x')?;
                let mut table = InlineTable::new();
                let size =
                    [width, height].map(|text| text.trim().parse::<f64>().ok().filter(|v| v.is_finite()));
                table.insert("size", array(size.into_iter().collect::<Option<Vec<_>>>()?));
                if let Some(format) = format {
                    let format = ThumbnailFormat::from_name(&format.trim().to_ascii_uppercase())?;
                    table.insert("format", format.canonical().into());
                }
                Some(table.into())
            };
            let items = text.split(',').filter(|text| !text.trim().is_empty());
            Toml::Array(items.map(thumbnail).collect::<Option<Array>>()?)
        }
        Form::Ramming => {
            let (steps, curve) = text.split_once('|')?;
            let is_blank = |c: char| c == ' ';
            let (steps, curve) = (numbers(steps, is_blank)?, numbers(curve, is_blank)?);
            let [width, spacing, flow @ ..] = &steps[..] else { return None };
            if curve.len() % 2 != 0 {
                return None;
            }
            let mut table = InlineTable::new();
            table.insert("line_width", percentage_to_toml(*width));
            table.insert("line_spacing", percentage_to_toml(*spacing));
            table.insert("flow", array(flow.to_vec()));
            table.insert("curve", Toml::Array(curve.chunks(2).map(|pair| array(pair.to_vec())).collect()));
            table.into()
        }
    })
}

/// Reverses [`unpack`].
fn pack(form: Form, toml: &Toml, index: usize) -> Option<String> {
    let join = |numbers: Vec<f64>, separator: &str| {
        numbers.into_iter().map(number).collect::<Vec<_>>().join(separator)
    };
    let outline = |toml: &Toml| -> Option<String> {
        let points = outline(toml)?.into_iter().map(|p| join(p.to_array().to_vec(), "x"));
        Some(points.collect::<Vec<_>>().join(","))
    };
    let items = |each: &dyn Fn(&Toml) -> Option<String>, separator: &str| -> Option<String> {
        let texts = toml.as_array()?.iter().map(each).collect::<Option<Vec<_>>>()?;
        Some(texts.join(separator))
    };
    /// The values under `keys`, unless there are others as well.
    fn fields<'a, const N: usize>(toml: &'a Toml, keys: [&str; N]) -> Option<[Option<&'a Toml>; N]> {
        let table = toml.as_inline_table()?;
        table.iter().all(|(key, _)| keys.contains(&key)).then(|| keys.map(|key| table.get(key)))
    }
    match form {
        Form::Plain | Form::BedType => None,
        Form::Numbers => reals(toml).map(|numbers| join(numbers, " ")),
        Form::Pair => {
            let pair = reals(toml).filter(|pair| pair.len() == 2)?;
            // Orca shows the pairs of a list as lines of text, one after the other.
            Some(format!("{}{}", if index > 0 { "\n" } else { "" }, join(pair, ",")))
        }
        Form::Triples => {
            items(&|v| reals(v).filter(|numbers| numbers.len() == 3).map(|numbers| join(numbers, ",")), "\n")
        }
        Form::Outline => outline(toml),
        Form::Volumes => {
            let volume = |toml: &Toml| -> Option<String> {
                let [points, from, to] = fields(toml, ["outline", "min_z", "max_z"])?;
                let mut text = String::new();
                if from.or(to).is_some() {
                    let limit = |v: Option<&Toml>| v.map_or(Some(String::new()), |v| real(v).map(number));
                    write!(text, "{}..{};", limit(from)?, limit(to)?).expect("strings take everything");
                }
                Some(text + &outline(points?).filter(|points| !points.is_empty())?)
            };
            items(&volume, "|")
        }
        Form::Thumbnails => {
            let thumbnail = |toml: &Toml| -> Option<String> {
                let [size, format] = fields(toml, ["size", "format"])?;
                let mut text = join(reals(size?).filter(|size| size.len() == 2)?, "x");
                if let Some(format) = format {
                    write!(text, "/{}", ThumbnailFormat::from_canonical(format.as_str()?)?.name())
                        .expect("strings take everything");
                }
                Some(text)
            };
            items(&thumbnail, ", ")
        }
        Form::Ramming => {
            let [width, spacing, flow, curve] =
                fields(toml, ["line_width", "line_spacing", "flow", "curve"])?;
            let mut steps = vec![percentage(width?.as_str()?)?, percentage(spacing?.as_str()?)?];
            steps.extend(reals(flow?)?);
            let curve = curve?.as_array()?.iter().map(|pair| reals(pair).filter(|pair| pair.len() == 2));
            let curve = curve.collect::<Option<Vec<_>>>()?.concat();
            Some(format!("{}| {}", join(steps, " "), join(curve, " ")))
        }
    }
}
