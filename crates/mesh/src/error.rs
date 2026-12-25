/// Why a mesh operation gave no result. The inputs are never modified.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MeshError {
    #[error("triangle {triangle} refers to a vertex that does not exist")]
    IndexOutOfRange { triangle: usize },
    #[error("vertex {vertex} is not a finite number")]
    NotFinite { vertex: usize },
    #[error("the mesh has too many vertices or triangles")]
    TooLarge,
    #[error("bodies of the mesh cross each other in too many places. Merge them where the model was made")]
    TooManyCrossings,
    #[error("the mesh does not enclose any volume")]
    NoVolume,
    #[error("the {operand} mesh of the boolean is not closed")]
    NotClosed { operand: Operand },
    #[error("the boolean operation failed: {0}")]
    Boolean(&'static str),
    #[error("cancelled")]
    Cancelled,
}

/// The side of a binary operation an error is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operand {
    First,
    Second,
}

impl std::fmt::Display for Operand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::First => "first",
            Self::Second => "second",
        })
    }
}

/// Lets the caller follow and stop a long operation. [`Monitor::NONE`] does neither.
///
/// Both functions may be called from any thread. Progress runs from 0 to 1 and never goes back.
#[derive(Clone, Copy, Default)]
pub struct Monitor<'a> {
    pub cancelled: Option<&'a (dyn Fn() -> bool + Sync)>,
    pub progress: Option<&'a (dyn Fn(f32) + Sync)>,
}

impl Monitor<'_> {
    pub const NONE: Self = Self { cancelled: None, progress: None };

    /// Fails with [`MeshError::Cancelled`] once the caller wants to stop.
    pub fn check(&self) -> Result<(), MeshError> {
        if self.cancelled.is_some_and(|cancelled| cancelled()) { Err(MeshError::Cancelled) } else { Ok(()) }
    }

    pub(crate) fn report(&self, done: f32) -> Result<(), MeshError> {
        self.check()?;
        if let Some(progress) = self.progress {
            progress(done);
        }
        Ok(())
    }
}
