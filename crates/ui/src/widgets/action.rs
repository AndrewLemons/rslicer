//! What starts something: the primary button, the chip of the printer, the dock, bars and menus.

use egui::containers::menu::SubMenu;
use egui::{
    Color32, CornerRadius, Id, InnerResponse, Popup, Rect, RectAlign, Response, Role, Sense, Stroke, Ui,
    WidgetInfo, pos2, vec2,
};

use super::paint::{self, elided, elided_middle};
use super::status::{paint_dashes, paint_ring};
use super::text::{shortcut_text, truncated};
use super::{Surface, icon_button};
use crate::Icon;
use crate::theme::{Type, colors, focus_ring, radius, row_height, size, space};

/// What the primary button is about to do.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PrimaryState<'a> {
    Ready,
    /// Nothing to do, and why.
    Unavailable(&'a str),
    /// At work, from 0 to 1 if that is known. The menu gives way to *Cancel*.
    Busy(Option<f32>),
    /// Something is in the way. The label says what.
    Problem,
}

/// The one next step, with its other forms behind the arrow.
#[must_use]
pub struct PrimaryButton<'a> {
    id: Id,
    text: &'a str,
    icon: Option<Icon>,
    state: PrimaryState<'a>,
    width: Option<f32>,
}

pub struct PrimaryResponse {
    pub button: Response,
    pub is_clicked: bool,
    pub is_cancelled: bool,
}

impl<'a> PrimaryButton<'a> {
    pub fn new(id: Id, text: &'a str) -> Self {
        Self { id, text, icon: None, state: PrimaryState::Ready, width: None }
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn state(mut self, state: PrimaryState<'a>) -> Self {
        self.state = state;
        self
    }

    /// With the arrow. Without this it is as wide as its text needs, but no less than 148.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    fn is_busy(&self) -> bool {
        matches!(self.state, PrimaryState::Busy(_))
    }

    fn sign(&self) -> Option<Icon> {
        if self.state == PrimaryState::Problem { Some(Icon::OctagonX) } else { self.icon }
    }

    /// The room for the sign before the text, and for the arrow or *Cancel* after it.
    fn ends(&self, has_menu: bool) -> (f32, f32) {
        const ARROW: f32 = 28.0;
        let lead = if self.sign().is_some() { size::ICON + space::M } else { 0.0 };
        (lead, if self.is_busy() || has_menu { ARROW + 1.0 } else { 0.0 })
    }

    /// How wide it is without [`PrimaryButton::width`].
    pub fn natural_width(&self, ui: &Ui, has_menu: bool) -> f32 {
        let (lead, end) = self.ends(has_menu);
        (paint::text(ui, self.text, Type::Strong).size().x + lead + 28.0 + end).max(148.0)
    }

    /// The least width that still shows all of its text.
    pub fn least_width(&self, ui: &Ui, has_menu: bool) -> f32 {
        let (lead, end) = self.ends(has_menu);
        (paint::text(ui, self.text, Type::Strong).size().x + lead + 17.0 + end).ceil()
    }

