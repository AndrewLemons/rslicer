//! Values as numbers, so that a million of them can be compared and kept.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use rslicer_config::Value;

/// Marks a value in [`Values`]. Equal values have equal marks.
pub type ValueId = u32;

#[derive(Default)]
pub struct Values {
    values: Vec<Value>,
    known: HashMap<u64, Vec<ValueId>>,
}

impl Values {
    pub fn intern(&mut self, value: Value) -> ValueId {
        let same = self.known.entry(fingerprint(&value)).or_default();
        if let Some(id) = same.iter().find(|id| self.values[**id as usize] == value) {
            return *id;
        }
        let id = self.values.len() as ValueId;
        same.push(id);
        self.values.push(value);
        id
    }

    pub fn get(&self, id: ValueId) -> &Value {
        &self.values[id as usize]
    }

    pub fn is_nil(&self, id: ValueId) -> bool {
        self.get(id).is_nil()
    }

    /// How much of a file the value takes, where a number counts as one: long texts are worth sharing.
    pub fn weight(&self, id: ValueId) -> f32 {
        let length = match self.get(id) {
            Value::Str(text) => text.len(),
            Value::Strs(list) => list.iter().map(|text| text.len()).sum(),
            Value::Points(list) => list.len() * 8,
            _ => 0,
        };
        1.0 + (length as f32 / 100.0).min(5.0)
    }
}

/// Equal values have equal fingerprints. The converse only holds nearly always.
fn fingerprint(value: &Value) -> u64 {
    let mut hasher = DefaultHasher::new();
    match value {
        // `-0` equals `0`, but reads differently.
        Value::Float(v) => (v + 0.0).to_bits().hash(&mut hasher),
        Value::Floats(list) => {
            list.iter().for_each(|v| v.map(|v| (v + 0.0).to_bits()).hash(&mut hasher));
        }
        Value::Str(text) => text.hash(&mut hasher),
        Value::Strs(list) => list.iter().for_each(|text| text.hash(&mut hasher)),
        Value::Bool(v) => v.hash(&mut hasher),
        Value::Int(v) => v.hash(&mut hasher),
        other => format!("{other:?}").replace("-0.0", "0.0").hash(&mut hasher),
    }
    std::mem::discriminant(value).hash(&mut hasher);
    hasher.finish()
}
