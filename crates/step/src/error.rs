use std::fmt;

use rslicer_mesh::MeshError;

use crate::p21::Id;

/// Why a file could not be read at all.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StepError {
    #[error("this is not a STEP file")]
    NotStep,
    #[error("the file does not contain any solids or surfaces")]
    Empty,
    /// An assembly whose parts are in files of their own.
    #[error("the parts are in other files: {0}")]
    Elsewhere(String),
    /// Out of proportion, as in files made to exhaust memory.
    #[error("{0} is too large")]
    TooLarge(&'static str),
    #[error("deflections must be more than zero")]
    BadQuality,
    #[error(transparent)]
    Mesh(MeshError),
    #[error("cancelled")]
    Cancelled,
}

impl From<MeshError> for StepError {
    fn from(error: MeshError) -> Self {
        match error {
            MeshError::Cancelled => Self::Cancelled,
            error => Self::Mesh(error),
        }
    }
}

/// Something that could not be read or is not as it should be. The rest of the file is read all the same.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("{id}: {what}")]
pub struct Problem {
    /// The instance in the file.
    pub id: Id,
    /// Index in [`Model::parts`](crate::Model::parts), if it is about one of them.
    pub part: Option<u32>,
    pub what: What,
}

#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum What {
    /// Something refers to an instance that is not in the file.
    Missing,
    /// The text of the instance is not valid.
    Damaged,
    /// An attribute is not what the type of the instance asks for.
    Expected(&'static str),
    /// A part is in this other file.
    Elsewhere(String),
    /// A type of instance that this version does not read.
    Unsupported(String),
    /// The numbers make no sense, such as a radius below zero.
    Invalid(&'static str),
    /// More of something than any real file has, such as points of a spline.
    TooLarge(&'static str),
    /// Instances that refer to each other in a circle, or almost without end.
    TooDeep,
    /// The surface of a face could not be filled.
    NoFace(&'static str),
    /// This many faces are not part of any shape that was read. The problem has the number of the first one.
    Unread(usize),
    /// The outline of a face crosses itself, so that nobody knows what is inside of it.
    Crossed,
    /// The edges of a face are this far from its surface, in mm.
    OffSurface(f64),
    /// A face would need too many triangles, and got fewer.
    Coarse,
    /// A solid had gaps, which were closed.
    Closed,
    /// A solid has gaps that could not be closed.
    Open,
}

impl What {
    pub(crate) fn at(self, id: Id) -> Problem {
        Problem { id, part: None, what: self }
    }
}

impl fmt::Display for What {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => f.write_str("missing from the file"),
            Self::Damaged => f.write_str("damaged"),
            Self::Expected(wanted) => write!(f, "does not have {wanted} where it should"),
            Self::Elsewhere(name) => write!(f, "refers to a part in another file, {name}"),
            Self::Unsupported(keyword) => write!(f, "{keyword} is not supported"),
            Self::Invalid(what) => f.write_str(what),
            Self::TooLarge(what) => write!(f, "{what} is too large"),
            Self::TooDeep => f.write_str("nested too deeply"),
            Self::NoFace(why) => write!(f, "no triangles for the face: {why}"),
            Self::Unread(1) => f.write_str("the face is not part of a shape that can be read"),
            Self::Unread(count) => {
                write!(f, "this face and {} others are not part of a shape that can be read", count - 1)
            }
            Self::Crossed => f.write_str("the outline of the face crosses itself"),
            Self::OffSurface(mm) => write!(f, "the edges of the face are up to {mm:.3} mm from its surface"),
            Self::Coarse => f.write_str("the face is too large for this deflection"),
            Self::Closed => f.write_str("the solid had gaps, which were closed"),
            Self::Open => f.write_str("the solid has gaps"),
        }
    }
}
