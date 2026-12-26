//! Writing on models, and putting drawings on them.

use egui::{Id, Key, PointerButton, Popup, PopupCloseBehavior, Pos2, RectAlign, Ui};
use glam::{DAffine3, DVec3};
use rslicer_emboss::{Horizontal, Preset, TextSource};
use rslicer_model::PartKind;
use rslicer_ui::theme::{Type, colors, size, space};
use rslicer_ui::{
    Button, Icon, Pick, PickList, SelectItem, icon_button, label_color, text_area, text_field, truncated,
};

use super::strip::{Item, Number, Strip, Where};
use super::tools::plain;
use crate::state::command::Command;
use crate::state::hints::Hint;
use crate::state::workspace::{Motif, Recipe, Tool};
use crate::view::Shell;

/// What the tool keeps between frames.
#[derive(Default)]
pub(super) struct LetterView {
    /// Where the text was when a drag began, and how far from its middle it was taken.
    slide: Option<(DAffine3, egui::Vec2)>,
    /// The name of the style being saved.
    naming: Option<String>,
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

    pub(super) fn lettering_strip(&self, hint: Hint) -> Strip {
        let Some(work) = &self.workspace.lettering else { return plain("lettering", hint) };
        let recipe = &work.recipe;
        let on_model = work.has_surface();
        let (mut options, mut more) = (Vec::new(), Vec::new());
        if let Some(trouble) = work.concern() {
            options.push(warning(trouble));
        }
        match &recipe.motif {
            Motif::Text(source) => {
                let (families, (family, face)) = (work.families.to_vec(), work.face());
                let chosen = family.as_ref().and_then(|family| families.iter().position(|f| f == family));
                options.push(words(source.text.clone(), work.is_new()));
                options.push(Item::list("font", "Font", families, chosen, 150.0, |shell, index| {
                    let families = shell.workspace.lettering.as_ref().map(|work| work.families.clone());
                    if let Some(family) = families.as_ref().and_then(|families| families.get(index)) {
                        shell.workspace.choose_family(family);
                    }
                }));
                if work.faces.len() > 1 {
                    let faces = work.faces.iter().map(|face| face.style.clone()).collect();
                    options.push(Item::list("face", "Font style", faces, face, 104.0, |shell, index| {
                        let faces = shell.workspace.lettering.as_ref().map(|work| work.faces.clone());
                        if let Some(face) = faces.as_ref().and_then(|faces| faces.get(index)) {
                            shell.workspace.choose_face(face.clone());
                        }
                    }));
                }
                let size = Number::new("letter size", "Size", source.style.size, "mm").range(1.0, 1000.0);
                options
                    .push(size.show(|shell, size, _| shell.with_source(|source| source.style.size = size)));
                more.push(Item::new("styles", |shell, ui, _| _ = ui.vertical(|ui| shell.text_styles(ui))));
                more.extend(typography(source, work.units()));
            }
            Motif::Drawing(_) => {
                if let Some(size) = work.size(self.workspace.document()).filter(|size| size.x > 0.0) {
                    let width = Number::new("drawing width", "Width", size.x, "mm").range(0.1, 2000.0);
                    options.push(width.show(move |shell, width, _| {
                        let by = DVec3::new(width / size.x, width / size.x, 1.0);
                        shell
                            .workspace
                            .change_lettering(|recipe| recipe.placement *= DAffine3::from_scale(by));
                    }));
                }
            }
        }
        let depth = Number::new("letter depth", "Depth", recipe.how.depth, "mm").range(0.01, 100.0).step(0.2);
        options.push(depth.show(|shell, depth, _| shell.with_recipe(|recipe| recipe.how.depth = depth)));
        if on_model {
            const KINDS: [PartKind; 3] = [PartKind::Solid, PartKind::Negative, PartKind::Modifier];
            let chosen = KINDS.iter().position(|kind| *kind == recipe.kind);
            options.push(Item::choice(
                "kind",
                "What it does to the model",
                &["Raise", "Cut in", "Mark"],
                chosen,
                |shell, index| shell.with_recipe(|recipe| recipe.kind = KINDS[index]),
            ));
        }
        let angle = Number::new("letter angle", "Angle", self.workspace.lettering_angle(), "°");
        let angle = angle.range(-180.0, 180.0).decimals(1);
        more.insert(0, angle.show(|shell, angle, _| shell.workspace.turn_lettering(angle)));
        if on_model {
            more.push(Item::switch("follow", "Follow the surface", recipe.how.on_surface, |shell, is_on| {
                shell.with_recipe(|recipe| recipe.how.on_surface = is_on);
            }));
            if matches!(&recipe.motif, Motif::Text(source) if source.text.trim().chars().count() > 1) {
                more.push(Item::switch(
                    "per letter",
                    "Turn each letter",
                    recipe.how.per_glyph,
                    |shell, is_on| {
                        shell.with_recipe(|recipe| recipe.how.per_glyph = is_on);
                    },
                ));
            }
            if !recipe.how.on_surface {
                let lift = Number::new("lift", "Lift", recipe.how.distance, "mm").range(-100.0, 100.0);
                more.push(lift.show(|shell, lift, _| shell.with_recipe(|recipe| recipe.how.distance = lift)));
            }
        }
        let done = Item::finish("done", "Done", |shell| shell.workspace.run(Command::Deselect));
        Strip { id: "lettering", hint, options, more, actions: vec![done] }
    }

