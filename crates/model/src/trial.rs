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
    (keys::SUPPORT_ENABLED.id, Only(&["0"])),
    (keys::SUPPORT_ENFORCED_LAYERS.id, Only(&["0"])),
    (keys::RAFT_LAYERS.id, Only(&["0"])),
    (keys::SPIRAL_VASE_ENABLED.id, Only(&["0", "1"])),
    (keys::SEQUENCE_MODE.id, Only(&["by_layer"])),
    (keys::LAYER_PRECISE_Z.id, Only(&["0"])),
    (keys::Z_CONTOURING_ENABLED.id, Only(&["0"])),
    (keys::SLICING_MODE.id, Only(&["regular"])),
    (keys::FUZZY_SKIN_WALLS.id, Only(&["disabled"])),
    (keys::IRONING_TYPE.id, Only(&["none"])),
    (keys::SEAM_SCARF_WALLS.id, Only(&["none"])),
    (keys::WALL_ALTERNATE_EXTRA.id, Only(&["0"])),
    (keys::SEAM_STAGGERED_INNER.id, Only(&["0"])),
    (keys::OVERHANG_REVERSAL_ENABLED.id, Only(&["0"])),
    (keys::OVERHANG_MAKE_PRINTABLE_ENABLED.id, Only(&["0"])),
    (keys::INTERLOCKING_ENABLED.id, Only(&["0"])),
    (keys::SKIRT_DRAFT_SHIELD.id, Only(&["disabled"])),
    (keys::PRIME_TOWER_ENABLED.id, Only(&["0"])),
    (keys::CLUMPING_DETECTION_ENABLED.id, Only(&["0"])),
    (keys::TIMELAPSE_TYPE.id, Only(&["traditional"])),
    (keys::RESONANCE_AVOIDANCE_ENABLED.id, Only(&["0"])),
    (keys::EXTRUSION_RATE_SMOOTHING_MAX_SLOPE.id, Only(&["0"])),
    (keys::FLOW_ADAPTIVE_VOLUMETRIC_SPEED.id, Only(&["0"])),
    (keys::FLOW_RATIO_PER_FEATURE.id, Only(&["0"])),
    (keys::SMALL_AREA_FLOW_ENABLED.id, Only(&["0"])),
    (keys::FILAMENT_FOR_SPARSE_INFILL.id, Only(&["0"])),
    (keys::FILAMENT_FOR_INTERNAL_SOLID_INFILL.id, Only(&["0"])),
    (keys::FILAMENT_FOR_TOP_SURFACE.id, Only(&["0"])),
    (keys::FILAMENT_FOR_BOTTOM_SURFACE.id, Only(&["0"])),
    (keys::FILAMENT_FOR_OUTER_WALL.id, Only(&["0"])),
    (keys::FILAMENT_FOR_INNER_WALL.id, Only(&["0"])),
    (keys::PROJECT_FIRST_LAYER_FILAMENT_ORDER.id, Only(&["0"])),
    (keys::PROJECT_OTHER_LAYERS_FILAMENT_ORDER_COUNT.id, Only(&["0"])),
    (keys::TOP_SURFACE_CALIBRATION_ORDER.id, Only(&["0", "1"])),
    // What the tests need.
    (keys::LAYER_HEIGHT.id, Between(0.05, 2.0)),
    // The Z offset may lower it further, so thin ones need the same question as elsewhere.
    (keys::LAYER_FIRST_LAYER_HEIGHT.id, Between(0.1, 2.0)),
    (keys::SPARSE_INFILL_DENSITY.id, Only(&["0%", "35%"])),
    (keys::TOP_SHELL_LAYERS.id, Only(&["0", "5"])),
    (keys::BOTTOM_SHELL_LAYERS.id, Only(&["0", "2"])),
    (keys::WALL_DETECT_THIN.id, Only(&["0", "1"])),
    (keys::BRIM_WIDTH.id, Only(&["5"])),
    (keys::BRIM_GAP.id, Only(&["0"])),
    (keys::BRIM_TYPE.id, Only(&["none", "outer", "outer_and_inner"])),
    (keys::COOLING_SLOW_DOWN.id, Only(&["0"])),
    (keys::SPEED_SLOW_LAYERS.id, Only(&["0"])),
    (keys::SPEED_OVERHANG_ENABLED.id, Only(&["0"])),
    (keys::SPEED_OVERHANG_SLOW_CURLED_WALLS.id, Only(&["0"])),
    (keys::WALL_LOOPS.id, Only(&["1", "2"])),
    (keys::TEMPERATURE_NOZZLE.id, First(Calibration::Temperature)),
    (keys::TEMPERATURE_FIRST_LAYER_NOZZLE.id, First(Calibration::Temperature)),
    (keys::WALL_SINGLE_ON_TOP.id, Only(&["1"])),
    (keys::WALL_SINGLE_ON_TOP_THRESHOLD.id, Only(&["100%"])),
    (keys::INTERNAL_BRIDGE_THICK.id, Only(&["0"])),
    (keys::BRIDGE_EXTRA_LAYER.id, Only(&["disabled"])),
    (keys::INTERNAL_BRIDGE_DENSITY.id, Only(&["100%"])),
    (keys::SPARSE_INFILL_PATTERN.id, Only(&["rectilinear"])),
    (keys::BOTTOM_SHELL_THICKNESS.id, Only(&["0"])),
    (keys::TOP_SHELL_THICKNESS.id, Only(&["0"])),
    (keys::GAP_FILL_MIN_LENGTH.id, Only(&["0"])),
    (keys::GAP_FILL_SURFACES.id, Only(&["nowhere"])),
    (keys::SPARSE_INFILL_DIRECTION.id, Only(&["45"])),
    (keys::SOLID_INFILL_DIRECTION.id, Only(&["135"])),
    (keys::SPARSE_INFILL_ALIGN_TO_MODEL.id, Only(&["1"])),
    (keys::SOLID_INFILL_CENTER_PER_PART.id, Only(&["0"])),
    (keys::FLOW_RATIO_TOP_SURFACE.id, Only(&["1"])),
    (keys::TOP_SURFACE_PATTERN.id, Only(&["archimedean_chords"])),
    (keys::SOLID_INFILL_PATTERN_CENTER.id, Only(&["each_surface"])),
    (keys::TOP_SURFACE_FILL_ORDER.id, Only(&["default"])),
    (keys::TRAVEL_AVOID_CROSSING_WALLS.id, Only(&["1"])),
    (keys::LINE_WIDTH_TOP_SURFACE.id, Between(0.1, 4.0)),
    (keys::LINE_WIDTH_INTERNAL_SOLID_INFILL.id, Between(0.1, 4.0)),
    (keys::LINE_WIDTH_OUTER_WALL.id, Between(0.1, 4.0)),
    (keys::SPEED_INTERNAL_SOLID_INFILL.id, Between(1.0, 1000.0)),
    (keys::SPEED_TOP_SURFACE.id, Between(1.0, 1000.0)),
    (keys::SPEED_OUTER_WALL.id, Between(1.0, 1000.0)),
    (keys::SPEED_INNER_WALL.id, Between(1.0, 1000.0)),
    (keys::SEAM_POSITION.id, Only(&["back"])),
    (keys::PRESSURE_ADVANCE_ENABLED.id, Only(&["0"])),
    (keys::PRESSURE_ADVANCE_ADAPTIVE_ENABLED.id, Only(&["0"])),
    (keys::SPIRAL_VASE_STARTING_FLOW_RATIO.id, Only(&["1"])),
    (keys::SPIRAL_VASE_FINISHING_FLOW_RATIO.id, Only(&["1"])),
    // Only the test for it goes beyond what the filament can do.
    (keys::FLOW_MAX_VOLUMETRIC_SPEED.id, Between(200.0, 200.0)),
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
        if id == keys::FLOW_MAX_VOLUMETRIC_SPEED.id && self.kind != Calibration::MaxFlow {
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
        assert!(allows(&temperature, keys::TEMPERATURE_NOZZLE.id, "240,240"));
        assert!(!allows(&temperature, keys::TEMPERATURE_NOZZLE.id, "240,300"));
        assert!(!allows(&flow, keys::TEMPERATURE_NOZZLE.id, "240"));
        assert!(allows(&flow, keys::FLOW_MAX_VOLUMETRIC_SPEED.id, "200"));
        assert!(!allows(&temperature, keys::FLOW_MAX_VOLUMETRIC_SPEED.id, "200"));
        for (id, text) in [
            (keys::BED_Z_OFFSET.id, "-2"),
            (keys::TEMPERATURE_BED_HIGH_TEMPERATURE.id, "120"),
            (keys::FAN_MAX_SPEED.id, "0"),
            (keys::LAYER_HEIGHT.id, "20"),
            (keys::LAYER_HEIGHT.id, "0.01"),
            (keys::LAYER_FIRST_LAYER_HEIGHT.id, "0.05"),
            (keys::GCODE_START.id, "M104 S999"),
        ] {
            assert!(!allows(&temperature, id, text), "{}", id.path());
        }
    }
}
