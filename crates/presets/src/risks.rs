//! What a project from a file changes that can harm a printer, compared with presets that do not come from the file.
//!
//! People change many of these settings by a little, which is no reason to ask or to warn. So there is some room around
//! the usual value, on the side where it does no harm often without end.

use std::borrow::Cow;
use std::sync::Arc;

use rslicer_config::names::clean_name;
use rslicer_config::variants::is_filament_override;
use rslicer_config::{DynamicConfig, Harm, Kind as Form, Layers, Lookup, OptionId, Value, keys, text};

use crate::kind::Kind;
use crate::library::Library;
use crate::names::bare_name;
use crate::preset::{Origin, Preset};
use crate::project::missing_presets;
use crate::selection::{Choice, Selection, is_project_option};

/// What no nozzle needs for a material that only the file knows, in °C.
const USUAL_NOZZLE: i32 = 230;
const USUAL_BED: i32 = 100;

/// Whose setting it is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Owner {
    Printer,
    Process,
    Filament(usize),
    /// Stored in the project and in no preset.
    Project,
}

/// A setting that goes further than people usually go.
#[derive(Clone, PartialEq, Debug)]
pub struct Risk {
    pub owner: Owner,
    pub id: OptionId,
    pub harm: Harm,
    pub value: Value,
    /// What the preset has.
    pub usual: Value,
}

/// A filament whose preset comes from the file.
#[derive(Clone, PartialEq, Debug)]
pub struct Stranger {
    pub slot: usize,
    pub name: Arc<str>,
    /// The preset it builds on, if that is known here.
    pub base: Option<Arc<str>>,
    /// As the file says.
    pub material: Arc<str>,
    /// The highest temperature that the nozzle may get for any reason, in °C.
    pub hottest: f64,
}

/// A printer whose preset comes from the file, and what it is built on. The name may promise the printer on the desk, while
/// the limits and the G-code are those of a larger one. So never show the name without the base, which the file cannot
/// choose freely.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ForeignPrinter {
    /// As the file has it. Use [`Self::shown_name`] to show it.
    pub name: Arc<str>,
    /// The preset known here that it builds on.
    pub base: Arc<str>,
}

impl ForeignPrinter {
    /// `None` if it is the preset known here itself.
    pub fn new(name: &Arc<str>, base: &Arc<str>) -> Option<Self> {
        (name != base).then(|| Self { name: name.clone(), base: base.clone() })
    }

    /// The name in one line, without what can hide a part of it.
    pub fn shown_name(&self) -> String {
        const LONGEST: usize = 80;
        // Characters without a width, some of which turn the direction of writing around.
        let is_invisible = |c| matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}');
        let name = clean_name(&self.name).replace(is_invisible, " ");
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        match name.char_indices().nth(LONGEST) {
            Some((end, _)) => format!("{}…", &name[..end]),
            None => name,
        }
    }

    /// The model of another printer that the name speaks of.
    pub fn other_model(&self) -> Option<&'static str> {
        let (name, base) = (words(&self.name), words(&self.base));
        let vendors = Library::embedded().vendors();
        let named = |model: &'static str| {
            let full = words(model);
            // People leave out who made it: `P1S`. A plain word or a number can mean anything.
            let short = full.rsplit(' ').find(|word| !word.is_empty()).unwrap_or_default();
            let is_telling = short.chars().any(char::is_alphabetic) && short.chars().any(char::is_numeric);
            let forms = [Some(full.clone()), is_telling.then(|| format!(" {short} "))];
            forms.into_iter().flatten().any(|form| name.contains(&form) && !base.contains(&form))
        };
        vendors.flat_map(|vendor| vendor.models()).map(|model| model.name()).find(|model| named(model))
    }

    /// The name does not begin like that of the base, or speaks of another printer too.
    pub fn is_disguised(&self) -> bool {
        !words(&self.name).starts_with(&words(&self.base)) || self.other_model().is_some()
    }
}

