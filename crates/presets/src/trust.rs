//! What presets of strangers could do to a printer, told before they are used. `docs/THREAT-MODEL.md` has the rules.
//!
//! | Where a preset is from | |
//! |-|-|
//! | the program, or the user's own library | trusted |
//! | another library | [`Libraries::library_risks`] when it is added and for each update; trusted once the user agrees |
//! | a project | [`Libraries::setup_risks`], and [`Libraries::make_safe`] |
//! | a single file | [`Libraries::file_risks`], and [`Incoming::make_safe`]; the user's own once it is imported |
//!
//! All libraries in [`Libraries`] count as trusted, apart from the one in question. Everything is compared with the nearest
//! trusted preset that a stranger's extends. People change many settings by a little, which is no reason to ask. So there
//! is some room around the usual value, on the side where it does no harm often without end.

use std::collections::BTreeMap;
use std::sync::Arc;

use rslicer_config::names::visible;
use rslicer_config::variants::is_filament_override;
use rslicer_config::{DynamicConfig, Harm, Heats, Kind as Form, Lookup, OptionId, Value, keys, text};

use crate::facts::{Conditions, Facts};
use crate::file::EditError;
use crate::libraries::{ChainError, Libraries};
use crate::library::{Library, LoadError};
use crate::names::{Kind, LibraryId, PresetId, PresetKey};
use crate::own::{Incoming, OwnLibrary};
use crate::preset::{Preset, ProblemKind, Scope, Section};
use crate::rework::merge;
use crate::setup::{Choice, PrinterInUse, Setup};

/// What no nozzle needs for a material that only the stranger knows, in °C.
const USUAL_NOZZLE: i32 = 230;
const USUAL_BED: i32 = 100;

/// Something that could do harm.
#[derive(Clone, Debug, PartialEq)]
pub struct Risk {
    pub place: Place,
    pub danger: Danger,
}

/// Where a risk is.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    /// A statement in a preset file.
    File {
        kind: Kind,
        preset: PresetKey,
        name: String,
        /// Counted from 1; 0 for the file as a whole.
        line: u32,
        /// What the `[[when]]` table asks for, if it is in one.
        when: Option<Box<Conditions>>,
    },
    /// Chosen in a [`Setup`]: by the preset or by a change to it.
    Printer,
    Process,
    /// Counted from 0.
    Filament(usize),
    /// What the project sets for itself.
    Project,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Danger {
    /// A setting that goes further than people usually go. G-code has [`Harm::Gcode`].
    Setting {
        id: OptionId,
        harm: Harm,
        value: Value,
        /// What the trusted preset has.
        usual: Value,
        /// Whether it only does harm together with others that are listed too.
        is_combined: bool,
    },
    /// Programs that run on this computer after slicing. They need another consent before they run:
    /// see [`Approvals`](crate::Approvals).
    Scripts { commands: Vec<String> },
    /// A setting that this version does not know, but a later one may.
    Unknown { name: String },
    /// It is shown instead of a trusted preset.
    StandsInFor { preset: PresetKey },
    /// It says that the printer can print the G-code of others.
    RunsGcodeOf { printers: Vec<PresetKey> },
    /// The printer extends none that is known here, so nothing can be compared with. Its G-code is listed.
    UnknownPrinter,
    /// The printer is called otherwise than the one it is built on, whose limits and G-code it has.
    Disguised {
        base: String,
        /// Another known model that the name speaks of.
        other: Option<String>,
    },
}

/// A chosen preset that comes from a stranger.
#[derive(Clone, Debug, PartialEq)]
pub struct Stranger {
    /// The place of a printer, process or filament.
    pub place: Place,
    pub preset: PresetKey,
    pub name: String,
    /// The trusted preset it builds on, and its name.
    pub base: Option<(PresetKey, String)>,
    /// As the preset itself says, for filaments.
    pub material: String,
    /// The highest temperature that the nozzle may get for any reason, in °C, for filaments.
    pub hottest: f64,
}

/// What a setup of somebody else brings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SetupRisks {
    /// The worst first.
    pub found: Vec<Risk>,
    pub strangers: Vec<Stranger>,
}

impl Danger {
    fn rank(&self) -> (u8, Option<Harm>) {
        match self {
            Self::UnknownPrinter | Self::Scripts { .. } | Self::Disguised { .. } => (0, None),
            Self::Setting { harm, .. } => (1, Some(*harm)),
            Self::RunsGcodeOf { .. } => (2, None),
            Self::StandsInFor { .. } => (3, None),
            Self::Unknown { .. } => (4, None),
        }
    }

    fn is_code(&self) -> bool {
        matches!(self, Self::Scripts { .. } | Self::Setting { harm: Harm::Gcode, .. })
    }

    fn setting(&self) -> Option<OptionId> {
        match self {
            Self::Setting { id, .. } => Some(*id),
            Self::Scripts { .. } => Some(keys::OUTPUT_POST_PROCESSING_SCRIPTS.id),
            _ => None,
        }
    }
}

/// All values that settings can have: for each tool, or wherever a table matches.
#[derive(Clone, Debug, Default)]
struct Values(BTreeMap<OptionId, Vec<Value>>);

impl Values {
    fn of(preset: &Preset) -> Self {
        let mut all = Self::default();
        let when = preset.when.iter().flat_map(|when| &when.settings);
        for one in preset.settings.iter().chain(when) {
            all.add(one.id, &one.value);
        }
        all
    }

    fn of_configs(configs: &[Arc<DynamicConfig>]) -> Self {
        let mut all = Self::default();
        for (id, value) in configs.iter().flat_map(|config| config.iter()) {
            all.add(id, value);
        }
        all
    }

    fn add(&mut self, id: OptionId, value: &Value) {
        let known = self.0.entry(id).or_default();
        if !known.contains(value) {
            known.push(value.clone());
        }
    }

    fn set(&mut self, id: OptionId, value: Value) {
        self.0.insert(id, vec![value]);
    }

    /// Slots that a change leaves out stay as they are.
    fn apply(&mut self, edits: &DynamicConfig) {
        for (id, value) in edits.iter() {
            if value.has_nil() {
                self.add(id, value);
            } else {
                self.set(id, value.clone());
            }
        }
    }

    /// The values, or the default.
    fn get(&self, id: OptionId) -> &[Value] {
        self.0.get(&id).map_or_else(|| std::slice::from_ref(id.default_value()), Vec::as_slice)
    }

    fn first(&self, id: OptionId) -> Value {
        self.get(id)[0].clone()
    }

