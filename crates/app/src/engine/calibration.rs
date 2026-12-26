//! Prints that find out what a filament or printer needs. Each is a plate of its own with ordinary settings, so that all of
//! it can be looked at and changed. What the user's own settings could do to spoil a test is turned off on that plate.

use glam::{DAffine3, DMat3, DVec2, DVec3};
use rslicer_config::enums::{ExtruderType, GcodeFlavor};
use rslicer_config::{
    CustomGcodeItem, CustomGcodeKind, DynamicConfig, Key, List, Lookup, OptionId, Scope, keys,
};
use rslicer_mesh::shapes;
use rslicer_model::{Calibration, HeightRange, Object, Part, PartKind, Trial};
use rslicer_print::Flow;

use super::SliceRequest;
use super::numerals::{TALL, numerals, width};

/// What the user decides about a calibration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wish {
    /// The slot of the filament to test.
    pub filament: usize,
    /// Whether the filament goes through a long tube, which takes ten times the pressure advance.
    pub is_bowden: bool,
    /// Flow in small steps around the present value, for a second round.
    pub is_fine: bool,
}

impl Wish {
    /// What suits the printer.
    pub fn new(job: &SliceRequest, filament: usize) -> Self {
        let is_bowden = is_bowden(&job.config, filament);
        Self { filament, is_bowden, is_fine: false }
    }
}

/// Whether the extruder of a filament feeds it through a tube, as far as the printer says so.
pub fn is_bowden(config: &DynamicConfig, filament: usize) -> bool {
    // Many profiles leave the type out, but pull the filament back as far as only a tube needs. Direct drives with wide
    // nozzles do so by 3 mm.
    const LONG: f64 = 4.0;
    let extruder = extruder(config, filament);
    config.get_or_default(keys::EXTRUDER_TYPE).at(extruder) == ExtruderType::Bowden
        || config.get_or_default(keys::RETRACTION_LENGTH).at(extruder) >= LONG
}

/// The extruder that prints with a filament.
fn extruder(config: &DynamicConfig, filament: usize) -> usize {
    let nozzles = config.get_or_default(keys::NOZZLE_DIAMETER).len();
    let is_shared = config.get_or_default(keys::MULTI_MATERIAL_SINGLE_EXTRUDER);
    if is_shared || filament >= nozzles { 0 } else { filament }
}

/// A plate for a calibration.
pub struct Calibrated {
    /// With places relative to the middle of the plate, if they matter.
    pub objects: Vec<(Object, Option<DVec2>)>,
    /// Goes on top of the presets, for this plate only.
    pub settings: DynamicConfig,
    pub events: Vec<CustomGcodeItem>,
    /// How to read the result.
    pub trial: Trial,
}

/// How to read a test print, for as long as it exists.
pub fn about(trial: &Trial) -> String {
    let first = trial.values.first().copied().unwrap_or_default();
    let last = trial.values.last().copied().unwrap_or_default();
    let step = trial.values.get(1).map_or(0.0, |second| second - first);
    let step = rounded(step);
    let tall = trial.step;
    match trial.kind {
        Calibration::Temperature => format!(
            "{first} °C at the bottom, {} °C less every {tall} mm, {last} °C at the top. The numbers on the pillar are the temperatures. Pick the one with a straight bridge, clean corners and no strings.",
            -step
        ),
        Calibration::FlowRate => {
            "Each tile has its own flow, and its number says by how many percent it differs. Pick the one with the smoothest top: gaps between lines mean too little, ridges too much.".into()
        }
        Calibration::PressureAdvance => format!(
            "{first} at the bottom, {step} more every {tall} mm, up to {last}. Look at the corners in front: they bulge where the value is too low, and are rounded or thin where it is too high. Measure the height of the sharpest ones. The numbers on the front are values too, each from its lower edge on."
        ),
        Calibration::MaxFlow => format!(
            "{first} mm³/s at the bottom, {step} more every {tall} mm, up to {last}. Measure up to where the wall is still smooth and solid. Above that, the hotend is too slow."
        ),
        Calibration::Tolerance => {
            "The number at each hole is the gap around the pin in mm, on every side. The smallest hole that lets the pin turn is the gap to leave between moving parts in your own models.".into()
        }
    }
}

