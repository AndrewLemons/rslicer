use std::path::PathBuf;

use rslicer_mesh::MeshError;

/// Why there is no embossed solid. All of these can come from what the user typed, picked or opened.
#[derive(Debug, thiserror::Error)]
pub enum EmbossError {
    #[error("cannot read the font file {path}: {source}")]
    FontFile { path: PathBuf, source: std::io::Error },
    #[error("this is not a font, or a damaged one")]
    BadFont,
    #[error("cannot read the SVG drawing: {0}")]
    Svg(#[from] usvg::Error),
    #[error("there is no shape to emboss")]
    Empty,
    #[error("the text has more than {} characters", crate::text::MAX_CHARS)]
    TextTooLong,
    #[error("the drawing is far larger than any printer")]
    TooLarge,
    #[error("the parts of the drawing refer to each other in a circle or far too deep")]
    TooDeep,
    #[error("the shape does not lie over the surface")]
    BesideSurface,
    #[error("the depth must be positive")]
    Depth,
    #[error("the placement squashes the shape flat")]
    Placement,
    #[error("the {name} attribute is missing or damaged")]
    Attribute { name: &'static str },
    #[error(transparent)]
    Mesh(#[from] MeshError),
}

impl EmbossError {
    /// Whether the caller stopped the work, so that there is nothing to tell the user.
    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Mesh(MeshError::Cancelled))
    }
}
