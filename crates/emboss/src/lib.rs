//! Text and SVG drawings as solids to add to a model or to cut out of it.
//!
//! Three steps, each quick enough to repeat while the user types or drags:
//!
//! 1. A [`Drawing`]: flat outlines in mm. For a text, get a [`Font`] from the [`Fonts`] and [`lay_out`] with a
//!    [`TextStyle`]. For a file, [`Svg::parse`] and [`Svg::drawing`].
//! 2. A placement in the object: [`place::on_surface`] where [`Surface::hit`] finds the model under the mouse, then
//!    [`place::moved`], [`place::turned`] and so on. The [`Surface`] is made of the solid parts of the object, once per
//!    editing session.
//! 3. A solid in the frame of the drawing: [`emboss`], flat, letter by letter along the model, or following its surface.
//!    The placement becomes the transform of the part.
//!
//! To edit a text later, keep a [`TextSource`] in the project; to offer a look again, a [`Preset`].
//!
//! Drawings have X to the right, Y up and Z towards the viewer.

mod clip;
mod drawing;
mod effort;
mod error;
mod font;
mod font_ref;
mod fonts;
mod line;
mod nesting;
mod outline;
pub mod place;
mod project;
mod solid;
mod source;
mod surface;
mod svg;
mod text;

pub use drawing::{Drawing, Piece};
pub use error::EmbossError;
pub use font::{Font, FontData, Metrics, Variation};
pub use font_ref::{DescriptorKind, FontRef};
pub use fonts::{Face, Fonts, Found};
pub use solid::{Emboss, Relief, SURFACE_OVERLAP, emboss};
pub use source::{Preset, TextSource, placement};
pub use surface::{Surface, SurfacePoint};
pub use svg::{Ignored, SVG_TOLERANCE, Svg};
pub use text::{Horizontal, MAX_CHARS, Shaping, TEXT_TOLERANCE, TextDrawing, TextStyle, Vertical, lay_out};
