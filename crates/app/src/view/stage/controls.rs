//! Where the camera stands and how it looks: the axes, and buttons for the rest.

use egui::{Id, RectAlign, Ui, Vec2};
use rslicer_render::{Navigation, navigator};
use rslicer_ui::theme::{Type, colors, reduced_motion, size, space};
use rslicer_ui::{Button, Icon, MenuItem, Surface, icon_toggle, label_color};

use crate::state::command::Command;
use crate::state::menus::Entry;
use crate::state::stage::Place;
use crate::view::{Layout, Shell, menus, tip};

const FRAME: &str = "Frame";
const VIEWS: &str = "Views";
/// Around what is in the row.
const MARGIN: f32 = space::S;

impl Shell {
    /// How wide the buttons are in a row, with words.
    pub(in crate::view) fn controls_width(ui: &Ui) -> f32 {
        let words = [frame_button(), views_button()].map(|button| button.natural_width(ui));
        (words.iter().sum::<f32>() + 2.0 * size::PRIMARY + 2.0 * MARGIN).ceil()
    }

    /// The axes and the buttons below them, which are one group.
    pub(super) fn view_controls(&mut self, ui: &mut Ui, layout: &Layout) {
        self.axes(ui, layout);
        let is_upright = layout.has_upright_controls;
        let surface = if is_upright {
            Surface::panel().margin(MARGIN as i8)
        } else {
            Surface::capsule().margin(egui::Margin::symmetric(MARGIN as i8, 0))
        };
        layout.view_controls().show(ui, Id::unique("view controls"), surface.named("View controls"), |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            for command in [Command::Frame, Command::Section, Command::Orthographic] {
                let name = tip(ui, &self.workspace, command);
                let is_clicked = if command == Command::Frame && !is_upright {
                    ui.add(frame_button()).on_hover_text(name).clicked()
                } else {
                    let icon = match command {
                        Command::Orthographic => Icon::Perspective,
                        Command::Section => Icon::Section,
                        command => command.icon(),
                    };
                    let is_on = (command != Command::Frame).then(|| self.workspace.is_on(command));
                    icon_toggle(ui, icon, &name, is_on, size::PRIMARY).clicked()
                };
                if is_clicked {
                    self.workspace.run(command);
                }
            }
            let button = if is_upright {
                icon_toggle(ui, Icon::Axes, VIEWS, None, size::PRIMARY)
            } else {
                ui.add(views_button())
            };
            let align = if is_upright { RectAlign::RIGHT_END } else { RectAlign::TOP_START };
            rslicer_ui::menu(&button).align(align).gap(space::L).show(|ui| {
                use Command::*;
                label_color(ui, "View from", Type::Small, colors(ui).ink_2);
                ui.add_space(space::XS);
                let views = [ViewDefault, ViewTop, ViewBottom, ViewFront, ViewBack, ViewLeft, ViewRight];
                for view in views {
                    let keys = self.workspace.shortcuts.keys(view).to_owned();
                    if MenuItem::new(from(view)).shortcut(&keys).show(ui).clicked() {
                        self.workspace.run(view);
                        ui.close();
                    }
                }
                let rest = vec![Entry::Line, Entry::Command(Overhangs)];
                menus::entries(ui, &mut self.workspace, &rest);
            });
        });
    }

    /// Tells that steep places are pointed out, and what counts as steep.
    pub(super) fn overhang_pill(&mut self, ui: &mut Ui, layout: &Layout) {
        let w = &self.workspace;
        if !w.is_on(Command::Overhangs) || w.stage().place() != Place::Prepare {
            return;
        }
        let degrees = 90.0 - w.support_threshold();
        // Below a job, if there is one.
        let mut slot = layout.job();
        if w.job_on_show().is_some() || w.shows_old_toolpaths() {
            slot.at.y += size::PRIMARY + space::GAP;
        }
        let margin = egui::Margin { left: 12, right: 6, top: 2, bottom: 2 };
        slot.show(ui, Id::unique("overhangs"), Surface::bar().margin(margin), |ui| {
            rslicer_ui::label(ui, &format!("Overhangs over {degrees:.0}°"), Type::Small);
            if ui.add(Button::quiet("Turn off").compact()).clicked() {
                self.workspace.run(Command::Overhangs);
            }
        });
    }

    /// Drawn on the scene. A click on an axis looks along it, a drag turns the view.
    fn axes(&mut self, ui: &mut Ui, layout: &Layout) {
        let Some((center, radius)) = layout.navigator() else { return };
        let style = Self::style(ui);
        let view = &mut self.viewport.view;
        match navigator(ui, Id::unique("navigator"), center, radius, &view.camera, &style) {
            Some(Navigation::Look(to)) => {
                let mut camera = view.camera;
                camera.look(to);
                view.motion.fly(&mut view.camera, camera, !reduced_motion(ui.ctx()));
            }
            Some(Navigation::Orbit(by)) => {
                view.motion.cancel();
                view.camera.orbit(by);
            }
            None => {}
        }
    }
}

fn frame_button() -> Button<'static> {
    Button::quiet(FRAME).icon(Icon::Maximize).height(size::PRIMARY)
}

fn views_button() -> Button<'static> {
    Button::quiet(VIEWS).trailing(Icon::ChevronDown).height(size::PRIMARY)
}

/// Where a command looks from, below a heading that says what it is about.
fn from(view: Command) -> &'static str {
    match view {
        Command::ViewTop => "Top",
        Command::ViewBottom => "Bottom",
        Command::ViewFront => "Front",
        Command::ViewBack => "Back",
        Command::ViewLeft => "Left",
        Command::ViewRight => "Right",
        _ => "Corner",
    }
}
