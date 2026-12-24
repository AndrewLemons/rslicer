//! What keeps a plate from being sliced or printed well.

use rslicer_config::OptionId;
use rslicer_print::{HeightError, Severity};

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

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum Reason {
    #[error("There is nothing to print on the plate.")]
    EmptyPlate,
    #[error("The object has no solid part.")]
    NothingToPrint,
    #[error("The layer heights cannot be used: {0}.")]
    Heights(HeightError),
}
