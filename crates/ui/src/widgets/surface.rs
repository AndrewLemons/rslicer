//! What everything lies on: panels, capsules, popovers and sheets.

use egui::epaint::RectShape;
use egui::{
    Align, Area, Color32, Context, CornerRadius, Frame, Id, InnerResponse, Layout, Margin, Modal, Order,
    Rect, Response, Role, Sense, Shadow, Shape, Stroke, StrokeKind, TextureId, Ui, UiBuilder, UiKind,
    UiStackInfo, pos2, vec2,
};

use super::icon_button;
use super::scroll::Ground;
use super::text::{label, truncated};
use crate::Icon;
use crate::theme::{Colors, Type, colors, radius, size, snapped, space};

/// A blurred copy of the scene, for panels to let a hint of through.
#[derive(Clone, Copy, Debug)]
pub struct Backdrop {
    pub texture: TextureId,
    /// Where on the screen the whole of it belongs.
    pub covers: Rect,
}

impl Backdrop {
    pub(super) fn uv(&self, rect: Rect) -> Rect {
        let at = |p: egui::Pos2| ((p - self.covers.min) / self.covers.size()).to_pos2();
        Rect::from_min_max(at(rect.min), at(rect.max))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Panel,
    Capsule,
    Bar,
    Popover,
    Sheet,
}

/// A piece of chrome that rests on the scene.
#[derive(Clone, Copy, Debug)]
#[must_use]
pub struct Surface {
    kind: Kind,
    backdrop: Option<Backdrop>,
    margin: Margin,
    name: Option<&'static str>,
}

impl Surface {
    fn new(kind: Kind, margin: Margin) -> Self {
        Self { kind, backdrop: None, margin, name: None }
    }

    /// A side panel. Its content reaches to its edges, so that rows can light up in full.
    pub fn panel() -> Self {
        Self::new(Kind::Panel, Margin::ZERO)
    }

    /// 44 pt high, for the top row and the dock.
    pub fn capsule() -> Self {
        Self::new(Kind::Capsule, Margin::symmetric(8, 0))
    }

    /// A small bar over the scene: what can be done with the selection, options of a tool, a job.
    pub fn bar() -> Self {
        Self::new(Kind::Bar, Margin::same(4))
    }

    pub fn popover() -> Self {
        Self::new(Kind::Popover, Margin::same(12))
    }

    pub fn sheet() -> Self {
        Self::new(Kind::Sheet, Margin::same(20))
    }

    /// Lets the scene through as far as the theme allows. Without one, the surface is opaque.
    pub fn backdrop(mut self, backdrop: Option<Backdrop>) -> Self {
        self.backdrop = backdrop;
        self
    }

    pub fn margin(mut self, margin: impl Into<Margin>) -> Self {
        self.margin = margin.into();
        self
    }

    /// What assistive technology calls this region of the window.
    pub fn named(mut self, name: &'static str) -> Self {
        self.name = Some(name);
        self
    }

    fn announce(&self, content: &Ui) {
        let Some(name) = self.name else { return };
        content.ctx().accesskit_node_builder(content.unique_id(), |node| {
            node.set_role(Role::Region);
            node.set_label(name);
        });
    }

    pub fn radius(&self) -> u8 {
        match self.kind {
            Kind::Panel | Kind::Capsule => radius::PANEL,
            Kind::Bar | Kind::Popover => radius::POPOVER,
            Kind::Sheet => radius::SHEET,
        }
    }

    fn look(&self, c: &Colors) -> (Color32, Shadow) {
        match self.kind {
            Kind::Panel | Kind::Capsule | Kind::Bar => (c.panel, c.resting),
            Kind::Popover => (c.raised, c.floating),
            Kind::Sheet => (c.panel, c.floating),
        }
    }

    /// The frame without a backdrop, for the containers of egui.
    pub fn frame(&self, ctx: &Context) -> Frame {
        let c = crate::theme::current(ctx).colors();
        let (fill, shadow) = self.look(c);
        Frame::new()
            .fill(fill)
            .shadow(shadow)
            .stroke(Stroke::new(1.0, c.inner_line))
            .corner_radius(self.radius())
            .inner_margin(self.margin)
    }

    fn shape(&self, c: &Colors, rect: Rect) -> Shape {
        let corner = CornerRadius::same(self.radius());
        let (fill, shadow) = self.look(c);
        let mut shapes = vec![shadow.as_shape(rect, corner).into()];
        let is_through = self.backdrop.filter(|_| c.panel_opacity < 1.0 && fill == c.panel);
        let fill = match is_through {
            Some(backdrop) => {
                let blurred = RectShape::filled(rect, corner, Color32::WHITE);
                shapes.push(blurred.with_texture(backdrop.texture, backdrop.uv(rect)).into());
                c.panel_fill()
            }
            None => fill,
        };
        shapes.push(RectShape::filled(rect, corner, fill).into());
        Shape::Vec(shapes)
    }