    /// `menu` adds [`MenuItem`]s. Without one, there is no arrow.
    pub fn show<R>(self, ui: &mut Ui, menu: Option<impl FnOnce(&mut Ui) -> R>) -> PrimaryResponse {
        let c = colors(ui);
        let (is_busy, icon) = (self.is_busy(), self.sign());
        let (lead, end) = self.ends(menu.is_some());
        let width = self.width.unwrap_or_else(|| self.natural_width(ui, menu.is_some()));
        let (_, rect) = ui.allocate_space(vec2(width, size::PRIMARY));
        let main = rect.with_max_x(rect.right() - end);
        let arrow = rect.with_min_x(rect.right() - end + 1.0);

        let mut button = ui.interact(main, self.id, Sense::click());
        let is_able = ui.is_enabled() && matches!(self.state, PrimaryState::Ready | PrimaryState::Problem);
        button.widget_info(|| WidgetInfo::labeled(Role::Button, is_able, self.text));
        if let PrimaryState::Busy(Some(fraction)) = self.state {
            ui.ctx().accesskit_node_builder(self.id, |node| {
                node.set_role(Role::ProgressIndicator);
                node.set_numeric_value(f64::from(fraction * 100.0));
            });
        }
        let r = radius::CONTROL + 2;
        let whole = CornerRadius::same(r);
        let left = CornerRadius { nw: r, sw: r, ne: 0, se: 0 };
        let right = CornerRadius { nw: 0, sw: 0, ne: r, se: r };
        let main_corner = if end > 0.0 { left } else { whole };
        let (rest, hover, press, ink) = match self.state {
            PrimaryState::Unavailable(_) => (c.sunken, c.sunken, c.sunken, c.ink_3),
            PrimaryState::Busy(_) => (c.solid_rest, c.solid_rest, c.solid_rest, c.on_solid),
            PrimaryState::Ready | PrimaryState::Problem => (c.solid, c.solid_hover, c.solid_rest, c.on_solid),
        };
        let painter = ui.painter();
        painter.rect_filled(main, main_corner, paint::fill(ui, &button, rest, hover, press));
        if let PrimaryState::Busy(fraction) = self.state {
            let reached = match fraction {
                Some(fraction) => main.with_max_x(main.left() + main.width() * fraction.clamp(0.0, 1.0)),
                None if crate::theme::reduced_motion(ui.ctx()) => main.with_max_x(main.center().x),
                None => {
                    ui.ctx().request_repaint();
                    let t = (ui.input(|i| i.time) * 0.7).fract() as f32;
                    let length = main.width() * 0.35;
                    let start = main.left() - length + t * (main.width() + length);
                    Rect::from_x_y_ranges(start..=start + length, main.y_range()).intersect(main)
                }
            };
            painter.with_clip_rect(ui.clip_rect().intersect(reached)).rect_filled(main, main_corner, c.solid);
        }
        let galley = elided(ui, self.text, Type::Strong, Color32::PLACEHOLDER, main.width() - lead - 16.0);
        let mut at = pos2(main.center().x - (galley.size().x + lead) / 2.0, main.center().y);
        if let Some(icon) = icon {
            let ink = if self.state == PrimaryState::Problem { c.danger_on_solid } else { ink };
            icon.paint(painter, at + vec2(size::ICON / 2.0, 0.0), size::ICON, ink);
            at.x += lead;
        }
        paint::put(painter, galley, at, ink);

        let mut is_cancelled = false;
        if end > 0.0 {
            let (icon, name) =
                if is_busy { (Icon::X, "Cancel") } else { (Icon::ChevronDown, "More ways to go on") };
            let more = ui.interact(arrow, self.id.with(name), Sense::click());
            more.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
            ui.painter().rect_filled(arrow, right, paint::fill(ui, &more, rest, hover, press));
            icon.paint(ui.painter(), arrow.center() - vec2(1.0, 0.0), size::ICON, ink);
            focus_ring(ui, &more, arrow);
            if is_busy {
                is_cancelled = more.clicked();
                more.on_hover_text(name);
            } else if let Some(menu) = menu {
                super::menu(&more).align(RectAlign::BOTTOM_END).gap(6.0).show(menu);
                more.on_hover_text(name);
            }
        }
        focus_ring(ui, &button, main);
        if let PrimaryState::Unavailable(reason) = self.state {
            ui.ctx().accesskit_node_builder(self.id, |node| node.set_description(reason));
            button = button.on_hover_text(reason);
        }
        PrimaryResponse { is_clicked: is_able && button.clicked(), button, is_cancelled }
    }
}

/// The sign before the name on a [`StatusChip`].
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Status {
    Good,
    /// At work, from 0 to 1.
    Busy(f32),
    Attention,
    Failed,
    /// Not there now, or nothing is known.
    Unknown,
    /// It was never there.
    Never,
}

