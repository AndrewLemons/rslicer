//! Writing on models, and putting drawings on them.

use egui::{Align, Id, Layout, PointerButton, Pos2, Ui};
use glam::{DAffine3, DVec3};
use rslicer_emboss::{Horizontal, Ignored};
use rslicer_model::PartKind;
use rslicer_ui::theme::{Type, colors};
use rslicer_ui::{
    Button, Icon, Section, Select, SelectItem, hairline, icon_button, label, label_color, notice, segmented,
    switch, text_area, text_field,
};

use super::paint::number;
use crate::state::command::Command;
use crate::state::workspace::{Motif, Tool};
use crate::view::{Shell, Slot, fitted};

pub(super) const WIDTH: f32 = 268.0;

/// What the tool keeps between frames.
#[derive(Default)]
pub(super) struct LetterView {
    /// Where the text was when a drag began, and how far from its middle it was taken.
    slide: Option<(DAffine3, egui::Vec2)>,
    /// The name of the style being saved.
    naming: Option<String>,
}

fn row<R>(ui: &mut Ui, name: &str, control: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        label(ui, name, Type::Body);
        ui.with_layout(Layout::right_to_left(Align::Center), control).inner
    })
    .inner
}

/// What of a drawing is not in the shape.
fn left_out(ignored: &[Ignored]) -> String {
    let words = ignored.iter().map(|what| match what {
        Ignored::Text => "text (convert it to paths first)",
        Ignored::Image => "pictures",
        Ignored::Gradient => "gradients",
        Ignored::Pattern => "patterns",
        Ignored::Transparency => "transparency",
        Ignored::Mask => "masks",
        Ignored::Filter => "effects",
    });
    format!("Not in the shape: {}.", words.collect::<Vec<_>>().join(", "))
}

impl Shell {
    fn world_ray(&self, at: Pos2) -> (DVec3, DVec3) {
        let ray = self.viewport.view.ray(self.viewport.rect, at);
        (ray.origin.as_dvec3(), ray.direction.as_dvec3())
    }

    /// The line of sight to the middle of what is selected.
    pub(in crate::view) fn sight(&self) -> Option<(DVec3, DVec3)> {
        if self.workspace.selection.is_empty() {
            return None;
        }
        Some(self.world_ray(self.project(self.workspace.selection_bounds().center())?))
    }

