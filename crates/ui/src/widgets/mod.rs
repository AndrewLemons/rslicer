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
mod scroll;
mod select;
mod slider;
mod status;
mod structure;
mod surface;
mod text;
mod toggle;

pub use action::{
    DIVIDER, DockButton, MenuItem, PrimaryButton, PrimaryResponse, PrimaryState, Status, StatusChip,
    context_bar, context_menu, divider, job_pill, menu, menu_divider, menu_heading, paint_status,
};
pub use button::{Button, ButtonKind, icon_button, icon_toggle};
pub use choice::{
    Choice, Picture, PlateCard, PlateMark, Thumbnail, Tile, thumbnail_columns, thumbnails, thumbnails_height,
    tiles,
};
pub use filament::{FilamentChip, add_button, number_swatch, paint_swatch};
pub(crate) use number::Edit;
pub use number::NumberField;
pub use overlay::{Explanation, Toast, ToastKind, Toasts, dialog, explain, explanation_ui};
pub use palette::{CommandPalette, PaletteResponse, PaletteRow};
pub use result::{Card, LegendRow, Tone, color_scale, figures, stat, state_line};
pub use row::{DialResponse, DialRow, DialTracks, SettingRow, SettingRowResponse};
pub use rule::{Mark, RuleResponse, bottom_of, growing_rule, layer_rule, move_scrubber};
pub use scroll::ScrollArea;
pub use select::{Pick, PickList, Select, SelectItem};
pub use slider::slider;
pub use status::{badge, empty_state, paint_dial, paint_ring, progress_bar};
pub use structure::{EdgeHandle, Section, TreeRow, TreeRowResponse, disclosed, hairline, tabs};
pub use surface::{Backdrop, SheetResponse, Surface, drop_target, page_header, section_header, sheet};
pub use text::{
    NAME_INSET, code_area, key_hint, keys, label, label_color, line, name_field, paint_name, search_button,
    search_field, secret_field, shortcut_text, text_area, text_field, text_width, truncated, value_field,
    wrong_field,
};
pub use toggle::{Segment, Segments, chip, dot_chip, swatch, switch};