/// Draws the sign of a state, as before the name on a [`StatusChip`].
pub fn paint_status(ui: &Ui, center: egui::Pos2, status: Status) {
    let (c, painter) = (colors(ui), ui.painter());
    match status {
        Status::Good => _ = painter.circle_filled(center, 4.0, c.success),
        Status::Unknown => _ = painter.circle_stroke(center, 3.5, Stroke::new(1.5, c.outline)),
        Status::Never => paint_dashes(ui, center, 4.0),
        Status::Attention => Icon::TriangleAlert.paint(painter, center, size::ICON_SMALL, c.warning),
        Status::Failed => Icon::OctagonX.paint(painter, center, size::ICON_SMALL, c.danger),
        Status::Busy(fraction) => paint_ring(ui, center, 5.5, fraction, c.ink),
    }
}

/// The room for the sign on a [`StatusChip`].
const SIGN: f32 = 22.0;
/// The room for its arrow.
const CHIP_ARROW: f32 = 28.0;

/// Something with a name and a state, such as the printer in use.
#[must_use]
pub struct StatusChip<'a> {
    id: Id,
    name: &'a str,
    state: &'a str,
    brief: &'a [String],
    status: Status,
}

impl<'a> StatusChip<'a> {
    pub fn new(id: Id, name: &'a str, state: &'a str, status: Status) -> Self {
        Self { id, name, state, brief: &[], status }
    }

    /// Shorter words for the state, the shortest last. Where even that does not fit, the state is left to the sign.
    pub fn brief(mut self, brief: &'a [String]) -> Self {
        self.brief = brief;
        self
    }

    /// How wide it is without any state, with no more than `most` of its name. It has a menu.
    pub fn width_of_name(&self, ui: &Ui, most: f32) -> f32 {
        let name = paint::text(ui, self.name, Type::Strong).size().x;
        (SIGN + name.min(most) + CHIP_ARROW + 16.0).ceil()
    }

    /// How wide it is with all of its name and the shortest of its [`StatusChip::brief`] words.
    pub fn width_with_state(&self, ui: &Ui) -> f32 {
        let state = self.brief.last().map(|state| paint::text(ui, state, Type::Value).size().x + space::S);
        (self.width_of_name(ui, f32::INFINITY) + state.unwrap_or(0.0)).ceil()
    }

    /// Takes the room there is, at most. The name comes before the state, and loses its middle only where it does not even
    /// fit alone. `menu` adds an arrow with [`MenuItem`]s.
    pub fn show<R>(self, ui: &mut Ui, menu: Option<impl FnOnce(&mut Ui) -> R>) -> Response {
        let c = colors(ui);
        let arrow = if menu.is_some() { CHIP_ARROW } else { 0.0 };
        let room = ui.available_width() - SIGN - arrow - 16.0;
        // One letter and dots say less than nothing.
        let name = if room < size::TARGET { "" } else { self.name };
        let name = elided_middle(ui, name, Type::Strong, room);
        let left = room - name.size().x - space::S;
        // Part of a state says nothing, so it is shown as a whole or in other words.
        let words = std::iter::once(self.state).chain(self.brief.iter().map(String::as_str));
        let words = words.filter(|words| !words.is_empty()).map(|words| paint::text(ui, words, Type::Value));
        let state = words.into_iter().find(|words| words.size().x <= left);
        let gap = if name.size().x > 0.0 { space::S } else { 0.0 };
        let text = name.size().x + state.as_ref().map_or(0.0, |state| state.size().x + gap);
        let (_, rect) = ui.allocate_space(vec2(SIGN + text + arrow + 14.0, size::PRIMARY));
        let main = rect.with_max_x(rect.right() - arrow);
        let response = ui.interact(main, self.id, Sense::click());
        let enabled = ui.is_enabled();
        let spoken = format!("{} {}", self.name, self.state);
        response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, spoken.trim()));
        let fill = paint::fill(ui, &response, Color32::TRANSPARENT, c.hover, c.press);
        ui.painter().rect_filled(main, radius::CARD, fill);
        let sign = pos2(rect.left() + 14.0, rect.center().y);
        paint_status(ui, sign, self.status);
        let painter = ui.painter();
        let at = pos2(rect.left() + SIGN + 4.0, rect.center().y);
        let end = paint::put(painter, name, at, c.ink);
        if let Some(state) = state {
            _ = paint::put(painter, state, pos2(end + gap, rect.center().y), c.ink_2);
        }
        focus_ring(ui, &response, main);
        if let Some(menu) = menu {
            let place = rect.with_min_x(main.right());
            let more = ui.interact(place, self.id.with("menu"), Sense::click());
            let name = "Other printers";
            more.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, name));
            let fill = paint::fill(ui, &more, Color32::TRANSPARENT, c.hover, c.press);
            ui.painter().rect_filled(place, radius::CARD, fill);
            Icon::ChevronDown.paint(ui.painter(), place.center(), size::ICON_SMALL, c.ink_2);
            focus_ring(ui, &more, place);
            super::menu(&more).align(RectAlign::BOTTOM_END).gap(6.0).show(menu);
            more.on_hover_text(name);
        }
        response
    }
}

