//! What a project from a file changes that can damage a printer: heat, the height of the nozzle, limits and G-code. The user
//! hears of it once, when the project is opened, and not again for values that they agreed to or saved themselves.
//!
//! Ordinary changes are none of it, so there is room above what the preset has.

use rslicer_config::{CustomGcodeKind, Kind as Form, Value, text};
use rslicer_presets::{Origin, Preset};
use sha2::{Digest, Sha256};

use super::own_settings::{label, short, value_text};
use super::*;

/// A filament may be printed this much hotter than usual, in °C.
const NOZZLE_ROOM: f64 = 30.0;
const BED_ROOM: f64 = 20.0;
const CHAMBER_ROOM: f64 = 15.0;
/// The nozzle may come this much closer to the bed, in mm.
const Z_ROOM: f64 = 0.15;
/// The printer may be allowed to be this much faster.
const LIMIT_ROOM: f64 = 1.1;

/// The worst first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Danger {
    Nozzle,
    Bed,
    Chamber,
    Height,
    Limit,
    Shape,
    Gcode,
}

fn danger(id: OptionId) -> Option<Danger> {
    let key = id.key();
    Some(match key {
        "nozzle_temperature"
        | "nozzle_temperature_initial_layer"
        | "idle_temperature"
        | "filament_flush_temp"
        | "filament_flush_temp_fast"
        | "filament_tower_interface_print_temp" => Danger::Nozzle,
        _ if key.ends_with("_plate_temp") || key.ends_with("_plate_temp_initial_layer") => Danger::Bed,
        "chamber_temperature" | "chamber_temperatures" | "chamber_minimal_temperature" => Danger::Chamber,
        "z_offset" => Danger::Height,
        "printable_area" | "printable_height" | "extruder_printable_area" | "extruder_printable_height" => {
            Danger::Shape
        }
        "bed_exclude_area" => Danger::Shape,
        _ if key.starts_with("machine_max_") => Danger::Limit,
        _ if key.ends_with("gcode") && matches!(id.def().kind, Form::String) => Danger::Gcode,
        _ => return None,
    })
}

/// Whether a wrong value can damage a printer or start a fire.
pub fn is_risky(id: OptionId) -> bool {
    danger(id).is_some() || matches!(id.key(), "fan_max_speed" | "fan_min_speed")
}

/// Whose setting it is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Owner {
    Printer,
    Process,
    Filament(usize),
    Plate(PlateId),
}

/// One thing that a project changes.
#[derive(Clone, PartialEq, Debug)]
pub struct Risk {
    /// "Nozzle temperature of filament 1: 300 °C instead of 220 °C".
    pub text: String,
    danger: Danger,
    fix: Fixing,
    /// Stands for exactly this value.
    fingerprint: String,
}

#[derive(Clone, PartialEq, Debug)]
enum Fixing {
    /// Take this value.
    Set(Owner, OptionId, Value),
    /// Use what the print has.
    Clear(PlateId, OptionId),
    /// Remove the G-code that was inserted at layers.
    Layers(PlateId),
    /// There is nothing to compare with.
    None,
}

/// Shown before anything else can be done with the project.
pub struct RiskQuestion {
    pub risks: Vec<Risk>,
}

fn fingerprint(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    hash.finalize().iter().take(16).map(|byte| format!("{byte:02x}")).collect()
}

/// The preset that a choice builds on, if it does not come from the file itself. The user's own are as good as those of
/// vendors.
fn trusted(choice: &Choice) -> Option<&Preset> {
    let mut preset = &choice.preset;
    while matches!(preset.origin, Origin::Project | Origin::File) {
        preset = preset.parent.as_ref()?;
    }
    Some(preset)
}

/// What is usual for a preset that only the file knows.
fn stand_in(choice: &Choice) -> DynamicConfig {
    let mut base = choice.preset.kind.defaults().clone();
    if choice.preset.kind == Kind::Filament {
        let material = choice.get_or_default(keys::FILAMENT_TYPE);
        let material = material.first().map(|name| name.to_uppercase()).unwrap_or_default();
        let is = |names: &[&str]| names.iter().any(|name| material.starts_with(name));
        let (nozzle, bed) = match () {
            () if is(&["PLA", "PVA", "BVOH", "TPU", "HIPS"]) => (220, 65),
            () if is(&["PETG", "PCTG", "ABS", "ASA"]) => (250, 100),
            () => (290, 110),
        };
        base.set(keys::NOZZLE_TEMPERATURE, [nozzle].into());
        base.set(keys::NOZZLE_TEMPERATURE_RANGE_HIGH, [nozzle].into());
        base.set(keys::TEXTURED_PLATE_TEMP, [bed].into());
    }
    base
}

