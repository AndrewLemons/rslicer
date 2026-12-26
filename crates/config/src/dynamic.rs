//! Sparse configs keyed by option, for presets, overrides, files and the user interface.

use crate::option::{Key, OptionDef, OptionId};
use crate::text;
use crate::value::{FloatOrPercent, Setting, Value};

/// Anything option values can be looked up in.
pub trait Lookup {
    fn value(&self, id: OptionId) -> Option<&Value>;

    fn contains(&self, id: impl Into<OptionId>) -> bool
    where
        Self: Sized,
    {
        self.value(id.into()).is_some()
    }

    /// The value of an option, if it is set.
    fn get<T: Setting>(&self, key: Key<T>) -> Option<T>
    where
        Self: Sized,
    {
        key.read(self.value(key.id)?)
    }

    /// The value of an option, or its default.
    fn get_or_default<T: Setting>(&self, key: Key<T>) -> T
    where
        Self: Sized,
    {
        self.get(key).unwrap_or_else(|| key.default_value())
    }

    /// The value of a number option in absolute terms, following [`OptionDef::ratio_over`](crate::OptionDef::ratio_over)
    /// for percentages. For lists, `index` selects the element. `None` if the option or the one it refers to is not set
    /// or not a number.
    ///
    /// Orca: Config.cpp::ConfigBase::get_abs_value
    fn abs_value(&self, id: OptionId, index: usize) -> Option<f64> {
        let def = id.def();
        let amount = amount_at(self.value(id)?, index)?;
        if let Some(other) = def.zero_is.filter(|_| amount.number() == 0.0) {
            return self.abs_value(other, 0);
        }
        match (amount, def.ratio_over) {
            (FloatOrPercent::Value(v), _) => Some(v),
            (FloatOrPercent::Percent(v), None) => Some(v / 100.0),
            (percent, Some(over)) => Some(percent.over(self.abs_value(over, index)?)),
        }
    }
}

/// The number at `index` of a scalar or list value.
fn amount_at(value: &Value, index: usize) -> Option<FloatOrPercent> {
    fn at<T: Copy>(list: &[Option<T>], index: usize) -> Option<T> {
        list.get(index).or_else(|| list.first()).copied().flatten()
    }
    Some(match value {
        Value::Int(v) => FloatOrPercent::Value(*v as f64),
        Value::Float(v) => FloatOrPercent::Value(*v),
        Value::Percent(v) => FloatOrPercent::Percent(v.0),
        Value::FloatOrPercent(v) => *v,
        Value::Ints(v) => FloatOrPercent::Value(at(v, index)? as f64),
        Value::Floats(v) => FloatOrPercent::Value(at(v, index)?),
        Value::Percents(v) => FloatOrPercent::Percent(at(v, index)?.0),
        Value::FloatsOrPercents(v) => at(v, index)?,
        _ => return None,
    })
}

/// Configs stacked on each other: the first one that has an option decides.
pub struct Layers<'a>(pub &'a [&'a dyn Lookup]);

impl Lookup for Layers<'_> {
    fn value(&self, id: OptionId) -> Option<&Value> {
        self.0.iter().find_map(|layer| layer.value(id))
    }
}

/// The value of every option is its default.
pub struct Defaults;

impl Lookup for Defaults {
    fn value(&self, id: OptionId) -> Option<&Value> {
        Some(id.default_value())
    }
}

/// A value was not usable for an option.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum SetError {
    #[error("unknown option `{0}`")]
    UnknownOption(String),
    #[error("invalid value for {id}: `{text}`")]
    Malformed { id: OptionId, text: String },
    #[error("{id} cannot hold {value:?}")]
    WrongType { id: OptionId, value: Value },
}

/// A sparse set of option values, sorted by id.
///
/// Cloning is cheap: long lists and strings are shared.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DynamicConfig {
    values: Vec<(OptionId, Value)>,
}

impl Lookup for DynamicConfig {
    fn value(&self, id: OptionId) -> Option<&Value> {
        self.position(id).ok().map(|i| &self.values[i].1)
    }
}

impl DynamicConfig {
    pub fn new() -> Self {
        Self::default()
    }

    /// Every option at its default.
    pub fn defaults() -> Self {
        OptionId::all().map(|id| (id, id.default_value().clone())).collect()
    }

