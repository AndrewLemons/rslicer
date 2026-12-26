//! Where the camera stands and how it looks: the axes, and buttons for the rest.

use egui::{Align, Id, Popup, RectAlign, Ui, Vec2};
use rslicer_render::{Navigation, navigator};
use rslicer_ui::theme::{reduced_motion, size, space};
use rslicer_ui::{Icon, MenuItem, Surface, icon_toggle};

use crate::state::command::Command;
use crate::state::menus::Entry;
use crate::view::{Layout, Shell, menus, tip};

impl Shell {
    pub(super) fn view_controls(&mut self, ui: &mut Ui, layout: &Layout) {
        self.axes(ui, layout);
        let is_upright = layout.has_upright_controls;
        let surface = Surface::panel().margin(space::S as i8);
        layout.view_controls().show(ui, Id::unique("view controls"), surface, |ui| {
            let direction = if is_upright {
                egui::Layout::top_down(Align::Min)
            } else {
                egui::Layout::left_to_right(Align::Min)
            };
            ui.with_layout(direction, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                for command in [Command::Frame, Command::Section, Command::Orthographic] {
                    let icon =
                        if command == Command::Orthographic { Icon::Perspective } else { command.icon() };
                    let name = tip(ui, &self.workspace, command);
                    let is_on = self.workspace.is_on(command);
                    if icon_toggle(ui, icon, &name, is_on, size::PRIMARY).clicked() {
                        self.workspace.run(command);
                    }
                }
                let button = icon_toggle(ui, Icon::Eye, "Views", false, size::PRIMARY);
                Popup::menu(&button).align(RectAlign::TOP_START).gap(space::L).show(|ui| {
                    use Command::*;
                    let views = [ViewDefault, ViewTop, ViewBottom, ViewFront, ViewBack, ViewLeft, ViewRight];
                    for view in views {
                        let keys = self.workspace.shortcuts.keys(view).to_owned();
                        if MenuItem::new(view.title()).shortcut(&keys).show(ui).clicked() {
                            self.workspace.run(view);
                            ui.close();
                        }
                    }
                    let rest = vec![Entry::Line, Entry::Command(Overhangs)];
                    menus::entries(ui, &mut self.workspace, &rest);
                });
            });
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
