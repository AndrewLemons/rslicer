//! How a preset combines with its parent.

use rslicer_config::variants::{Table, apply_child, fit_to_tables, is_filament_override, set_extruder_count};
use rslicer_config::{DynamicConfig, Lookup, OptionId, keys};

use crate::kind::Kind;

/// Layers a vendor preset over its parent. Unlike in user presets, lists replace the parent's as a whole.
///
/// Orca: PresetBundle.cpp::resolve_vendor_preset
pub fn derive(
    kind: Kind,
    parent: &DynamicConfig,
    includes: &[DynamicConfig],
    own: &DynamicConfig,
) -> DynamicConfig {
    let mut config = parent.clone();
    for layer in includes.iter().chain([own]) {
        // Wholly unset lists of variants stand for the parent's, except for overrides, which they turn off. Settings
        // that belong to another kind of preset are ignored.
        let is_stated =
            |id: OptionId| kind.has(id) && !(layer.value(id).is_some_and(|v| v.is_nil()) && inherits_nil(id));
        config.apply_only(layer, layer.ids().filter(|id| is_stated(*id)));
    }
    config
}

/// Whether `nil` in a list means the parent's value.
pub(crate) fn inherits_nil(id: OptionId) -> bool {
    Table::of(id).is_some() && !is_filament_override(id)
}

/// Gives all lists of a preset the length they need.
///
/// Orca: Preset.cpp::extend_default_config_length, Preset::normalize
pub fn normalize(kind: Kind, config: &mut DynamicConfig) {
    match kind {
        Kind::Printer if !config.get_or_default(keys::SINGLE_EXTRUDER_MULTI_MATERIAL) => {
            let nozzles = config.get_or_default(keys::NOZZLE_DIAMETER).len();
            set_extruder_count(config, nozzles);
        }
        Kind::Filament => {
            let count = config.get_or_default(keys::FILAMENT_DIAMETER).len();
            let is_per_filament = |id: &OptionId| {
                id.def().is_list
                    && Table::of(*id).is_none()
                    && !id.key().starts_with("filament_dev_")
                    && ![keys::COMPATIBLE_PRINTERS.id, keys::COMPATIBLE_PRINTS.id].contains(id)
            };
            for id in config.ids().filter(is_per_filament).collect::<Vec<_>>() {
                let Some(value) = config.value(id).filter(|v| v.list_len() != Some(count)) else { continue };
                let resized = value.resized(count, id.default_value());
                config.set_value(id, resized).expect("the type stays the same");
            }
        }
        _ => {}
    }
}

/// Completes a vendor preset after [`derive`]. Only presets that users can choose are normalized.
pub fn complete(kind: Kind, config: &mut DynamicConfig, is_visible: bool) {
    fit_to_tables(config, true);
    if is_visible {
        normalize(kind, config);
    }
}

/// What a preset that others include hands to them: the values that differ from the defaults.
pub fn stated(kind: Kind, config: &DynamicConfig) -> DynamicConfig {
    let changed = config.diff(kind.defaults());
    let mut stated = DynamicConfig::new();
    stated.apply_only(config, changed);
    stated
}

/// Layers a user's preset over its parent, or over the defaults. Slots of lists that it leaves unset follow the parent.
///
/// Orca: Preset.cpp::PresetCollection::resolve_user_preset
pub fn derive_user(kind: Kind, parent: Option<&DynamicConfig>, own: &DynamicConfig) -> DynamicConfig {
    let mut own = own.clone();
    own.retain(|id, _| kind.has(id));
    let mut config;
    match parent {
        Some(parent) => {
            config = parent.clone();
            let nozzles =
                |config: &DynamicConfig| config.get(keys::NOZZLE_DIAMETER).map_or(0, |list| list.len());
            if kind == Kind::Printer && nozzles(&own) > nozzles(parent) {
                set_extruder_count(&mut config, nozzles(&own));
            }
            fit_to_tables(&mut own, false);
            apply_child(&mut config, &own, kind.table());
            if kind == Kind::Printer {
                fit_to_tables(&mut config, false);
            }
        }
        None => {
            config = kind.defaults().clone();
            config.apply(&own);
            fit_to_tables(&mut config, true);
        }
    }
    normalize(kind, &mut config);
    config
}
