//! Test prints for calibration, as far as a plate has to remember them.

use rslicer_config::names::clean_name;
use rslicer_config::{DynamicConfig, OptionId, keys};

/// What a test print finds out.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Calibration {
    Temperature,
    FlowRate,
    PressureAdvance,
    MaxFlow,
    Tolerance,
}

impl Calibration {
    pub const ALL: [Calibration; 5] =
        [Self::Temperature, Self::FlowRate, Self::PressureAdvance, Self::MaxFlow, Self::Tolerance];

    pub fn label(self) -> &'static str {
        match self {
            Self::Temperature => "Temperature",
            Self::FlowRate => "Flow rate",
            Self::PressureAdvance => "Pressure advance",
            Self::MaxFlow => "Maximum flow",
            Self::Tolerance => "Tolerance",
        }
    }

    /// The name in project files. Never changes.
    pub fn key(self) -> &'static str {
        match self {
            Self::Temperature => "temperature",
            Self::FlowRate => "flow_rate",
            Self::PressureAdvance => "pressure_advance",
            Self::MaxFlow => "max_flow",
            Self::Tolerance => "tolerance",
        }
    }

    /// Results that make sense. Notes of strangers may say anything, and a click makes a setting of it.
    fn range(self) -> (f64, f64) {
        match self {
            Self::Temperature => (50.0, 500.0),
            Self::FlowRate => (0.1, 3.0),
            Self::PressureAdvance => (0.0, 2.0),
            Self::MaxFlow => (0.0, 250.0),
            Self::Tolerance => (0.0, 2.0),
        }
    }
}

/// What a test print may set on its plate.
enum Allowed {
    /// One of these texts, for each item of a list.
    Only(&'static [&'static str]),
    Between(f64, f64),
    /// The first value of the test.
    First(Calibration),
}
use Allowed::{Between, First, Only};

