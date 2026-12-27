//! What keeps a plate from being sliced or printed well.

use rslicer_config::OptionId;
use rslicer_gcode::Feature;
use rslicer_print::{HeightError, Severity};

use crate::regions::TooManyRegions;
use crate::tower::Overlap;

/// Something for the user to look at before slicing.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    /// `None` for what makes slicing impossible.
    pub warning: Option<Severity>,
    /// The object it is about, as an index into the snapshot.
    pub object: Option<usize>,
    /// The setting to change.
    pub setting: Option<OptionId>,
    pub reason: Reason,
}

impl Problem {
    pub fn error(reason: Reason) -> Self {
        Self { warning: None, object: None, setting: None, reason }
    }

    pub fn warning(reason: Reason) -> Self {
        Self { warning: Some(Severity::Notice), ..Self::error(reason) }
    }

    pub fn of_object(self, object: usize) -> Self {
        Self { object: Some(object), ..self }
    }

    pub fn with_setting(self, setting: impl Into<OptionId>) -> Self {
        Self { setting: Some(setting.into()), ..self }
    }

    pub fn is_error(&self) -> bool {
        self.warning.is_none()
    }
}

fn what_moves(feature: &Option<Feature>) -> String {
    match feature {
        Some(feature) => format!("Lines of the kind “{}”", feature.name()),
        None => "The nozzle".into(),
    }
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum Reason {
    #[error("There is nothing to print on the plate.")]
    EmptyPlate,
    #[error("The object has no solid part.")]
    NothingToPrint,
    #[error("The layer heights cannot be used: {0}.")]
    Heights(HeightError),
    #[error("The object cannot be divided by its settings: {0}.")]
    Regions(TooManyRegions),
    #[error("The setting cannot be used: {0}.")]
    Setting(rslicer_config::validate::Reason),
    #[error("The preset has {written}, which must be a mistake of its author. {meant} is used instead.")]
    Misprint { written: String, meant: String },

    #[error("The object is not entirely on the plate.")]
    OutsideBed,
    #[error("The object is in an area that has to stay free.")]
    InExcludedArea,
    /// What makes an object wider than it is.
    #[error("With this setting, the print gets wider than the plate.")]
    GrownOffBed,
    #[error(
        "{} would leave the space in which the printer can print by {beyond:.1} mm, at X {x:.1}, Y {y:.1}, Z {z:.2}.",
        what_moves(.feature)
    )]
    PathOutside {
        /// `None` for a move without a line.
        feature: Option<Feature>,
        /// In mm, like the place.
        beyond: f64,
        x: f64,
        y: f64,
        z: f64,
    },
    #[error(
        "{} would go through an area that has to stay free, at X {x:.1}, Y {y:.1}, Z {z:.2}.",
        what_moves(.feature)
    )]
    PathInExcludedArea { feature: Option<Feature>, x: f64, y: f64, z: f64 },
    #[error("The object is too close to another one, so they may collide.")]
    TooClose,
    #[error(
        "The object is too close to the one printed before it, so the toolhead may hit that one. \
         They need {missing:.1} mm more between them."
    )]
    TooCloseInTurn {
        /// The one printed before it, as an index into the snapshot.
        earlier: usize,
        /// In mm.
        missing: f64,
    },
    #[error("The object is higher than {limit} mm, so the printer hits it while printing the next one.")]
    TooTall { limit: f64 },
    #[error("The object is higher than the printer can print.")]
    TooHigh,
    #[error(
        "The object is higher than the printer can print, because it is made larger to make up for shrinkage."
    )]
    GrownTooHigh,

    #[error("The flow ratio of filament {filament} has to be greater than 0.")]
    NoFlow { filament: usize },
    #[error("The lowest recommended temperature of a filament is above the highest.")]
    TemperatureRange,
    #[error("The filaments need nozzle temperatures that are too far apart for a single nozzle.")]
    TemperaturesApart,
    #[error("Filament {filament} is printed at {celsius} °C, but it is only meant for up to {highest} °C.")]
    HotterThanFilament { filament: usize, celsius: i32, highest: i32 },
    #[error(
        "Filament {filament} is printed at {celsius} °C, but it needs at least {lowest} °C to flow well."
    )]
    ColderThanFilament { filament: usize, celsius: i32, lowest: i32 },
    #[error("Filament {filament} asks for a nozzle at {celsius} °C, which no printer withstands.")]
    NozzleTooHot { filament: usize, celsius: i32 },
    #[error(
        "Filament {filament} asks for a plate at {celsius} °C, which is more than most printers withstand."
    )]
    BedTooHot { filament: usize, celsius: i32 },
    #[error(
        "The first layer is printed at Z {z:.2} mm, so the nozzle may scratch the plate. The Z offset of the printer \
         and its plate is {offset:.2} mm."
    )]
    BelowBed { z: f64, offset: f64 },
    #[error(
        "Filament {filament} may be flushed at {celsius} °C, because the highest temperature that is given for it says so. It \
         is printed at {usual} °C."
    )]
    FlushedTooHot { filament: usize, celsius: i32, usual: i32 },
    #[error(
        "Filament {filament} is moved by {length} mm at a time, which pulls it out of the extruder or grinds it."
    )]
    PulledTooFar { filament: usize, length: f64 },
    #[error("A change of filament pushes out {volume:.0} mm³, which is far more than any needs.")]
    FlushedTooMuch { volume: f64 },
    #[error("The object is too close to the edge: the nozzle cannot reach all of it.")]
    CarriageOutsideBed,
    #[error("Filament {filament} is not meant for this build surface.")]
    BedType { filament: usize },
    #[error("Adaptive pressure advance is on, but there are no measurements for it.")]
    NoPressureModel,
    #[error("The gradient of a mixed filament needs mixed color sublayers.")]
    GradientNeedsSublayers,

    #[error("rslicer does not make {0} yet.")]
    Unfinished(&'static str),
    #[error("Belt printers are not supported.")]
    BeltPrinter,
    #[error("Printing copies with several toolheads at once is not supported.")]
    ParallelMode,

    #[error("{0} does not work when objects are printed one after the other.")]
    NotByObject(&'static str),
    #[error("Clumping detection needs a prime tower.")]
    ClumpingNeedsTower,
    #[error("Several objects in vase mode have to be printed one after the other.")]
    SpiralNeedsByObject,
    #[error("Vase mode works with a single filament for each object.")]
    SpiralWithFilaments,
    #[error("Precise walls need inner walls to be printed first.")]
    PreciseWallNeedsInnerFirst,

    #[error("\"G92 E0\" has to be written in capitals.")]
    ResetInLowercase,
    #[error(
        "The G-code has the comment \";{0}\", which the slicer uses itself. Previews and printers may take it for \
         something else."
    )]
    ReservedComment(String),

    #[error("The layer is higher than the nozzle is wide.")]
    LayerOverNozzle,
    #[error("The lines are narrower than the layer is high.")]
    ThinLines,
    #[error("The lines are only as wide as the layer is high, so they may not stick well to each other.")]
    RoundLines,
    #[error("Bridge lines cannot be wider than the nozzle.")]
    WideBridges,

    #[error("Support is enforced in places, but support is off.")]
    EnforcersWithoutSupport,
    #[error("This kind of support does not have the pattern. Rectilinear is used instead.")]
    SupportPattern,
    #[error("Organic supports only have two walls if they are hollow.")]
    OrganicWalls,
    #[error("Organic supports need layers of the same height.")]
    OrganicHeights,
    #[error("The tips of organic supports have to be as wide as a line of support.")]
    ThinTips,
    #[error("Organic branches have to be as wide as two lines of support, and as their tips.")]
    ThinBranches,

    #[error("Precise height and a prime tower do not work well together.")]
    PreciseHeightWithTower,
    #[error("The filament of the prime tower cannot be a mixed one.")]
    MixedTowerFilament,
    #[error("Ooze prevention is left out, as all filaments share a nozzle.")]
    OozePreventionWithTower,
    #[error("Prime towers may not work well with nozzles or filaments of different diameters.")]
    TowerWithSizes,
    #[error("The prime tower does not work: {0}.")]
    Tower(rslicer_plan::tower::TowerError),
    #[error("The prime tower is not entirely where all nozzles can print.")]
    TowerOffBed,
    #[error("The prime tower is in an area that has to stay free.")]
    TowerInExcludedArea,
    #[error("The prime tower is in the same place as the {0}.")]
    TowerOverlap(Overlap),
    #[error("The prime tower has all layers, because the toolhead would hit something beside a lower one.")]
    TowerKeptWhole,
    #[error("Something is printed where the filaments are primed at the edge of the plate.")]
    PrimingOverlap,
    #[error("With a prime tower, all objects need the same number of raft layers.")]
    TowerNeedsRafts,
    #[error("With a prime tower, all objects need the same layer heights.")]
    TowerNeedsLayers,

    #[error("A jerk of 1 mm/s may leave marks on curved surfaces.")]
    LowJerk,
    #[error("The printer allows no more than {limit}, which is used instead.")]
    OverLimit { limit: f64 },
}
