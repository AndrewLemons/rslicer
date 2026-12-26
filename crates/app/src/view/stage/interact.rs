//! What the hand does in the scene: moving the camera, picking, dragging objects and handles, and typing numbers for them.

use egui::{Event, Id, Key, Modifiers, MouseWheelSource, PointerButton, Pos2, Rect, Ui};
use glam::{DAffine3, DVec3, Vec2, Vec3};
use rslicer_render::{Axis, Gizmo, GizmoDrag, GizmoMode, GizmoStyle, Typed};
use rslicer_ui::theme::{Type, colors, reduced_motion};

use super::{Drag as Dragging, Pick, pick, region_id};
use crate::state::command::Command;
use crate::state::navigation::{Button, CameraAction, Held, Input};
use crate::state::pointing::{Click, Drag, Press};
use crate::state::workspace::Tool;
use crate::view::{Shell, menus};

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];

impl Shell {
    /// Moves the camera the way the user is used to. `is_free` tells whether a drag with the left button means nothing else.
    /// Returns whether it moved.
    pub(super) fn navigate(
        &mut self,
        ui: &Ui,
        response: &egui::Response,
        is_free: bool,
        keeps_still: bool,
    ) -> bool {
        let mouse = self.workspace.prefs.mouse;
        let held = ui.input(|i| Held {
            shift: i.modifiers.shift,
            command: i.modifiers.command,
            alt: i.modifiers.alt,
        });
        let mut inputs = Vec::new();
        for (button, pointer) in [
            (Button::Left, PointerButton::Primary),
            (Button::Middle, PointerButton::Middle),
            (Button::Right, PointerButton::Secondary),
        ] {
            if response.dragged_by(pointer) {
                inputs.push(Input::Drag { button, by: response.drag_delta().into(), is_free });
            }
        }
        if response.hovered() && !keeps_still {
            inputs.push(scrolled(ui));
            inputs.push(Input::Twist(ui.input(|i| i.rotation_delta())));
        }
        let size = Vec2::new(response.rect.width(), response.rect.height());
        let view = &mut self.viewport.view;
        let mut has_moved = false;
        for action in inputs.into_iter().filter_map(|input| mouse.camera(input, held)) {
            has_moved = true;
            view.motion.cancel();
            match action {
                CameraAction::Orbit(by) => view.camera.orbit(by.into()),
                CameraAction::Pan(by) => {
                    view.let_go();
                    view.camera.pan(by.into(), size.y);
                }
                CameraAction::Zoom { factor, at_pointer } => {
                    view.let_go();
                    let pointer = response.hover_pos().filter(|_| at_pointer);
                    let at = pointer.unwrap_or(response.rect.center()) - response.rect.min;
                    view.camera.zoom(factor, Vec2::new(at.x, at.y), size);
                }
            }
        }
        has_moved
    }

    /// What is under a place on the screen.
    pub(super) fn pick(&self, at: Pos2) -> Option<Pick> {
        let ray = self.viewport.view.ray(self.viewport.rect, at);
        pick(&self.workspace, &ray, self.viewport.cut)
    }

    pub(super) fn project(&self, at: Vec3) -> Option<Pos2> {
        self.viewport.on_screen(at)
    }

    /// Clicks and drags in the scene. What they mean is for the workspace to say.
    pub(super) fn point(&mut self, ui: &mut Ui, response: &egui::Response) {
        let Some(pointer) = ui.input(|i| i.pointer.interact_pos()) else { return };
        if self.slide(ui, response) {
            return;
        }
        let is_secondary = response.clicked_by(PointerButton::Secondary);
        let press =
            ui.input(|i| Press { is_secondary, shift: i.modifiers.shift, command: i.modifiers.command });
        self.viewport.box_area = None;
        if response.drag_started_by(PointerButton::Primary) {
            let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(pointer);
            let hit = self.pick(origin);
            match self.workspace.drag_means(hit.as_ref().map(|hit| hit.copy), press) {
                Drag::Box => self.viewport.box_from = Some(origin),
                Drag::Move(copy, extends) => {
                    if !self.workspace.selection.copies.contains(&copy) {
                        self.workspace.select([copy], extends);
                    }
                    self.viewport.view.motion.cancel();
                    self.begin_drag(hit.map(|hit| hit.at));
                }
                Drag::Nothing => {}
            }
        }
        self.drag_object(ui, response, pointer);
        if let Some(start) = self.viewport.box_from {
            let area = Rect::from_two_pos(start, pointer);
            self.viewport.box_area = Some(area);
            if response.drag_stopped() || !ui.input(|i| i.pointer.primary_down()) {
                (self.viewport.box_from, self.viewport.box_area) = (None, None);
                let view = &self.viewport;
                let on_screen = |at: Vec3| view.on_screen(at).map(|p| Vec2::new(p.x, p.y));
                let corners = [area.min, area.max].map(|p| Vec2::new(p.x, p.y));
                self.workspace.select_in(corners, press.command, on_screen);
            }
        }
        if response.clicked_by(PointerButton::Primary) || is_secondary {
            self.click(ui, pointer, press);
        }
        if response.double_clicked() && !self.workspace.selection.is_empty() {
            let part = self.pick(pointer).map(|hit| hit.part);
            if !part.is_some_and(|part| self.workspace.edit_lettering(part)) {
                self.workspace.run(Command::Frame);
            }
        }
    }

