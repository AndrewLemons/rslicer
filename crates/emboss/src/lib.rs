//! Text and SVG drawings as solids.
mod clip;
mod drawing;
mod error;
mod font;
mod font_ref;
mod fonts;
mod line;
mod outline;
pub mod place;
mod project;
mod solid;
mod surface;
mod svg;
mod text;

pub use drawing::{Drawing, Piece};
pub use error::EmbossError;
pub use font::{Font, FontData, Metrics, Variation};
pub use font_ref::{DescriptorKind, FontRef};
pub use fonts::{Face, Fonts, Found};
pub use solid::{Emboss, Relief, SURFACE_OVERLAP, emboss};
pub use surface::{Surface, SurfacePoint};
pub use svg::{Ignored, SVG_TOLERANCE, Svg};
pub use text::{Horizontal, Shaping, TEXT_TOLERANCE, TextDrawing, TextStyle, Vertical, lay_out};