/// A tool in the dock: an icon over its name.
#[must_use]
pub struct DockButton<'a> {
    icon: Icon,
    name: &'a str,
    is_chosen: bool,
    has_menu: bool,
    is_compact: bool,
    shortcut: &'a str,
}

impl<'a> DockButton<'a> {
    pub fn new(icon: Icon, name: &'a str) -> Self {
        Self { icon, name, is_chosen: false, has_menu: false, is_compact: false, shortcut: "" }
    }

    pub fn chosen(mut self, chosen: bool) -> Self {
        self.is_chosen = chosen;
        self
    }

    /// Opens a list of tools: attach it with [`menu`].
    pub fn menu(mut self, has_menu: bool) -> Self {
        self.has_menu = has_menu;
        self
    }

    /// Only the icon, for narrow windows. The name is told on hover.
    pub fn compact(mut self, compact: bool) -> Self {
        self.is_compact = compact;
        self
    }

    /// In `cmd+shift+S` notation, for the tooltip.
    pub fn shortcut(mut self, shortcut: &'a str) -> Self {
        self.shortcut = shortcut;
        self
    }

    /// What it takes, for deciding whether a row of them fits.
    pub fn size(&self, ui: &Ui) -> egui::Vec2 {
        let arrow = self.arrow();
        if self.is_compact {
            return vec2(36.0 + arrow, 36.0);
        }
        let label = paint::text(ui, self.name, Type::Small).size().x;
        vec2((label + arrow + 10.0).max(size::DOCK_TOOL.x), size::DOCK_TOOL.y)
    }

    fn arrow(&self) -> f32 {
        if self.has_menu { 10.0 } else { 0.0 }
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        let c = colors(ui);
        let label = paint::text(ui, self.name, Type::Small);
        let (arrow, wanted) = (self.arrow(), self.size(ui));
        let (rect, response) = ui.allocate_exact_size(wanted, Sense::click());
        let enabled = ui.is_enabled();
        response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, self.is_chosen, self.name));
        let hover = paint::fill(ui, &response, Color32::TRANSPARENT, c.hover, c.press);
        let fill = if self.is_chosen { c.accent_soft } else { hover };
        let ink = if self.is_chosen { c.accent } else { c.ink };
        let painter = ui.painter();
        painter.rect_filled(rect, radius::CARD, fill);
        if self.is_compact {
            let center = rect.center() - vec2(arrow / 2.0, 0.0);
            self.icon.paint(painter, center, size::ICON_DOCK, ink);
            if self.has_menu {
                Icon::ChevronDown.paint(painter, center + vec2(16.0, 0.0), 10.0, ink);
            }
        } else {
            self.icon.paint(painter, pos2(rect.center().x, rect.top() + 13.0), size::ICON_DOCK, ink);
            let start = rect.center().x - (label.size().x + arrow) / 2.0;
            let y = rect.bottom() - 9.0;
            let end = paint::put(painter, label, pos2(start, y), if self.is_chosen { ink } else { c.ink_2 });
            if self.has_menu {
                Icon::ChevronDown.paint(painter, pos2(end + 7.0, y + 0.5), 11.0, ink);
            }
        }
        focus_ring(ui, &response, rect);
        if self.is_compact || !self.shortcut.is_empty() {
            let shortcut = shortcut_text(ui.ctx(), self.shortcut);
            return response.on_hover_text(format!("{}  {shortcut}", self.name).trim_end());
        }
        response
    }
}