    fn outline(&self, c: &Colors, rect: Rect) -> Shape {
        let line = Stroke::new(1.0, c.inner_line);
        Shape::rect_stroke(rect, CornerRadius::same(self.radius()), line, StrokeKind::Inside)
    }

    /// Tells what lies on it what it looks like: where a list goes on, it fades into that.
    fn ground(&self, ui: &Ui, rect: Option<Rect>) -> UiStackInfo {
        let c = colors(ui);
        let fill = self.look(c).0;
        let backdrop = self.backdrop.filter(|_| c.panel_opacity < 1.0 && fill == c.panel);
        let ground = Ground {
            rect,
            radius: self.radius().into(),
            fill: if backdrop.is_some() { c.panel_fill() } else { fill },
            backdrop,
        };
        let info = UiStackInfo::new(UiKind::Frame).with_frame(Frame::new().fill(fill));
        info.with_tag_value(Ground::TAG, ground)
    }

    /// Paints it in a place that is already known.
    pub fn paint(&self, ui: &Ui, rect: Rect) {
        let (c, rect) = (colors(ui), snapped(ui.ctx(), rect));
        ui.painter().extend([self.shape(c, rect), self.outline(c, rect)]);
    }

    /// Fills `rect` with it and lays out `content` inside, clipped to it.
    pub fn show_in<R>(&self, ui: &mut Ui, rect: Rect, content: impl FnOnce(&mut Ui) -> R) -> R {
        let (c, whole) = (colors(ui), snapped(ui.ctx(), rect));
        ui.painter().add(self.shape(c, whole));
        let layout = if self.kind == Kind::Capsule {
            Layout::left_to_right(Align::Center)
        } else {
            Layout::top_down(Align::Min)
        };
        let builder = UiBuilder::new().max_rect(rect - self.margin).layout(layout);
        let mut child = ui.new_child(builder.ui_stack_info(self.ground(ui, Some(whole))));
        child.set_clip_rect(ui.clip_rect().intersect(rect));
        self.announce(&child);
        let inner = content(&mut child);
        // Over everything that reaches to the edge.
        ui.painter().add(self.outline(c, whole));
        inner
    }

    /// Lays out `content` and puts the surface behind it, as large as that needs.
    pub fn show<R>(&self, ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
        let place = ui.painter().add(Shape::Noop);
        let frame = Frame::new().inner_margin(self.margin);
        let shown = frame.show(ui, |ui| match self.kind {
            Kind::Capsule | Kind::Bar => {
                let height = if self.kind == Kind::Capsule { size::CAPSULE } else { 28.0 };
                let row = Layout::left_to_right(Align::Center);
                ui.allocate_ui_with_layout(vec2(ui.available_width(), height), row, |ui| {
                    ui.set_min_height(height);
                    self.announce(ui);
                    content(ui)
                })
                .inner
            }
            _ => {
                let column = UiBuilder::new().layout(Layout::top_down(Align::Min));
                ui.scope_builder(column.ui_stack_info(self.ground(ui, None)), |ui| {
                    self.announce(ui);
                    content(ui)
                })
                .inner
            }
        });
        let (c, rect) = (colors(ui), snapped(ui.ctx(), shown.response.rect));
        ui.painter().set(place, self.shape(c, rect));
        ui.painter().add(self.outline(c, rect));
        shown
    }
}

/// What came of a [`sheet`].
pub struct SheetResponse<R> {
    pub inner: R,
    /// Esc, the button, or a click beside it.
    pub is_closed: bool,
    /// The button that closes it, which takes the focus when nothing in the sheet does.
    pub close: Response,
}

/// A page that needs room, over the dimmed scene, in the place that `rect` says. `content` gets all of the space below the
/// title. Esc in a text field only ends the typing.
pub fn sheet<R>(
    ctx: &Context,
    id: Id,
    title: &str,
    rect: Rect,
    content: impl FnOnce(&mut Ui) -> R,
) -> SheetResponse<R> {
    let c = crate::theme::current(ctx).colors();
    let is_typing = ctx.text_edit_focused();
    let surface = Surface::sheet().margin(0);
    let area = Area::new(id)
        .kind(UiKind::Modal)
        .sense(Sense::hover())
        .order(Order::Foreground)
        .fixed_pos(rect.min)
        .constrain(false);
    let modal = Modal::new(id).area(area).frame(surface.frame(ctx)).backdrop_color(c.scrim);
    let modal = modal.show(ctx, |ui| {
        ui.set_min_size(rect.size());
        ui.set_max_size(rect.size());
        ui.spacing_mut().item_spacing.y = 0.0;
        let close = Frame::new()
            .inner_margin(Margin { left: 20, right: 12, top: 12, bottom: 12 })
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    label(ui, title, Type::Title);
                    let end = Layout::right_to_left(Align::Center);
                    ui.with_layout(end, |ui| icon_button(ui, Icon::X, "Close")).inner
                })
                .inner
            })
            .inner;
        super::hairline(ui);
        let inner = Frame::new().inner_margin(Margin::same(20)).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = space::S;
            ui.set_min_size(ui.available_size());
            content(ui)
        });
        ui.ctx().accesskit_node_builder(ui.unique_id(), |node| {
            node.set_role(Role::Dialog);
            node.set_label(title);
            node.set_bounds(egui::accesskit::Rect {
                x0: rect.left().into(),
                y0: rect.top().into(),
                x1: rect.right().into(),
                y1: rect.bottom().into(),
            });
        });
        (inner.inner, close)
    });
    let is_dismissed = if is_typing { modal.backdrop_response.clicked() } else { modal.should_close() };
    let (inner, close) = modal.inner;
    SheetResponse { inner, is_closed: is_dismissed || close.clicked(), close }
}