/// The letters and digits of a name in words, with a space around each. Everything else only looks like something.
fn words(name: &str) -> String {
    let words = bare_name(name).split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty());
    let words: Vec<_> = words.map(str::to_lowercase).collect();
    format!(" {} ", words.join(" "))
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Risks {
    /// The worst first.
    pub found: Vec<Risk>,
    /// The name of a printer that only the file knows. There is nothing to compare its settings with.
    pub unknown_printer: Option<Arc<str>>,
    /// A printer of the file that builds on one known here.
    pub foreign_printer: Option<ForeignPrinter>,
    pub strangers: Vec<Stranger>,
}

/// The preset that a choice builds on, if it does not come from the file itself. The user's own are as good as those of
/// vendors.
pub fn trusted(choice: &Choice) -> Option<&Preset> {
    let mut preset = &choice.preset;
    while is_foreign(preset) {
        preset = preset.parent.as_ref()?;
    }
    Some(preset)
}

fn is_foreign(preset: &Preset) -> bool {
    matches!(preset.origin, Origin::Project | Origin::File)
}

/// What is usual for a choice: the settings of its trusted preset, or modest ones without it.
pub fn trusted_config(choice: &Choice) -> Cow<'_, DynamicConfig> {
    match trusted(choice) {
        Some(preset) => Cow::Borrowed(&preset.config),
        None => Cow::Owned(stand_in(choice)),
    }
}

fn stand_in(choice: &Choice) -> DynamicConfig {
    let mut base = choice.preset.kind.defaults().clone();
    if choice.preset.kind == Kind::Filament {
        // The file says so itself, so it must not lead to much heat.
        let material = material(choice).to_uppercase();
        let is_soft = ["PLA", "PVA", "BVOH", "TPU", "HIPS"].iter().any(|name| material.starts_with(name));
        let (nozzle, bed) = if is_soft { (220, 65) } else { (USUAL_NOZZLE, USUAL_BED) };
        base.set(keys::NOZZLE_TEMPERATURE, [nozzle].into());
        base.set(keys::NOZZLE_TEMPERATURE_INITIAL_LAYER, [nozzle].into());
        base.set(keys::NOZZLE_TEMPERATURE_RANGE_HIGH, [nozzle].into());
        for id in base.ids().filter(|id| is_bed_heat(*id)).collect::<Vec<_>>() {
            base.set_text(id, &bed.to_string()).expect("a number for a temperature");
        }
    }
    base
}

fn material(choice: &Choice) -> Arc<str> {
    choice.get_or_default(keys::FILAMENT_TYPE).first().cloned().unwrap_or_default()
}

fn is_bed_heat(id: OptionId) -> bool {
    let key = id.key();
    key.ends_with("_plate_temp") || key.ends_with("_plate_temp_initial_layer")
}

/// Whether an option adds to a temperature, or takes from it.
fn is_difference(id: OptionId) -> bool {
    [
        keys::STANDBY_TEMPERATURE_DELTA.id,
        keys::FILAMENT_PREHEAT_TEMPERATURE_DELTA.id,
        keys::FILAMENT_MAX_TEMPERATURE_DROP_WHEN_EC.id,
        keys::FILAMENT_COOLING_BEFORE_TOWER.id,
    ]
    .contains(&id)
}

fn is_nozzle_heat(id: OptionId) -> bool {
    let is_elsewhere = is_bed_heat(id) || id.key().contains("chamber") || id.key().contains("_drying_");
    id.harm() == Some(Harm::Heat) && !is_elsewhere && !is_difference(id)
}

/// The elements of a value as texts, without those that are not set.
fn items(value: &Value) -> Vec<String> {
    let items = match value {
        Value::Str(text) => vec![text.to_string()],
        _ => text::list_items(value).unwrap_or_else(|| vec![text::format_value(value)]),
    };
    items.into_iter().filter(|item| item != "nil").collect()
}

/// `None` if one of the elements is no number.
fn numbers(items: &[String]) -> Option<Vec<f64>> {
    items.iter().map(|item| item.trim_end_matches('%').trim().parse().ok()).collect()
}

fn highest(base: &impl Lookup, ids: impl IntoIterator<Item = OptionId>) -> f64 {
    let values = ids.into_iter().filter_map(|id| numbers(&items(base.value(id)?)));
    values.flatten().fold(0.0, f64::max)
}

/// G-code without blank lines and indentation. Comments stay, because templates can print from there.
pub fn squeezed(text: &str) -> String {
    let lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    lines.collect::<Vec<_>>().join("\n")
}

