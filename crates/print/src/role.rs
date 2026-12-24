use std::fmt;

macro_rules! roles {
    ($($(#[$doc:meta])* $name:ident = $text:literal,)*) => {
        /// What an extruded line is for. Speed, flow, cooling and preview colors depend on it.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[repr(u8)]
        pub enum Role {
            $($(#[$doc])* $name,)*
        }

        impl Role {
            pub const ALL: &[Self] = &[$(Self::$name,)*];

            /// The name written to G-code (`;TYPE:`), which other tools parse.
            // Orca: ExtrusionEntity.cpp::ExtrusionEntity::role_to_string
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$name => $text,)*
                }
            }
        }
    };
}

roles! {
    InnerWall = "Inner wall",
    OuterWall = "Outer wall",
    /// A wall, inner or outer, printed over air.
    OverhangWall = "Overhang wall",
    SparseInfill = "Sparse infill",
    SolidInfill = "Internal solid infill",
    TopSurface = "Top surface",
    BottomSurface = "Bottom surface",
    Ironing = "Ironing",
    /// Solid lines across air.
    Bridge = "Bridge",
    /// Solid lines across sparse infill.
    InternalBridge = "Internal Bridge",
    GapFill = "Gap infill",
    Skirt = "Skirt",
    Brim = "Brim",
    Support = "Support",
    SupportInterface = "Support interface",
    SupportTransition = "Support transition",
    PrimeTower = "Prime tower",
    Custom = "Custom",
}

impl Role {
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|r| r.name() == name)
    }

    pub const fn is_wall(self) -> bool {
        Roles::WALLS.contains(self)
    }

    /// Lines that fill an area, ironing included. Gap fill belongs to the walls.
    pub const fn is_infill(self) -> bool {
        Roles::INFILL.contains(self)
    }

    pub const fn is_solid_infill(self) -> bool {
        self.is_infill() && !matches!(self, Self::SparseInfill)
    }

    /// Printed over a void, so bridging speed and cooling apply.
    pub const fn is_bridge(self) -> bool {
        Roles::BRIDGES.contains(self)
    }

    pub const fn is_support(self) -> bool {
        Roles::SUPPORT.contains(self)
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.pad(self.name())
    }
}

/// A set of roles.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Roles(u32);

impl Roles {
    pub const NONE: Self = Self(0);
    pub const WALLS: Self = Self::of(&[Role::InnerWall, Role::OuterWall, Role::OverhangWall]);
    pub const INFILL: Self = Self::of(&[
        Role::SparseInfill,
        Role::SolidInfill,
        Role::TopSurface,
        Role::BottomSurface,
        Role::Ironing,
        Role::Bridge,
        Role::InternalBridge,
    ]);
    pub const BRIDGES: Self = Self::of(&[Role::Bridge, Role::InternalBridge, Role::OverhangWall]);
    pub const SUPPORT: Self = Self::of(&[Role::Support, Role::SupportInterface, Role::SupportTransition]);

    pub const fn of(roles: &[Role]) -> Self {
        let (mut bits, mut i) = (0, 0);
        while i < roles.len() {
            bits |= 1 << roles[i] as u32;
            i += 1;
        }
        Self(bits)
    }

    pub const fn contains(self, role: Role) -> bool {
        self.0 & (1 << role as u32) != 0
    }

    pub const fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    /// Whether every role in `self` is in `other`.
    pub const fn within(self, other: Self) -> bool {
        self.0 & !other.0 == 0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn insert(&mut self, role: Role) {
        *self = self.union(Self::of(&[role]));
    }

    pub fn iter(self) -> impl Iterator<Item = Role> {
        Role::ALL.iter().copied().filter(move |&r| self.contains(r))
    }
}

impl FromIterator<Role> for Roles {
    fn from_iter<I: IntoIterator<Item = Role>>(roles: I) -> Self {
        roles.into_iter().fold(Self::NONE, |set, r| set.union(Self::of(&[r])))
    }
}

impl fmt::Debug for Roles {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_set().entries(self.iter()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip() {
        for &role in Role::ALL {
            assert_eq!(Role::from_name(role.name()), Some(role));
        }
        assert_eq!(Role::from_name("Multiple"), None);
    }

    #[test]
    fn classes() {
        assert!(
            Role::OverhangWall.is_wall() && Role::OverhangWall.is_bridge() && !Role::OverhangWall.is_infill()
        );
        assert!(Role::Ironing.is_solid_infill() && !Role::SparseInfill.is_solid_infill());
        assert!(!Role::GapFill.is_infill() && !Role::GapFill.is_wall());
        let set = Roles::from_iter([Role::OuterWall, Role::InnerWall]);
        assert!(set.within(Roles::WALLS) && set.intersects(Roles::WALLS) && !set.intersects(Roles::BRIDGES));
        assert_eq!(set.iter().collect::<Vec<_>>(), [Role::InnerWall, Role::OuterWall]);
    }
}