    /// Dragging a text along the surface. Returns true if that is what the pointer does.
    pub(super) fn slide(&mut self, ui: &Ui, response: &egui::Response) -> bool {
        let Some(work) = self.workspace.lettering.as_ref().filter(|_| self.workspace.tool == Tool::Emboss)
        else {
            self.viewport.letters.slide = None;
            return false;
        };
        let (placement, part) = (work.recipe.placement, work.part);
        if response.drag_started_by(PointerButton::Primary)
            && work.has_surface()
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
            && let Some(hit) = self.pick(origin).filter(|hit| Some(hit.part) == part)
            && let Some((_, copy)) = self.workspace.document().instance(hit.copy)
            && let Some(middle) =
                self.project(self.workspace.placement(copy).transform_point3(placement.translation).as_vec3())
        {
            self.viewport.letters.slide = Some((placement, middle - origin));
        }
        let Some((from, offset)) = self.viewport.letters.slide else { return false };
        if response.dragged_by(PointerButton::Primary)
            && let Some(pointer) = ui.input(|i| i.pointer.interact_pos())
        {
            let ray = self.world_ray(pointer + offset);
            self.workspace.slide_lettering(&from, ray);
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        if response.drag_stopped() || !ui.input(|i| i.pointer.primary_down()) {
            self.viewport.letters.slide = None;
            self.workspace.seal();
        }
        true
    }

    pub(super) fn lettering_panel(&mut self, ui: &mut Ui, slot: Slot) {
        let Some(work) = &self.workspace.lettering else { return };
        let before = work.recipe.clone();
        let mut recipe = before.clone();
        let (families, faces) = (work.families.clone(), work.faces.clone());
        let (family, face) = work.face();
        let (trouble, stand_in, on_model) = (work.trouble.clone(), work.stand_in.clone(), work.has_surface());
        let size = work.size(self.workspace.document());
        let mut angle = self.workspace.lettering_angle();
        let old_angle = angle;
        let (mut new_family, mut new_face, mut new_width, mut is_done) = (None, None, None, false);
        fitted(ui, Id::unique("lettering"), slot, WIDTH, |ui| {
            let c = colors(ui);
            let inner = ui.available_width();
            let title = if matches!(recipe.motif, Motif::Text(_)) { "Text" } else { "Drawing" };
            label(ui, title, Type::Strong);
            match &mut recipe.motif {
                Motif::Text(source) => {
                    let id = Id::unique("lettering-text");
                    let field = text_area(ui, id, "Text to write", &mut source.text, "Type here", inner, 2);
                    if work_is_new(ui, self.workspace.lettering.as_ref().is_some_and(|w| w.is_new())) {
                        field.request_focus();
                    }
                    if field.lost_focus() {
                        self.workspace.seal();
                    }
                    self.styles(ui, source, &mut recipe.how, inner);
                    let items: Vec<_> = families.iter().map(|name| SelectItem::new(name)).collect();
                    let chosen = family.as_ref().and_then(|family| families.iter().position(|f| f == family));
                    let hint = if families.is_empty() { "Looking for fonts…" } else { "Choose…" };
                    let select = Select::new("Font", Id::unique("lettering-font")).width(inner);
                    if let (_, Some(i)) = select.placeholder(hint).show(ui, &items, chosen) {
                        new_family = Some(families[i].clone());
                    }
                    if faces.len() > 1 {
                        let items: Vec<_> = faces.iter().map(|face| SelectItem::new(&face.style)).collect();
                        let select = Select::new("Font style", Id::unique("lettering-face")).width(inner);
                        if let (_, Some(i)) = select.show(ui, &items, face) {
                            new_face = Some(faces[i].clone());
                        }
                    }
                    number(ui, "Size", &mut source.style.size, "mm", (1.0, 1000.0));
                }
                Motif::Drawing(sketch) => {
                    label_color(ui, &sketch.name, Type::Small, c.ink_2);
                    if !sketch.ignored().is_empty() {
                        let text = left_out(sketch.ignored());
                        notice(ui, Icon::Info, c.ink_2, c.sunken, &text, |_| {});
                    }
                    if let Some(size) = size {
                        let mut width = size.x;
                        if number(ui, "Width", &mut width, "mm", (0.1, 2000.0)) && size.x > 0.0 {
                            new_width = Some(width / size.x);
                        }
                    }
                }
            }
            if on_model {
                let kinds =
                    [(PartKind::Solid, "Raise"), (PartKind::Negative, "Cut"), (PartKind::Modifier, "Mark")];
                segmented(ui, &mut recipe.kind, &kinds, true);
                if recipe.kind == PartKind::Modifier {
                    label_color(ui, "A region with settings or a filament of its own.", Type::Small, c.ink_2);
                }
            }
            number(ui, "Depth", &mut recipe.how.depth, "mm", (0.01, 100.0));
            if on_model {
                row(ui, "Follow the surface", |ui| {
                    switch(ui, &mut recipe.how.on_surface, "Follow the surface");
                });
            }
            let is_many =
                matches!(&recipe.motif, Motif::Text(source) if source.text.trim().chars().count() > 1);
            if on_model && is_many {
                row(ui, "Turn each letter", |ui| switch(ui, &mut recipe.how.per_glyph, "Turn each letter"))
                    .on_hover_text(
                        "Each letter faces away from the surface where it is, for writing around curves",
                    );
            }
            Section::new("More", Id::unique("lettering-more")).default_open(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                if let Motif::Text(source) = &mut recipe.motif {
                    let sides = [
                        (Horizontal::Left, "Left"),
                        (Horizontal::Center, "Middle"),
                        (Horizontal::Right, "Right"),
                    ];
                    segmented(ui, &mut source.style.horizontal, &sides, true);
                    let style = &mut source.style;
                    // Fonts have their own units. What is meant is a share of the size.
                    let units = self.workspace.lettering.as_ref().map_or(1000.0, |work| work.units());
                    for (name, gap) in
                        [("Letter spacing", &mut style.char_gap), ("Line spacing", &mut style.line_gap)]
                    {
                        let mut percent = f64::from(*gap) / units * 100.0;
                        if number(ui, name, &mut percent, "%", (-100.0, 500.0)) {
                            *gap = (percent / 100.0 * units).round() as i32;
                        }
                    }
                    let mut thicker = style.boldness / units;
                    if number(ui, "Thicken", &mut thicker, "mm", (-5.0, 5.0)) {
                        style.boldness = thicker * units;
                    }
                    let mut slant = style.skew.atan().to_degrees();
                    if number(ui, "Slant", &mut slant, "°", (-60.0, 60.0)) {
                        style.skew = slant.to_radians().tan();
                    }
                }
                number(ui, "Angle", &mut angle, "°", (-180.0, 180.0));
                if on_model && !recipe.how.on_surface {
                    number(ui, "Lift", &mut recipe.how.distance, "mm", (-100.0, 100.0));
                }
            });
            if let Some(name) = &stand_in {
                let text = format!("The font of this text is not on this computer. Changes use {name}.");
                notice(ui, Icon::TriangleAlert, c.changed, c.changed_soft, &text, |_| {});
            }
            if let Some(trouble) = &trouble {
                notice(ui, Icon::TriangleAlert, c.changed, c.changed_soft, trouble, |_| {});
            }
            hairline(ui);
            ui.horizontal(|ui| {
                if on_model {
                    label_color(ui, "Drag it along the surface.", Type::Small, c.ink_2);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    is_done = ui.add(Button::primary("Done").compact()).clicked();
                });
            });
        });
        if recipe.is_unlike(&before) {
            self.workspace.change_lettering(|old| *old = recipe);
        }
        if angle != old_angle {
            self.workspace.turn_lettering(angle);
        }
        if let Some(by) = new_width {
            self.workspace.change_lettering(|recipe| {
                recipe.placement *= DAffine3::from_scale(DVec3::new(by, by, 1.0));
            });
        }
        if let Some(family) = new_family {
            self.workspace.choose_family(&family);
        }
        if let Some(face) = new_face {
            self.workspace.choose_face(face);
        }
        if is_done {
            self.workspace.run(Command::Deselect);
        }
    }

    /// Looks that the user saved under a name.
    fn styles(
        &mut self,
        ui: &mut Ui,
        source: &mut rslicer_emboss::TextSource,
        how: &mut rslicer_emboss::Emboss,
        width: f32,
    ) {
        let button = 32.0;
        if let Some(name) = &mut self.viewport.letters.naming {
            let mut end = None;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let id = Id::unique("lettering-style-name");
                let field =
                    text_field(ui, id, "Name of the style", name, "Name of the style", width - 2.0 * button);
                field.request_focus();
                let entered = ui.input(|i| i.key_pressed(egui::Key::Enter));
                let can = !name.trim().is_empty();
                if ui.add_enabled_ui(can, |ui| icon_button(ui, Icon::Check, "Save style").clicked()).inner
                    || can && entered
                {
                    end = Some(Some(name.trim().to_owned()));
                } else if icon_button(ui, Icon::X, "Cancel").clicked() {
                    end = Some(None);
                }
            });
            if let Some(end) = end {
                self.viewport.letters.naming = None;
                if let Some(name) = end {
                    source.preset.clone_from(&name);
                    self.workspace.save_text_style(rslicer_emboss::Preset {
                        name,
                        font: source.font.clone(),
                        style: source.style.clone(),
                        emboss: rslicer_emboss::Emboss { distance: 0.0, ..*how },
                        angle: 0.0,
                    });
                }
            }
            return;
        }
        let styles = self.workspace.prefs.text_styles.clone();
        if styles.is_empty() {
            if ui.add(Button::quiet("Save these choices as a style").icon(Icon::Save).compact()).clicked() {
                self.viewport.letters.naming = Some(String::new());
            }
            return;
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let items: Vec<_> = styles.iter().map(|style| SelectItem::new(&style.name)).collect();
            let chosen = styles.iter().position(|style| style.name == source.preset);
            let select = Select::new("Style", Id::unique("lettering-style")).width(width - 2.0 * button);
            if let (_, Some(i)) = select.placeholder("Style…").show(ui, &items, chosen) {
                self.workspace.use_text_style(&styles[i], source, how);
            }
            if icon_button(ui, Icon::Save, "Save as style").clicked() {
                self.viewport.letters.naming = Some(source.preset.clone());
            }
            let delete =
                ui.add_enabled_ui(chosen.is_some(), |ui| icon_button(ui, Icon::Trash2, "Delete style"));
            if let (true, Some(i)) = (delete.inner.clicked(), chosen) {
                self.workspace.delete_text_style(&styles[i].name);
            }
        });
    }
}

/// True once for each new text, whose placeholder is there to be typed over.
fn work_is_new(ui: &Ui, is_new: bool) -> bool {
    let id = Id::unique("lettering-is-new");
    let was_new = ui.data_mut(|data| std::mem::replace(data.get_temp_mut_or_default::<bool>(id), is_new));
    is_new && !was_new
}