/// The corners of the smallest box around areas such as `0x0,256x0`.
fn extent(items: &[String]) -> Option<[f64; 4]> {
    let mut extent = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    for point in items.iter().flat_map(|item| item.split([',', '#', ';'])) {
        let (x, y) = point.trim().trim_matches('"').split_once('x')?;
        let (x, y) = (x.parse::<f64>().ok()?, y.parse::<f64>().ok()?);
        extent = [extent[0].min(x), extent[1].min(y), extent[2].max(x), extent[3].max(y)];
    }
    extent[0].is_finite().then_some(extent)
}

/// Between which values nobody needs to be asked, if `low` to `high` is usual.
fn room(id: OptionId, harm: Harm, low: f64, high: f64, base: &impl Lookup) -> (f64, f64) {
    const NONE: f64 = f64::NEG_INFINITY;
    const ANY: f64 = f64::INFINITY;
    let key = id.key();
    let up_to = |most: f64| (NONE, most);
    // A quarter, and something for what is usually switched off.
    let part = |value: f64| if value == 0.0 { 1.0 } else { 0.25 * value.abs() };
    let nearly = (low - part(low), high + part(high));
    match harm {
        Harm::Heat if is_bed_heat(id) => {
            up_to(highest(base, OptionId::all().filter(|id| is_bed_heat(*id))) + 20.0)
        }
        // Less than nothing makes it hotter.
        Harm::Heat if id == keys::FILAMENT_COOLING_BEFORE_TOWER.id => (low.min(0.0) - 10.0, ANY),
        Harm::Heat if is_difference(id) => up_to(high.max(0.0) + 10.0),
        Harm::Heat if key.contains("drying") => up_to(high.max(80.0) + 10.0),
        Harm::Heat if key.contains("chamber") => up_to(high.max(45.0) + 15.0),
        Harm::Heat => {
            let usual =
                highest(base, [keys::NOZZLE_TEMPERATURE.id, keys::NOZZLE_TEMPERATURE_INITIAL_LAYER.id]);
            up_to((usual + 30.0).max(highest(base, [keys::NOZZLE_TEMPERATURE_RANGE_HIGH.id]) + 10.0))
        }
        Harm::Collision => match key {
            "z_offset" => (low - 0.15, high + 0.5),
            "initial_layer_print_height" => (low.min(0.1), high + 0.3),
            "z_hop" | "filament_z_hop" => (0.0, (high * 1.5).max(2.0)),
            "printable_height" | "extruder_printable_height" => up_to(high + 1.0),
            // How far away the rod and what is around the nozzle are, and how much fits under them.
            "extruder_clearance_radius" | "extruder_clearance_dist_to_rod" => (low * 0.95, ANY),
            "extruder_clearance_height_to_rod" | "extruder_clearance_height_to_lid" | "nozzle_height" => {
                up_to(high * 1.05)
            }
            _ => (low, high),
        },
        Harm::Limit => match key {
            // Zero is no limit.
            _ if key.starts_with("machine_max_") => {
                (if low > 0.0 { f64::MIN_POSITIVE } else { NONE }, high * 1.1)
            }
            "retraction_length" | "filament_retraction_length" => (low.min(0.0), (high * 1.5).max(2.0)),
            "retraction_speed"
            | "deretraction_speed"
            | "filament_retraction_speed"
            | "filament_deretraction_speed"
            | "deretract_speed_extruder_change" => up_to((high * 1.5).max(60.0)),
            _ if key.contains("restart_extra") => (low - 0.5, high + 0.5),
            "filament_retract_length_nc" => (low.min(0.0), (high * 1.25).max(20.0)),
            _ if key.contains("retraction_distances") => (low.min(0.0), (high * 1.25).max(30.0)),
            // Less does no harm.
            _ => (low.min(0.0) - part(low), high + part(high)),
        },
        Harm::Cooling => match key {
            "close_fan_the_first_x_layers" => up_to(high + 5.0),
            "full_fan_speed_layer" => up_to(high + 10.0),
            _ => (low - 40.0, ANY),
        },
        Harm::Other => match key {
            "nozzle_diameter" => (low, high),
            "filament_diameter" => (low - 0.1, high + 0.1),
            _ if key.ends_with("ironing_flow") => up_to((high * 1.25).max(50.0)),
            "pressure_advance" => up_to(high + 0.1),
            "filament_max_volumetric_speed" => (if low > 0.0 { f64::MIN_POSITIVE } else { NONE }, high * 1.5),
            "filament_flush_volumetric_speed" => {
                up_to(high.max(highest(base, [keys::FILAMENT_MAX_VOLUMETRIC_SPEED.id])) * 1.5)
            }
            _ => nearly,
        },
        Harm::Gcode => (low, high),
    }
}