fn numbers(value: Option<&Value>) -> Vec<f64> {
    let Some(value) = value else { return Vec::new() };
    let items = text::list_items(value).unwrap_or_else(|| vec![text::format_value(value)]);
    items.iter().filter_map(|item| item.trim_end_matches('%').parse().ok()).collect()
}

fn most(values: impl IntoIterator<Item = f64>) -> f64 {
    values.into_iter().fold(0.0, f64::max)
}

/// The corners of the smallest box around areas such as `0x0,256x0`.
fn extent(value: Option<&Value>) -> [f64; 4] {
    let mut extent = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    let text = value.map(text::format_value).unwrap_or_default();
    for point in text.split([',', '#', ';']) {
        let mut parts = point.trim().trim_matches('"').split('x').filter_map(|n| n.parse::<f64>().ok());
        if let (Some(x), Some(y)) = (parts.next(), parts.next()) {
            extent = [extent[0].min(x), extent[1].min(y), extent[2].max(x), extent[3].max(y)];
        }
    }
    extent
}

/// G-code without what makes no difference.
fn squeezed(value: Option<&Value>) -> String {
    let texts = value.map(|value| match value {
        Value::Str(text) => vec![text.to_string()],
        _ => text::list_items(value).unwrap_or_default(),
    });
    let lines = texts.iter().flatten().flat_map(|text| text.lines()).map(str::trim);
    lines.filter(|line| !line.is_empty()).collect::<Vec<_>>().join("\n")
}

/// Whether a value goes further than what the preset has by more than people usually change.
fn is_beyond(kind: Danger, id: OptionId, value: &Value, base: &DynamicConfig) -> bool {
    let usual = base.value(id);
    let there = numbers(Some(value));
    match kind {
        Danger::Nozzle => {
            let usual = most(numbers(base.value(keys::NOZZLE_TEMPERATURE.id)));
            let range = most(numbers(base.value(keys::NOZZLE_TEMPERATURE_RANGE_HIGH.id)));
            most(there) > (usual + NOZZLE_ROOM).max(range + 10.0)
        }
        Danger::Bed => {
            let beds = base.ids().filter(|id| danger(*id) == Some(Danger::Bed));
            let usual = most(beds.flat_map(|id| numbers(base.value(id))));
            most(there) > usual + BED_ROOM
        }
        Danger::Chamber => most(there) > most(numbers(usual)).max(45.0) + CHAMBER_ROOM,
        Danger::Height => {
            let lowest = |values: Vec<f64>| values.into_iter().reduce(f64::min).unwrap_or_default();
            lowest(there) < lowest(numbers(usual)) - Z_ROOM
        }
        Danger::Limit => {
            let usual = numbers(usual);
            let of = |i: usize| usual.get(i).or(usual.first()).copied().unwrap_or(f64::INFINITY);
            there.iter().enumerate().any(|(i, value)| *value > of(i) * LIMIT_ROOM + 1e-6)
        }
        Danger::Shape if id == keys::BED_EXCLUDE_AREA.id => {
            usual.is_some_and(|usual| extent(Some(usual))[0].is_finite() && usual != value)
        }
        Danger::Shape if matches!(id.def().kind, Form::Float) => {
            let usual = numbers(usual);
            !usual.is_empty() && most(there) > most(usual) + 1.0
        }
        Danger::Shape => {
            let (new, old) = (extent(Some(value)), extent(usual));
            let is_wider = new[0] < old[0] - 1.0 || new[1] < old[1] - 1.0;
            old[0].is_finite() && (is_wider || new[2] > old[2] + 1.0 || new[3] > old[3] + 1.0)
        }
        Danger::Gcode => squeezed(Some(value)) != squeezed(usual),
    }
}