/// The first row of a page in the inspector: a way back, what it is, and room at the end. Returns the button that goes back.
pub fn page_header(ui: &mut Ui, title: &str, trailing: impl FnOnce(&mut Ui)) -> Response {
    let row = Layout::left_to_right(Align::Center);
    let shown = ui.allocate_ui_with_layout(vec2(ui.available_width(), size::CAPSULE), row, |ui| {
        ui.set_min_height(size::CAPSULE);
        ui.add_space(space::S);
        let back = icon_button(ui, Icon::ArrowLeft, "Back");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(space::M);
            trailing(ui);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                truncated(ui, title, Type::Title, colors(ui).ink);
            });
        });
        back
    });
    let rect = shown.response.rect;
    ui.painter().hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, colors(ui).line));
    shown.inner
}

/// The header of a section: its name, maybe a count, and buttons at the end.
pub fn section_header<R>(
    ui: &mut Ui,
    title: &str,
    count: Option<&str>,
    trailing: impl FnOnce(&mut Ui) -> R,
) -> R {
    let height = crate::theme::row_height(ui);
    let row = Layout::left_to_right(Align::Center);
    ui.allocate_ui_with_layout(vec2(ui.available_width(), height), row, |ui| {
        ui.set_min_height(height);
        ui.spacing_mut().item_spacing.x = space::S;
        let response = label(ui, title, Type::Heading);
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_role(Role::Heading));
        if let Some(count) = count {
            label(ui, count, Type::Caption);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = space::HAIR;
            trailing(ui)
        })
        .inner
    })
    .inner
}

/// Where files can be dropped. `is_over` while something is held above it.
pub fn drop_target<R>(ui: &mut Ui, size: egui::Vec2, is_over: bool, content: impl FnOnce(&mut Ui) -> R) -> R {
    let c = colors(ui);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let (fill, ink) = if is_over { (c.accent_soft, c.accent) } else { (c.panel_fill(), c.outline) };
    ui.painter().rect_filled(rect, radius::SHEET, fill);
    let stroke = Stroke::new(1.5, ink);
    ui.painter().extend(Shape::dashed_line(
        &rounded(rect.shrink(0.75), radius::SHEET as f32),
        stroke,
        6.0,
        5.0,
    ));
    let inside = rect.shrink(space::XL);
    let known: egui::Vec2 = ui.data(|d| d.get_temp(ui.auto_id_with("drop target"))).unwrap_or(inside.size());
    let top = (inside.center().y - known.y / 2.0).max(inside.top());
    let place = Rect::from_min_max(pos2(inside.left(), top), inside.max);
    let id = ui.auto_id_with("drop target");
    let layout = Layout::top_down(Align::Center);
    let mut child = ui.new_child(UiBuilder::new().max_rect(place).layout(layout));
    let inner = content(&mut child);
    let used = child.min_rect().size();
    if used != known {
        ui.data_mut(|d| d.insert_temp(id, used));
        ui.ctx().request_repaint();
    }
    inner
}

/// The outline of a rectangle with round corners, closed.
fn rounded(rect: Rect, radius: f32) -> Vec<egui::Pos2> {
    use std::f32::consts::FRAC_PI_2;
    let inner = rect.shrink(radius);
    let corners = [inner.right_top(), inner.right_bottom(), inner.left_bottom(), inner.left_top()];
    let mut points: Vec<_> = corners
        .iter()
        .enumerate()
        .flat_map(|(corner, center)| {
            (0..=8).map(move |i| {
                let angle = (corner as f32 - 1.0 + i as f32 / 8.0) * FRAC_PI_2;
                *center + vec2(angle.cos(), angle.sin()) * radius
            })
        })
        .collect();
    points.push(points[0]);
    points
}