/// Text of a value of a test print, with its unit.
pub fn value_text(kind: Calibration, value: f64) -> String {
    let value = rounded(value);
    let unit = match kind {
        Calibration::Temperature => " °C",
        Calibration::MaxFlow => " mm³/s",
        Calibration::Tolerance => " mm",
        Calibration::FlowRate | Calibration::PressureAdvance => "",
    };
    format!("{value}{unit}")
}

/// What would spoil every test. They need each layer to be as high as they say, and only the filament that they are for.
const NEUTRAL: [(OptionId, &str); 34] = [
    (keys::SUPPORT_ENABLED.id, "0"),
    (keys::SUPPORT_ENFORCED_LAYERS.id, "0"),
    (keys::RAFT_LAYERS.id, "0"),
    (keys::SPIRAL_VASE_ENABLED.id, "0"),
    (keys::SEQUENCE_MODE.id, "by_layer"),
    (keys::LAYER_PRECISE_Z.id, "0"),
    (keys::Z_CONTOURING_ENABLED.id, "0"),
    (keys::SLICING_MODE.id, "regular"),
    (keys::FUZZY_SKIN_WALLS.id, "disabled"),
    (keys::IRONING_TYPE.id, "none"),
    (keys::SEAM_SCARF_WALLS.id, "none"),
    (keys::WALL_ALTERNATE_EXTRA.id, "0"),
    (keys::SEAM_STAGGERED_INNER.id, "0"),
    (keys::OVERHANG_REVERSAL_ENABLED.id, "0"),
    (keys::OVERHANG_MAKE_PRINTABLE_ENABLED.id, "0"),
    (keys::INTERLOCKING_ENABLED.id, "0"),
    (keys::SKIRT_DRAFT_SHIELD.id, "disabled"),
    (keys::PRIME_TOWER_ENABLED.id, "0"),
    (keys::CLUMPING_DETECTION_ENABLED.id, "0"),
    (keys::TIMELAPSE_TYPE.id, "traditional"),
    (keys::RESONANCE_AVOIDANCE_ENABLED.id, "0"),
    (keys::EXTRUSION_RATE_SMOOTHING_MAX_SLOPE.id, "0"),
    (keys::FLOW_ADAPTIVE_VOLUMETRIC_SPEED.id, "0"),
    (keys::FLOW_RATIO_PER_FEATURE.id, "0"),
    (keys::SMALL_AREA_FLOW_ENABLED.id, "0"),
    (keys::FILAMENT_FOR_SPARSE_INFILL.id, "0"),
    (keys::FILAMENT_FOR_INTERNAL_SOLID_INFILL.id, "0"),
    (keys::FILAMENT_FOR_TOP_SURFACE.id, "0"),
    (keys::FILAMENT_FOR_BOTTOM_SURFACE.id, "0"),
    (keys::FILAMENT_FOR_OUTER_WALL.id, "0"),
    (keys::FILAMENT_FOR_INNER_WALL.id, "0"),
    (keys::PROJECT_FIRST_LAYER_FILAMENT_ORDER.id, "0"),
    (keys::PROJECT_OTHER_LAYERS_FILAMENT_ORDER_COUNT.id, "0"),
    (keys::TOP_SURFACE_CALIBRATION_ORDER.id, "0"),
];

/// A plate in the making.
struct Draft<'a> {
    job: &'a SliceRequest,
    config: &'a DynamicConfig,
    slot: usize,
    nozzle: f64,
    /// For the plate, and for each object.
    plate: DynamicConfig,
    shape: DynamicConfig,
    events: Vec<CustomGcodeItem>,
    height: f64,
}

pub(super) fn plate(kind: Calibration, wish: Wish, job: &SliceRequest) -> Calibrated {
    let config = &*job.config;
    let slot = wish.filament.min(job.document.filament_count().saturating_sub(1));
    let nozzle = config.get_or_default(keys::NOZZLE_DIAMETER).at(extruder(config, slot)).clamp(0.1, 2.0);
    let mut draft = Draft {
        job,
        config,
        slot,
        nozzle,
        plate: DynamicConfig::new(),
        shape: DynamicConfig::new(),
        events: Vec::new(),
        height: 0.0,
    };
    for (id, text) in NEUTRAL {
        draft.set(id, text);
    }
    draft.shape.set(keys::FILAMENT_FOR_OBJECT, slot as i32 + 1);
    let (mut objects, step, values) = match kind {
        Calibration::Temperature => draft.temperature(),
        Calibration::FlowRate => draft.flow_rate(wish.is_fine),
        Calibration::PressureAdvance => draft.pressure_advance(wish.is_bowden),
        Calibration::MaxFlow => draft.max_flow(),
        Calibration::Tolerance => draft.tolerance(),
    };
    for (object, _) in &mut objects {
        let own = std::mem::replace(&mut object.settings, draft.shape.clone());
        object.settings.apply(&own);
    }
    let trial = Trial { kind, filament: slot, material: job.presets.filament_name(slot), step, values };
    Calibrated { objects, settings: draft.plate, events: draft.events, trial }
}