    /// Moves the object that the pointer took hold of over the plate.
    fn drag_object(&mut self, ui: &Ui, response: &egui::Response, pointer: Pos2) {
        let Some((drag, grip)) = self.viewport.drag.as_ref().and_then(|drag| Some((drag, drag.grip?))) else {
            return;
        };
        if response.dragged_by(PointerButton::Primary)
            && let Some(to) = self.viewport.view.ray(self.viewport.rect, pointer).plane(grip, Vec3::Z)
        {
            let by = (to - grip) * Vec3::new(1.0, 1.0, 0.0);
            let (from, center, tag) = (drag.from.clone(), drag.center, drag.tag);
            self.workspace.drag(&from, center, GizmoDrag::Translate(by), tag);
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        if response.drag_stopped() {
            self.viewport.drag = None;
            self.workspace.drop_selection();
        }
    }

    fn click(&mut self, ui: &Ui, pointer: Pos2, press: Press) {
        let hit = self.pick(pointer);
        let on = hit.as_ref().map(|hit| hit.copy);
        let mut click = self.workspace.click_means(on, press);
        if click == Click::Ear && !self.ear_click(pointer) {
            // There is no place for an ear there.
            click = self.workspace.selecting(on, press);
        }
        match click {
            Click::Select(copy, extends) => self.workspace.select([copy], extends),
            Click::Deselect => {
                let at = self.viewport.plate_point(pointer);
                self.workspace.click_plate(at);
            }
            Click::Rest => {
                if self.rest_click(hit.as_ref(), pointer) {
                    self.workspace.put_tool_away();
                }
            }
            Click::Measure => self.measure_click(&ui.ctx().clone(), hit.as_ref(), pointer),
            Click::Pin => self.pin_click(pointer),
            Click::Ear | Click::Nothing => {}
        }
    }

    fn begin_drag(&mut self, grip: Option<Vec3>) {
        self.viewport.drags += 1;
        self.viewport.drag = Some(Dragging {
            from: self.workspace.grab(),
            center: self.workspace.selection_bounds().center(),
            grip,
            tag: Id::unique(("drag", self.viewport.drags)).value(),
        });
    }

    pub(super) fn style(ui: &Ui) -> GizmoStyle {
        let c = colors(ui);
        GizmoStyle {
            axes: c.axes,
            ink: c.ink,
            plate: c.raised,
            highlight: c.accent,
            font: Type::ValueSmall.font(),
        }
    }

    pub(super) fn gizmo(&mut self, ui: &mut Ui, rect: Rect) {
        let mode = match self.workspace.tool {
            Tool::Move => GizmoMode::Move,
            Tool::Rotate => GizmoMode::Rotate,
            Tool::Scale => GizmoMode::Scale,
            _ => return,
        };
        let bounds = self.workspace.selection_bounds();
        if bounds.is_empty() {
            return;
        }
        let style = Self::style(ui);
        let camera = self.viewport.view.camera;
        let typing = self.workspace.typing().cloned();
        let typed = typing.as_ref().map(|typing| Typed { axis: AXES[typing.axis()], text: typing.text() });
        let gizmo = Gizmo {
            mode,
            center: bounds.center(),
            half_size: bounds.size() / 2.0,
            camera: &camera,
            style: &style,
            typed,
            is_even: self.workspace.keeps_proportions(),
        };
        let response = gizmo.show(ui, Id::unique("gizmo"), rect);
        if let Some(axis) = response.hot.and_then(|hot| AXES.iter().position(|axis| *axis == hot)) {
            self.viewport.last_axis = axis;
        }
        if response.started {
            self.workspace.forget_numbers();
            self.begin_drag(None);
        }
        if let (Some(change), Some(drag)) = (response.drag, &self.viewport.drag) {
            let (from, center, tag) = (drag.from.clone(), drag.center, drag.tag);
            self.workspace.drag(&from, center, change, tag);
        }
        if response.finished {
            self.viewport.drag = None;
            self.workspace.drop_selection();
        }
    }

    /// Whether the keyboard belongs to the scene, and not to a control.
    fn has_keys(ui: &Ui) -> bool {
        ui.memory(|m| m.focused().is_none_or(|id| id == region_id()))
    }

    /// Takes the keys of a number that is typed while a handle is in use, before they mean something else.
    pub(in crate::view) fn type_numbers(&mut self, ui: &Ui) {
        if !Self::has_keys(ui) || egui::Popup::is_any_open(ui.ctx()) {
            self.workspace.forget_numbers();
            return;
        }
        let axis = self.viewport.last_axis;
        let events = ui.input(|i| i.events.clone());
        let mut taken = Vec::new();
        for (index, event) in events.iter().enumerate() {
            let is_taken = match event {
                Event::Text(text) => self.workspace.type_number(text, axis),
                Event::Key { key, pressed: true, modifiers, .. } if self.workspace.typing().is_some() => {
                    match key {
                        Key::Tab => self.workspace.next_number(if modifiers.shift { -1 } else { 1 }),
                        Key::Enter => self.workspace.take_numbers(),
                        Key::Backspace | Key::Delete => self.workspace.erase_number(),
                        _ => {}
                    }
                    matches!(key, Key::Tab | Key::Enter | Key::Backspace | Key::Delete)
                }
                _ => false,
            };
            if is_taken {
                taken.push(index);
            }
        }
        if !taken.is_empty() {
            ui.input_mut(|i| {
                let mut index = 0;
                i.events.retain(|_| {
                    index += 1;
                    !taken.contains(&(index - 1))
                });
            });
        }
        if self.workspace.typing().is_some() {
            // Tab goes to the next axis, not to the next control.
            let filter = egui::EventFilter { tab: true, ..Default::default() };
            ui.memory_mut(|m| {
                m.request_focus(region_id());
                m.set_focus_lock_filter(region_id(), filter);
            });
        }
    }

    pub(super) fn arrow_keys(&mut self, ui: &Ui, toolpaths: bool) {
        if !Self::has_keys(ui) {
            return;
        }
        let (mut x, mut y, shift) = ui.input(|i| {
            let axis = |plus, minus| i.num_presses(plus) as i32 - i.num_presses(minus) as i32;
            let (x, y) = (axis(Key::ArrowRight, Key::ArrowLeft), axis(Key::ArrowUp, Key::ArrowDown));
            (x, y, i.modifiers.shift)
        });
        if (x, y) == (0, 0) {
            return;
        }
        if !toolpaths {
            let step = if shift { 1.0 } else { 10.0 };
            self.workspace.transform_selection("Nudge", Some(0x4E_55), false, |placed| {
                DAffine3::from_translation(DVec3::new(f64::from(x), f64::from(y), 0.0) * step)
                    * placed.transform
            });
            return;
        }
        if shift {
            (x, y) = (x * 10, y * 10);
        }
        if y != 0 {
            self.workspace.step_layers(y);
        } else {
            self.workspace.step_moves(x);
        }
    }

    /// The menu of what is selected, or of the plate.
    pub(super) fn context_menu(&mut self, response: &egui::Response) {
        rslicer_ui::context_menu(response).show(|ui| {
            let w = &mut self.workspace;
            let entries = if w.selection.is_empty() { w.scene_menu() } else { w.object_menu() };
            menus::entries(ui, w, &entries);
        });
    }
}

/// What the wheel or two fingers did. Without motion, everything stops with the hand.
fn scrolled(ui: &Ui) -> Input {
    let is_still = reduced_motion(ui.ctx());
    // egui makes something else of a scroll while keys are held, which here mean what the scheme says.
    let (mut by_hand, mut pinch, mut source) = (egui::Vec2::ZERO, 1.0, None);
    ui.input(|i| {
        for event in &i.events {
            match event {
                Event::Zoom(factor) => pinch *= factor,
                Event::MouseWheel { unit, delta, source: from, .. } => {
                    let is_point = *unit == egui::MouseWheelUnit::Point;
                    let is_wheel = match from {
                        MouseWheelSource::Unknown => !is_point,
                        from => *from == MouseWheelSource::Wheel,
                    };
                    source = Some(!is_wheel);
                    if *from != MouseWheelSource::Momentum || !is_still {
                        by_hand += *delta * if is_point { 1.0 } else { LINE };
                    }
                }
                _ => {}
            }
        }
    });
    // The wheel is smoothed, which goes on after its last event.
    let memory = Id::unique("trackpad");
    if let Some(is_trackpad) = source {
        ui.data_mut(|d| d.insert_temp(memory, is_trackpad));
    }
    if source.or_else(|| ui.data(|d| d.get_temp(memory))).unwrap_or(false) {
        return if pinch == 1.0 { Input::Swipe(by_hand.into()) } else { Input::Pinch(pinch) };
    }
    let (smooth, zoom) = ui.input(|i| (i.smooth_scroll_delta(), i.zoom_delta()));
    let by = if is_still { by_hand } else { smooth };
    match zoom {
        1.0 => Input::Wheel(by.x + by.y),
        _ if is_still && pinch == 1.0 => Input::Wheel(by_hand.y),
        _ => Input::Pinch(zoom),
    }
}

/// Points for a notch of the wheel, as egui has it.
const LINE: f32 = 40.0;

/// Whether Shift is held, which selects with a box instead of turning the view.
pub(super) fn is_boxing(ui: &Ui) -> bool {
    ui.input(|i| i.modifiers.matches_logically(Modifiers::SHIFT))
}