/// Whether G-code neither moves nor heats anything. Most filaments of vendors only switch fans, and there is nothing to
/// compare those with that only the file knows.
fn is_calm(value: &Value) -> bool {
    const CALM: [&str; 11] =
        ["M106", "M107", "M142", "M117", "M118", "M73", "M400", "M572", "M900", "G4", "SET_PRESSURE_ADVANCE"];
    let (mut depth, mut commands) = (0, String::new());
    // What is in braces decides or computes, but is no command.
    for c in squeezed(Some(value)).chars() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                commands.push('\n');
            }
            _ if depth <= 0 => commands.push(c),
            _ => {}
        }
    }
    let lines = commands.lines().map(|line| line.split(';').next().unwrap_or_default());
    let words = lines.filter_map(|line| line.split_whitespace().next());
    depth == 0 && words.into_iter().all(|word| CALM.contains(&word.to_uppercase().as_str()))
}

/// The first line that the preset does not have.
fn first_new_line(value: &Value, usual: Option<&Value>) -> Option<String> {
    let (new, old) = (squeezed(Some(value)), squeezed(usual));
    let old: BTreeSet<&str> = old.lines().collect();
    new.lines().find(|line| !old.contains(line) && !line.starts_with(';')).map(short)
}

struct Search {
    found: Vec<Risk>,
}

impl Search {
    fn look(&mut self, owner: Owner, whose: &str, id: OptionId, value: &Value, base: &DynamicConfig) {
        let Some(danger) = danger(id).filter(|danger| is_beyond(*danger, id, value, base)) else { return };
        let usual = base.value(id).unwrap_or_else(|| id.default_value());
        let text = match danger {
            Danger::Gcode => match first_new_line(value, Some(usual)) {
                Some(line) => format!("{}{whose}: has other commands, such as {line}", label(id)),
                None => format!("{}{whose}: some commands are missing", label(id)),
            },
            Danger::Shape if !matches!(id.def().kind, Form::Float) => {
                format!("{}{whose}: another shape", label(id))
            }
            _ => format!(
                "{}{whose}: {} instead of {}",
                label(id),
                value_text(id, value),
                value_text(id, usual)
            ),
        };
        let fingerprint = match danger {
            Danger::Gcode => fingerprint(&[id.key(), &squeezed(Some(value))]),
            _ => fingerprint(&[id.key(), &text::format_value(value), &text::format_value(usual)]),
        };
        let fix = match owner {
            Owner::Plate(plate) => Fixing::Clear(plate, id),
            owner => Fixing::Set(owner, id, usual.clone()),
        };
        self.found.push(Risk { text, danger, fix, fingerprint });
    }
}

/// Everything in a project that goes too far.
fn risks(project: &Project) -> Vec<Risk> {
    let presets = &project.presets;
    let mut search = Search { found: Vec::new() };
    let several = presets.filaments.len() > 1;
    let choices = [(Owner::Printer, &presets.printer), (Owner::Process, &presets.process)];
    let filaments = presets.filaments.iter().enumerate().map(|(i, choice)| (Owner::Filament(i), choice));
    for (owner, choice) in choices.into_iter().chain(filaments) {
        let whose = match owner {
            Owner::Filament(slot) if several => format!(" of filament {}", slot + 1),
            _ => String::new(),
        };
        let Some(base) = trusted(choice).map(|preset| &preset.config) else {
            if owner == Owner::Printer {
                let all: Vec<String> = choice
                    .preset
                    .config
                    .ids()
                    .filter(|id| danger(*id).is_some())
                    .filter_map(|id| Some(format!("{} {}", id.key(), text::format_value(choice.value(id)?))))
                    .collect();
                search.found.push(Risk {
                    text: format!(
                        "The printer “{}” is not known here. Its limits and its G-code are those of the file.",
                        short(&choice.preset.name)
                    ),
                    danger: Danger::Nozzle,
                    fix: Fixing::None,
                    fingerprint: fingerprint(&[&all.join("\n")]),
                });
                continue;
            }
            let base = stand_in(choice);
            for id in choice.preset.config.ids() {
                let is_calm = |value: &Value| danger(id) == Some(Danger::Gcode) && is_calm(value);
                if let Some(value) = choice.value(id).filter(|value| !is_calm(value)) {
                    search.look(owner, &whose, id, value, &base);
                }
            }
            continue;
        };
        for id in choice.preset.config.ids() {
            if let Some(value) = choice.value(id) {
                search.look(owner, &whose, id, value, base);
            }
        }
    }
    let bases: Vec<&DynamicConfig> = [&presets.printer, &presets.process]
        .into_iter()
        .chain(&presets.filaments)
        .map(|choice| trusted(choice).map_or(&choice.preset.config, |preset| &preset.config))
        .collect();
    for plate in &project.document.plates {
        let whose = format!(" on {}", short(&project.document.plate_name(plate.id)));
        for (id, value) in plate.settings.iter() {
            if danger(id).is_none() {
                continue;
            }
            // It holds for all filaments, so the most sensitive one decides.
            let known = bases.iter().filter(|base| base.contains(id));
            let base = known.min_by(|a, b| most(numbers(a.value(id))).total_cmp(&most(numbers(b.value(id)))));
            search.look(
                Owner::Plate(plate.id),
                &whose,
                id,
                value,
                base.copied().unwrap_or(&DynamicConfig::new()),
            );
        }
        let items = plate.custom_gcode.items.iter().filter(|item| item.kind == CustomGcodeKind::Custom);
        let texts: BTreeSet<&str> =
            items.map(|item| item.extra.trim()).filter(|text| !text.is_empty()).collect();
        if let Some(first) = texts.first() {
            let line = short(first.lines().next().unwrap_or_default());
            search.found.push(Risk {
                text: format!("G-code between layers{whose}: {line}"),
                danger: Danger::Gcode,
                fix: Fixing::Layers(plate.id),
                fingerprint: fingerprint(&texts.iter().copied().collect::<Vec<_>>()),
            });
        }
    }
    search.found.sort_by_key(|risk| risk.danger);
    search.found
}

