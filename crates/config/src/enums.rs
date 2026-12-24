//! Every enumeration used by an option.
//!
//! The strings are the spellings in Orca's files. Variants keep Orca's order, because some files and firmware hooks
//! store the position instead of the name.

use crate::value::{ConfigEnum, EnumInfo};

macro_rules! config_enums {
    ($($(#[$doc:meta])* $name:ident { $($variant:ident = $text:literal,)+ })+) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[repr(u8)]
        pub enum $name { $($variant,)+ }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant,)+];
        }

        impl ConfigEnum for $name {
            const INFO: &'static EnumInfo =
                &EnumInfo { type_name: stringify!($name), names: &[$($text,)+] };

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
        FirstFilament = "by_first_filament",
        HighestTemperature = "by_highest_temp",
    }

    /// Build plate on the bed.
    BedType {
        Default = "Default Plate",
        Cool = "Cool Plate",
        Engineering = "Engineering Plate",
        HighTemp = "High Temp Plate",
        TexturedPei = "Textured PEI Plate",
        TexturedCool = "Textured Cool Plate",
        Supertack = "Supertack Plate",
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
        Auto = "auto_brim",
        Ears = "brim_ears",
        Painted = "painted",
        Outer = "outer_only",
        Inner = "inner_only",
        OuterAndInner = "outer_and_inner",
        None = "no_brim",
        LeadingEdge = "leading_edge_only",
    }

    /// How to bridge counterbore holes.
    CounterboreBridging {
        None = "none",
        Partial = "partiallybridge",
        SacrificialLayer = "sacrificiallayer",
    }

    /// Whether the skirt is as tall as the object.
    DraftShield {
        Disabled = "disabled",
        Enabled = "enabled",
    }

    /// Which bridges get a second layer.
    ExtraBridgeLayer {
        Disabled = "disabled",
        External = "external_bridge_only",
        Internal = "internal_bridge_only",
        All = "apply_to_all",
    }

    /// Where the extruder motor sits.
    ExtruderType {
        DirectDrive = "Direct Drive",
        Bowden = "Bowden",
    }

    /// Side of the auxiliary fan.
    FanDirection {
        Undefined = "undefine",
        Left = "left",
        Right = "right",
        Both = "both",
    }

    /// How filaments are assigned to extruders.
    FilamentMapMode {
        AutoForFlush = "Auto For Flush",
        AutoForMatch = "Auto For Match",
        Manual = "Manual",
        NozzleManual = "Nozzle Manual",
    }

    /// Noise driving fuzzy skin.
    FuzzyNoise {
        Classic = "classic",
        Perlin = "perlin",
        Billow = "billow",
        RidgedMulti = "ridgedmulti",
        Voronoi = "voronoi",
        Ripple = "ripple",
    }

    /// Which walls get fuzzy skin.
    FuzzySkin {
        PaintedOnly = "none",
        External = "external",
        Hole = "hole",
        All = "all",
        AllWalls = "allwalls",
        Disabled = "disabled_fuzzy",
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
        TopBottom = "topbottom",
        Nowhere = "nowhere",
    }

    /// Firmware dialect.
    GcodeFlavor {
        MarlinLegacy = "marlin",
        Klipper = "klipper",
        RepRapFirmware = "reprapfirmware",
        Repetier = "repetier",
        Marlin2 = "marlin2",
        RepRapSprinter = "reprap",
        Teacup = "teacup",
        MakerWare = "makerware",
        Sailfish = "sailfish",
        Mach3 = "mach3",
        Machinekit = "machinekit",
        Smoothie = "smoothie",
        NoExtrusion = "no-extrusion",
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
        FrontLeft = "front-left",
        FrontRight = "front-right",
        RearLeft = "rear-left",
        RearRight = "rear-right",
    }

    /// Infill pattern.
    InfillPattern {
        Monotonic = "monotonic",
        MonotonicLine = "monotonicline",
        Rectilinear = "rectilinear",
        AlignedRectilinear = "alignedrectilinear",
        ZigZag = "zigzag",
        CrossZag = "crosszag",
        LockedZag = "lockedzag",
        Line = "line",
        Grid = "grid",
        Triangles = "triangles",
        TriHexagon = "tri-hexagon",
        Cubic = "cubic",
        AdaptiveCubic = "adaptivecubic",
        QuarterCubic = "quartercubic",
        SupportCubic = "supportcubic",
        Lightning = "lightning",
        Honeycomb = "honeycomb",
        Honeycomb3d = "3dhoneycomb",
        LateralHoneycomb = "lateral-honeycomb",
        LateralLattice = "lateral-lattice",
        CrossHatch = "crosshatch",
        TpmsD = "tpmsd",
        TpmsFk = "tpmsfk",
        Gyroid = "gyroid",
        Concentric = "concentric",
        SpiralInset = "spiralinset",
        HilbertCurve = "hilbertcurve",
        ArchimedeanChords = "archimedeanchords",
        OctagramSpiral = "octagramspiral",
    }

    /// Input shaping algorithm.
    InputShaper {
        Default = "Default",
        Mzv = "MZV",
        Zv = "ZV",
        Zvd = "ZVD",
        Zvdd = "ZVDD",
        Zvddd = "ZVDDD",
        Ei = "EI",
        Ei2 = "EI2",
        TwoHumpEi = "2HUMP_EI",
        Ei3 = "EI3",
        ThreeHumpEi = "3HUMP_EI",
        Daa = "DAA",
        Disable = "Disable",
    }

    /// Whether small internal bridges are dropped.
    InternalBridgeFilter {
        Disabled = "disabled",
        Limited = "limited",
        NoFilter = "nofilter",
    }

    /// Which surfaces to iron.
    IroningType {
        None = "no ironing",
        AllTop = "top",
        Topmost = "topmost",
        AllSolid = "solid",
    }

    /// Where Z hops are allowed.
    LiftSurfaces {
        All = "All Surfaces",
        TopOnly = "Top Only",
        BottomOnly = "Bottom Only",
        TopAndBottom = "Top and Bottom",
    }

    /// Shape of a Z hop.
    LiftType {
        Auto = "Auto Lift",
        Normal = "Normal Lift",
        Slope = "Slope Lift",
        Spiral = "Spiral Lift",
    }

    /// Nozzle material.
    NozzleType {
        Undefined = "undefine",
        HardenedSteel = "hardened_steel",
        StainlessSteel = "stainless_steel",
        TungstenCarbide = "tungsten_carbide",
        Brass = "brass",
    }

    /// Melt zone of a nozzle. `Hybrid` means an extruder holds nozzles of several types.
    NozzleVolumeType {
        Standard = "Standard",
        HighFlow = "High Flow",
        Hybrid = "Hybrid",
        TpuHighFlow = "TPU High Flow",
        E3dHighFlow = "E3D High Flow",
        ExtraHighFlow = "Extra High Flow",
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
        Enable = "enable",
        Disable = "disable",
    }

    /// How much to prime.
    PrimeVolumeMode {
        Default = "Default",
        Saving = "Saving",
        Fast = "Fast",
    }

    /// Order of objects within a layer.
    PrintOrder {
        Default = "default",
        ObjectList = "as_obj_list",
        BestOf = "best_of",
        Snake = "snake",
    }

    /// Whether to finish one object before the next.
    PrintSequence {
        ByLayer = "by layer",
        ByObject = "by object",
    }

    /// Kinematics.
    PrinterStructure {
        Undefined = "undefine",
        CoreXy = "corexy",
        I3 = "i3",
        HBot = "hbot",
        Delta = "delta",
    }

    /// Printing process.
    PrinterTechnology {
        Fff = "FFF",
        Sla = "SLA",
    }

    /// Axis (and direction) to write in place of another.
    RemapAxis {
        PosX = "pos_x",
        PosY = "pos_y",
        PosZ = "pos_z",
        NegX = "neg_x",
        NegY = "neg_y",
        NegZ = "neg_z",
        RevX = "rev_x",
        RevY = "rev_y",
        RevZ = "rev_z",
    }

    /// Which contours get scarf seams.
    ScarfSeam {
        None = "none",
        External = "external",
        All = "all",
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
        Auto = "Auto",
        Customize = "Customize",
    }

    /// One skirt or one per object.
    SkirtType {
        Combined = "combined",
        PerObject = "perobject",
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
        SpiralInset = "spiralinset",
        RectilinearInterlaced = "rectilinear_interlaced",
        Grid = "grid",
    }

    /// Pattern of support bodies.
    SupportPattern {
        Default = "default",
        Rectilinear = "rectilinear",
        RectilinearGrid = "rectilinear-grid",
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
        NormalAuto = "normal(auto)",
        TreeAuto = "tree(auto)",
        NormalManual = "normal(manual)",
        TreeManual = "tree(manual)",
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
        Png = "PNG",
        Jpg = "JPG",
        Qoi = "QOI",
        BttTft = "BTT_TFT",
        ColPic = "COLPIC",
    }

    /// How the head parks for timelapse photos.
    TimelapseMode {
        Traditional = "0",
        Smooth = "1",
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
        CriticalOnly = "ensure_critical_only",
        Moderate = "ensure_moderate",
        All = "ensure_all",
    }

    /// Printing direction of walls.
    WallDirection {
        CounterClockwise = "ccw",
        Clockwise = "cw",
    }

    /// Algorithm that lays out walls.
    WallGenerator {
        Classic = "classic",
        Arachne = "arachne",
    }

    /// Order of walls.
    WallSequence {
        InnerOuter = "inner wall/outer wall",
        OuterInner = "outer wall/inner wall",
        InnerOuterInner = "inner-outer-inner wall",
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