    fn items(&self, id: OptionId) -> Vec<String> {
        self.get(id).iter().flat_map(items).collect()
    }

    fn numbers(&self, id: OptionId) -> Vec<f64> {
        numbers(&self.items(id)).unwrap_or_default()
    }

    fn highest(&self, ids: impl IntoIterator<Item = OptionId>) -> f64 {
        ids.into_iter().flat_map(|id| self.numbers(id)).fold(0.0, f64::max)
    }

    fn lowest(&self, id: OptionId) -> f64 {
        self.numbers(id).into_iter().reduce(f64::min).unwrap_or(0.0)
    }

    /// Adds what filaments have from the printer where they say nothing.
    fn or_printer(mut self, printer: &Self) -> Self {
        for id in OptionId::all().filter(|id| is_filament_override(*id)) {
            let Some(own) = id.def().overrides.filter(|_| self.items(id).is_empty()) else { continue };
            self.0.insert(id, printer.get(own).to_vec());
        }
        self
    }

    /// What is usual for a filament that extends nothing known. It says itself what it is made of, so that must not lead to much
    /// heat.
    fn stand_in(material: &str) -> Self {
        let name = material.to_uppercase();
        let is_soft = ["PLA", "PVA", "BVOH", "TPU", "HIPS"].iter().any(|soft| name.starts_with(soft));
        let (nozzle, bed) = if is_soft { (220, 65) } else { (USUAL_NOZZLE, USUAL_BED) };
        let mut all = Self::default();
        all.set(keys::MATERIAL_TYPE.id, vec![Arc::<str>::from(material)].into());
        for id in [
            keys::TEMPERATURE_NOZZLE.id,
            keys::TEMPERATURE_FIRST_LAYER_NOZZLE.id,
            keys::TEMPERATURE_MAX_NOZZLE.id,
        ] {
            all.set(id, vec![nozzle].into());
        }
        OptionId::all().filter(|id| is_bed_heat(*id)).for_each(|id| all.set(id, vec![bed].into()));
        all
    }
}

fn is_bed_heat(id: OptionId) -> bool {
    id.def().heats == Some(Heats::Bed)
}

/// Whether an option adds to a temperature, or takes from it.
fn is_difference(id: OptionId) -> bool {
    [
        keys::OOZE_PREVENTION_TEMPERATURE_CHANGE.id,
        keys::TEMPERATURE_PREHEAT_CHANGE.id,
        keys::PROJECT_MAX_TEMPERATURE_DROP_ON_EXTRUDER_CHANGE.id,
        keys::PRIME_TOWER_TEMPERATURE_DROP.id,
    ]
    .contains(&id)
}