/// The width of a [`divider`].
pub const DIVIDER: f32 = 9.0;

/// The hairline between groups in a dock, a bar or a capsule.
pub fn divider(ui: &mut Ui, height: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(DIVIDER, height), Sense::hover());
    ui.painter().vline(rect.center().x, rect.y_range(), Stroke::new(1.0, colors(ui).line));
}

/// A small bar with what is most likely next. Fill it with quiet buttons, [`divider`]s and icon buttons.
pub fn context_bar<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
    Surface::bar().show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = space::HAIR;
        content(ui)
    })
}

/// A job at work: what it does, how far it is, and *Cancel*. Returns whether that was clicked.
pub fn job_pill(ui: &mut Ui, text: &str, fraction: Option<f32>) -> bool {
    let margin = egui::Margin { left: 12, right: 6, top: 2, bottom: 2 };
    let shown = Surface::bar().margin(margin).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = space::M;
        ui.scope(|ui| {
            ui.set_max_width(260.0);
            truncated(ui, text, Type::Small, colors(ui).ink);
        });
        super::progress_bar(ui, fraction, 72.0, text);
        icon_button(ui, Icon::X, "Cancel").clicked()
    });
    shown.inner
}

/// What a click on `button` opens: rows from edge to edge, one below the other. Fill it with [`MenuItem`]s.
pub fn menu<'a>(button: &Response) -> Popup<'a> {
    Popup::menu(button).style(menu_style)
}

/// The same at the pointer, after a click with the other mouse button.
pub fn context_menu<'a>(response: &Response) -> Popup<'a> {
    Popup::context_menu(response).style(menu_style)
}

fn menu_style(style: &mut egui::Style) {
    egui::containers::menu::menu_style(style);
    style.spacing.menu_margin = egui::Margin::same(4);
    style.spacing.item_spacing.y = 0.0;
}

/// A row in a menu.
#[must_use]
pub struct MenuItem<'a> {
    text: &'a str,
    icon: Option<Icon>,
    checked: Option<bool>,
    swatch: Option<(Color32, usize)>,
    shortcut: &'a str,
    detail: &'a str,
    is_danger: bool,
    leads_on: bool,
}

