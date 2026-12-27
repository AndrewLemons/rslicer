//! Where the camera stands and how it looks: the axes, and buttons for the rest.

use egui::{Id, RectAlign, Ui, Vec2};
use rslicer_render::{Navigation, View, navigator};
use rslicer_ui::theme::{Type, reduced_motion, size, space};
use rslicer_ui::{
    Button, Icon, MenuItem, NumberField, Segment, Segments, Surface, icon_button, icon_toggle, menu_divider,
    menu_heading, slider,
};

use super::strip::NUMBER;
use crate::state::command::Command;
use crate::state::section::Section;
use crate::state::stage::Lasting;
use crate::view::shell::Controls;
use crate::view::{Layout, Shell, tip};

const FRAME: &str = "Frame";
const OFF: &str = "Turn off";
const VIEWS: &str = "Views";
/// From where the camera can look.
const SIDES: [(Command, View, &str); 7] = [
    (Command::ViewDefault, View::Default, "Corner"),
    (Command::ViewTop, View::Top, "Top"),
    (Command::ViewBottom, View::Bottom, "Bottom"),
    (Command::ViewFront, View::Front, "Front"),
    (Command::ViewBack, View::Back, "Back"),
    (Command::ViewLeft, View::Left, "Left"),
    (Command::ViewRight, View::Right, "Right"),
];
/// Around what is in the row.
const MARGIN: f32 = space::S;

impl Shell {
    /// How wide the buttons are in a row, all of them and only those with words.
    pub(in crate::view) fn controls_width(ui: &Ui) -> [f32; 2] {
        let words = [frame_button(), views_button()].map(|button| button.natural_width(ui));
        let named = words.iter().sum::<f32>() + 2.0 * MARGIN;
        [named + 2.0 * size::PRIMARY, named].map(f32::ceil)
    }

    /// The axes and the buttons below them, which are one group.
    pub(super) fn view_controls(&mut self, ui: &mut Ui, layout: &Layout) {
        self.axes(ui, layout);
        let is_upright = layout.controls == Controls::Upright;
        let surface = if is_upright {
            Surface::panel().margin(MARGIN as i8)
        } else {
            Surface::capsule().margin(egui::Margin::symmetric(MARGIN as i8, 0))
        };
        layout.view_controls().show(ui, Id::unique("view controls"), surface.named("View controls"), |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let all = [Command::Frame, Command::Section, Command::Orthographic];
            for command in if layout.controls == Controls::Named { &all[..1] } else { &all[..] } {
                let command = *command;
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
                menu_heading(ui, "View from");
                let camera = self.viewport.view.motion.goal(&self.viewport.view.camera);
                for (command, view, name) in SIDES {
                    let keys = self.workspace.shortcuts.keys(command).to_owned();
                    let item = MenuItem::new(name).shortcut(&keys).checked(camera.is_at(view));
                    if item.show(ui).clicked() {
                        self.workspace.run(command);
                        ui.close();
                    }
                }
                menu_divider(ui);
                let switches = [Overhangs, Section, Orthographic];
                for switch in if layout.controls == Controls::Named { &switches[..] } else { &switches[..1] }
                {
                    let keys = self.workspace.shortcuts.keys(*switch).to_owned();
                    let title = self.workspace.title_of(*switch);
                    let item = MenuItem::new(&title).shortcut(&keys);
                    if item.checked(self.workspace.is_on(*switch)).show(ui).clicked() {
                        self.workspace.run(*switch);
                        ui.close();
                    }
                }
            });
        });
    }

    /// What changes how the scene looks until it is turned off, one below the other under the places.
    pub(super) fn lasting_pills(&mut self, ui: &mut Ui, layout: &Layout) {
        for (index, lasting) in self.workspace.lasting().into_iter().enumerate() {
            let margin = egui::Margin { left: 12, right: 6, top: 2, bottom: 2 };
            let (name, id) = match lasting {
                Lasting::Section(_) => ("Section", "section"),
                Lasting::Overhangs => ("Overhangs", "overhangs"),
            };
            let slot = layout.pill(index);
            let room = slot.within.span();
            slot.show(ui, Id::unique(id), Surface::bar().named(name).margin(margin), |ui| {
                ui.spacing_mut().item_spacing.x = space::S;
                match lasting {
                    Lasting::Section(section) => self.section_pill(ui, section, room),
                    Lasting::Overhangs => {
                        let degrees = self.workspace.support_threshold();
                        rslicer_ui::label(ui, &format!("Overhangs under {degrees:.0}°"), Type::Small)
                            .on_hover_text("As steep as supports begin, by the settings for supports");
                        if ui.add(Button::quiet(OFF).compact()).clicked() {
                            self.workspace.run(Command::Overhangs);
                        }
                    }
                }
            });
        }
    }

    /// Where the section view cuts, while other tools are used.
    fn section_pill(&mut self, ui: &mut Ui, section: Section, room: f32) {
        const AXES: [&str; 3] = ["X", "Y", "Z"];
        /// With less room than this there is no slider: the number can be dragged too. With still less, there is no name, and
        /// then only signs.
        const SLIDER: f32 = 480.0;
        const NAME: f32 = 330.0;
        const WORDS: f32 = 290.0;
        let [low, high] = self.workspace.section_span(section.axis);
        let mut mm = low + (high - low) * f64::from(section.at);
        let mut now = section;
        if room >= NAME {
            rslicer_ui::label(ui, "Section", Type::Small);
        }
        let segments = AXES.map(Segment::new);
        let chosen = Segments::new(Id::unique("section axis"), "Direction of the cut", &segments)
            .height(size::TARGET)
            .show(ui, Some(section.axis));
        let mut has_moved = false;
        if room >= SLIDER {
            has_moved |= slider(ui, "Position of the section", &mut mm, low..=high, 140.0).changed();
        }
        let field = NumberField::new("Position", &mut mm).unit("mm").range(low, high).decimals(1);
        has_moved |= field.width(NUMBER).show(ui, Id::unique("section at")).changed();
        if has_moved {
            now.at = ((mm - low) / (high - low).max(1e-3)) as f32;
        }
        if room >= WORDS && icon_button(ui, Icon::FlipHorizontal, "Show the other side").clicked() {
            now.flipped = !now.flipped;
        }
        now.axis = chosen.unwrap_or(now.axis);
        if now != section {
            self.workspace.cut_away(Some(now));
        }
        let is_off = match room >= WORDS {
            true => ui.add(Button::quiet(OFF).compact()),
            false => icon_button(ui, Icon::X, OFF),
        };
        if is_off.clicked() {
            self.workspace.cut_away(None);
        }
    }

    /// Drawn on the scene. A click on an axis looks along it, a drag turns the view.
    fn axes(&mut self, ui: &mut Ui, layout: &Layout) {
        let Some((center, radius)) = layout.navigator() else { return };
        let style = Self::style(ui);
        let view = &mut self.viewport.view;
        match navigator(ui, Id::unique("navigator"), center, radius, &view.camera, &style) {
            Some(Navigation::Look(to)) => {
                view.look(to, !reduced_motion(ui.ctx()));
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