/// All settings that test prints change on their plates. Nothing shows these settings, so files can bring no others.
const SETTINGS: [(OptionId, Allowed); 82] = [
    // What would spoil every test.
    (keys::ENABLE_SUPPORT.id, Only(&["0"])),
    (keys::ENFORCE_SUPPORT_LAYERS.id, Only(&["0"])),
    (keys::RAFT_LAYERS.id, Only(&["0"])),
    (keys::SPIRAL_MODE.id, Only(&["0", "1"])),
    (keys::PRINT_SEQUENCE.id, Only(&["by layer"])),
    (keys::PRECISE_Z_HEIGHT.id, Only(&["0"])),
    (keys::ZAA_ENABLED.id, Only(&["0"])),
    (keys::SLICING_MODE.id, Only(&["regular"])),
    (keys::FUZZY_SKIN.id, Only(&["disabled_fuzzy"])),
    (keys::IRONING_TYPE.id, Only(&["no ironing"])),
    (keys::SEAM_SLOPE_TYPE.id, Only(&["none"])),
    (keys::ALTERNATE_EXTRA_WALL.id, Only(&["0"])),
    (keys::STAGGERED_INNER_SEAMS.id, Only(&["0"])),
    (keys::OVERHANG_REVERSE.id, Only(&["0"])),
    (keys::MAKE_OVERHANG_PRINTABLE.id, Only(&["0"])),
    (keys::INTERLOCKING_BEAM.id, Only(&["0"])),
    (keys::DRAFT_SHIELD.id, Only(&["disabled"])),
    (keys::ENABLE_PRIME_TOWER.id, Only(&["0"])),
    (keys::ENABLE_WRAPPING_DETECTION.id, Only(&["0"])),
    (keys::TIMELAPSE_TYPE.id, Only(&["0"])),
    (keys::RESONANCE_AVOIDANCE.id, Only(&["0"])),
    (keys::MAX_VOLUMETRIC_EXTRUSION_RATE_SLOPE.id, Only(&["0"])),
    (keys::FILAMENT_ADAPTIVE_VOLUMETRIC_SPEED.id, Only(&["0"])),
    (keys::SET_OTHER_FLOW_RATIOS.id, Only(&["0"])),
    (keys::SMALL_AREA_INFILL_FLOW_COMPENSATION.id, Only(&["0"])),
    (keys::SPARSE_INFILL_FILAMENT_ID.id, Only(&["0"])),
    (keys::INTERNAL_SOLID_FILAMENT_ID.id, Only(&["0"])),
    (keys::TOP_SURFACE_FILAMENT_ID.id, Only(&["0"])),
    (keys::BOTTOM_SURFACE_FILAMENT_ID.id, Only(&["0"])),
    (keys::OUTER_WALL_FILAMENT_ID.id, Only(&["0"])),
    (keys::INNER_WALL_FILAMENT_ID.id, Only(&["0"])),
    (keys::FIRST_LAYER_PRINT_SEQUENCE.id, Only(&["0"])),
    (keys::OTHER_LAYERS_PRINT_SEQUENCE_NUMS.id, Only(&["0"])),
    (keys::CALIB_FLOWRATE_TOPINFILL_SPECIAL_ORDER.id, Only(&["0", "1"])),
    // What the tests need.
    (keys::LAYER_HEIGHT.id, Between(0.05, 2.0)),
    // The Z offset may lower it further, so thin ones need the same question as elsewhere.
    (keys::INITIAL_LAYER_PRINT_HEIGHT.id, Between(0.1, 2.0)),
    (keys::SPARSE_INFILL_DENSITY.id, Only(&["0%", "35%"])),
    (keys::TOP_SHELL_LAYERS.id, Only(&["0", "5"])),
    (keys::BOTTOM_SHELL_LAYERS.id, Only(&["0", "2"])),
    (keys::DETECT_THIN_WALL.id, Only(&["0", "1"])),
    (keys::BRIM_WIDTH.id, Only(&["5"])),
    (keys::BRIM_OBJECT_GAP.id, Only(&["0"])),
    (keys::BRIM_TYPE.id, Only(&["no_brim", "outer_only", "outer_and_inner"])),
    (keys::SLOW_DOWN_FOR_LAYER_COOLING.id, Only(&["0"])),
    (keys::SLOW_DOWN_LAYERS.id, Only(&["0"])),
    (keys::ENABLE_OVERHANG_SPEED.id, Only(&["0"])),
    (keys::SLOWDOWN_FOR_CURLED_PERIMETERS.id, Only(&["0"])),
    (keys::WALL_LOOPS.id, Only(&["1", "2"])),
    (keys::NOZZLE_TEMPERATURE.id, First(Calibration::Temperature)),
    (keys::NOZZLE_TEMPERATURE_INITIAL_LAYER.id, First(Calibration::Temperature)),
    (keys::ONLY_ONE_WALL_TOP.id, Only(&["1"])),
    (keys::MIN_WIDTH_TOP_SURFACE.id, Only(&["100%"])),
    (keys::THICK_INTERNAL_BRIDGES.id, Only(&["0"])),
    (keys::ENABLE_EXTRA_BRIDGE_LAYER.id, Only(&["disabled"])),
    (keys::INTERNAL_BRIDGE_DENSITY.id, Only(&["100%"])),
    (keys::SPARSE_INFILL_PATTERN.id, Only(&["rectilinear"])),
    (keys::BOTTOM_SHELL_THICKNESS.id, Only(&["0"])),
    (keys::TOP_SHELL_THICKNESS.id, Only(&["0"])),
    (keys::FILTER_OUT_GAP_FILL.id, Only(&["0"])),
    (keys::GAP_FILL_TARGET.id, Only(&["nowhere"])),
    (keys::INFILL_DIRECTION.id, Only(&["45"])),
    (keys::SOLID_INFILL_DIRECTION.id, Only(&["135"])),
    (keys::ALIGN_INFILL_DIRECTION_TO_MODEL.id, Only(&["1"])),
    (keys::SEPARATED_INFILLS.id, Only(&["0"])),
    (keys::TOP_SOLID_INFILL_FLOW_RATIO.id, Only(&["1"])),
    (keys::TOP_SURFACE_PATTERN.id, Only(&["archimedeanchords"])),
    (keys::CENTER_OF_SURFACE_PATTERN.id, Only(&["each_surface"])),
    (keys::TOP_SURFACE_FILL_ORDER.id, Only(&["default"])),
    (keys::REDUCE_CROSSING_WALL.id, Only(&["1"])),
    (keys::TOP_SURFACE_LINE_WIDTH.id, Between(0.1, 4.0)),
    (keys::INTERNAL_SOLID_INFILL_LINE_WIDTH.id, Between(0.1, 4.0)),
    (keys::OUTER_WALL_LINE_WIDTH.id, Between(0.1, 4.0)),
    (keys::INTERNAL_SOLID_INFILL_SPEED.id, Between(1.0, 1000.0)),
    (keys::TOP_SURFACE_SPEED.id, Between(1.0, 1000.0)),
    (keys::OUTER_WALL_SPEED.id, Between(1.0, 1000.0)),
    (keys::INNER_WALL_SPEED.id, Between(1.0, 1000.0)),
    (keys::SEAM_POSITION.id, Only(&["back"])),
    (keys::ENABLE_PRESSURE_ADVANCE.id, Only(&["0"])),
    (keys::ADAPTIVE_PRESSURE_ADVANCE.id, Only(&["0"])),
    (keys::SPIRAL_STARTING_FLOW_RATIO.id, Only(&["1"])),
    (keys::SPIRAL_FINISHING_FLOW_RATIO.id, Only(&["1"])),
    // Only the test for it goes beyond what the filament can do.
    (keys::FILAMENT_MAX_VOLUMETRIC_SPEED.id, Between(200.0, 200.0)),
];

