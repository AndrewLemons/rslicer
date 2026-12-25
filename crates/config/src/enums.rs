//! Every enumeration used by an option.
//!
//! The strings are the spellings in Orca's files, followed by those of our own where they differ: see
//! [`EnumInfo`](crate::EnumInfo). Variants keep Orca's order, because some files and firmware hooks
//! store the position instead of the name.

use crate::value::{ConfigEnum, EnumInfo};

macro_rules! canonical {
    ($orca:literal) => {
        $orca
    };
    ($orca:literal $new:literal) => {
        $new
    };
}

macro_rules! config_enums {
    ($($(#[$doc:meta])* $name:ident { $($variant:ident = $text:literal $(=> $new:literal)?,)+ })+) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[repr(u8)]
        pub enum $name { $($variant,)+ }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant,)+];
        }

        impl ConfigEnum for $name {
            const INFO: &'static EnumInfo =
                &EnumInfo {
                    type_name: stringify!($name),
                    names: &[$($text,)+],
                    canonical: &[$(canonical!($text $($new)?),)+],
                };

            fn index(self) -> u8 {
                self as u8
            }

            fn from_index(index: u8) -> Option<Self> {
                Self::ALL.get(index as usize).copied()
            }
        }
    )+};
}

config_enums! {
    /// How density falls off away from the shells.
    AdaptiveInfillGradient {
        Linear = "linear",
        Quadratic = "quadratic",
        Exponential = "exponential",
    }

    /// How sparse infill varies its density.
    AdaptiveInfillMode {
        Disabled = "disabled",
        DistanceWarp = "distance_warp",
        SmoothBlend = "smooth_blend",
        SteppedShells = "stepped_shells",
        Lobes = "lobes",
        NormalZ = "normal_z",
        NormalY = "normal_y",
        NormalX = "normal_x",
    }

    /// Which paths may be written as arcs.
    ArcFitting {
        Disabled = "disabled",
        Enabled = "enabled",
        SparseInfill = "sparse_infill",
    }

    /// How to log in to a print host.
    AuthorizationType {
        Key = "key",
        User = "user",
    }

    /// Who an exclusion volume applies to.
    BedExcludeVolumeMode {
        Shared = "shared",
        ToolheadOffset = "toolhead_offset",
        PerExtruder = "per_extruder",
    }

    /// Which filament decides the bed temperature.
    BedTemperatureFormula {
        FirstFilament = "by_first_filament" => "first_filament",
        HighestTemperature = "by_highest_temp" => "highest",
    }

    /// Build plate on the bed.
    BedType {
        Default = "Default Plate" => "default",
        Cool = "Cool Plate" => "cool",
        Engineering = "Engineering Plate" => "engineering",
        HighTemp = "High Temp Plate" => "high_temperature",
        TexturedPei = "Textured PEI Plate" => "textured_pei",
        TexturedCool = "Textured Cool Plate" => "textured_cool",
        Supertack = "Supertack Plate" => "supertack",
    }

    /// Axis a belt printer slices around.
    BeltRotationAxis {
        None = "none",
        X = "x",
        Y = "y",
        Z = "z",
    }

    /// Where to add a brim.
    BrimType {
        Auto = "auto_brim" => "auto",
        Ears = "brim_ears" => "ears",
        Painted = "painted",
        Outer = "outer_only" => "outer",
        Inner = "inner_only" => "inner",
        OuterAndInner = "outer_and_inner",
        None = "no_brim" => "none",
        LeadingEdge = "leading_edge_only" => "leading_edge",
    }

    /// How to bridge counterbore holes.
    CounterboreBridging {
        None = "none",
        Partial = "partiallybridge" => "partial",
        SacrificialLayer = "sacrificiallayer" => "sacrificial_layer",
    }

    /// Whether the skirt is as tall as the object.
    DraftShield {
        Disabled = "disabled",
        Enabled = "enabled",
    }

    /// Which bridges get a second layer.
    ExtraBridgeLayer {
        Disabled = "disabled",
        External = "external_bridge_only" => "external",
        Internal = "internal_bridge_only" => "internal",
        All = "apply_to_all" => "all",
    }

    /// Where the extruder motor sits.
    ExtruderType {
        DirectDrive = "Direct Drive" => "direct_drive",
        Bowden = "Bowden" => "bowden",
    }

    /// Side of the auxiliary fan.
    FanDirection {
        Undefined = "undefine" => "undefined",
        Left = "left",
        Right = "right",
        Both = "both",
    }

    /// How filaments are assigned to extruders.
    FilamentMapMode {
        AutoForFlush = "Auto For Flush" => "auto_for_flush",
        AutoForMatch = "Auto For Match" => "auto_for_match",
        Manual = "Manual" => "manual",
        NozzleManual = "Nozzle Manual" => "nozzle_manual",
    }

    /// Noise driving fuzzy skin.
    FuzzyNoise {
        Classic = "classic",
        Perlin = "perlin",
        Billow = "billow",
        RidgedMulti = "ridgedmulti" => "ridged_multi",
        Voronoi = "voronoi",
        Ripple = "ripple",
    }

    /// Which walls get fuzzy skin.
    FuzzySkin {
        PaintedOnly = "none" => "painted_only",
        External = "external" => "contour",
        Hole = "hole",
        All = "all" => "contour_and_hole",
        AllWalls = "allwalls" => "all_walls",
        Disabled = "disabled_fuzzy" => "disabled",
    }

    /// What fuzzy skin varies.
    FuzzySkinMode {
        Displacement = "displacement",
        Extrusion = "extrusion",
        Combined = "combined",
    }

    /// Which solid surfaces get gap fill.
    GapFillTarget {
        Everywhere = "everywhere",
        TopBottom = "topbottom" => "top_and_bottom",
        Nowhere = "nowhere",
    }

    /// Firmware dialect.
    GcodeFlavor {
        MarlinLegacy = "marlin" => "marlin_legacy",
        Klipper = "klipper",
        RepRapFirmware = "reprapfirmware" => "reprap_firmware",
        Repetier = "repetier",
        Marlin2 = "marlin2" => "marlin_2",
        RepRapSprinter = "reprap" => "reprap_sprinter",
        Teacup = "teacup",
        MakerWare = "makerware",
        Sailfish = "sailfish",
        Mach3 = "mach3",
        Machinekit = "machinekit",
        Smoothie = "smoothie",
        NoExtrusion = "no-extrusion" => "no_extrusion",
    }

    /// Print host software.
    HostType {
        PrusaLink = "prusalink",
        PrusaConnect = "prusaconnect",
        OctoPrint = "octoprint",
        Duet = "duet",
        Ultimaker = "ultimaker",
        FlashAir = "flashair",
        AstroBox = "astrobox",
        Repetier = "repetier",
        Mks = "mks",
        Esp3d = "esp3d",
        CrealityPrint = "crealityprint",
        Obico = "obico",
        FlashForge = "flashforge",
        SimplyPrint = "simplyprint",
        ElegooLink = "elegoolink",
        ThreeDPrinterOs = "3dprinteros",
        Moonraker = "moonraker",
    }

    /// Colours of the IMEX zones.
    ImexTheme {
        Standard = "standard",
        Deuteranopia = "deuteranopia",
        Tritanopia = "tritanopia",
        HighContrast = "high_contrast",
    }

    /// Where the first tool sits on an IMEX machine.
    ImexToolLayout {
        FrontLeft = "front-left" => "front_left",
        FrontRight = "front-right" => "front_right",
        RearLeft = "rear-left" => "rear_left",
        RearRight = "rear-right" => "rear_right",
    }

    /// Infill pattern.
    InfillPattern {
        Monotonic = "monotonic",
        MonotonicLine = "monotonicline" => "monotonic_line",
        Rectilinear = "rectilinear",
        AlignedRectilinear = "alignedrectilinear" => "aligned_rectilinear",
        ZigZag = "zigzag" => "zig_zag",
        CrossZag = "crosszag" => "cross_zag",
        LockedZag = "lockedzag" => "locked_zag",
        Line = "line",
        Grid = "grid",
        Triangles = "triangles",
        TriHexagon = "tri-hexagon" => "tri_hexagon",
        Cubic = "cubic",
        AdaptiveCubic = "adaptivecubic" => "adaptive_cubic",
        QuarterCubic = "quartercubic" => "quarter_cubic",
        SupportCubic = "supportcubic" => "support_cubic",
        Lightning = "lightning",
        Honeycomb = "honeycomb",
        Honeycomb3d = "3dhoneycomb" => "honeycomb_3d",
        LateralHoneycomb = "lateral-honeycomb" => "lateral_honeycomb",
        LateralLattice = "lateral-lattice" => "lateral_lattice",
        CrossHatch = "crosshatch" => "cross_hatch",
        TpmsD = "tpmsd" => "tpms_d",
        TpmsFk = "tpmsfk" => "tpms_fk",
        Gyroid = "gyroid",
        Concentric = "concentric",
        SpiralInset = "spiralinset" => "spiral_inset",
        HilbertCurve = "hilbertcurve" => "hilbert_curve",
        ArchimedeanChords = "archimedeanchords" => "archimedean_chords",
        OctagramSpiral = "octagramspiral" => "octagram_spiral",
    }

    /// Input shaping algorithm.
    InputShaper {
        Default = "Default" => "default",
        Mzv = "MZV" => "mzv",
        Zv = "ZV" => "zv",
        Zvd = "ZVD" => "zvd",
        Zvdd = "ZVDD" => "zvdd",
        Zvddd = "ZVDDD" => "zvddd",
        Ei = "EI" => "ei",
        Ei2 = "EI2" => "ei2",
        TwoHumpEi = "2HUMP_EI" => "two_hump_ei",
        Ei3 = "EI3" => "ei3",
        ThreeHumpEi = "3HUMP_EI" => "three_hump_ei",
        Daa = "DAA" => "daa",
        Disable = "Disable" => "disabled",
    }

    /// Whether small internal bridges are dropped.
    InternalBridgeFilter {
        Disabled = "disabled" => "full",
        Limited = "limited",
        NoFilter = "nofilter" => "none",
    }

    /// Which surfaces to iron.
    IroningType {
        None = "no ironing" => "none",
        AllTop = "top",
        Topmost = "topmost",
        AllSolid = "solid",
    }

    /// Where Z hops are allowed.
    LiftSurfaces {
        All = "All Surfaces" => "all",
        TopOnly = "Top Only" => "top",
        BottomOnly = "Bottom Only" => "bottom",
        TopAndBottom = "Top and Bottom" => "top_and_bottom",
    }

    /// Shape of a Z hop.
    LiftType {
        Auto = "Auto Lift" => "auto",
        Normal = "Normal Lift" => "normal",
        Slope = "Slope Lift" => "slope",
        Spiral = "Spiral Lift" => "spiral",
    }

    /// Nozzle material.
    NozzleType {
        Undefined = "undefine" => "undefined",
        HardenedSteel = "hardened_steel",
        StainlessSteel = "stainless_steel",
        TungstenCarbide = "tungsten_carbide",
        Brass = "brass",
    }

    /// Melt zone of a nozzle. `Hybrid` means an extruder holds nozzles of several types.
    NozzleVolumeType {
        Standard = "Standard" => "standard",
        HighFlow = "High Flow" => "high",
        Hybrid = "Hybrid" => "hybrid",
        TpuHighFlow = "TPU High Flow" => "tpu_high",
        E3dHighFlow = "E3D High Flow" => "e3d_high",
        ExtraHighFlow = "Extra High Flow" => "extra_high",
    }

    /// Overhang from which the overhang fan speed applies.
    OverhangThreshold {
        P0 = "0%",
        P10 = "10%",
        P25 = "25%",
        P50 = "50%",
        P75 = "75%",
        P95 = "95%",
    }

    /// Whether to touch power-loss recovery.
    PowerLossRecovery {
        PrinterConfiguration = "printer_configuration",
        Enable = "enable" => "enabled",
        Disable = "disable" => "disabled",
    }

    /// How much to prime.
    PrimeVolumeMode {
        Default = "Default" => "default",
        Saving = "Saving" => "saving",
        Fast = "Fast" => "fast",
    }

    /// Order of objects within a layer.
    PrintOrder {
        Default = "default",
        ObjectList = "as_obj_list" => "object_list",
        BestOf = "best_of",
        Snake = "snake",
    }

    /// Whether to finish one object before the next.
    PrintSequence {
        ByLayer = "by layer" => "by_layer",
        ByObject = "by object" => "by_object",
    }

    /// Kinematics.
    PrinterStructure {
        Undefined = "undefine" => "undefined",
        CoreXy = "corexy" => "core_xy",
        I3 = "i3",
        HBot = "hbot" => "h_bot",
        Delta = "delta",
    }

    /// Printing process.
    PrinterTechnology {
        Fff = "FFF" => "fff",
        Sla = "SLA" => "sla",
    }

    /// Axis (and direction) to write in place of another.
    RemapAxis {
        PosX = "pos_x" => "positive_x",
        PosY = "pos_y" => "positive_y",
        PosZ = "pos_z" => "positive_z",
        NegX = "neg_x" => "negative_x",
        NegY = "neg_y" => "negative_y",
        NegZ = "neg_z" => "negative_z",
        RevX = "rev_x" => "reversed_x",
        RevY = "rev_y" => "reversed_y",
        RevZ = "rev_z" => "reversed_z",
    }

    /// Which contours get scarf seams.
    ScarfSeam {
        None = "none",
        External = "external" => "contour",
        All = "all" => "contour_and_hole",
    }

    /// Where layers start their walls.
    SeamPosition {
        Nearest = "nearest",
        Aligned = "aligned",
        AlignedBack = "aligned_back",
        Back = "back",
        Random = "random",
    }

    /// Whether a tool order was customised.
    SequenceChoice {
        Auto = "Auto" => "auto",
        Customize = "Customize" => "custom",
    }

    /// One skirt or one per object.
    SkirtType {
        Combined = "combined",
        PerObject = "perobject" => "per_object",
    }

    /// How to treat overlapping contours.
    SlicingMode {
        Regular = "regular",
        EvenOdd = "even_odd",
        CloseHoles = "close_holes",
    }

    /// Pattern of support interfaces.
    SupportInterfacePattern {
        Auto = "auto",
        Rectilinear = "rectilinear",
        Concentric = "concentric",
        SpiralInset = "spiralinset" => "spiral_inset",
        RectilinearInterlaced = "rectilinear_interlaced",
        Grid = "grid",
    }

    /// Pattern of support bodies.
    SupportPattern {
        Default = "default",
        Rectilinear = "rectilinear",
        RectilinearGrid = "rectilinear-grid" => "rectilinear_grid",
        Honeycomb = "honeycomb",
        Lightning = "lightning",
        Hollow = "hollow",
    }

    /// Shape of the supports.
    SupportStyle {
        Default = "default",
        Grid = "grid",
        Snug = "snug",
        Organic = "organic",
        TreeSlim = "tree_slim",
        TreeStrong = "tree_strong",
        TreeHybrid = "tree_hybrid",
    }

    /// Kind of supports, and whether overhangs get them automatically.
    SupportType {
        NormalAuto = "normal(auto)" => "normal_auto",
        TreeAuto = "tree(auto)" => "tree_auto",
        NormalManual = "normal(manual)" => "normal_manual",
        TreeManual = "tree(manual)" => "tree_manual",
    }

    /// What centred surface patterns are centred on.
    SurfaceCenter {
        EachSurface = "each_surface",
        EachModel = "each_model",
        EachAssembly = "each_assembly",
    }

    /// Direction in which centred patterns are printed.
    SurfaceFillOrder {
        Default = "default",
        Outward = "outward",
        Inward = "inward",
    }

    /// Encoding of embedded thumbnails.
    ThumbnailFormat {
        Png = "PNG" => "png",
        Jpg = "JPG" => "jpg",
        Qoi = "QOI" => "qoi",
        BttTft = "BTT_TFT" => "btt_tft",
        ColPic = "COLPIC" => "colpic",
    }

    /// How the head parks for timelapse photos.
    TimelapseMode {
        Traditional = "0" => "traditional",
        Smooth = "1" => "smooth",
    }

    /// Order of tools within a layer.
    ToolChangeOrder {
        Default = "default",
        Cyclic = "cyclic",
    }

    /// Which way top surfaces grow.
    TopSurfaceExpansionDirection {
        InwardAndOutward = "inward_and_outward",
        Inward = "inward",
        Outward = "outward",
    }

    /// Where to add solid infill behind sloping walls.
    VerticalShells {
        None = "none",
        CriticalOnly = "ensure_critical_only" => "critical_only",
        Moderate = "ensure_moderate" => "moderate",
        All = "ensure_all" => "all",
    }

    /// Printing direction of walls.
    WallDirection {
        CounterClockwise = "ccw" => "counterclockwise",
        Clockwise = "cw" => "clockwise",
    }

    /// Algorithm that lays out walls.
    WallGenerator {
        Classic = "classic",
        Arachne = "arachne",
    }

    /// Order of walls.
    WallSequence {
        InnerOuter = "inner wall/outer wall" => "inner_outer",
        OuterInner = "outer wall/inner wall" => "outer_inner",
        InnerOuterInner = "inner-outer-inner wall" => "inner_outer_inner",
    }

    /// Prime tower implementation.
    WipeTowerType {
        Type1 = "type1",
        Type2 = "type2",
    }

    /// Outline of the prime tower.
    WipeTowerWallType {
        Rectangle = "rectangle",
        Cone = "cone",
        Rib = "rib",
    }
}

impl NozzleVolumeType {
    /// The number that `filament_volume_map` and printers use. Four is reserved.
    pub fn wire_id(self) -> i32 {
        match self {
            Self::Standard => 0,
            Self::HighFlow => 1,
            Self::Hybrid => 2,
            Self::TpuHighFlow => 3,
            Self::E3dHighFlow => 5,
            Self::ExtraHighFlow => 6,
        }
    }

    pub fn from_wire_id(id: i32) -> Option<Self> {
        Self::ALL.iter().copied().find(|t| t.wire_id() == id)
    }
}
