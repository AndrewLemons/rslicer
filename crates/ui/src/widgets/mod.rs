//! Widgets. All of them are keyboard-operable, carry an AccessKit role and name, and read their colours from the theme.

mod button;
mod number;
mod overlay;
mod palette;
mod rule;
mod select;
mod slider;
mod status;
mod structure;
mod text;
mod toggle;

pub use button::{Button, ButtonKind, icon_button, icon_toggle};
pub(crate) use number::Edit;
pub use number::NumberField;
pub use overlay::{
    Explanation, Toast, ToastKind, Toasts, confirm, dialog, explain, explanation_ui, sheet_header,
};
pub use palette::{CommandPalette, PaletteItem};
pub use rule::{Mark, RuleResponse, bottom_of, layer_rule, move_scrubber};
pub use select::{Pick, Select, SelectItem};
pub use slider::slider;
pub use status::{badge, empty_state, notice, progress_bar};
pub use structure::{Section, TreeRow, TreeRowResponse, hairline, splitter, tabs};
pub use text::{
    keys, label, label_color, line, search_field, secret_field, text_area, text_field, truncated,
};
pub use toggle::{chip, segmented, swatch, switch};