/// How to read a test print. It belongs to its plate, because the print is read hours after it was set up.
#[derive(Clone, Debug, PartialEq)]
pub struct Trial {
    pub kind: Calibration,
    /// The slot of the filament that is tested.
    pub filament: usize,
    /// Its name at that time.
    pub material: String,
    /// Height of each value in mm, from the plate up. Zero if there is a piece for each value instead.
    pub step: f64,
    /// What is tried: what the setting becomes if the value turns out best.
    pub values: Vec<f64>,
}

impl Trial {
    /// Which value was printed at a height.
    pub fn index_at(&self, height: f64) -> Option<usize> {
        let index = (height / self.step).floor();
        // The top belongs to the last value.
        let is_top = height > 0.0 && index == self.values.len() as f64 && height <= self.height() + 1e-6;
        let index = if is_top { index - 1.0 } else { index };
        (index >= 0.0 && index < self.values.len() as f64).then_some(index as usize)
    }

    pub fn height(&self) -> f64 {
        self.step * self.values.len() as f64
    }

    /// Whether a plate for this test may have a setting with the value that it has there.
    pub fn allows(&self, id: OptionId, settings: &DynamicConfig) -> bool {
        let Some((_, allowed)) = SETTINGS.iter().find(|(known, _)| *known == id) else { return false };
        if id == keys::FILAMENT_MAX_VOLUMETRIC_SPEED.id && self.kind != Calibration::MaxFlow {
            return false;
        }
        let Some(text) = settings.text(id) else { return false };
        let number = |text: &str| text.parse::<f64>().ok();
        text.split(',').map(str::trim).all(|item| match allowed {
            Only(texts) => texts.contains(&item),
            Between(low, high) => number(item).is_some_and(|n| (*low..=*high).contains(&n)),
            First(kind) => *kind == self.kind && number(item) == self.values.first().copied(),
        })
    }

    /// One line for project files.
    pub fn to_text(&self) -> String {
        let values: Vec<_> = self.values.iter().map(f64::to_string).collect();
        let values = values.join(",");
        format!("{} {} {} {values} {}", self.kind.key(), self.filament + 1, self.step, self.material)
    }

