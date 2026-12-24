//! The slicing steps, and which of them a changed option affects.

use std::fmt;

/// A stage of slicing whose result can be kept while its settings and inputs stay the same.
///
/// The order is the order of execution. Each option lists the steps that read it directly
/// ([`OptionDef::steps`](crate::OptionDef::steps)); steps further down are affected through their inputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Step {
    /// Layer heights and per-region outlines.
    Slice,
    /// Walls and gap fill.
    Walls,
    /// Classification into top, bottom, bridge and sparse areas.
    Shells,
    /// Infill and ironing.
    Infill,
    Support,
    /// Order of tools and filament changes, and the prime tower.
    Tools,
    SkirtBrim,
    /// Ordering of paths, travel, cooling, speeds and the G-code text.
    Gcode,
}

impl Step {
    pub const ALL: [Step; 8] = [
        Self::Slice,
        Self::Walls,
        Self::Shells,
        Self::Infill,
        Self::Support,
        Self::Tools,
        Self::SkirtBrim,
        Self::Gcode,
    ];

    /// The step itself and everything that consumes its result, directly or not.
    ///
    /// Support reads the walls, the exposed surfaces and the ends of bridges. Orca keeps the old support when those
    /// change.
    pub const fn affected(self) -> Steps {
        match self {
            Self::Slice => Steps(0xFF),
            Self::Walls => Steps::of(&[Self::Walls]).union(Self::Shells.affected()),
            Self::Shells => {
                Steps::of(&[Self::Shells]).union(Self::Infill.affected()).union(Self::Support.affected())
            }
            Self::Infill => Steps::of(&[Self::Infill]).union(Self::Tools.affected()),
            Self::Support => Steps::of(&[Self::Support]).union(Self::Tools.affected()),
            Self::Tools => Steps::of(&[Self::Tools]).union(Self::SkirtBrim.affected()),
            Self::SkirtBrim => Steps::of(&[Self::SkirtBrim, Self::Gcode]),
            Self::Gcode => Steps::of(&[Self::Gcode]),
        }
    }
}

/// A set of [`Step`]s.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Steps(u8);

impl Steps {
    pub const NONE: Self = Self(0);

    pub const fn of(steps: &[Step]) -> Self {
        let mut bits = 0;
        let mut i = 0;
        while i < steps.len() {
            bits |= 1 << steps[i] as u8;
            i += 1;
        }
        Self(bits)
    }

    pub const fn contains(self, step: Step) -> bool {
        self.0 & (1 << step as u8) != 0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    pub fn iter(self) -> impl Iterator<Item = Step> {
        Step::ALL.into_iter().filter(move |s| self.contains(*s))
    }

    /// The steps of the set and everything downstream of them.
    pub fn affected(self) -> Self {
        self.iter().map(Step::affected).fold(Self::NONE, Self::union)
    }
}

impl FromIterator<Step> for Steps {
    fn from_iter<I: IntoIterator<Item = Step>>(iter: I) -> Self {
        iter.into_iter().fold(Self::NONE, |set, step| set.union(Self::of(&[step])))
    }
}

impl std::ops::BitOr for Steps {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        self.union(other)
    }
}

impl std::ops::BitOrAssign for Steps {
    fn bitor_assign(&mut self, other: Self) {
        *self = self.union(other);
    }
}

impl fmt::Debug for Steps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.iter()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downstream_steps_follow() {
        assert_eq!(Step::Slice.affected(), Step::ALL.into_iter().collect());
        assert_eq!(
            Steps::of(&[Step::Infill, Step::Support]).affected(),
            Steps::of(&[Step::Infill, Step::Support, Step::Tools, Step::SkirtBrim, Step::Gcode])
        );
        for step in [Step::Walls, Step::Shells] {
            assert!(step.affected().contains(Step::Support), "{step:?}");
        }
        assert!(!Step::Support.affected().contains(Step::Infill));
        assert!(Steps::NONE.affected().is_empty());
    }
}