impl Workspace {
    /// Asks about what a project from a file does to the printer, unless the user knows it.
    pub(super) fn look_for_risks(&mut self) {
        let mut risks = risks(self.project());
        risks.retain(|risk| !self.prefs.known_risks.contains(&risk.fingerprint));
        if !risks.is_empty() {
            self.risk_question = Some(RiskQuestion { risks });
        }
    }

    /// What the user saves is what they want.
    pub(super) fn know_risks(&mut self) {
        let known = risks(self.project()).into_iter().map(|risk| risk.fingerprint);
        self.prefs.known_risks.extend(known);
    }

    /// Goes on with the project as it is, or with the values of its presets.
    pub fn answer_risks(&mut self, is_kept: bool) {
        let Some(RiskQuestion { risks }) = self.risk_question.take() else { return };
        if is_kept {
            self.prefs.known_risks.extend(risks.into_iter().map(|risk| risk.fingerprint));
            return;
        }
        self.edit_project("Use the values of the presets", None, |project| {
            for risk in risks {
                match risk.fix {
                    Fixing::Set(owner, id, value) => {
                        let choice = match owner {
                            Owner::Printer => Some(&mut project.presets.printer),
                            Owner::Process => Some(&mut project.presets.process),
                            Owner::Filament(slot) => project.presets.filaments.get_mut(slot),
                            Owner::Plate(_) => None,
                        };
                        // Fails only for options that the preset does not have.
                        _ = choice.map(|choice| choice.set(id, value));
                    }
                    Fixing::Clear(plate, id) => {
                        if let Some(plate) = project.document.plates.get_mut(plate) {
                            plate.settings.remove(id);
                        }
                    }
                    Fixing::Layers(plate) => {
                        if let Some(plate) = project.document.plates.get_mut(plate) {
                            plate.custom_gcode.items.retain(|item| item.kind != CustomGcodeKind::Custom);
                        }
                    }
                    Fixing::None => {}
                }
            }
            project.sync();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fans_are_calm_and_heat_is_not() {
        let usual = "; filament start gcode\n{if (bed_temperature[current_extruder] >55)}M106 P3 S200\n{elsif x}M106 P3 \
                     S150\n{endif}\nM142 P1 R35\nM107";
        assert!(is_calm(&Value::Str(usual.into())));
        for text in [
            "M104 S400",
            "{if a}M106 S1{endif}G1 Z-3",
            "SET_GCODE_OFFSET Z=-2",
            "M106 S1\n g92 Z5",
            "M107 {if",
        ] {
            assert!(!is_calm(&Value::Str(text.into())), "{text}");
        }
    }
}