/// The objects, the height of each step and the values.
type Made = (Vec<(Object, Option<DVec2>)>, f64, Vec<f64>);

impl Draft<'_> {
    /// Sets an option for everything on the plate; one with a list for each filament or nozzle.
    fn set(&mut self, id: OptionId, value: impl ToString) {
        let mut text = value.to_string();
        if id.def().is_list {
            let count = self.config.value(id).and_then(|v| v.list_len()).unwrap_or(1).max(1);
            text = vec![text; count].join(",");
        }
        // Objects can also be looked at one by one, and other slicers know no such settings of a plate.
        let of_objects = matches!(id.def().scope, Scope::Region | Scope::Object);
        for config in [Some(&mut self.plate), of_objects.then_some(&mut self.shape)].into_iter().flatten() {
            let done = config.set_text(id, &text);
            debug_assert!(done.is_ok(), "{}: {text}", id.name());
        }
    }

    /// Every layer is this high, so that steps begin where they should.
    fn set_layer_height(&mut self, height: f64) {
        let height = rounded(height);
        self.height = height;
        self.set(keys::LAYER_HEIGHT.id, height);
        self.set(keys::LAYER_FIRST_LAYER_HEIGHT.id, height);
    }

    /// The highest layer up to a share of the nozzle that the printer allows.
    fn layer(&self, share: f64) -> f64 {
        let most = self.config.get_or_default(keys::LAYER_MAX_HEIGHT);
        let most = most.at(extruder(self.config, self.slot));
        let height = self.nozzle * share;
        if most > 0.0 { height.min(most) } else { height }
    }

    /// Inserts a command with the first layer that lies above a height.
    fn at(&mut self, z: f64, command: String) {
        self.events.push(CustomGcodeItem {
            print_z: z + self.height,
            kind: CustomGcodeKind::Custom,
            extruder: self.slot as i32 + 1,
            color: String::new(),
            extra: command,
        });
    }

    /// A hollow wall that stands by itself.
    fn hollow(&mut self, walls: u32, brim: &str) {
        for (id, text) in [
            (keys::SPARSE_INFILL_DENSITY.id, "0"),
            (keys::TOP_SHELL_LAYERS.id, "0"),
            (keys::BOTTOM_SHELL_LAYERS.id, "0"),
            (keys::WALL_DETECT_THIN.id, "0"),
            (keys::BRIM_WIDTH.id, "5"),
            (keys::BRIM_GAP.id, "0"),
            (keys::BRIM_TYPE.id, brim),
            // Speeds are what is tested.
            (keys::COOLING_SLOW_DOWN.id, "0"),
            (keys::SPEED_SLOW_LAYERS.id, "0"),
            (keys::SPEED_OVERHANG_ENABLED.id, "0"),
            (keys::SPEED_OVERHANG_SLOW_CURLED_WALLS.id, "0"),
        ] {
            self.set(id, text);
        }
        self.set(keys::WALL_LOOPS.id, walls);
    }

    /// The width of a square of the numbers: at least one line, but readable.
    fn square(&self) -> f64 {
        (self.nozzle * 2.5).clamp(0.5, 1.2)
    }

    /// Numbers on the side that faces the front: raised by `depth`, or cut in as deep.
    fn number(&self, text: &str, at: DVec3, depth: f64, is_cut: bool) -> Part {
        /// How far it goes into the wall that it is on, or out of the one that it cuts.
        const OVERLAP: f64 = 0.5;
        let mesh = numerals(text, self.square(), depth + OVERLAP);
        let back = if is_cut { depth } else { OVERLAP };
        let upright = DMat3::from_cols(DVec3::X, DVec3::Z, DVec3::NEG_Y);
        let transform = DAffine3::from_mat3_translation(upright, at + DVec3::Y * back);
        let kind = if is_cut { PartKind::Negative } else { PartKind::Solid };
        Part::new(text, mesh).with_kind(kind).with_transform(transform)
    }

    /// A value of the filament that is tested.
    fn own(&self, id: OptionId) -> f64 {
        self.job.filament(self.slot, id)
    }

    /// The flow that the filament and the process ask for, by which all lines get more or less plastic.
    fn ratio(&self) -> f64 {
        let own = self.own(keys::FLOW_RATIO.id);
        (if own > 0.0 { own } else { 1.0 }) * self.config.get_or_default(keys::FLOW_RATIO_OVERALL)
    }

    /// The speed at which a line takes a flow in mm³/s.
    fn speed(&self, flow: f64, width: f64) -> f64 {
        let area = Flow::new(width, self.height, self.nozzle).map_or(width * self.height, |f| f.area());
        flow / (area * self.ratio())
    }

    // Orca: Plater.cpp::Plater::calib_temp
    fn temperature(&mut self) -> Made {
        const STEP: i32 = 5;
        const MOST: i32 = 11;
        /// Between the pillars: far enough for strings and for a bridge that can sag.
        const GAP: f64 = 30.0;
        const DEEP: f64 = 10.0;
        let of = |id: OptionId| self.own(id).round() as i32;
        let usual = of(keys::TEMPERATURE_NOZZLE.id);
        let (low, high) = (of(keys::TEMPERATURE_MIN_NOZZLE.id), of(keys::TEMPERATURE_MAX_NOZZLE.id));
        let (low, high) = if low > 0 && high > low { (low, high) } else { (usual - 20, usual + 20) };

        self.set_layer_height(self.layer(0.5));
        // The numbers have to fit on a step.
        let square = self.square();
        let tall = if self.nozzle < 0.3 { 5.0 } else { 10.0 };
        let room = self.job.volume.height;
        let fits = if room > 0.0 { ((room - 1.0) / tall) as i32 } else { MOST };
        let steps = ((high - low) / STEP + 1).clamp(2, MOST).min(fits.max(1));
        // Of a wide range, the part around the usual value.
        let high = high.min((usual + steps / 2 * STEP).max(low + (steps - 1) * STEP));
        let values: Vec<i32> = (0..steps).map(|i| high - STEP * i).collect();

        self.set(keys::TEMPERATURE_NOZZLE.id, high);
        self.set(keys::TEMPERATURE_FIRST_LAYER_NOZZLE.id, high);
        for (id, text) in
            [(keys::BRIM_TYPE.id, "outer"), (keys::BRIM_WIDTH.id, "5"), (keys::BRIM_GAP.id, "0")]
        {
            self.set(id, text);
        }
        for (i, value) in values.iter().enumerate().skip(1) {
            let command = temperature(self.config, *value);
            self.at(i as f64 * tall, command);
        }

        let wide = width("000") as f64 * square + 3.0;
        let height = tall * f64::from(steps);
        let (left, right) = (-(GAP + wide) / 2.0, (GAP + DEEP) / 2.0);
        // The whole is centered, as objects are.
        let middle = (DEEP - wide) / 2.0;
        let (left, right) = (left - middle, right - middle);
        let mut parts = vec![
            block("Left pillar", [wide, DEEP, height], [left, 0.0, 0.0]),
            block("Right pillar", [DEEP, DEEP, height], [right, 0.0, 0.0]),
        ];
        let thick = (4.0 * self.height).min(tall / 4.0);
        for (i, value) in values.iter().enumerate() {
            let top = tall * (i + 1) as f64;
            // Into both pillars, so that all of it is one body.
            let size = [GAP + 4.0, DEEP, thick];
            parts.push(block(&format!("Bridge {value} °C"), size, [-middle, 0.0, top - thick]));
        }
        for (i, value) in values.iter().enumerate() {
            let z = tall * i as f64 + (tall - TALL as f64 * square) / 2.0;
            let at = DVec3::new(left, -DEEP / 2.0, z);
            parts.push(self.number(&value.to_string(), at, self.nozzle, true));
        }
        let tower = Object::new("Temperature tower", parts);
        (vec![(tower, Some(DVec2::ZERO))], tall, values.into_iter().map(f64::from).collect())
    }

    // Orca: Plater.cpp::adjust_settings_for_flowrate_calib
    fn flow_rate(&mut self, is_fine: bool) -> Made {
        /// Layers of a tile: 2 at the bottom, 5 at the top.
        const LAYERS: f64 = 10.0;
        const GAP: f64 = 5.0;
        let step = if is_fine { 0.01 } else { 0.05 };
        let own = self.own(keys::FLOW_RATIO.id);
        let (own, others) =
            (if own > 0.0 { own } else { 1.0 }, self.config.get_or_default(keys::FLOW_RATIO_OVERALL));
        let values = (-4..=4).map(|i| rounded(own * (1.0 + step * f64::from(i))));
        let values: Vec<f64> = values.collect();

        self.set_layer_height(self.layer(0.5));
        let line = rounded(self.nozzle * 1.2);
        for (id, text) in [
            (keys::WALL_LOOPS.id, "1"),
            (keys::WALL_SINGLE_ON_TOP.id, "1"),
            (keys::WALL_SINGLE_ON_TOP_THRESHOLD.id, "100%"),
            (keys::INTERNAL_BRIDGE_THICK.id, "0"),
            (keys::BRIDGE_EXTRA_LAYER.id, "disabled"),
            (keys::INTERNAL_BRIDGE_DENSITY.id, "100%"),
            (keys::SPARSE_INFILL_DENSITY.id, "35%"),
            (keys::SPARSE_INFILL_PATTERN.id, "rectilinear"),
            (keys::BOTTOM_SHELL_LAYERS.id, "2"),
            (keys::TOP_SHELL_LAYERS.id, "5"),
            (keys::BOTTOM_SHELL_THICKNESS.id, "0"),
            (keys::TOP_SHELL_THICKNESS.id, "0"),
            (keys::WALL_DETECT_THIN.id, "1"),
            (keys::GAP_FILL_MIN_LENGTH.id, "0"),
            (keys::GAP_FILL_SURFACES.id, "nowhere"),
            (keys::SPARSE_INFILL_DIRECTION.id, "45"),
            (keys::SOLID_INFILL_DIRECTION.id, "135"),
            (keys::SPARSE_INFILL_ALIGN_TO_MODEL.id, "1"),
            (keys::SOLID_INFILL_CENTER_PER_PART.id, "0"),
            (keys::FLOW_RATIO_TOP_SURFACE.id, "1"),
            // Lines from two directions meet, where too much plastic shows and can be felt.
            (keys::TOP_SURFACE_PATTERN.id, "archimedean_chords"),
            (keys::SOLID_INFILL_PATTERN_CENTER.id, "each_surface"),
            (keys::TOP_SURFACE_FILL_ORDER.id, "default"),
            (keys::TOP_SURFACE_CALIBRATION_ORDER.id, "1"),
            (keys::TRAVEL_AVOID_CROSSING_WALLS.id, "1"),
            // Tiles must not grow together.
            (keys::BRIM_TYPE.id, "none"),
        ] {
            self.set(id, text);
        }
        self.set(keys::LINE_WIDTH_TOP_SURFACE.id, line);
        self.set(keys::LINE_WIDTH_INTERNAL_SOLID_INFILL.id, line);
        // The filament's limit would slow down only the tiles with the most flow, and speed changes how a surface looks.
        let limit = self.own(keys::FLOW_MAX_VOLUMETRIC_SPEED.id);
        if limit > 0.0 {
            // A little below it, as lengths are rounded in the file.
            let most = 0.97 * self.speed(limit, line) / (1.0 + 4.0 * step);
            for key in [keys::SPEED_INTERNAL_SOLID_INFILL, keys::SPEED_TOP_SURFACE] {
                let speed = self.config.get_or_default(key).at(0);
                self.set(key.id, speed.min(most).floor().max(1.0));
            }
        }

        let scale = if self.nozzle > 0.72 { self.nozzle / 0.6 } else { 1.0 };
        let (side, square) = (30.0 * scale, self.square());
        let tab = TALL as f64 * square + 2.0;
        let deep = side + tab;
        let tile = |(i, value): (usize, &f64)| {
            let (column, row) = ((i % 3) as f64 - 1.0, (i / 3) as f64 - 1.0);
            let percent = (i as f64 - 4.0) * step * 100.0;
            let label = if i == 4 { "0".to_owned() } else { format!("{percent:+.0}") };
            // The number lies on a step in front, lower than the surface that is judged.
            let low = 3.0 * self.height;
            let y = -deep / 2.0 + 1.0;
            let number = Part::new(&label, numerals(&label, square, low + 3.0 * self.height))
                .with_transform(DAffine3::from_translation(DVec3::new(0.0, y, 0.0)));
            let parts = [
                block("Tile", [side, side, LAYERS * self.height], [0.0, tab / 2.0, 0.0]),
                // Into the tile, so that both are one body.
                block("Step", [side, tab + 1.0, low], [0.0, (1.0 - side) / 2.0, 0.0]),
                number,
            ];
            let mut object = Object::new(format!("Flow {label}%"), parts);
            object.settings.set(keys::FLOW_RATIO_OVERALL, rounded(others * value / own));
            (object, Some(DVec2::new(column * (side + GAP), row * (deep + GAP))))
        };
        (values.iter().enumerate().map(tile).collect(), 0.0, values)
    }

    // Orca: Plater.cpp::Plater::_calib_pa_tower, calib_dlg.cpp::PA_Calibration_Dlg::reset_params
    fn pressure_advance(&mut self, is_bowden: bool) -> Made {
        const STEPS: usize = 51;
        const SIDE: f64 = 60.0;
        /// Steps between the numbers.
        const NUMBERS: usize = 10;
        let step = if is_bowden { 0.02 } else { 0.002 };
        let values = (0..STEPS).map(|i| rounded(i as f64 * step));
        let values: Vec<f64> = values.collect();
        let most = self.layer(0.75);
        self.set_layer_height(self.config.get_or_default(keys::LAYER_HEIGHT).clamp(0.05, most));
        // At least three layers for each value.
        let tall = (3.0 * self.height).ceil().max(1.0);

        self.hollow(2, "outer");
        self.set(keys::SEAM_POSITION.id, "back");
        self.set(keys::PRESSURE_ADVANCE_ENABLED.id, "0");
        self.set(keys::PRESSURE_ADVANCE_ADAPTIVE_ENABLED.id, "0");
        // Corners tell more, the faster the walls are.
        let fast = self.config.get_or_default(keys::SPEED_OUTER_WALL).at(0).max(100.0);
        let limit = self.own(keys::FLOW_MAX_VOLUMETRIC_SPEED.id);
        let usual = self.nozzle * 1.125;
        let speed = if limit > 0.0 { fast.min(self.speed(limit, usual)) } else { fast };
        self.set(keys::SPEED_OUTER_WALL.id, speed.floor().max(1.0));
        self.set(keys::SPEED_INNER_WALL.id, speed.floor().max(1.0));
        let drive = extruder(self.config, self.slot);
        for (i, value) in values.iter().enumerate() {
            let command = pressure_advance(self.config, drive, *value);
            self.at(i as f64 * tall, command);
        }

        let height = tall * STEPS as f64;
        // Seams go to the ridge at the back, away from the corners.
        let ridge = DAffine3::from_translation(DVec3::Y * SIDE / 2.0)
            * DAffine3::from_rotation_z(std::f64::consts::FRAC_PI_4)
            * DAffine3::from_translation(DVec3::new(-1.0, -1.0, 0.0));
        let mut parts = vec![
            block("Tower", [SIDE, SIDE, height], [0.0; 3]),
            Part::new("Seam", shapes::cuboid(2.0, 2.0, height)).with_transform(ridge),
        ];
        for i in (NUMBERS..STEPS - 1).step_by(NUMBERS) {
            let text = format!("{:.*}", if is_bowden { 1 } else { 2 }, values[i]);
            let at = DVec3::new(0.0, -SIDE / 2.0, i as f64 * tall);
            // As far as a line can hang over.
            parts.push(self.number(&text, at, self.nozzle * 0.75, false));
        }
        (vec![(Object::new("Pressure advance tower", parts), Some(DVec2::ZERO))], tall, values)
    }

    // Orca: Plater.cpp::Plater::calib_max_vol_speed
    fn max_flow(&mut self) -> Made {
        const TALL: f64 = 2.0;
        const STEPS: f64 = 20.0;
        let bed = self.job.volume.size();
        let size = DVec2::new(120.0, 25.0).min(bed - 20.0).max(DVec2::splat(20.0));
        let line = rounded(self.nozzle * 1.75);
        self.set_layer_height(self.layer(0.8));

        // What the profile says is where to look, whatever the nozzle and the hotend.
        let usual = self.own(keys::FLOW_MAX_VOLUMETRIC_SPEED.id);
        let usual = if (0.2..=100.0).contains(&usual) { usual } else { 12.0 * self.nozzle / 0.4 };
        let most = (2.0 * usual).min(self.fastest(size.x) / self.speed(1.0, line));
        let first = (0.3 * usual).min(most / 4.0);
        let raw = (most - first) / STEPS;
        let nice = [0.05, 0.1, 0.2, 0.25, 0.5, 1.0, 2.0, 2.5, 5.0, 10.0];
        let step = nice.into_iter().find(|step| *step >= raw - 1e-9).unwrap_or(raw);
        let from = (first / step).round().max(1.0);
        let count = (most / step + 1e-6).floor() - from + 1.0;
        let count = count.clamp(1.0, STEPS + 1.0) as usize;
        let values: Vec<f64> = (0..count).map(|i| rounded((from + i as f64) * step)).collect();

        self.hollow(1, "outer_and_inner");
        self.set(keys::SPIRAL_VASE_ENABLED.id, "1");
        self.set(keys::SPIRAL_VASE_STARTING_FLOW_RATIO.id, "1");
        // The last step would thin out like a hotend that is too slow.
        self.set(keys::SPIRAL_VASE_FINISHING_FLOW_RATIO.id, "1");
        self.set(keys::LINE_WIDTH_OUTER_WALL.id, line);
        self.set(keys::FLOW_MAX_VOLUMETRIC_SPEED.id, usual.max(200.0));
        let mut wall = block("Wall", [size.x, size.y, TALL * count as f64], [0.0; 3]);
        wall.name = "Wall".into();
        let mut wall = Object::new("Maximum flow", [wall]);
        let lists = self.config.value(keys::SPEED_OUTER_WALL.id).and_then(|v| v.list_len()).unwrap_or(1);
        let range = |(i, value): (usize, &f64)| {
            let mut settings = DynamicConfig::new();
            // Ranges have a layer height of their own, whether they change it or not.
            settings.set(keys::LAYER_HEIGHT, self.height);
            let speed = rounded(self.speed(*value, line));
            settings.set(keys::SPEED_OUTER_WALL, std::iter::repeat_n(speed, lists.max(1)).collect());
            HeightRange { from: i as f64 * TALL, to: (i + 1) as f64 * TALL, settings }
        };
        wall.height_ranges = values.iter().enumerate().map(range).collect();
        (vec![(wall, Some(DVec2::ZERO))], TALL, values)
    }

    /// The speed that the printer reaches on most of a line of this length.
    fn fastest(&self, length: f64) -> f64 {
        let at = |key: Key<List<f64>>| self.config.get_or_default(key).at(0);
        let limit = |value: f64| if value > 0.0 { value } else { f64::INFINITY };
        let own = at(keys::ACCELERATION_OUTER_WALL);
        let acceleration = limit(if own > 0.0 { own } else { at(keys::ACCELERATION_DEFAULT) })
            .min(limit(at(keys::LIMITS_MAX_ACCELERATION_EXTRUDING)))
            .min(limit(at(keys::LIMITS_MAX_ACCELERATION_X)));
        // A third of the line may go into getting there and stopping.
        let reached = (acceleration * length / 3.0).sqrt();
        let filament =
            std::f64::consts::PI * (self.config.get_or_default(keys::MATERIAL_DIAMETER).at(0) / 2.0).powi(2);
        // The way of the nozzle for each mm of filament.
        let geared = self.speed(filament, self.nozzle * 1.75) * limit(at(keys::LIMITS_MAX_SPEED_E));
        limit(at(keys::LIMITS_MAX_SPEED_X))
            .min(limit(at(keys::LIMITS_MAX_SPEED_Y)))
            .min(reached)
            .min(geared)
            .min(1000.0)
    }

    fn tolerance(&mut self) -> Made {
        const GAPS: [f64; 6] = [0.05, 0.1, 0.15, 0.2, 0.3, 0.4];
        const RADIUS: f64 = 5.0;
        const THICK: f64 = 8.0;
        const EDGE: f64 = 0.8;
        const SIDES: usize = 128;
        // Whatever the first layer does to an edge must not decide about the fit.
        let round = |radius: f64, height: f64, out: f64| {
            let profile = [
                (0.0, 0.0),
                (radius + out, 0.0),
                (radius, EDGE),
                (radius, height - EDGE),
                (radius + out, height),
                (0.0, height),
            ];
            shapes::revolve(&profile, SIDES, 0.0)
        };
        self.set(keys::BRIM_TYPE.id, "none");
        // Otherwise with the layers of the profile, as parts will be.
        let first = self.config.get_or_default(keys::LAYER_FIRST_LAYER_HEIGHT);
        self.set(keys::LAYER_FIRST_LAYER_HEIGHT.id, rounded(first.min(self.layer(0.75))));
        let square = self.square().min(0.8);
        let pitch = width("0.05") as f64 * square + 4.0;
        let pitch = pitch.max(2.0 * RADIUS + 6.0);
        let deep = 2.0 * RADIUS + 6.0 + TALL as f64 * square + 2.0;
        let long = pitch * GAPS.len() as f64;
        let mut parts = vec![block("Plate", [long, deep, THICK], [0.0; 3])];
        let x = |i: usize| (i as f64 - (GAPS.len() - 1) as f64 / 2.0) * pitch;
        for (i, gap) in GAPS.iter().enumerate() {
            let at = DVec3::new(x(i), deep / 2.0 - RADIUS - 3.0, 0.0);
            let hole = round(RADIUS + gap, THICK, EDGE);
            parts.push(
                Part::new(format!("Gap {gap} mm"), hole)
                    .with_kind(PartKind::Negative)
                    .with_transform(DAffine3::from_translation(at)),
            );
        }
        for (i, gap) in GAPS.iter().enumerate() {
            let text = gap.to_string();
            let at = DVec3::new(x(i), -deep / 2.0 + 1.5, THICK - 0.6);
            let number = Part::new(&text, numerals(&text, square, 1.0));
            parts.push(number.with_kind(PartKind::Negative).with_transform(DAffine3::from_translation(at)));
        }
        let pin = Object::new("Pin", [Part::new("Pin", round(RADIUS, 20.0, -EDGE))]);
        let beside = DVec2::new(0.0, deep / 2.0 + RADIUS + 8.0);
        let holes = Object::new("Tolerance", parts);
        (vec![(holes, Some(DVec2::ZERO)), (pin, Some(beside))], 0.0, GAPS.to_vec())
    }
}