    fn position(&self, id: OptionId) -> Result<usize, usize> {
        self.values.binary_search_by_key(&id, |(id, _)| *id)
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (OptionId, &Value)> {
        self.values.iter().map(|(id, v)| (*id, v))
    }

    pub fn ids(&self) -> impl Iterator<Item = OptionId> {
        self.values.iter().map(|(id, _)| *id)
    }

    pub fn set<T: Setting>(&mut self, key: Key<T>, value: T) {
        self.insert(key.id, value.to_value());
    }

    /// Sets a value whose type is only known at run time.
    pub fn set_value(&mut self, id: OptionId, value: Value) -> Result<(), SetError> {
        if !same_type(id.default_value(), &value, id) {
            return Err(SetError::WrongType { id, value });
        }
        self.insert(id, value);
        Ok(())
    }

    /// Sets an option from its text form.
    pub fn set_text(&mut self, id: OptionId, text: &str) -> Result<(), SetError> {
        self.set_parsed(id, text, text::parse_value)
    }

    /// As [`set_text`](Self::set_text), with choices as Orca spells them.
    pub fn set_orca_text(&mut self, id: OptionId, text: &str) -> Result<(), SetError> {
        self.set_parsed(id, text, text::parse_orca)
    }

    fn set_parsed(
        &mut self,
        id: OptionId,
        text: &str,
        parse: impl Fn(&OptionDef, &str) -> Option<Value>,
    ) -> Result<(), SetError> {
        let value = parse(id.def(), text).ok_or_else(|| SetError::Malformed { id, text: text.to_owned() })?;
        self.insert(id, value);
        Ok(())
    }

    /// The text form of an option's value.
    pub fn text(&self, id: impl Into<OptionId>) -> Option<String> {
        self.value(id.into()).map(text::format_value)
    }

    /// As [`text`](Self::text), with choices as Orca spells them.
    pub fn orca_text(&self, id: impl Into<OptionId>) -> Option<String> {
        let id = id.into();
        self.value(id).map(|value| text::format_orca(id.def(), value))
    }

    /// What Orca knows of these settings, under its names and in the order of those.
    pub fn orca_settings(&self) -> Vec<(&'static str, OptionId, &Value)> {
        let mut named: Vec<_> =
            self.iter().filter_map(|(id, value)| Some((id.orca_name()?, id, value))).collect();
        named.sort_unstable_by_key(|(name, ..)| *name);
        named
    }

    pub(crate) fn insert(&mut self, id: OptionId, value: Value) {
        match self.position(id) {
            Ok(i) => self.values[i].1 = value,
            Err(i) => self.values.insert(i, (id, value)),
        }
    }

    pub fn remove(&mut self, id: impl Into<OptionId>) -> Option<Value> {
        self.position(id.into()).ok().map(|i| self.values.remove(i).1)
    }

    pub fn retain(&mut self, mut keep: impl FnMut(OptionId, &Value) -> bool) {
        self.values.retain(|(id, v)| keep(*id, v));
    }

    /// Takes over all values of `other`.
    pub fn apply(&mut self, other: &DynamicConfig) {
        let old = std::mem::take(&mut self.values);
        let mut merged = Vec::with_capacity(old.len().max(other.len()));
        let mut theirs = other.values.iter().peekable();
        for (id, value) in old {
            while let Some(entry) = theirs.next_if(|(other, _)| *other < id) {
                merged.push(entry.clone());
            }
            merged.push(match theirs.next_if(|(other, _)| *other == id) {
                Some(entry) => entry.clone(),
                None => (id, value),
            });
        }
        merged.extend(theirs.cloned());
        self.values = merged;
    }

    /// Takes over the values `source` has for `ids`.
    pub fn apply_only(&mut self, source: &impl Lookup, ids: impl IntoIterator<Item = OptionId>) {
        for id in ids {
            if let Some(value) = source.value(id) {
                self.insert(id, value.clone());
            }
        }
    }

    /// The options set in both configs, with different values.
    pub fn diff(&self, other: &impl Lookup) -> Vec<OptionId> {
        self.common(other).filter(|(_, a, b)| a != b).map(|(id, ..)| id).collect()
    }

    /// The options set in both configs, with the same value.
    pub fn equal(&self, other: &impl Lookup) -> Vec<OptionId> {
        self.common(other).filter(|(_, a, b)| a == b).map(|(id, ..)| id).collect()
    }

    fn common<'a>(
        &'a self,
        other: &'a impl Lookup,
    ) -> impl Iterator<Item = (OptionId, &'a Value, &'a Value)> {
        self.iter().filter_map(|(id, a)| other.value(id).map(|b| (id, a, b)))
    }

    /// Releases spare memory; worthwhile for configs that are kept.
    pub fn shrink(&mut self) {
        self.values.shrink_to_fit();
    }
}

impl FromIterator<(OptionId, Value)> for DynamicConfig {
    /// Later values win over earlier ones for the same option.
    fn from_iter<I: IntoIterator<Item = (OptionId, Value)>>(iter: I) -> Self {
        let mut values: Vec<_> = iter.into_iter().collect();
        values.sort_by_key(|(id, _)| *id);
        values.dedup_by(|later, kept| {
            later.0 == kept.0 && {
                std::mem::swap(&mut later.1, &mut kept.1);
                true
            }
        });
        Self { values }
    }
}

fn same_type(expected: &Value, value: &Value, id: OptionId) -> bool {
    use crate::option::Kind;
    let enum_ok = |v: crate::value::EnumValue| matches!(id.def().kind, Kind::Enum(info) if info.type_name == v.info().type_name);
    std::mem::discriminant(expected) == std::mem::discriminant(value)
        && (id.def().nullable || !value.has_nil())
        && match value {
            Value::Enum(v) => enum_ok(*v),
            Value::Enums(v) => v.iter().flatten().all(|v| enum_ok(*v)),
            _ => true,
        }
}
