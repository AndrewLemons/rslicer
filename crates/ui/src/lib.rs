//! egui design system: tokens, icons and accessible widgets. See `docs/DESIGN.md`.

pub mod expr;
pub mod fuzzy;
pub mod icons;
pub mod theme;
pub mod widgets;

pub use icons::Icon;
pub use theme::{Colors, Type, colors, install};
pub use widgets::*;