/// What a value can do that goes further than people usually go from what `base` has. Texts, switches and shapes have to be
/// the same, apart from beds that are smaller.
pub fn is_beyond(id: OptionId, value: &Value, base: &impl Lookup) -> Option<Harm> {
    let harm = id.harm()?;
    let usual = base.value(id).unwrap_or_else(|| id.default_value());
    if value == usual {
        return None;
    }
    let (there, known) = (items(value), items(usual));
    let known = if known.is_empty() { items(id.default_value()) } else { known };
    let is_same = || {
        let is_known = |item: &String| known.iter().any(|known| squeezed(known) == squeezed(item));
        there.iter().all(is_known) && there.is_empty() == known.is_empty()
    };
    let is_fine = match id.def().kind {
        // Nothing of its own.
        _ if there.is_empty() && !matches!(value, Value::Strs(_)) => true,
        _ if id == keys::PRINTABLE_AREA.id || id == keys::EXTRUDER_PRINTABLE_AREA.id => {
            match (extent(&there), extent(&known)) {
                (Some(new), Some(old)) => {
                    let is_low = new[0] >= old[0] - 1.0 && new[1] >= old[1] - 1.0;
                    is_low && new[2] <= old[2] + 1.0 && new[3] <= old[3] + 1.0
                }
                // Each nozzle reaches everything unless there is an area for it.
                (None, None) => true,
                (new, _) => id == keys::EXTRUDER_PRINTABLE_AREA.id && new.is_some(),
            }
        }
        // More of them are only a nuisance.
        _ if id.key().contains("bed_exclude_") && id != keys::BED_EXCLUDE_VOLUME_MODE.id => {
            known.iter().all(|item| item.trim().is_empty()) || is_same()
        }
        Form::Int | Form::Float | Form::Percent | Form::FloatOrPercent => {
            let is_part = |items: &[String]| items.iter().any(|item| item.ends_with('%'));
            match (numbers(&there), numbers(&known)) {
                (Some(new), Some(old)) if !old.is_empty() && is_part(&there) == is_part(&known) => {
                    let low = old.iter().copied().fold(f64::INFINITY, f64::min);
                    let high = old.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                    let (least, most) = room(id, harm, low, high, base);
                    // -1 lets another setting decide.
                    let is_left = |n: f64| harm == Harm::Cooling && n == -1.0;
                    new.iter().all(|n| (least - 1e-6..=most + 1e-6).contains(n) || is_left(*n))
                }
                _ => is_same(),
            }
        }
        _ => is_same(),
    };
    (!is_fine).then_some(harm)
}

fn look(owner: Owner, config: &impl Lookup, ids: &[OptionId], base: &impl Lookup, found: &mut Vec<Risk>) {
    for &id in ids {
        let Some(value) = config.value(id) else { continue };
        if let Some(harm) = is_beyond(id, value, base) {
            let usual = base.value(id).unwrap_or_else(|| id.default_value()).clone();
            found.push(Risk { owner, id, harm, value: value.clone(), usual });
        }
    }
}