fn is_nozzle_heat(id: OptionId) -> bool {
    id.def().heats == Some(Heats::Nozzle) && !is_difference(id)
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

/// G-code without blank lines and indentation. Comments stay, because templates can print from there.
fn squeezed(text: &str) -> String {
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
fn room(id: OptionId, harm: Harm, low: f64, high: f64, base: &Values) -> (f64, f64) {
    const NONE: f64 = f64::NEG_INFINITY;
    const ANY: f64 = f64::INFINITY;
    let up_to = |most: f64| (NONE, most);
    let is_one_of = |options: &[OptionId]| {
        options.contains(&id) || id.def().overrides.is_some_and(|own| options.contains(&own))
    };
    // A quarter, and something for what is usually switched off.
    let part = |value: f64| if value == 0.0 { 1.0 } else { 0.25 * value.abs() };
    let nearly = (low - part(low), high + part(high));
    match harm {
        Harm::Heat if is_bed_heat(id) => {
            up_to(base.highest(OptionId::all().filter(|id| is_bed_heat(*id))) + 20.0)
        }
        // Less than nothing makes it hotter.
        Harm::Heat if id == keys::PRIME_TOWER_TEMPERATURE_DROP.id => (low.min(0.0) - 10.0, ANY),
        Harm::Heat if is_difference(id) => up_to(high.max(0.0) + 10.0),
        Harm::Heat if id.def().heats == Some(Heats::Drying) => up_to(high.max(80.0) + 10.0),
        Harm::Heat if id.def().heats == Some(Heats::Chamber) => up_to(high.max(45.0) + 15.0),
        Harm::Heat => {
            let usual = base.highest([keys::TEMPERATURE_NOZZLE.id, keys::TEMPERATURE_FIRST_LAYER_NOZZLE.id]);
            up_to((usual + 30.0).max(base.highest([keys::TEMPERATURE_MAX_NOZZLE.id]) + 10.0))
        }
        Harm::Collision if id == keys::BED_Z_OFFSET.id => (low - 0.15, high + 0.5),
        Harm::Collision if id == keys::LAYER_FIRST_LAYER_HEIGHT.id => (low.min(0.1), high + 0.3),
        Harm::Collision if is_one_of(&[keys::Z_HOP_HEIGHT.id]) => (0.0, (high * 1.5).max(2.0)),
        Harm::Collision
            if is_one_of(&[keys::BED_PRINTABLE_HEIGHT.id, keys::EXTRUDER_PRINTABLE_HEIGHT.id]) =>
        {
            up_to(high + 1.0)
        }
        // How far away the rod and what is around the nozzle are, and how much fits under them.
        Harm::Collision if is_one_of(&[keys::CLEARANCE_RADIUS.id, keys::CLEARANCE_DISTANCE_TO_ROD.id]) => {
            (low * 0.95, ANY)
        }
        Harm::Collision
            if is_one_of(&[
                keys::CLEARANCE_HEIGHT_TO_ROD.id,
                keys::CLEARANCE_HEIGHT_TO_LID.id,
                keys::NOZZLE_HEIGHT.id,
            ]) =>
        {
            up_to(high * 1.05)
        }
        Harm::Collision => (low, high),
        // Zero is no limit.
        Harm::Limit if id.is_grouped_with(keys::LIMITS_MAX_SPEED_X) && id != keys::LIMITS_BED_MASS_Y.id => {
            (if low > 0.0 { f64::MIN_POSITIVE } else { NONE }, high * 1.1)
        }
        Harm::Limit if is_one_of(&[keys::RETRACTION_LENGTH.id]) => (low.min(0.0), (high * 1.5).max(2.0)),
        Harm::Limit
            if is_one_of(&[
                keys::RETRACTION_SPEED.id,
                keys::RETRACTION_DERETRACTION_SPEED.id,
                keys::RETRACTION_EXTRUDER_CHANGE_DERETRACTION_SPEED.id,
            ]) =>
        {
            up_to((high * 1.5).max(60.0))
        }
        Harm::Limit
            if is_one_of(&[
                keys::RETRACTION_EXTRA_RESTART_LENGTH.id,
                keys::RETRACTION_TOOL_CHANGE_EXTRA_RESTART_LENGTH.id,
            ]) =>
        {
            (low - 0.5, high + 0.5)
        }
        Harm::Limit if id == keys::RETRACTION_HOTEND_CHANGE_LENGTH.id => {
            (low.min(0.0), (high * 1.25).max(20.0))
        }
        Harm::Limit
            if is_one_of(&[keys::RETRACTION_CUT_LENGTH.id, keys::RETRACTION_EXTRUDER_CHANGE_LENGTH.id]) =>
        {
            (low.min(0.0), (high * 1.25).max(30.0))
        }
        // Less does no harm.
        Harm::Limit => (low.min(0.0) - part(low), high + part(high)),
        Harm::Cooling if id == keys::FAN_OFF_FIRST_LAYERS.id => up_to(high + 5.0),
        Harm::Cooling if id == keys::FAN_FULL_SPEED_LAYER.id => up_to(high + 10.0),
        Harm::Cooling => (low - 40.0, ANY),
        Harm::Other if id == keys::MATERIAL_DIAMETER.id => (low - 0.1, high + 0.1),
        Harm::Other if is_one_of(&[keys::IRONING_FLOW.id, keys::SUPPORT_IRONING_FLOW.id]) => {
            up_to((high * 1.25).max(50.0))
        }
        Harm::Other if id == keys::PRESSURE_ADVANCE_VALUE.id => up_to(high + 0.1),
        Harm::Other if id == keys::FLOW_MAX_VOLUMETRIC_SPEED.id => {
            (if low > 0.0 { f64::MIN_POSITIVE } else { NONE }, high * 1.5)
        }
        Harm::Other if id == keys::FLUSH_VOLUMETRIC_SPEED.id => {
            up_to(high.max(base.highest([keys::FLOW_MAX_VOLUMETRIC_SPEED.id])) * 1.5)
        }
        Harm::Other => nearly,
        Harm::Gcode => (low, high),
    }
}

/// What a value can do that goes further than people usually go from what `base` has. Texts, switches and shapes have to be
/// the same, apart from beds that are smaller.
fn beyond(id: OptionId, value: &Value, base: &Values) -> Option<Harm> {
    let harm = id.harm()?;
    if base.get(id).contains(value) {
        return None;
    }
    let there = items(value);
    let mut known = base.items(id);
    if known.is_empty() {
        known = items(id.default_value());
    }
    let is_same = || {
        let is_known = |item: &String| known.iter().any(|known| squeezed(known) == squeezed(item));
        there.iter().all(is_known) && there.is_empty() == known.is_empty()
    };
    let is_fine = match id.def().kind {
        // Nothing of its own.
        _ if there.is_empty() && !matches!(value, Value::Strs(_)) => true,
        _ if id == keys::BED_PRINTABLE_AREA.id || id == keys::EXTRUDER_PRINTABLE_AREA.id => {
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
        _ if [
            keys::BED_EXCLUDED_AREA.id,
            keys::BED_EXCLUDED_VOLUMES.id,
            keys::EXTRUDER_EXCLUDED_VOLUMES.id,
            keys::PARALLEL_PRINTHEADS_EXCLUDED_AREAS.id,
        ]
        .contains(&id) =>
        {
            known.iter().all(|item| item.trim().is_empty()) || is_same()
        }
        // Lines are made for one nozzle, so close is not enough.
        _ if id == keys::NOZZLE_DIAMETER.id => is_same(),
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

fn danger(id: OptionId, value: &Value, base: &Values) -> Option<Danger> {
    if id == keys::OUTPUT_POST_PROCESSING_SCRIPTS.id {
        let commands: Vec<_> =
            items(value).into_iter().filter(|command| !command.trim().is_empty()).collect();
        let known = base.items(id);
        let is_new = commands.iter().any(|command| !known.contains(command));
        return is_new.then_some(Danger::Scripts { commands });
    }
    let harm = beyond(id, value, base)?;
    Some(Danger::Setting { id, harm, value: value.clone(), usual: base.first(id), is_combined: false })
}

/// How far the nozzle is above the bed in the first layer is the sum of two settings, each of which may look fine by itself.
/// The offset of the trusted printer counts as right, however large it is: it says where the bed of that printer is.
///
/// Whether it is less than people usually print. Half of a usual first layer is thin, but people do print that.
fn is_low_start(height: f64, usual_height: f64, offset: f64) -> bool {
    height + offset < 0.5 * usual_height - 1e-6
}

/// How much comes out of the nozzle is the product of settings, each of which may look fine by itself. These count for
/// everything.
const FLOW: [OptionId; 2] = [keys::FLOW_RATIO.id, keys::FLOW_RATIO_OVERALL.id];

/// And these for single features, if [`keys::FLOW_RATIO_PER_FEATURE`] is on.
const FEATURE_FLOW: [OptionId; 12] = [
    keys::FLOW_RATIO_FIRST_LAYER.id,
    keys::FLOW_RATIO_TOP_SURFACE.id,
    keys::FLOW_RATIO_BOTTOM_SURFACE.id,
    keys::FLOW_RATIO_OUTER_WALL.id,
    keys::FLOW_RATIO_INNER_WALL.id,
    keys::FLOW_RATIO_OVERHANG.id,
    keys::FLOW_RATIO_SPARSE_INFILL.id,
    keys::FLOW_RATIO_INTERNAL_SOLID_INFILL.id,
    keys::FLOW_RATIO_GAP_FILL.id,
    keys::FLOW_RATIO_SUPPORT.id,
    keys::FLOW_RATIO_SUPPORT_INTERFACE.id,
    keys::FLOW_RATIO_BRIM.id,
];

/// As much as for each setting by itself.
const MOST_FLOW: f64 = 1.25 + 1e-6;

/// How many times more than usual comes out because of these settings, with those that add to it.
fn flow(ids: &[OptionId], own: &Values, base: &Values) -> Vec<(f64, OptionId)> {
    let factor = |id: OptionId| own.highest([id]) / base.highest([id]).max(0.01);
    ids.iter().map(|id| (factor(*id), *id)).filter(|(factor, _)| *factor > 1.0).collect()
}

fn process_flow(own: &Values, base: &Values) -> Vec<(f64, OptionId)> {
    let mut parts = flow(&[keys::FLOW_RATIO_OVERALL.id], own, base);
    if own.get(keys::FLOW_RATIO_PER_FEATURE.id).contains(&Value::Bool(true)) {
        parts.extend(flow(&FEATURE_FLOW, own, base).into_iter().max_by(|a, b| a.0.total_cmp(&b.0)));
    }
    parts
}

fn product(parts: &[(f64, OptionId)]) -> f64 {
    parts.iter().map(|(factor, _)| factor).product()
}

fn combined(id: OptionId, harm: Harm, value: Value, base: &Values) -> Danger {
    Danger::Setting { id, harm, value, usual: base.first(id), is_combined: true }
}

/// The value that goes furthest up, or down.
fn extreme(values: &Values, id: OptionId, is_up: bool) -> Value {
    let of = |value: &Value| numbers(&items(value)).unwrap_or_default().into_iter().next().unwrap_or(0.0);
    let all = values.get(id).iter();
    let by = |a: &&Value, b: &&Value| of(a).total_cmp(&of(b));
    let found = if is_up { all.max_by(by) } else { all.min_by(by) };
    found.unwrap_or_else(|| id.default_value()).clone()
}

/// A name in which nothing is hidden, and which does not push away what stands next to it.
pub(crate) fn shown(name: &str) -> String {
    const LONGEST: usize = 80;
    let name = visible(name);
    match name.char_indices().nth(LONGEST) {
        Some((end, _)) => format!("{}…", &name[..end]),
        None => name,
    }
}

/// What a preset calls the model of the printer in G-code, in the form of [`words`].
fn models(preset: &Preset) -> Vec<String> {
    let own = match &preset.section {
        Section::Printer(section) => Some(section),
        _ => None,
    };
    let sections = own.into_iter().chain(preset.when.iter().filter_map(|when| when.printer.as_ref()));
    sections.filter_map(|section| section.model.as_deref().map(words)).collect()
}

/// The letters and digits of a name in words, with a space around each. Everything else only looks like something.
fn words(name: &str) -> String {
    let words = name.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty());
    let words: Vec<_> = words.map(str::to_lowercase).collect();
    format!(" {} ", words.join(" "))
}

/// A preset of a stranger with the trusted one it builds on.
struct Judged {
    kind: Kind,
    key: PresetKey,
    preset: Arc<Preset>,
    /// All that it says with the strangers it extends, on top of `usual`.
    own: Values,
    usual: Values,
    base: Option<(PresetKey, String)>,
}

impl Judged {
    fn place(&self, line: u32, when: Option<&Conditions>) -> Place {
        Place::File {
            kind: self.kind,
            preset: self.key.clone(),
            name: shown(&self.preset.name),
            line,
            when: when.cloned().map(Box::new),
        }
    }

    /// Where a setting is stated in the file itself.
    fn place_of(&self, id: OptionId, value: &Value) -> Place {
        let when =
            self.preset.when.iter().flat_map(|when| when.settings.iter().map(move |s| (Some(when), s)));
        let all = self.preset.settings.iter().map(|stated| (None, stated)).chain(when);
        let found =
            all.filter(|(_, stated)| stated.id == id).max_by_key(|(_, stated)| stated.value == *value);
        let (when, line) = found.map_or((None, 0), |(when, stated)| (when, stated.line));
        self.place(line, when.map(|when| &when.conditions))
    }

    fn states(&self, id: OptionId) -> bool {
        let when = self.preset.when.iter().flat_map(|when| &when.settings);
        self.preset.settings.iter().chain(when).any(|stated| stated.id == id)
    }

    /// What the file itself states that goes too far. `before` is what the user agreed to earlier.
    fn risks(&self, libraries: &Libraries, before: Option<&Self>) -> Vec<Risk> {
        let mut found = Vec::new();
        let is_unknown_printer = self.kind == Kind::Printer && self.base.is_none();
        let mut look = |line: u32, when: Option<&Conditions>, danger: Danger| {
            found.push(Risk { place: self.place(line, when), danger });
        };
        if is_unknown_printer && !self.preset.is_abstract {
            look(0, None, Danger::UnknownPrinter);
        }
        let when = self.preset.when.iter().map(|when| (Some(&when.conditions), &when.settings));
        for (conditions, settings) in std::iter::once((None, &self.preset.settings)).chain(when) {
            for stated in settings {
                let danger = danger(stated.id, &stated.value, &self.usual).filter(|danger| match danger {
                    Danger::Setting { id, harm, value, .. } if is_unknown_printer => {
                        // Its limits are its own business, until they change.
                        *harm == Harm::Gcode
                            || before.is_some_and(|before| {
                                before.base.is_none() && !before.own.get(*id).contains(value)
                            })
                    }
                    _ => true,
                });
                if let Some(danger) = danger {
                    look(stated.line, conditions, danger);
                }
            }
        }
        for problem in &self.preset.problems {
            if let ProblemKind::UnknownSetting { name, .. } = &problem.kind {
                look(problem.line, None, Danger::Unknown { name: name.clone() });
            }
        }
        let other = self.preset.replaces.as_ref().map(|other| other.within(&self.key.library));
        if let Some(other) = other.filter(|other| other.library != self.key.library) {
            look(0, None, Danger::StandsInFor { preset: other });
        }
        if self.kind == Kind::Printer {
            if let Some(danger) = runs_gcode_of(&self.key, &self.preset) {
                look(0, None, danger);
            }
            if let Some(disguise) = self.base.as_ref().filter(|_| !self.preset.is_abstract).and_then(|base| {
                libraries.disguise(&self.preset.name, &models(&self.preset), base, &self.key.library)
            }) {
                look(0, None, disguise);
            }
        }
        found
    }
}

fn runs_gcode_of(key: &PresetKey, preset: &Preset) -> Option<Danger> {
    let Section::Printer(section) = &preset.section else { return None };
    let when = preset.when.iter().filter_map(|when| when.printer.as_deref());
    let runs = std::iter::once(&**section).chain(when).filter_map(|one| one.runs_gcode_of.as_ref());
    let printers: Vec<_> = runs.flatten().map(|one| one.within(&key.library)).collect();
    (!printers.is_empty()).then_some(Danger::RunsGcodeOf { printers })
}

/// Settings of several strangers' presets that go too far together.
fn combined_risks(all: &[Judged], found: &mut Vec<Risk>) {
    let of = |kind: Kind| all.iter().filter(move |one| one.kind == kind && !one.preset.is_abstract);
    let mut add = |one: &Judged, id: OptionId, harm: Harm, is_up: bool| {
        let value = extreme(&one.own, id, is_up);
        let is_known = |risk: &Risk| {
            risk.danger.setting() == Some(id)
                && matches!(&risk.place, Place::File { preset, kind, .. } if (preset, *kind) == (&one.key, one.kind))
        };
        // What it inherits is listed where it is stated.
        if one.states(id) && !found.iter().any(is_known) {
            let danger = combined(id, harm, value.clone(), &one.usual);
            found.push(Risk { place: one.place_of(id, &value), danger });
        }
    };

    let (height, offset) = (keys::LAYER_FIRST_LAYER_HEIGHT.id, keys::BED_Z_OFFSET.id);
    // The trusted offset is right, and there is none to compare with for unknown printers.
    let lowered = |one: &Judged| one.own.lowest(offset) - one.usual.lowest(offset);
    let printers = of(Kind::Printer).filter(|one| one.base.is_some());
    let lowest = printers.min_by(|a, b| lowered(a).total_cmp(&lowered(b)));
    let by = lowest.map_or(0.0, |one| lowered(one).min(0.0));
    let usual_height = keys::LAYER_FIRST_LAYER_HEIGHT.default_value();
    let mut is_low = lowest.is_some() && is_low_start(usual_height, usual_height, by);
    for one in of(Kind::Process) {
        if is_low_start(one.own.lowest(height), one.usual.lowest(height), by) {
            add(one, height, Harm::Collision, false);
            is_low = true;
        }
    }
    if let Some(printer) = lowest.filter(|_| is_low && by < 0.0) {
        add(printer, offset, Harm::Collision, false);
    }

    let ratio = keys::FLOW_RATIO.id;
    let fullest = of(Kind::Filament)
        .map(|one| (product(&flow(&[ratio], &one.own, &one.usual)), one))
        .max_by(|a, b| a.0.total_cmp(&b.0));
    let by = fullest.map_or(1.0, |(factor, _)| factor);
    let mut is_much = false;
    for one in of(Kind::Process) {
        let parts = process_flow(&one.own, &one.usual);
        if !parts.is_empty() && product(&parts) * by > MOST_FLOW {
            parts.iter().for_each(|(_, id)| add(one, *id, Harm::Other, true));
            is_much = true;
        }
    }
    if let Some((_, filament)) = fullest.filter(|(factor, _)| is_much && *factor > 1.0) {
        add(filament, ratio, Harm::Other, true);
    }
}

fn sort(found: &mut [Risk]) {
    found.sort_by_key(|risk| risk.danger.rank());
}

impl Libraries {
    /// Whether the name of a printer promises another one than it is built on. The limits and the G-code are those of `base`,
    /// so show that too, whatever the name says. `called` is what the printer is to be called in G-code.
    fn disguise(
        &self,
        name: &str,
        called: &[String],
        base: &(PresetKey, String),
        home: &LibraryId,
    ) -> Option<Danger> {
        let (name, own) = (words(name), words(&base.1));
        // What several models have in common has a name that nobody knows.
        let is_model = self.find(Kind::Printer, &base.0).is_none_or(|one| !one.entry().is_abstract);
        let models = self.all(Kind::Printer).filter(|one| {
            let library = one.library.id();
            library != home && *library != OwnLibrary::id() && !one.entry().is_abstract
        });
        let speaks_of = |model: &str| {
            let full = words(model);
            // People leave out who made it: `P1S`. A plain word or a number can mean anything.
            let short = full.rsplit(' ').find(|word| !word.is_empty()).unwrap_or_default();
            let is_telling = short.chars().any(char::is_alphabetic) && short.chars().any(char::is_numeric);
            let forms = [Some(full.clone()), is_telling.then(|| format!(" {short} "))];
            forms.into_iter().flatten().any(|form| {
                let is_told = name.contains(&form) || called.iter().any(|name| name.contains(&form));
                is_told && !own.contains(&form)
            })
        };
        let other = models.map(|one| one.entry().name.to_string()).find(|model| speaks_of(model));
        (is_model && !name.starts_with(&own) || other.is_some())
            .then(|| Danger::Disguised { base: base.1.clone(), other })
    }

    /// Compares a preset with the nearest trusted one it extends. `line` is it and the strangers it extends, the root first.
    fn judge(
        &self,
        line: &[(PresetKey, Arc<Preset>)],
        base: Option<&PresetKey>,
    ) -> Result<Judged, ChainError> {
        let Some((key, preset)) = line.last() else { unreachable!("there is at least the preset itself") };
        let kind = preset.kind();
        let refs = |line: &[(PresetKey, Arc<Preset>)]| {
            line.iter().map(|(k, p)| (k.clone(), p.clone())).collect::<Vec<_>>()
        };
        let mut whole = refs(line);
        let mut usual = None;
        let mut named = None;
        if let Some(base) = base {
            let chain = self.chain(kind, base)?;
            let trusted: Vec<_> = chain.presets().collect();
            let merged = merge(&trusted, &key.library, None);
            named = self.find(kind, base).map(|found| (found.key(), found.entry().name.to_string()));
            usual = Some(Values::of(&merged));
            whole.insert(0, (base.clone(), Arc::new(merged)));
        }
        let whole: Vec<_> = whole.iter().map(|(key, preset)| (key, &**preset)).collect();
        // `merge` takes the references of the base for its own, which does not matter for settings.
        let own = Values::of(&merge(&whole, &key.library, None));
        let usual = usual.unwrap_or_else(|| match kind {
            Kind::Filament => {
                Values::stand_in(&own.items(keys::MATERIAL_TYPE.id).into_iter().next().unwrap_or_default())
            }
            _ => Values::default(),
        });
        // Of any printer, as nobody knows which.
        let usual = if kind == Kind::Filament { usual.or_printer(&Values::default()) } else { usual };
        Ok(Judged { kind, key: key.clone(), preset: preset.clone(), own, usual, base: named })
    }

    fn judge_library(&self, library: &Library) -> Result<Vec<Judged>, ChainError> {
        // References to the library itself must find this version of it.
        let mut others = self.clone();
        others.remove(library.id());
        let load = |kind, id: &PresetId| -> Result<Option<Arc<Preset>>, Arc<LoadError>> {
            library.load(kind, id).transpose()
        };
        let mut all = Vec::with_capacity(library.entries().len());
        for entry in library.entries() {
            let kind = entry.kind();
            let mut line = Vec::new();
            let mut next = Some(library.key(entry));
            let mut base = None;
            while let Some(key) = next.take() {
                if key.library != *library.id() {
                    base = Some(key);
                    break;
                }
                let missing = || ChainError::Missing { kind, key: key.clone(), by: Some(library.key(entry)) };
                let preset = load(kind, &key.id)?.ok_or_else(missing)?;
                let key = PresetKey { library: key.library, id: preset.id.clone() };
                if line.iter().any(|(known, _)| *known == key) {
                    return Err(ChainError::Cycle(line.into_iter().map(|(key, _)| key).collect()));
                }
                next = preset.extends.as_ref().map(|parent| parent.within(library.id()));
                line.push((key, preset));
            }
            line.reverse();
            // The library it extends may not have been added yet: then nothing is known to compare with.
            let base = base.filter(|base| others.chain(kind, base).is_ok());
            all.push(others.judge(&line, base.as_ref())?);
        }
        Ok(all)
    }

    /// Everything in a library that could do harm, the worst first. `agreed` is the version that the user has agreed to: what
    /// was in there is not listed again.
    pub fn library_risks(
        &self,
        library: &Library,
        agreed: Option<&Library>,
    ) -> Result<Vec<Risk>, ChainError> {
        let list = |all: &[Judged], before: &[Judged]| {
            let known: BTreeMap<_, _> = before.iter().map(|one| ((one.kind, &one.key.id), one)).collect();
            let each =
                all.iter().flat_map(|one| one.risks(self, known.get(&(one.kind, &one.key.id)).copied()));
            let mut found: Vec<_> = each.collect();
            combined_risks(all, &mut found);
            found
        };
        let all = self.judge_library(library)?;
        // An agreed version that cannot be read any more means nothing.
        let before = agreed.map(|agreed| self.judge_library(agreed));
        let before = before.transpose().unwrap_or_else(|error| {
            tracing::warn!("the version agreed to cannot be compared: {error}");
            None
        });
        let mut found = list(&all, before.as_deref().unwrap_or_default());
        if let Some(before) = before {
            let mut known: BTreeMap<_, Vec<Risk>> = BTreeMap::new();
            for risk in list(&before, &[]) {
                known.entry(place_key(&risk.place)).or_default().push(risk);
            }
            found.retain(|risk| {
                let known = known.get(&place_key(&risk.place));
                !known.is_some_and(|known| known.iter().any(|old| is_same_risk(old, risk)))
            });
        }
        sort(&mut found);
        Ok(found)
    }

    /// Everything in a single file that could do harm, the worst first.
    pub fn file_risks(&self, incoming: &Incoming) -> Result<Vec<Risk>, ChainError> {
        let preset = incoming.preset();
        // It is no part of a library yet, but its references are those of the user's own.
        let key = OwnLibrary::key(&preset.id);
        let base = preset.extends.as_ref().map(|parent| parent.within(&key.library));
        let judged = [self.judge(&[(key, Arc::new(preset.clone()))], base.as_ref())?];
        let mut found = judged[0].risks(self, None);
        combined_risks(&judged, &mut found);
        sort(&mut found);
        Ok(found)
    }
}

fn place_key(place: &Place) -> Option<(Kind, PresetId)> {
    match place {
        Place::File { kind, preset, .. } => Some((*kind, preset.id.clone())),
        _ => None,
    }
}

/// The same thing in two versions of a preset, wherever it is in the file.
fn is_same_risk(a: &Risk, b: &Risk) -> bool {
    let when = |risk: &Risk| match &risk.place {
        Place::File { when, .. } => when.clone(),
        _ => None,
    };
    let is_same_danger = match (&a.danger, &b.danger) {
        // The usual value can change without the library.
        (Danger::Setting { id, value, .. }, Danger::Setting { id: other, value: new, .. }) => {
            (id, value) == (other, new)
        }
        (a, b) => a == b,
    };
    is_same_danger && when(a) == when(b)
}

/// What a setup has for one of its presets, and what is usual.
struct Part {
    place: Place,
    own: Values,
    usual: Values,
    /// Without a known printer there are no limits to compare with, only G-code.
    is_known: bool,
}

impl Part {
    fn risks(&self, found: &mut Vec<Risk>) {
        for (id, values) in &self.own.0 {
            let danger = values.iter().find_map(|value| danger(*id, value, &self.usual));
            let danger = danger.filter(|danger| self.is_known || danger.is_code());
            found.extend(danger.map(|danger| Risk { place: self.place.clone(), danger }));
        }
    }

    fn combined(&self, id: OptionId, harm: Harm, is_up: bool, found: &mut Vec<Risk>) {
        let is_known = |risk: &Risk| risk.place == self.place && risk.danger.setting() == Some(id);
        if !found.iter().any(is_known) {
            let value = extreme(&self.own, id, is_up);
            found.push(Risk { place: self.place.clone(), danger: combined(id, harm, value, &self.usual) });
        }
    }
}

struct Parts {
    printer: Part,
    process: Part,
    filaments: Vec<Part>,
    strangers: Vec<Stranger>,
    printer_dangers: Vec<Danger>,
}

impl Libraries {
    /// The nearest preset of a line that is not from a stranger.
    fn trusted(
        &self,
        kind: Kind,
        key: &PresetKey,
        strangers: &[LibraryId],
    ) -> Result<Option<PresetKey>, ChainError> {
        let found = self.find(kind, key);
        let found = found.ok_or_else(|| ChainError::Missing { kind, key: key.clone(), by: None })?;
        let line = self.ancestry(found)?;
        Ok(line.into_iter().map(|one| one.key()).find(|key| !strangers.contains(&key.library)))
    }

    fn resolve_all(&self, kind: Kind, key: &PresetKey, facts: &[Facts]) -> Result<Values, ChainError> {
        Ok(Values::of_configs(&self.chain(kind, key)?.resolve_each(facts)))
    }

    /// All that a preset can have, with every table of the strangers it extends: what is installed can change later.
    fn all_values(
        &self,
        kind: Kind,
        key: &PresetKey,
        facts: &[Facts],
        strangers: &[LibraryId],
    ) -> Result<Values, ChainError> {
        let chain = self.chain(kind, key)?;
        let mut all = Values::of_configs(&chain.resolve_each(facts));
        for (_, preset) in chain.presets().filter(|(key, _)| strangers.contains(&key.library)) {
            for (id, values) in Values::of(preset).0 {
                values.iter().for_each(|value| all.add(id, value));
            }
        }
        Ok(all)
    }

    fn parts(&self, setup: &Setup, strangers: &[LibraryId]) -> Result<Parts, ChainError> {
        let facts = self.facts_in_use(&setup.printer)?;
        let with_modes = |facts: &[Facts]| -> Vec<Facts> {
            facts.iter().flat_map(|one| [one.clone(), one.clone().with_mode("quiet")]).collect()
        };
        let mut all = Vec::new();
        let mut printer_dangers = Vec::new();

        let base = self.trusted(Kind::Printer, &setup.printer.preset, strangers)?;
        let mut own =
            self.all_values(Kind::Printer, &setup.printer.preset, &with_modes(&facts), strangers)?;
        let nozzle = |value: f64| Value::from(vec![value]);
        let nozzles = facts.iter().filter_map(|one| one.nozzle).chain(setup.printer.installed.nozzle.clone());
        nozzles.for_each(|value| own.add(keys::NOZZLE_DIAMETER.id, &nozzle(value)));
        own.apply(&setup.printer.edits);
        // What is installed in the trusted printer comes first, but trusted presets are right for other nozzles too.
        let mut trusted_facts = Vec::new();
        if let Some(base) = &base {
            trusted_facts = self.facts_in_use(&base.clone().into())?;
        }
        let installed: Vec<_> = trusted_facts.iter().filter_map(|one| one.nozzle).collect();
        trusted_facts.extend(facts.iter().cloned());
        let mut usual = Values::default();
        if let Some(base) = &base {
            usual = self.resolve_all(Kind::Printer, base, &with_modes(&trusted_facts))?;
            let offered = self.find(Kind::Printer, base).map(|one| self.printer(one, &trusted_facts[0]));
            let offered = offered.transpose()?.map(|section| section.nozzles).unwrap_or_default();
            // What the project says is installed is not usual.
            usual.0.remove(&keys::NOZZLE_DIAMETER.id);
            let nozzles = installed.into_iter().chain(offered);
            nozzles.for_each(|value| usual.add(keys::NOZZLE_DIAMETER.id, &nozzle(value)));
        }
        let mut stranger =
            |place: Place, kind: Kind, key: &PresetKey, base: &Option<PresetKey>, own: &Values| {
                if !strangers.contains(&key.library) {
                    return;
                }
                let name = |key: &PresetKey| self.find(kind, key).map(|one| shown(&one.entry().name));
                let is_filament = kind == Kind::Filament;
                let material = own.items(keys::MATERIAL_TYPE.id).into_iter().next().filter(|_| is_filament);
                let hottest = if is_filament {
                    own.highest(own.0.keys().copied().filter(|id| is_nozzle_heat(*id)))
                } else {
                    0.0
                };
                all.push(Stranger {
                    place,
                    preset: key.clone(),
                    name: name(key).unwrap_or_default(),
                    base: base.as_ref().map(|base| (base.clone(), name(base).unwrap_or_default())),
                    material: material.unwrap_or_default(),
                    hottest,
                });
            };
        let key = &setup.printer.preset;
        stranger(Place::Printer, Kind::Printer, key, &base, &own);
        match &base {
            None => printer_dangers.push(Danger::UnknownPrinter),
            Some(base) if base != key && strangers.contains(&key.library) => {
                let name = |key| self.find(Kind::Printer, key).map(|one| one.entry().name.to_string());
                let known = (base.clone(), name(base).unwrap_or_default());
                let line = self.chain(Kind::Printer, key)?;
                let theirs = line.presets().filter(|(key, _)| strangers.contains(&key.library));
                let called: Vec<_> = theirs.flat_map(|(_, preset)| models(preset)).collect();
                let name = name(key).unwrap_or_default();
                printer_dangers.extend(self.disguise(&name, &called, &known, &key.library));
            }
            Some(_) => {}
        }
        let chain = self.chain(Kind::Printer, key)?;
        for (key, preset) in chain.presets().filter(|(key, _)| strangers.contains(&key.library)) {
            printer_dangers.extend(runs_gcode_of(key, preset));
        }
        let known_printer = usual.clone();
        let printer = Part { place: Place::Printer, own, usual, is_known: base.is_some() };

        let key = &setup.process.preset;
        let base = self.trusted(Kind::Process, key, strangers)?;
        let mut own = self.all_values(Kind::Process, key, &facts, strangers)?;
        own.apply(&setup.process.edits);
        stranger(Place::Process, Kind::Process, key, &base, &own);
        let usual = base.map(|base| self.resolve_all(Kind::Process, &base, &trusted_facts)).transpose()?;
        let process = Part { place: Place::Process, own, usual: usual.unwrap_or_default(), is_known: true };

        let mut filaments = Vec::new();
        for (slot, Choice { preset: key, edits }) in setup.filaments.iter().enumerate() {
            let place = Place::Filament(slot);
            let base = self.trusted(Kind::Filament, key, strangers)?;
            let mut own = self.all_values(Kind::Filament, key, &facts, strangers)?;
            own.apply(edits);
            stranger(place.clone(), Kind::Filament, key, &base, &own);
            let usual = match base {
                Some(base) => self.resolve_all(Kind::Filament, &base, &trusted_facts)?,
                None => {
                    let material = own.items(keys::MATERIAL_TYPE.id).into_iter().next();
                    Values::stand_in(&material.unwrap_or_default())
                }
            };
            filaments.push(Part { place, own, usual: usual.or_printer(&known_printer), is_known: true });
        }
        Ok(Parts { printer, process, filaments, strangers: all, printer_dangers })
    }

    /// Everything in the setup of a project from somebody else that could do harm. `strangers` are the libraries that hold the
    /// presets that came with the project. All changes in the setup count as those of the stranger.
    pub fn setup_risks(&self, setup: &Setup, strangers: &[LibraryId]) -> Result<SetupRisks, ChainError> {
        let mut parts = self.parts(setup, strangers)?;
        let mut found: Vec<Risk> =
            parts.printer_dangers.drain(..).map(|danger| Risk { place: Place::Printer, danger }).collect();
        parts.printer.risks(&mut found);
        parts.process.risks(&mut found);
        parts.filaments.iter().for_each(|part| part.risks(&mut found));

        // What the project sets goes before all presets.
        let nothing = Values::default();
        let loose = parts.filaments.first().map_or(&nothing, |part| &part.usual);
        for (id, value) in setup.project.iter() {
            let filaments = parts.filaments.iter().filter(|_| id.is_in(Kind::Filament));
            let of = |part: &Part, kind| id.is_in(kind).then(|| danger(id, value, &part.usual));
            let mut all: Vec<_> = filaments.map(|part| danger(id, value, &part.usual)).collect();
            let printer = of(&parts.printer, Kind::Printer).flatten();
            all.push(printer.filter(|danger| parts.printer.is_known || danger.is_code()));
            all.extend(of(&parts.process, Kind::Process));
            if Kind::ALL.iter().all(|kind| !id.is_in(*kind)) {
                // It is in no preset.
                all.push(danger(id, value, loose));
            }
            let danger = all.into_iter().flatten().next();
            found.extend(danger.map(|danger| Risk { place: Place::Project, danger }));
        }

        let project = |own: &Values| {
            let mut own = own.clone();
            own.apply(&setup.project);
            own
        };
        // Which of them made a setting what it is.
        let mut add = |part: &Part, id: OptionId, harm: Harm, is_up: bool| match setup.project.value(id) {
            None => part.combined(id, harm, is_up, &mut found),
            Some(value) => {
                let part = Part {
                    place: Place::Project,
                    own: Values([(id, vec![value.clone()])].into()),
                    usual: part.usual.clone(),
                    is_known: true,
                };
                part.combined(id, harm, is_up, &mut found);
            }
        };
        let (height, offset) = (keys::LAYER_FIRST_LAYER_HEIGHT.id, keys::BED_Z_OFFSET.id);
        let own_height = project(&parts.process.own).lowest(height);
        let usual_height = parts.process.usual.lowest(height);
        let printer = &parts.printer;
        let lowered = project(&printer.own).lowest(offset) - printer.usual.lowest(offset);
        let by = if printer.is_known { lowered } else { 0.0 };
        if is_low_start(own_height, usual_height, by) {
            if own_height < usual_height {
                add(&parts.process, height, Harm::Collision, false);
            }
            if by < 0.0 {
                add(printer, offset, Harm::Collision, false);
            }
        }
        let process = process_flow(&project(&parts.process.own), &parts.process.usual);
        for part in &parts.filaments {
            let filament = flow(&FLOW[..1], &project(&part.own), &part.usual);
            if product(&process) * product(&filament) > MOST_FLOW {
                process.iter().for_each(|(_, id)| add(&parts.process, *id, Harm::Other, true));
                filament.iter().for_each(|(_, id)| add(part, *id, Harm::Other, true));
            }
        }
        sort(&mut found);
        Ok(SetupRisks { found, strangers: parts.strangers })
    }

    /// What the settings of a plate, object or part would do on top of a setup; the last of `layers` counts. Only what they set
    /// themselves is listed, as [`Place::Project`].
    pub fn overlay_risks(
        &self,
        setup: &Setup,
        strangers: &[LibraryId],
        layers: &[&DynamicConfig],
    ) -> Result<Vec<Risk>, ChainError> {
        let mut setup = setup.clone();
        layers.iter().for_each(|layer| setup.project.apply(layer));
        let mut found = self.setup_risks(&setup, strangers)?.found;
        found.retain(|risk| {
            let is_theirs = |id| layers.iter().any(|layer| layer.value(id).is_some());
            risk.place == Place::Project && risk.danger.setting().is_some_and(is_theirs)
        });
        Ok(found)
    }

    /// Takes out of a setup what [`setup_risks`](Self::setup_risks) finds, and keeps the rest. The printer becomes the trusted
    /// one that it builds on, with its own limits, G-code and what is installed in it.
    ///
    /// Returns what is still wrong, such as a printer that builds on none that is known here: let the user choose one with
    /// [`adapt`](Self::adapt) and do this again.
    pub fn make_safe(&self, setup: &mut Setup, strangers: &[LibraryId]) -> Result<Vec<Risk>, ChainError> {
        let mut safe = setup.clone();
        if let Some(base) = self.trusted(Kind::Printer, &safe.printer.preset, strangers)? {
            // What is not dangerous of the changes to the printer stays.
            let edits = std::mem::take(&mut safe.printer.edits);
            safe.printer = PrinterInUse { edits, ..base.into() };
        }
        // Without one of the settings, others can still go too far together.
        for _ in 0..8 {
            let found = self.setup_risks(&safe, strangers)?.found;
            if found.is_empty() {
                break;
            }
            let parts = self.parts(&safe, strangers)?;
            for risk in &found {
                let Some(id) = risk.danger.setting() else { continue };
                let restore = |edits: &mut DynamicConfig, part: &Part| {
                    // First without the change, then against the preset.
                    if edits.remove(id).is_none() {
                        let usual = part.usual.first(id);
                        let usual = if usual.is_nil() { id.default_value().clone() } else { usual };
                        _ = edits.set_value(id, usual);
                    }
                };
                match risk.place {
                    Place::Printer => {
                        if parts.printer.is_known {
                            restore(&mut safe.printer.edits, &parts.printer);
                        }
                    }
                    Place::Process => restore(&mut safe.process.edits, &parts.process),
                    Place::Filament(slot) => {
                        restore(&mut safe.filaments[slot].edits, &parts.filaments[slot]);
                    }
                    Place::Project => _ = safe.project.remove(id),
                    Place::File { .. } => {}
                }
            }
        }
        let left = self.setup_risks(&safe, strangers)?.found;
        *setup = safe;
        Ok(left)
    }
}

impl Incoming {
    /// Takes the settings out of the file that [`Libraries::file_risks`] finds. What it extends decides about them then.
    /// Returns what is still wrong.
    pub fn make_safe(&mut self, libraries: &Libraries) -> Result<Vec<Risk>, SafeError> {
        loop {
            let found = libraries.file_risks(self)?;
            let mut has_changed = false;
            for id in found.iter().filter_map(|risk| risk.danger.setting()) {
                for scope in (0..self.preset().when.len()).map(Scope::When).chain([Scope::Always]) {
                    if self.preset().stated(scope).iter().any(|stated| stated.id == id) {
                        self.file.unset(scope, id)?;
                        has_changed = true;
                    }
                }
            }
            for risk in &found {
                match &risk.danger {
                    Danger::StandsInFor { .. } => self.file.set_replaces(None)?,
                    Danger::RunsGcodeOf { .. } => {
                        if let Section::Printer(mut section) = self.preset().section.clone() {
                            section.runs_gcode_of = None;
                            self.file.set_section(&Section::Printer(section))?;
                        }
                        for index in 0..self.preset().when.len() {
                            if let Some(mut section) = self.preset().when[index].printer.clone() {
                                section.runs_gcode_of = None;
                                self.file.set_when_printer(index, Some(&section))?;
                            }
                        }
                    }
                    _ => continue,
                }
                has_changed = true;
            }
            if !has_changed {
                return Ok(found);
            }
        }
    }
}

/// A file cannot be judged or changed.
#[derive(Debug, thiserror::Error)]
pub enum SafeError {
    #[error(transparent)]
    Chain(#[from] ChainError),
    #[error(transparent)]
    Edit(#[from] EditError),
}