    fn with_recipe(&mut self, change: impl FnOnce(&mut Recipe)) {
        self.workspace.change_lettering(change);
    }

    fn with_source(&mut self, change: impl FnOnce(&mut TextSource)) {
        self.with_recipe(|recipe| {
            if let Motif::Text(source) = &mut recipe.motif {
                change(source);
            }
        });
    }

    /// Looks that the user saved under a name.
    fn text_styles(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = space::XS;
        label_color(ui, "Style", Type::Small, colors(ui).ink_2);
        let styles: Vec<Preset> = self.workspace.prefs.text_styles.clone();
        let now = self.workspace.lettering.as_ref().and_then(|work| match &work.recipe.motif {
            Motif::Text(source) => Some(source.preset.clone()),
            Motif::Drawing(_) => None,
        });
        let chosen = styles.iter().position(|style| Some(&style.name) == now.as_ref());
        if let Some(name) = &mut self.viewport.letters.naming {
            let mut end = None;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::XS;
                let id = Id::unique("lettering-style-name");
                let width = ui.available_width() - 60.0;
                let field = text_field(ui, id, "Name of the style", name, "Name of the style", width);
                field.request_focus();
                let can = !name.trim().is_empty();
                let is_saved =
                    ui.add_enabled_ui(can, |ui| icon_button(ui, Icon::Check, "Save style").clicked()).inner;
                if is_saved || can && ui.input(|i| i.key_pressed(Key::Enter)) {
                    end = Some(Some(name.trim().to_owned()));
                } else if icon_button(ui, Icon::X, "Cancel").clicked() {
                    end = Some(None);
                }
            });
            if let Some(end) = end {
                self.viewport.letters.naming = None;
                end.iter().for_each(|name| self.workspace.keep_text_style(name));
            }
            return;
        }
        if !styles.is_empty() {
            let items: Vec<_> = styles.iter().map(|style| SelectItem::new(&style.name)).collect();
            let list = PickList::new(Id::unique("lettering-style"), "Style").height(120.0);
            if let Some(Pick::Item(index)) = list.show(ui, &items, chosen) {
                self.workspace.take_text_style(&styles[index]);
            }
        }
        ui.horizontal(|ui| {
            if ui.add(Button::quiet("Save as style…").icon(Icon::Save)).clicked() {
                self.viewport.letters.naming = Some(now.unwrap_or_default());
            }
            if let Some(index) = chosen
                && ui.add(Button::quiet("Delete style").icon(Icon::Trash2)).clicked()
            {
                self.workspace.delete_text_style(&styles[index].name);
            }
        });
    }
}

