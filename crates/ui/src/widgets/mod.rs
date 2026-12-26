//! Widgets. All of them are keyboard-operable, carry an AccessKit role and name, and read their colors from the theme.

mod action;
mod button;
mod choice;
mod filament;
mod number;
mod overlay;
mod paint;
mod palette;
mod result;
mod row;
mod rule;
mod select;
mod slider;
mod status;
mod structure;
mod surface;
mod text;
mod toggle;

pub use action::{
    DockButton, MenuItem, PrimaryButton, PrimaryResponse, PrimaryState, Status, StatusChip, context_bar,
    divider, job_pill, menu_divider,
};
pub use button::{Button, ButtonKind, icon_button, icon_toggle};
pub use choice::{Choice, Picture, PlateCard, PlateMark, Thumbnail, Tile, thumbnails, tiles};
pub use filament::{FilamentChip, add_button, number_swatch, paint_swatch};
pub(crate) use number::Edit;
pub use number::NumberField;
use overlay::sheet_header;
pub use overlay::{Explanation, Toast, ToastKind, Toasts, confirm, dialog, explain, explanation_ui};
pub use palette::{CommandPalette, PaletteResponse, PaletteRow};
pub use result::{Card, LegendRow, Share, Tone, color_scale, figures, stacked_bar, stat, state_line};
pub use row::{DialResponse, DialRow, SettingRow, SettingRowResponse};
pub use rule::{Mark, RuleResponse, bottom_of, layer_rule, move_scrubber};
pub use select::{Pick, PickList, Select, SelectItem};
pub use slider::slider;
pub use status::{badge, empty_state, notice, paint_ring, progress_bar};
pub use structure::{EdgeHandle, Section, TreeRow, TreeRowResponse, disclosed, hairline, splitter, tabs};
pub use surface::{Backdrop, SheetResponse, Surface, drop_target, page_header, section_header, sheet};
pub use text::{
    code_area, key_hint, keys, label, label_color, line, search_button, search_field, secret_field,
    shortcut_text, text_area, text_field, truncated, value_field,
};
pub use toggle::{Segment, Segments, chip, dot_chip, segmented, swatch, switch};