impl<'a> MenuItem<'a> {
    pub fn new(text: &'a str) -> Self {
        Self {
            text,
            icon: None,
            checked: None,
            swatch: None,
            shortcut: "",
            detail: "",
            is_danger: false,
            leads_on: false,
        }
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn maybe_icon(mut self, icon: Option<Icon>) -> Self {
        self.icon = icon;
        self
    }

    /// For what is on or off, or one of several.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    /// The color of a filament with its number, before the name.
    pub fn swatch(mut self, color: Color32, number: usize) -> Self {
        self.swatch = Some((color, number));
        self
    }

    /// In `cmd+shift+S` notation.
    pub fn shortcut(mut self, shortcut: &'a str) -> Self {
        self.shortcut = shortcut;
        self
    }

    pub fn detail(mut self, detail: &'a str) -> Self {
        self.detail = detail;
        self
    }

    pub fn danger(mut self) -> Self {
        self.is_danger = true;
        self
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        let c = colors(ui);
        let keys = shortcut_text(ui.ctx(), self.shortcut);
        let end = if self.detail.is_empty() { &keys } else { self.detail };
        let end = paint::text(ui, end, Type::Small);
        let text = paint::text(ui, self.text, Type::Body);
        let has_sign = self.icon.is_some() || self.checked.is_some();
        let lead = if has_sign { 30.0 } else { 10.0 };
        let sign_end = lead;
        let lead = if self.swatch.is_some() { lead + 18.0 + space::M } else { lead };
        let gap = if end.size().x > 0.0 { space::XXL } else { 0.0 };
        let arrow = if self.leads_on { size::ICON } else { 0.0 };
        let natural = (lead + text.size().x + gap + end.size().x + arrow + 12.0).max(160.0);
        let width = if ui.is_sizing_pass() { natural } else { ui.available_width().max(natural) };
        let (rect, response) = ui.allocate_exact_size(vec2(width, row_height(ui)), Sense::click());
        let enabled = ui.is_enabled();
        response.widget_info(|| match self.checked {
            Some(on) => WidgetInfo::selected(Role::MenuItemCheckBox, enabled, on, self.text),
            None => WidgetInfo::labeled(Role::MenuItem, enabled, self.text),
        });
        // At once and without a ring, as menus do: the row under the pointer or the focus is the one that Enter takes.
        if response.hovered() || response.has_focus() {
            ui.painter().rect_filled(
                rect,
                radius::CONTROL,
                if self.is_danger { c.danger_soft } else { c.hover },
            );
        }
        let ink = if self.is_danger { c.danger } else { c.ink };
        let sign = if self.checked == Some(true) { Some(Icon::Check) } else { self.icon };
        if let Some(icon) = sign {
            let faded = match (self.is_danger, self.checked) {
                (true, _) => c.danger,
                (_, Some(true)) => c.accent,
                _ => c.ink_2,
            };
            icon.paint(ui.painter(), rect.left_center() + vec2(16.0, 0.0), size::ICON, faded);
        }
        if let Some((color, number)) = self.swatch {
            let place = paint::square_at(rect.left() + sign_end, rect, 18.0);
            super::filament::paint_swatch(ui, place, color, &number.to_string());
        }
        paint::put(ui.painter(), text, rect.left_center() + vec2(lead, 0.0), ink);
        paint::put_right(ui.painter(), end, rect.right_center() - vec2(10.0, 0.0), c.ink_3);
        if self.leads_on {
            let at = rect.right_center() - vec2(14.0, 0.0);
            Icon::ChevronRight.paint(ui.painter(), at, size::ICON_SMALL, c.ink_3);
        }
        response
    }

    /// A row that opens another menu beside it.
    pub fn menu<R>(mut self, ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        self.leads_on = true;
        let response = self.show(ui);
        SubMenu::new().show(ui, &response, content).map(|shown| shown.inner)
    }
}

/// What the rows below it in a menu have in common.
pub fn menu_heading(ui: &mut Ui, text: &str) {
    let galley = paint::text(ui, text, Type::Heading);
    let natural = galley.size().x + 20.0;
    let width = if ui.is_sizing_pass() { natural } else { ui.available_width().max(natural) };
    let (rect, response) = ui.allocate_exact_size(vec2(width, row_height(ui)), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
    paint::put(ui.painter(), galley, rect.left_center() + vec2(10.0, 2.0), colors(ui).ink_2);
}

/// The hairline between groups in a menu.
pub fn menu_divider(ui: &mut Ui) {
    let width = if ui.is_sizing_pass() { 0.0 } else { ui.available_width() };
    let (rect, _) = ui.allocate_exact_size(vec2(width, 9.0), Sense::hover());
    let line = rect.x_range().shrink(space::S);
    ui.painter().hline(line, rect.center().y, Stroke::new(1.0, colors(ui).line));
}