/// The value that a command between the layers of a test sets, if it is one of ours. Files can bring others.
pub fn step_of(trial: &Trial, config: &DynamicConfig, command: &str) -> Option<f64> {
    let slot = trial.filament;
    trial.values.iter().copied().find(|&value| match trial.kind {
        Calibration::Temperature => temperature(config, value as i32) == command,
        Calibration::PressureAdvance => pressure_advance(config, extruder(config, slot), value) == command,
        _ => false,
    })
}

/// To the four digits that files keep.
fn rounded(value: f64) -> f64 {
    (value * 1e4).round() / 1e4
}

/// A block around the origin that stands on the plate.
fn block(name: &str, [x, y, z]: [f64; 3], at: [f64; 3]) -> Part {
    let corner = DVec3::from(at) - DVec3::new(x / 2.0, y / 2.0, 0.0);
    Part::new(name, shapes::cuboid(x, y, z)).with_transform(DAffine3::from_translation(corner))
}

/// For the tool that prints, which is the only one on the plate.
// Orca: GCodeWriter.cpp::GCodeWriter::set_temperature
fn temperature(config: &DynamicConfig, celsius: i32) -> String {
    match config.get_or_default(keys::GCODE_FLAVOR) {
        GcodeFlavor::RepRapFirmware => format!("G10 S{celsius}"),
        GcodeFlavor::Mach3 | GcodeFlavor::Machinekit => format!("M104 P{celsius}"),
        _ => format!("M104 S{celsius}"),
    }
}

// Orca: GCodeWriter.cpp::GCodeWriter::set_pressure_advance
fn pressure_advance(config: &DynamicConfig, drive: usize, value: f64) -> String {
    match config.get_or_default(keys::GCODE_FLAVOR) {
        _ if config.get_or_default(keys::BOOKKEEPING_PRINTER_MODEL).starts_with("Bambu Lab") => {
            format!("M900 K{value} L1000 M10")
        }
        GcodeFlavor::Klipper => format!("SET_PRESSURE_ADVANCE ADVANCE={value}"),
        GcodeFlavor::RepRapFirmware => format!("M572 D{drive} S{value}"),
        GcodeFlavor::Repetier => format!("M233 X{value} Y{value}"),
        _ => format!("M900 K{value}"),
    }
}

#[cfg(test)]
#[path = "calibration/tests.rs"]
mod tests;
