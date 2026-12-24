//! Where templates find their variables.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::dynamic::{Defaults, DynamicConfig, Layers, Lookup};
use crate::option::OptionId;
use crate::value::Value;

/// A set of named values. `id` is the option that `name` stands for, if there is one.
pub trait Vars {
    fn var(&self, name: &str, id: Option<OptionId>) -> Option<&Value>;

    /// The tags of [`Variables::set_deferred`].
    fn deferred_tags(&self) -> &[Arc<str>] {
        &[]
    }
}

impl Vars for DynamicConfig {
    fn var(&self, _: &str, id: Option<OptionId>) -> Option<&Value> {
        self.value(id?)
    }
}

impl Vars for Layers<'_> {
    fn var(&self, _: &str, id: Option<OptionId>) -> Option<&Value> {
        self.value(id?)
    }
}

impl Vars for Defaults {
    fn var(&self, _: &str, id: Option<OptionId>) -> Option<&Value> {
        self.value(id?)
    }
}

/// Variables with any name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Variables {
    values: BTreeMap<Arc<str>, Value>,
    deferred: Vec<Arc<str>>,
}

impl Variables {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&mut self, name: &str, value: impl Into<Value>) {
        let value = value.into();
        // Most variables are set again and again, for each layer or tool change.
        match self.values.get_mut(name) {
            Some(old) => *old = value,
            None => drop(self.values.insert(name.into(), value)),
        }
    }

    /// Sets a value that is known only when the G-code is complete. Templates print `tag`, to be replaced later. Using
    /// it in a calculation or comparison is an error.
    pub fn set_deferred(&mut self, name: &str, tag: &str) {
        self.set(name, tag);
        if !self.deferred.iter().any(|t| **t == *tag) {
            self.deferred.push(tag.into());
        }
    }

    pub fn get(&self, name: &str) -> Option<&Value> {
        self.values.get(name)
    }

    pub(super) fn get_mut(&mut self, name: &str) -> Option<&mut Value> {
        self.values.get_mut(name)
    }

    pub fn remove(&mut self, name: &str) -> Option<Value> {
        self.values.remove(name)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.values.iter().map(|(name, value)| (&**name, value))
    }

    /// Takes over all variables of `other`.
    pub fn extend(&mut self, other: &Variables) {
        self.values.extend(other.values.iter().map(|(name, value)| (name.clone(), value.clone())));
        for tag in &other.deferred {
            if !self.deferred.contains(tag) {
                self.deferred.push(tag.clone());
            }
        }
    }
}

impl Vars for Variables {
    fn var(&self, name: &str, _: Option<OptionId>) -> Option<&Value> {
        self.get(name)
    }

    fn deferred_tags(&self) -> &[Arc<str>] {
        &self.deferred
    }
}
