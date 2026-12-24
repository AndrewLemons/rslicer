use egui::{Color32, Response, Role, Sense, Stroke, StrokeKind, Ui, Widget, WidgetInfo, vec2};

use crate::Icon;
use crate::theme::{COMPACT_HEIGHT, CONTROL_HEIGHT, RADIUS, Type, colors, focus_ring};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ButtonKind {
    /// The one next step. At most one per region.
    Primary,
    Secondary,
    /// No outline until hovered.
    Quiet,
    Danger,
}

#[must_use]
pub struct Button<'a> {
    text: &'a str,
    icon: Option<Icon>,
    trailing: Option<Icon>,
    kind: ButtonKind,
    height: f32,
    min_width: f32,
    left: bool,
}

impl<'a> Button<'a> {
    pub fn new(text: &'a str) -> Self {
        Self {
            text,
            icon: None,
            trailing: None,
            kind: ButtonKind::Secondary,
            height: CONTROL_HEIGHT,
            min_width: 0.0,
            left: false,
        }
    }

    pub fn primary(text: &'a str) -> Self {
        Self::new(text).kind(ButtonKind::Primary)
    }

    pub fn quiet(text: &'a str) -> Self {
        Self::new(text).kind(ButtonKind::Quiet)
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

    pub fn compact(mut self) -> Self {
        self.height = COMPACT_HEIGHT;
        self
    }

    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    pub fn min_width(mut self, width: f32) -> Self {
        self.min_width = width;
        self
    }

    /// Aligns the content left, for menus and lists.
    pub fn left(mut self) -> Self {
        self.left = true;
        self
    }
}

impl Widget for Button<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let c = colors(ui);
        let text = crate::line(self.text);
        let font = if self.kind == ButtonKind::Primary { Type::Strong } else { Type::Body }.font();
        let icon_space = |icon: Option<Icon>| if icon.is_some() { 21.0 } else { 0.0 };
        let icons = icon_space(self.icon) + icon_space(self.trailing);
        let padding = if self.height > CONTROL_HEIGHT { 16.0 } else { 10.0 };
        let max_text = (ui.available_width() - icons - padding * 2.0).max(16.0);
        let mut job =
            egui::text::LayoutJob::simple_singleline(text.clone().into(), font, Color32::PLACEHOLDER);
        job.wrap = egui::text::TextWrapping::truncate_at_width(max_text);
        let galley = ui.painter().layout_job(job);
        let content = galley.size().x + icons;
        let size = vec2((content + padding * 2.0).max(self.min_width), self.height);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let enabled = ui.is_enabled();
        response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, &*text));
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let (hover, down) = (response.hovered(), response.is_pointer_button_down_on());
        let (fill, border, ink) = match self.kind {
            ButtonKind::Primary => {
                (if hover { c.solid_hover } else { c.solid }, Color32::TRANSPARENT, c.on_solid)
            }
            ButtonKind::Danger => (if hover { c.danger_soft } else { c.raised }, c.danger, c.danger),
            ButtonKind::Secondary => (
                if down {
                    c.press
                } else if hover {
                    c.hover
                } else {
                    c.raised
                },
                c.outline,
                c.ink,
            ),
            ButtonKind::Quiet => {
                let fill = if down {
                    c.press
                } else if hover {
                    c.hover
                } else {
                    Color32::TRANSPARENT
                };
                (fill, Color32::TRANSPARENT, c.ink)
            }
        };
        let painter = ui.painter();
        painter.rect(rect, RADIUS, fill, Stroke::new(1.0, border), StrokeKind::Inside);
        let mut x = if self.left { rect.left() + padding } else { rect.center().x - content / 2.0 };
        if let Some(icon) = self.icon {
            icon.paint(painter, egui::pos2(x + 8.0, rect.center().y), 16.0, ink);
            x += 21.0;
        }
        painter.galley(egui::pos2(x, rect.center().y - galley.size().y / 2.0), galley, ink);
        if let Some(icon) = self.trailing {
            let x = if self.left { rect.right() - padding + 2.0 } else { rect.center().x + content / 2.0 };
            icon.paint(painter, egui::pos2(x - 7.0, rect.center().y), 14.0, ink);
        }
        focus_ring(ui, &response, rect);
        response
    }
}

/// A square quiet button. `name` is spoken by screen readers and shown as the tooltip.
pub fn icon_button(ui: &mut Ui, icon: Icon, name: &str) -> Response {
    icon_control(ui, icon, name, None, COMPACT_HEIGHT)
}

/// An icon button that stays pressed, for tools and visibility.
pub fn icon_toggle(ui: &mut Ui, icon: Icon, name: &str, on: bool, size: f32) -> Response {
    icon_control(ui, icon, name, Some(on), size)
}

fn icon_control(ui: &mut Ui, icon: Icon, name: &str, on: Option<bool>, size: f32) -> Response {
    let c = colors(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| match on {
        Some(on) => WidgetInfo::selected(Role::Button, enabled, on, name),
        None => WidgetInfo::labeled(Role::Button, enabled, name),
    });
    let fill = match (on, response.hovered(), response.is_pointer_button_down_on()) {
        (Some(true), ..) => c.accent_soft,
        (_, _, true) => c.press,
        (_, true, _) => c.hover,
        _ => Color32::TRANSPARENT,
    };
    ui.painter().rect_filled(rect, RADIUS, fill);
    let ink = match (on, response.hovered()) {
        (Some(true), _) => c.accent,
        (_, true) => c.ink,
        _ => c.ink_2,
    };
    icon.paint(ui.painter(), rect.center(), if size >= 32.0 { 18.0 } else { 16.0 }, ink);
    focus_ring(ui, &response, rect);
    response.on_hover_text(name).on_disabled_hover_text(name)
}
