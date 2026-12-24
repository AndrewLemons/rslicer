use rslicer_print::Role;

/// What a move prints. The G-code names are the ones of `;TYPE:` comments, which other tools parse.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Feature {
    /// Nothing announced yet.
    #[default]
    Unknown,
    InnerWall,
    OuterWall,
    OverhangWall,
    SparseInfill,
    SolidInfill,
    TopSurface,
    BottomSurface,
    Ironing,
    Bridge,
    InternalBridge,
    GapFill,
    Skirt,
    Brim,
    Support,
    SupportInterface,
    SupportTransition,
    PrimeTower,
    Custom,
    Mixed,
}

impl Feature {
    pub const COUNT: usize = Self::ALL.len();

    pub const ALL: [Self; 20] = [
        Self::Unknown,
        Self::InnerWall,
        Self::OuterWall,
        Self::OverhangWall,
        Self::SparseInfill,
        Self::SolidInfill,
        Self::TopSurface,
        Self::BottomSurface,
        Self::Ironing,
        Self::Bridge,
        Self::InternalBridge,
        Self::GapFill,
        Self::Skirt,
        Self::Brim,
        Self::Support,
        Self::SupportInterface,
        Self::SupportTransition,
        Self::PrimeTower,
        Self::Custom,
        Self::Mixed,
    ];

    // Orca: ExtrusionEntity.cpp::ExtrusionEntity::role_to_string
    pub const fn name(self) -> &'static str {
        match self {
            Self::Unknown => "Undefined",
            Self::InnerWall => "Inner wall",
            Self::OuterWall => "Outer wall",
            Self::OverhangWall => "Overhang wall",
            Self::SparseInfill => "Sparse infill",
            Self::SolidInfill => "Internal solid infill",
            Self::TopSurface => "Top surface",
            Self::BottomSurface => "Bottom surface",
            Self::Ironing => "Ironing",
            Self::Bridge => "Bridge",
            Self::InternalBridge => "Internal Bridge",
            Self::GapFill => "Gap infill",
            Self::Skirt => "Skirt",
            Self::Brim => "Brim",
            Self::Support => "Support",
            Self::SupportInterface => "Support interface",
            Self::SupportTransition => "Support transition",
            Self::PrimeTower => "Prime tower",
            Self::Custom => "Custom",
            Self::Mixed => "Multiple",
        }
    }

    /// Reads the names written by Orca, Bambu Studio, PrusaSlicer, SuperSlicer and Cura.
    pub fn from_name(name: &str) -> Option<Self> {
        if let Some(f) = Self::ALL.into_iter().find(|f| f.name() == name) {
            return Some(f);
        }
        Some(match name {
            // Bambu Studio and older Orca versions
            "Floating vertical shell" => Self::SolidInfill,
            "Internal bridge" => Self::InternalBridge,
            // PrusaSlicer and SuperSlicer
            "Perimeter" | "Internal perimeter" => Self::InnerWall,
            "External perimeter" => Self::OuterWall,
            "Overhang perimeter" => Self::OverhangWall,
            "Internal infill" => Self::SparseInfill,
            "Solid infill" => Self::SolidInfill,
            "Top solid infill" => Self::TopSurface,
            "Bridge infill" => Self::Bridge,
            "Internal bridge infill" => Self::InternalBridge,
            "Gap fill" => Self::GapFill,
            "Skirt/Brim" => Self::Skirt,
            "Support material" => Self::Support,
            "Support material interface" => Self::SupportInterface,
            "Wipe tower" => Self::PrimeTower,
            // Cura
            "WALL-OUTER" => Self::OuterWall,
            "WALL-INNER" => Self::InnerWall,
            "SKIN" => Self::SolidInfill,
            "FILL" => Self::SparseInfill,
            "SUPPORT" => Self::Support,
            "SUPPORT-INTERFACE" => Self::SupportInterface,
            "SKIRT" => Self::Skirt,
            "PRIME-TOWER" => Self::PrimeTower,
            _ => return None,
        })
    }

    pub(crate) const fn from_u8(v: u8) -> Self {
        if (v as usize) < Self::COUNT { Self::ALL[v as usize] } else { Self::Unknown }
    }

    pub const fn is_support(self) -> bool {
        matches!(self, Self::Support | Self::SupportInterface | Self::SupportTransition)
    }

    /// Lines with a round cross-section, from which the line width is derived when a file does not state it.
    pub(crate) const fn is_round(self) -> bool {
        matches!(self, Self::Bridge | Self::InternalBridge | Self::Unknown)
    }
}

impl From<Role> for Feature {
    fn from(role: Role) -> Self {
        match role {
            Role::InnerWall => Self::InnerWall,
            Role::OuterWall => Self::OuterWall,
            Role::OverhangWall => Self::OverhangWall,
            Role::SparseInfill => Self::SparseInfill,
            Role::SolidInfill => Self::SolidInfill,
            Role::TopSurface => Self::TopSurface,
            Role::BottomSurface => Self::BottomSurface,
            Role::Ironing => Self::Ironing,
            Role::Bridge => Self::Bridge,
            Role::InternalBridge => Self::InternalBridge,
            Role::GapFill => Self::GapFill,
            Role::Skirt => Self::Skirt,
            Role::Brim => Self::Brim,
            Role::Support => Self::Support,
            Role::SupportInterface => Self::SupportInterface,
            Role::SupportTransition => Self::SupportTransition,
            Role::PrimeTower => Self::PrimeTower,
            Role::Custom => Self::Custom,
        }
    }
}
