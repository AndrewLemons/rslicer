use egui::{Color32, Response, Role, Sense, Stroke, StrokeKind, Ui, Widget, WidgetInfo, pos2, vec2};

use super::paint::{self, elided};
use crate::Icon;
use crate::theme::{Type, colors, focus_ring, radius, row_height, size, space};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ButtonKind {
    /// Solid ink: the one next step. Only where nothing else has it: in dialogs and sheets, which dim the button in the
    /// top row.
    Primary,
    /// The likely answer on a page or strip, beside the primary button of the window.
    Raised,
    Secondary,
    /// Nothing but its text until hovered.
    Quiet,
    Danger,
    /// Quiet, in the accent: leads somewhere else.
    Link,
}

#[must_use]
pub struct Button<'a> {
    text: &'a str,
    icon: Option<Icon>,
    trailing: Option<Icon>,
    kind: ButtonKind,
    height: Option<f32>,
    min_width: f32,
    is_opaque: bool,
}

/// Between an icon and its text.
const ICON_GAP: f32 = space::S;

impl<'a> Button<'a> {
    pub fn new(text: &'a str) -> Self {
        Self {
            text,
            icon: None,
            trailing: None,
            kind: ButtonKind::Secondary,
            height: None,
            min_width: 0.0,
            is_opaque: false,
        }
    }

    pub fn primary(text: &'a str) -> Self {
        Self::new(text).kind(ButtonKind::Primary)
    }

    pub fn raised(text: &'a str) -> Self {
        Self::new(text).kind(ButtonKind::Raised)
    }

    pub fn quiet(text: &'a str) -> Self {
        Self::new(text).kind(ButtonKind::Quiet)
    }

    pub fn link(text: &'a str) -> Self {
        Self::new(text).kind(ButtonKind::Link)
    }