/// Everything in the presets of a project that goes too far.
pub fn risks(selection: &Selection) -> Risks {
    let mut risks = Risks::default();
    let found = &mut risks.found;
    let ids = |choice: &Choice| choice.preset.config.ids().collect::<Vec<_>>();
    let printer = trusted_config(&selection.printer);
    if let Some(base) = trusted(&selection.printer) {
        let own = &selection.printer.preset;
        if is_foreign(own) {
            risks.foreign_printer = ForeignPrinter::new(&own.name, &base.name);
        }
        look(Owner::Printer, &selection.printer, &ids(&selection.printer), &*printer, found);
    } else {
        risks.unknown_printer = Some(selection.printer.preset.name.clone());
    }
    let process = &selection.process;
    look(Owner::Process, process, &ids(process), &*trusted_config(process), found);
    for (slot, choice) in selection.filaments.iter().enumerate() {
        let mut base = trusted_config(choice).into_owned();
        // Without a value of its own a filament has that of the printer.
        for id in base.ids().filter(|id| is_filament_override(*id)).collect::<Vec<_>>() {
            let own = id.key().strip_prefix("filament_").and_then(OptionId::from_key);
            if let Some(value) = own.and_then(|own| printer.value(own))
                && base.value(id).is_none_or(|value| items(value).is_empty())
            {
                // Both are of the same type, apart from values that are not set.
                _ = base.set_text(id, &text::format_value(value));
            }
        }
        look(Owner::Filament(slot), choice, &ids(choice), &base, found);
        if is_foreign(&choice.preset) {
            risks.strangers.push(Stranger {
                slot,
                name: choice.preset.name.clone(),
                base: trusted(choice).map(|preset| preset.name.clone()),
                material: material(choice),
                hottest: highest(choice, OptionId::all().filter(|id| is_nozzle_heat(*id))),
            });
        }
    }
    for risk in low_start(&selection.process, &selection.printer, selection).into_iter().flatten() {
        let number = |value: &Value| numbers(&items(value)).and_then(|n| n.first().copied()).unwrap_or(0.0);
        if number(&risk.value) < number(&risk.usual) && !found.iter().any(|known| known.id == risk.id) {
            found.push(risk);
        }
    }
    for (slot, choice) in selection.filaments.iter().enumerate() {
        for risk in high_flow(&selection.process, slot, choice, selection).into_iter().flatten() {
            if !found.iter().any(|known| (known.owner, known.id) == (risk.owner, risk.id)) {
                found.push(risk);
            }
        }
    }
    found.sort_by_key(|risk| risk.harm);
    risks
}

/// How far the nozzle is above the bed in the first layer by the sum of two settings, each of which may look fine by itself.
/// `None` if that is no less than people usually print. The offset of the trusted preset counts as right, however large it is:
/// it says where the bed of that printer is.
fn low_start(process: &impl Lookup, printer: &impl Lookup, selection: &Selection) -> Option<[Risk; 2]> {
    let bases = [trusted_config(&selection.process), trusted_config(&selection.printer)];
    let height = keys::INITIAL_LAYER_PRINT_HEIGHT;
    let offset = keys::Z_OFFSET;
    let usual = bases[0].get_or_default(height);
    let own =
        process.get_or_default(height) + printer.get_or_default(offset) - bases[1].get_or_default(offset);
    // Half of a usual first layer is thin, but people do print that.
    if own >= 0.5 * usual - 1e-6 {
        return None;
    }
    let risk = |owner, id: OptionId, value: f64, base: &DynamicConfig| {
        let usual = base.value(id).unwrap_or_else(|| id.default_value()).clone();
        Risk { owner, id, harm: Harm::Collision, value: Value::Float(value), usual }
    };
    Some([
        risk(Owner::Process, height.id, process.get_or_default(height), &bases[0]),
        risk(Owner::Printer, offset.id, printer.get_or_default(offset), &bases[1]),
    ])
}

/// How much comes out of the nozzle is the product of settings, each of which may look fine by itself. The first list has those
/// that count for everything, the second one those of single features.
const FLOW: [&[OptionId]; 2] = [
    &[keys::FILAMENT_FLOW_RATIO.id, keys::PRINT_FLOW_RATIO.id],
    &[
        keys::FIRST_LAYER_FLOW_RATIO.id,
        keys::TOP_SOLID_INFILL_FLOW_RATIO.id,
        keys::BOTTOM_SOLID_INFILL_FLOW_RATIO.id,
        keys::OUTER_WALL_FLOW_RATIO.id,
        keys::INNER_WALL_FLOW_RATIO.id,
        keys::OVERHANG_FLOW_RATIO.id,
        keys::SPARSE_INFILL_FLOW_RATIO.id,
        keys::INTERNAL_SOLID_INFILL_FLOW_RATIO.id,
        keys::GAP_FILL_FLOW_RATIO.id,
        keys::SUPPORT_FLOW_RATIO.id,
        keys::SUPPORT_INTERFACE_FLOW_RATIO.id,
        keys::BRIM_FLOW_RATIO.id,
    ],
];

