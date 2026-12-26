//! What lists and searches need to know about the presets of a library, without their settings.

use rslicer_config::{Value, keys};
use serde::{Deserialize, Serialize};

use crate::facts::Conditions;
use crate::names::{Kind, PresetId, Reference, folder};
use crate::preset::{Preset, PrinterSection, Section};

/// A preset in the index of a library.
///
/// This is what its own file states. [`Libraries::summary`](crate::Libraries::summary) adds what it inherits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: PresetId,
    pub name: Box<str>,
    pub extends: Option<Reference>,
    pub is_abstract: bool,
    pub formerly: Box<[PresetId]>,
    /// `[for]`; `None` if it is offered where the parent is.
    pub offered_for: Option<Box<[Conditions]>>,
    pub replaces: Option<Reference>,
    pub section: Section,
    /// Each `[when.printer]`, with what it asks for.
    pub when: Box<[(Conditions, PrinterSection)]>,
    pub shown: Shown,
    /// Where the file is in the library, if that does not follow from the id.
    pub(crate) path: Option<Box<str>>,
}

/// Settings that lists show.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Shown {
    /// The maker of a filament or a printer.
    pub brand: Option<Box<str>>,
    /// Of filaments: `PLA`, `PETG` and so on.
    pub material: Option<Box<str>>,
    /// Of processes, in mm.
    pub layer_height: Option<f64>,
}

impl Entry {
    /// Describes a preset whose file is at `path` in its library.
    pub(crate) fn new(preset: &Preset, path: &str) -> Self {
        Self {
            id: preset.id.clone(),
            name: preset.name.as_str().into(),
            extends: preset.extends.clone(),
            is_abstract: preset.is_abstract,
            formerly: preset.formerly.as_slice().into(),
            offered_for: preset.offered_for.clone().map(Into::into),
            replaces: preset.replaces.clone(),
            section: preset.section.clone(),
            when: (preset.when.iter())
                .filter_map(|when| {
                    Some((when.conditions.clone(), PrinterSection::clone(when.printer.as_ref()?)))
                })
                .collect(),
            shown: Shown::new(preset),
            path: (path != usual_path(preset.kind(), &preset.id)).then(|| path.into()),
        }
    }

    pub fn kind(&self) -> Kind {
        self.section.kind()
    }

    /// Where the file is in the library, with `/` between folders.
    pub fn path(&self) -> String {
        self.path.as_deref().map_or_else(|| usual_path(self.kind(), &self.id), Into::into)
    }
}

/// Where the file of a preset belongs in a library.
pub fn usual_path(kind: Kind, id: &PresetId) -> String {
    format!("{}/{id}.toml", folder(kind))
}

impl Shown {
    fn new(preset: &Preset) -> Self {
        let find = |id| preset.settings.iter().rev().find(|one| one.id == id).map(|one| &one.value);
        let text = |id| match find(id)? {
            Value::Str(text) => Some(text.as_ref().into()),
            Value::Strs(list) => list.first().map(|text| text.as_ref().into()),
            _ => None,
        };
        match preset.kind() {
            Kind::Printer => {
                let Section::Printer(section) = &preset.section else {
                    unreachable!("the kind is that of the section")
                };
                Self { brand: section.maker.as_deref().map(Into::into), ..Self::default() }
            }
            Kind::Filament => Self {
                brand: text(keys::MATERIAL_VENDOR.id),
                material: text(keys::MATERIAL_TYPE.id),
                layer_height: None,
            },
            Kind::Process => Self {
                layer_height: match find(keys::LAYER_HEIGHT.id) {
                    Some(Value::Float(height)) => Some(*height),
                    _ => None,
                },
                ..Self::default()
            },
        }
    }

    pub(crate) fn inherit(&mut self, parent: &Self) {
        if self.brand.is_none() {
            self.brand.clone_from(&parent.brand);
        }
        if self.material.is_none() {
            self.material.clone_from(&parent.material);
        }
        self.layer_height = self.layer_height.or(parent.layer_height);
    }
}