    pub fn kind(mut self, kind: ButtonKind) -> Self {
        self.kind = kind;
        self
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn trailing(mut self, icon: Icon) -> Self {
        self.trailing = Some(icon);
        self
    }

    pub fn compact(self) -> Self {
        self.height(size::TARGET)
    }

    pub fn height(mut self, height: f32) -> Self {
        self.height = Some(height);
        self
    }

    pub fn min_width(mut self, width: f32) -> Self {
        self.min_width = width;
        self
    }

    /// Keeps the color of what is below out of it, for tinted grounds.
    pub fn opaque(mut self) -> Self {
        self.is_opaque = true;
        self
    }

    fn style(&self) -> Type {
        match self.kind {
            ButtonKind::Primary | ButtonKind::Raised | ButtonKind::Danger => Type::Strong,
            _ => Type::Body,
        }
    }

    fn row(&self, ui: &Ui) -> f32 {
        self.height.unwrap_or_else(|| row_height(ui))
    }

    /// What it takes beside its text: before it, after it, and at each end.
    fn extras(&self, ui: &Ui) -> [f32; 3] {
        let lead = if self.icon.is_some() { size::ICON + ICON_GAP } else { 0.0 };
        let trail = if self.trailing.is_some() { size::ICON_SMALL + space::XS } else { 0.0 };
        let padding = match self.kind {
            // Without a fill at rest it is only text, which lines up with the text of rows.
            ButtonKind::Quiet | ButtonKind::Link if self.row(ui) <= size::TARGET => space::M,
            _ if self.row(ui) > 30.0 => 14.0,
            _ => 10.0,
        };
        [lead, trail, padding]
    }

    /// How wide it is where there is room for all of its text.
    pub fn natural_width(&self, ui: &Ui) -> f32 {
        let [lead, trail, padding] = self.extras(ui);
        let text = paint::text(ui, self.text, self.style()).size().x;
        (text + lead + trail + padding * 2.0).max(self.min_width)
    }
}

impl Widget for Button<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let c = colors(ui);
        let text = crate::line(self.text);
        let (style, height) = (self.style(), self.row(ui));
        let [lead, trail, padding] = self.extras(ui);
        let room = ui.available_width() - lead - trail - padding * 2.0;
        let galley = elided(ui, &text, style, Color32::PLACEHOLDER, room.max(16.0));
        let content = galley.size().x + lead + trail;
        let wanted = vec2((content + padding * 2.0).max(self.min_width), height);
        let (rect, response) = ui.allocate_exact_size(wanted, Sense::click());
        let enabled = ui.is_enabled();
        let role = if self.kind == ButtonKind::Link { Role::Link } else { Role::Button };
        response.widget_info(|| WidgetInfo::labeled(role, enabled, &*text));
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let on_raised = |share| crate::theme::mix(c.raised, c.ink, share);
        let ([rest, hover, press], ink) = match self.kind {
            // One look for all that has a ground, so that nobody has to guess what a faded button was.
            ButtonKind::Quiet | ButtonKind::Link if !enabled => ([Color32::TRANSPARENT; 3], c.ink_3),
            _ if !enabled => ([c.sunken; 3], c.ink_3),
            ButtonKind::Primary => ([c.solid, c.solid_hover, c.solid_rest], c.on_solid),
            ButtonKind::Raised => ([c.raised, on_raised(0.06), on_raised(0.1)], c.ink),
            ButtonKind::Danger => {
                let deeper = |share| crate::theme::mix(c.danger_soft, c.danger, share);
                ([c.danger_soft, deeper(0.12), deeper(0.2)], c.danger)
            }
            ButtonKind::Secondary => ([c.button, c.button_hover, c.button_hover], c.ink),
            ButtonKind::Quiet => ([Color32::TRANSPARENT, c.hover, c.press], c.ink),
            ButtonKind::Link => ([Color32::TRANSPARENT, c.hover, c.press], c.accent),
        };
        let fill = paint::fill(ui, &response, rest, hover, press);
        let edge = match self.kind {
            ButtonKind::Raised if enabled => c.outline,
            ButtonKind::Secondary | ButtonKind::Danger | ButtonKind::Raised => c.edge,
            _ => Color32::TRANSPARENT,
        };
        let painter = &paint::undimmed(ui);
        if self.is_opaque {
            painter.rect_filled(rect, radius::CONTROL, c.raised);
        }
        painter.rect(rect, radius::CONTROL, fill, Stroke::new(1.0, edge), StrokeKind::Inside);
        let start = rect.center().x - content / 2.0;
        let y = rect.center().y;
        if let Some(icon) = self.icon {
            let faded = if ink == c.ink { c.ink_2 } else { ink };
            icon.paint(painter, pos2(start + size::ICON / 2.0, y), size::ICON, faded);
        }
        let end = paint::put(painter, galley, pos2(start + lead, y), ink);
        if let Some(icon) = self.trailing {
            let at = pos2(end + trail - size::ICON_SMALL / 2.0, y);
            icon.paint(painter, at, size::ICON_SMALL, if ink == c.ink { c.ink_2 } else { ink });
        }
        focus_ring(ui, &response, rect);
        response
    }
}

/// A square quiet button. `name` is spoken by screen readers and shown as the tooltip, both with more about it in the lines
/// after the first.
pub fn icon_button(ui: &mut Ui, icon: Icon, name: &str) -> Response {
    icon_control(ui, icon, name, None, size::TARGET)
}

/// An icon button of any size, for tools and visibility: it stays pressed while it is `on`, unless there is no such thing.
pub fn icon_toggle(ui: &mut Ui, icon: Icon, name: &str, on: impl Into<Option<bool>>, size: f32) -> Response {
    icon_control(ui, icon, name, on.into(), size)
}

fn icon_control(ui: &mut Ui, icon: Icon, name: &str, on: Option<bool>, side: f32) -> Response {
    let c = colors(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), Sense::click());
    let enabled = ui.is_enabled();
    let (first, more) = name.split_once('\n').unwrap_or((name, ""));
    response.widget_info(|| match on {
        Some(on) => WidgetInfo::selected(Role::Button, enabled, on, first),
        None => WidgetInfo::labeled(Role::Button, enabled, first),
    });
    if !more.is_empty() {
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(more));
    }
    let is_on = on == Some(true);
    let fill = if is_on {
        c.accent_soft
    } else {
        paint::fill(ui, &response, Color32::TRANSPARENT, c.hover, c.press)
    };
    ui.painter().rect_filled(rect, radius::CONTROL, fill);
    let ink = match (is_on, response.hovered()) {
        (true, _) => c.accent,
        (_, true) => c.ink,
        _ => c.ink_2,
    };
    icon.paint(ui.painter(), rect.center(), if side >= 32.0 { size::ICON_DOCK } else { size::ICON }, ink);
    focus_ring(ui, &response, rect);
    response.on_hover_text(name).on_disabled_hover_text(name)
}