/// Something is missing from the shape.
fn warning(text: String) -> Item {
    Item::new("trouble", move |_, ui, _| {
        let c = colors(ui);
        let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(size::ICON), egui::Sense::hover());
        Icon::TriangleAlert.paint(ui.painter(), rect.center(), size::ICON, c.warning);
        ui.scope(|ui| {
            ui.set_max_width(260.0);
            truncated(ui, &text, Type::Body, c.warning).on_hover_text(&text);
        });
    })
}

/// What to write. Several lines are written in a popover, as there is only room for one.
fn words(text: String, is_new: bool) -> Item {
    const HINT: &str = "Type here";
    Item::new("words", move |shell, ui, place| {
        let mut now = text.clone();
        let id = Id::unique("lettering-text");
        let mut changed = false;
        if place == Where::Strip && !text.contains('\n') {
            let field = text_field(ui, id, "Text to write", &mut now, HINT, 150.0);
            if is_first(ui, is_new) {
                field.request_focus();
            }
            changed = field.changed();
            if field.lost_focus() {
                shell.workspace.seal();
            }
        }
        let mut lines = |shell: &mut Shell, ui: &mut Ui| {
            let id = id.with("lines");
            let field = text_area(ui, id, "Lines to write", &mut now, HINT, ui.available_width(), 4);
            changed |= field.changed();
            if field.lost_focus() {
                shell.workspace.seal();
            }
        };
        if place == Where::Strip {
            let button = if text.contains('\n') {
                let first = text.lines().next().unwrap_or_default();
                ui.add(Button::new(&format!("{first} …")).trailing(Icon::ChevronDown))
            } else {
                icon_button(ui, Icon::Pencil, "Write several lines")
            };
            // The button changes with the first new line. The popover stays.
            let popup = Popup::menu(&button).id(id.with("popover")).align(RectAlign::TOP).gap(space::L);
            popup.close_behavior(PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                ui.set_width(260.0);
                lines(shell, ui);
            });
        } else {
            lines(shell, ui);
        }
        if changed {
            shell.with_source(|source| source.text = now);
        }
    })
}

/// What fonts leave to choose. They have their own units; what is meant is a share of the size.
fn typography(source: &TextSource, units: f64) -> Vec<Item> {
    const SIDES: [Horizontal; 3] = [Horizontal::Left, Horizontal::Center, Horizontal::Right];
    let style = &source.style;
    let chosen = SIDES.iter().position(|side| *side == style.horizontal);
    let percent = |key, name, gap: i32| {
        Number::new(key, name, f64::from(gap) / units * 100.0, "%").range(-100.0, 500.0).decimals(0)
    };
    let to_units = move |percent: f64| (percent / 100.0 * units).round() as i32;
    let slant = Number::new("slant", "Slant", style.skew.atan().to_degrees(), "°").range(-60.0, 60.0);
    vec![
        Item::choice("side", "Lines align", &["Left", "Middle", "Right"], chosen, |shell, index| {
            shell.with_source(|source| source.style.horizontal = SIDES[index]);
        }),
        percent("letter gap", "Letter spacing", style.char_gap).show(move |shell, percent, _| {
            shell.with_source(|source| source.style.char_gap = to_units(percent));
        }),
        percent("line gap", "Line spacing", style.line_gap).show(move |shell, percent, _| {
            shell.with_source(|source| source.style.line_gap = to_units(percent));
        }),
        Number::new("thicken", "Thicken", style.boldness / units, "mm").range(-5.0, 5.0).step(0.1).show(
            move |shell, thicker, _| shell.with_source(|source| source.style.boldness = thicker * units),
        ),
        slant.decimals(1).show(|shell, slant, _| {
            shell.with_source(|source| source.style.skew = slant.to_radians().tan());
        }),
    ]
}

/// True once for each new text, whose placeholder is there to be typed over.
fn is_first(ui: &Ui, is_new: bool) -> bool {
    let id = Id::unique("lettering-is-new");
    let was_new = ui.data_mut(|data| std::mem::replace(data.get_temp_mut_or_default::<bool>(id), is_new));
    is_new && !was_new
}