/// The settings that together let much more out of the nozzle than is usual for a filament. `None` if it is not that much.
fn high_flow(
    process: &impl Lookup,
    slot: usize,
    choice: &Choice,
    selection: &Selection,
) -> Option<Vec<Risk>> {
    let bases = [trusted_config(choice), trusted_config(&selection.process)];
    let compare = |id: OptionId| {
        let (own, base) = if Kind::Filament.has(id) {
            (process.value(id).or_else(|| choice.value(id)), &bases[0])
        } else {
            (process.value(id), &bases[1])
        };
        let usual = base.value(id).unwrap_or_else(|| id.default_value());
        let most = |value: &Value| numbers(&items(value)).unwrap_or_default().into_iter().fold(0.0, f64::max);
        let own = own.unwrap_or(usual);
        let factor = most(own) / most(usual).max(0.01);
        let owner = if Kind::Filament.has(id) { Owner::Filament(slot) } else { Owner::Process };
        (factor, Risk { owner, id, harm: Harm::Other, value: own.clone(), usual: usual.clone() })
    };
    let mut parts: Vec<_> = FLOW[0].iter().map(|id| compare(*id)).collect();
    if process.get_or_default(keys::SET_OTHER_FLOW_RATIOS) {
        parts.extend(FLOW[1].iter().map(|id| compare(*id)).max_by(|a, b| a.0.total_cmp(&b.0)));
    }
    // As much as for each of them.
    let is_much = parts.iter().map(|(factor, _)| factor).product::<f64>() > 1.25 + 1e-6;
    is_much.then(|| parts.into_iter().filter(|(factor, _)| *factor > 1.0).map(|(_, risk)| risk).collect())
}

/// Settings of a plate, object or part that go too far together with each other and with those of the project.
/// [`is_beyond`] sees only one setting at a time. `settings` are its own ones, followed by those of what it belongs to.
pub fn combined_risks(settings: &[&DynamicConfig], selection: &Selection) -> Vec<Risk> {
    let around = |choice| {
        let own = settings.iter().map(|config| *config as &dyn Lookup);
        own.chain([choice as &dyn Lookup]).collect::<Vec<_>>()
    };
    let (process, printer) = (around(&selection.process), around(&selection.printer));
    let (process, printer) = (Layers(&process), Layers(&printer));
    let mut found: Vec<Risk> = low_start(&process, &printer, selection).into_iter().flatten().collect();
    for (slot, choice) in selection.filaments.iter().enumerate() {
        found.extend(high_flow(&process, slot, choice, selection).into_iter().flatten());
    }
    // The others are the business of what it belongs to.
    found.retain(|risk| settings.first().is_some_and(|own| own.value(risk.id).is_some()));
    found.sort_by_key(|risk| risk.id);
    found.dedup_by_key(|risk| risk.id);
    found
}

impl Choice {
    /// Goes back to what the trusted preset has, or to `usual` if that says nothing.
    pub fn restore(&mut self, id: OptionId, usual: &Value) {
        let value = trusted(self).and_then(|preset| preset.config.value(id)).unwrap_or(usual).clone();
        // Fails only for options that the preset does not have.
        _ = self.set(id, value);
    }
}