    /// `None` for what no test of ours would say.
    pub fn from_text(text: &str) -> Option<Self> {
        const MOST: usize = 1000;
        const HIGHEST_STEP: f64 = 100.0;
        let number = |text: &str| text.parse::<f64>().ok().filter(|n| n.is_finite());
        let mut words = text.splitn(5, ' ');
        let kind = words.next()?;
        let kind = Calibration::ALL.into_iter().find(|k| k.key() == kind)?;
        let filament = words.next()?.parse::<u16>().ok()?.checked_sub(1)?.into();
        let step = number(words.next()?).filter(|step| (0.0..=HIGHEST_STEP).contains(step))?;
        let values = words.next()?.split(',').take(MOST + 1).map(number).collect::<Option<Vec<_>>>()?;
        let material = clean_name(words.next().unwrap_or_default());
        let (low, high) = kind.range();
        let makes_sense = values.len() <= MOST && values.iter().all(|value| (low..=high).contains(value));
        makes_sense.then_some(Self { kind, filament, material, step, values })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trial() -> Trial {
        Trial {
            kind: Calibration::PressureAdvance,
            filament: 2,
            material: "My PLA @X1".into(),
            step: 2.0,
            values: vec![0.0, 0.002, 0.004],
        }
    }

    #[test]
    fn heights_have_values() {
        let trial = trial();
        for (height, index) in [(0.0, Some(0)), (1.9, Some(0)), (2.0, Some(1)), (6.0, Some(2))] {
            assert_eq!(trial.index_at(height), index, "{height}");
        }
        for height in [-0.1, 6.1, f64::NAN, f64::INFINITY] {
            assert_eq!(trial.index_at(height), None, "{height}");
        }
        assert_eq!(Trial { step: 0.0, ..trial }.index_at(0.0), None);
    }

    #[test]
    fn text_comes_back() {
        for kind in Calibration::ALL {
            let low = kind.range().0;
            let trial = Trial { kind, values: vec![low, low + 1.0], ..trial() };
            assert_eq!(Trial::from_text(&trial.to_text()), Some(trial));
        }
        for bad in
            ["", "flow_rate", "flow_rate 0 1 1 a", "flow_rate 1 1 NaN a", "flow_rate 1 -1 1 a", "x 1 1 1 a"]
        {
            assert_eq!(Trial::from_text(bad), None, "{bad}");
        }
    }

    #[test]
    fn notes_make_sense() {
        for bad in ["temperature 1 10 9999 a", "temperature 1 10 230,1500 a", "temperature 1 1e9 230 a"]
            .into_iter()
            .chain(["flow_rate 1 0 50 a", "pressure_advance 1 1 -1 a", "max_flow 1 2 1e6 a"])
        {
            assert_eq!(Trial::from_text(bad), None, "{bad}");
        }
        let long = format!("tolerance 1 0 0.1 {}", "x".repeat(5000));
        assert!(Trial::from_text(&long).unwrap().material.len() < 1000);
    }

    #[test]
    fn plates_get_only_what_their_test_needs() {
        let temperature = Trial { kind: Calibration::Temperature, values: vec![240.0, 235.0], ..trial() };
        let flow = Trial { kind: Calibration::MaxFlow, values: vec![5.0], ..trial() };
        let allows = |trial: &Trial, id: OptionId, text: &str| {
            let mut settings = DynamicConfig::new();
            settings.set_text(id, text).unwrap();
            trial.allows(id, &settings)
        };
        assert!(allows(&temperature, keys::NOZZLE_TEMPERATURE.id, "240,240"));
        assert!(!allows(&temperature, keys::NOZZLE_TEMPERATURE.id, "240,300"));
        assert!(!allows(&flow, keys::NOZZLE_TEMPERATURE.id, "240"));
        assert!(allows(&flow, keys::FILAMENT_MAX_VOLUMETRIC_SPEED.id, "200"));
        assert!(!allows(&temperature, keys::FILAMENT_MAX_VOLUMETRIC_SPEED.id, "200"));
        for (id, text) in [
            (keys::Z_OFFSET.id, "-2"),
            (keys::HOT_PLATE_TEMP.id, "120"),
            (keys::FAN_MAX_SPEED.id, "0"),
            (keys::LAYER_HEIGHT.id, "20"),
            (keys::LAYER_HEIGHT.id, "0.01"),
            (keys::INITIAL_LAYER_PRINT_HEIGHT.id, "0.05"),
            (keys::MACHINE_START_GCODE.id, "M104 S999"),
        ] {
            assert!(!allows(&temperature, id, text), "{}", id.key());
        }
    }
}
