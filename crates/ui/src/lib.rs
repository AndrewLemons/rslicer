//! egui design system: tokens, icons and accessible widgets. See `docs/DESIGN.md`.

pub mod expr;
pub mod fuzzy;
pub mod icons;
mod shadow;
mod tabbing;
pub mod theme;
mod typing;
pub mod widgets;

pub use icons::Icon;
pub use theme::{Colors, Theme, Type, colors, install};
pub use typing::{Draft, drop_typing, edits_text, finish_typing};
pub use widgets::*;