/// Vendors change their G-code and limits all the time, so most projects of others differ from the presets that they name.
/// Where the file does not declare a change, the preset here is what it means, but only where it matters for safety:
/// harmless values stay as they are. `file` is the settings of the project that `selection` was made of.
///
/// If the diameter of the nozzle follows, so do the widths and heights of lines, which were made for another one.
///
/// Returns what was replaced: `value` is what the file had, `usual` what the preset has.
pub fn follow_undeclared(selection: &mut Selection, file: &DynamicConfig) -> Vec<Risk> {
    let declared = file.get_or_default(keys::DIFFERENT_SETTINGS_TO_SYSTEM);
    let missing = missing_presets(file);
    let printer = selection.filaments.len() + 1;
    let mut replaced = risks(selection).found;
    let is_declared = |index: usize, id: OptionId| {
        let names = declared.get(index);
        names.is_some_and(|names| names.split(';').any(|name| name.trim() == id.key()))
    };
    replaced.retain(|risk| {
        let (choice, index) = match risk.owner {
            Owner::Process => (&mut selection.process, 0),
            Owner::Filament(slot) => (&mut selection.filaments[slot], slot + 1),
            Owner::Printer => (&mut selection.printer, printer),
            Owner::Project => return false,
        };
        // Presets that the file says nothing about are the user's, and there is nothing to follow for those that only the
        // file knows.
        if is_declared(index, risk.id) || missing.contains(&choice.preset.kind) || is_foreign(&choice.preset)
        {
            return false;
        }
        choice.restore(risk.id, &risk.usual);
        true
    });
    let process = &mut selection.process;
    let has_other_nozzle = replaced.iter().any(|risk| risk.id == keys::NOZZLE_DIAMETER.id);
    if has_other_nozzle && !missing.contains(&Kind::Process) && !is_foreign(&process.preset) {
        let is_size = |id: &OptionId| {
            let key = id.key();
            key.ends_with("line_width")
                || key.ends_with("layer_height")
                || *id == keys::INITIAL_LAYER_PRINT_HEIGHT.id
        };
        for id in process.preset.config.ids().filter(is_size).collect::<Vec<_>>() {
            let Some(usual) = trusted(process).and_then(|preset| preset.config.value(id)).cloned() else {
                continue;
            };
            let Some(value) = process.value(id).filter(|value| **value != usual).cloned() else { continue };
            if !is_declared(0, id) {
                process.restore(id, &usual);
                replaced.push(Risk { owner: Owner::Process, id, harm: Harm::Other, value, usual });
            }
        }
    }
    replaced
}

/// What a preset builds on apart from the others that came with it.
fn known_base<'a>(preset: &'a Preset, with_it: &[Arc<Preset>]) -> Option<&'a Arc<Preset>> {
    let came = |preset: &Preset| with_it.iter().any(|p| p.kind == preset.kind && p.name == preset.name);
    let mut base = preset.parent.as_ref();
    while let Some(parent) = base.filter(|parent| came(parent)) {
        base = parent.parent.as_ref();
    }
    base
}

pub(crate) fn foreign_printer(printer: &Preset, with_it: &[Arc<Preset>]) -> Option<ForeignPrinter> {
    ForeignPrinter::new(&printer.name, &known_base(printer, with_it)?.name)
}

/// What a preset has that goes too far, compared with what it builds on apart from the others that came with it.
pub(crate) fn preset_risks(preset: &Arc<Preset>, with_it: &[Arc<Preset>]) -> Vec<Risk> {
    let choice = Choice::from(preset.clone());
    let base = known_base(preset, with_it)
        .map_or_else(|| Cow::Owned(stand_in(&choice)), |base| Cow::Borrowed(&base.config));
    let owner = match preset.kind {
        Kind::Printer => Owner::Printer,
        Kind::Process => Owner::Process,
        Kind::Filament => Owner::Filament(0),
    };
    let mut found = Vec::new();
    look(owner, &choice, &preset.config.ids().collect::<Vec<_>>(), &*base, &mut found);
    found.sort_by_key(|risk| risk.harm);
    found
}

/// The same for the settings of a project that belong to no preset. [`Selection`] leaves them out, but they count for who
/// slices with the settings of the file as they are.
pub fn loose_risks(config: &DynamicConfig) -> Vec<Risk> {
    let is_loose = |id: &OptionId| !is_project_option(*id) && !Kind::ALL.iter().any(|kind| kind.has(*id));
    let ids: Vec<_> = config.ids().filter(is_loose).collect();
    let mut found = Vec::new();
    // What is usual for the filaments cannot be more than what they have themselves, which is looked at with them.
    let mut base = DynamicConfig::new();
    base.apply_only(config, [keys::NOZZLE_TEMPERATURE.id, keys::NOZZLE_TEMPERATURE_RANGE_HIGH.id]);
    look(Owner::Project, config, &ids, &base, &mut found);
    found
}
