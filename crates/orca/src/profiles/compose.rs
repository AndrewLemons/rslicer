//! Joining presets into the config that is sliced and stored in projects.

use rslicer_config::variants::collect_drying_options;
use rslicer_config::{DynamicConfig, List, Lookup, OptionId, Source, Value, keys};

use super::preset::Preset;
use crate::kind::Kind;

/// A chosen preset with the changes made since.
pub(crate) struct Part<'a> {
    pub preset: &'a Preset,
    pub config: &'a DynamicConfig,
}

impl Part<'_> {
    /// The keys that differ from the parent, or for complete presets from the preset as saved.
    fn changed(&self) -> String {
        let base = self.preset.parent.as_ref().map_or(&self.preset.config, |parent| &parent.config);
        let changed = super::preset::changes(self.config, base);
        changed.iter().map(|id| id.key()).collect::<Vec<_>>().join(";")
    }

    fn inherits(&self) -> &str {
        self.preset.parent.as_ref().map_or("", |parent| &parent.name)
    }

    fn text(&self, id: OptionId) -> String {
        self.config.text(id).unwrap_or_default()
    }
}

/// Orca: PresetBundle.cpp::full_fff_config
pub(crate) fn compose(
    printer: &Part,
    process: &Part,
    filaments: &[Part],
    project: &DynamicConfig,
) -> DynamicConfig {
    let count = filaments.len();
    let mut out = DynamicConfig::defaults();
    out.apply(process.config);
    out.apply(&join_filaments(filaments));
    out.apply(printer.config);
    out.apply(project);

    // These mean something different in each kind of preset.
    for id in [
        keys::COMPATIBLE_PRINTS.id,
        keys::COMPATIBLE_PRINTS_CONDITION.id,
        keys::COMPATIBLE_PRINTERS.id,
        keys::COMPATIBLE_PRINTERS_CONDITION.id,
        keys::INHERITS.id,
        keys::DIFFERENT_SETTINGS_TO_SYSTEM.id,
    ] {
        out.remove(id);
    }
    clamp_filaments(&mut out, count);

    let names = |list: Vec<&str>| list.into_iter().map(Into::into).collect::<List<_>>();
    out.set(keys::PRINT_SETTINGS_ID, process.preset.name.clone());
    out.set(keys::PRINTER_SETTINGS_ID, printer.preset.name.clone());
    out.set(keys::FILAMENT_SETTINGS_ID, filaments.iter().map(|f| f.preset.name.clone()).collect());
    out.set(keys::FILAMENT_IDS, filaments.iter().map(|f| f.preset.filament_id.clone()).collect());
    let map = out.get(keys::FILAMENT_MAP).unwrap_or_default();
    out.set(keys::FILAMENT_MAP, (0..count).map(|i| map.get(i).copied().unwrap_or(1)).collect());

    let parts = || std::iter::once(process).chain(filaments).chain([printer]);
    let printers = keys::COMPATIBLE_PRINTERS_CONDITION.id;
    let processes = keys::COMPATIBLE_PRINTS_CONDITION.id;
    let printer_conditions: Vec<_> = parts().take(count + 1).map(|part| part.text(printers)).collect();
    let process_conditions: Vec<_> = filaments.iter().map(|part| part.text(processes)).collect();
    let changed: Vec<_> = parts().map(Part::changed).collect();
    for (key, list) in [
        (keys::COMPATIBLE_MACHINE_EXPRESSION_GROUP, names(printer_conditions.iter().map(|s| &**s).collect())),
        (keys::COMPATIBLE_PROCESS_EXPRESSION_GROUP, names(process_conditions.iter().map(|s| &**s).collect())),
        (keys::INHERITS_GROUP, names(parts().map(Part::inherits).collect())),
        (keys::DIFFERENT_SETTINGS_TO_SYSTEM, names(changed.iter().map(|s| &**s).collect())),
        (keys::PRINT_COMPATIBLE_PRINTERS, process.config.get(keys::COMPATIBLE_PRINTERS).unwrap_or_default()),
    ] {
        if list.iter().any(|text| !text.is_empty()) {
            out.set(key, list);
        }
    }
    out
}

/// The settings of all filaments, one after the other in each list.
fn join_filaments(filaments: &[Part]) -> DynamicConfig {
    let Some(first) = filaments.first() else { return Kind::Filament.defaults().clone() };
    let mut out = first.config.clone();
    let ids: Vec<_> = out.ids().filter(|id| id.def().is_list).collect();
    for id in ids {
        let values = filaments.iter().filter_map(|f| f.config.value(id));
        let joined = values.map(Value::clone).reduce(|all, next| append(&all, &next));
        if let Some(value) = joined {
            out.set_value(id, value).expect("the values are of this option");
        }
    }
    let variants = |part: &Part| part.config.get_or_default(keys::FILAMENT_EXTRUDER_VARIANT).len();
    let slots = filaments.iter().zip(1..).flat_map(|(part, index)| vec![index; variants(part)]);
    out.set(keys::FILAMENT_SELF_INDEX, slots.collect());
    let configs: Vec<_> = filaments.iter().map(|part| part.config).collect();
    collect_drying_options(&mut out, &configs, |_| false);
    out
}

fn append(list: &Value, more: &Value) -> Value {
    let len = |value: &Value| value.list_len().unwrap_or(0);
    let own = (0..len(list)).map(Source::This);
    list.assemble(more, own.chain((0..len(more)).map(Source::Other))).unwrap_or_else(|| list.clone())
}

/// Resets features that are to be printed with filaments that do not exist.
fn clamp_filaments(config: &mut DynamicConfig, count: usize) {
    let count = count as i32;
    for key in [keys::SUPPORT_FILAMENT, keys::SUPPORT_INTERFACE_FILAMENT, keys::WIPE_TOWER_FILAMENT] {
        let filament = config.get_or_default(key);
        config.set(key, filament.clamp(0, count));
    }
    for key in [
        keys::OUTER_WALL_FILAMENT_ID,
        keys::INNER_WALL_FILAMENT_ID,
        keys::SPARSE_INFILL_FILAMENT_ID,
        keys::INTERNAL_SOLID_FILAMENT_ID,
        keys::TOP_SURFACE_FILAMENT_ID,
        keys::BOTTOM_SURFACE_FILAMENT_ID,
    ] {
        if !(0..=count).contains(&config.get_or_default(key)) {
            config.set(key, 0);
        }
    }
}
