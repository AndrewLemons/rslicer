//! The strips of the tools that need no more than one: what they are called, what a click does, and their options.

use egui::{Id, Ui, vec2};
use rslicer_arrange::orient::Prefer;
use rslicer_mesh::BooleanOp;
use rslicer_ui::theme::{Type, colors, row_height, size, space};
use rslicer_ui::{
    Button, Icon, NumberField, Pick, PickList, SelectItem, icon_button, icon_toggle, label, label_color,
    paint_swatch, slider, truncated,
};

use super::strip::{BARE_NUMBER, Item, NUMBER, Number, Strip, Where};
use crate::state::command::Command;
use crate::state::hints::{Hint, thousands};
use crate::state::section::Section;
use crate::state::stage::{InspectorPage, Surface};
use crate::state::workspace::{Fusion, MOST_COLORS, Thinning, Tool};
use crate::view::shell::Layout;
use crate::view::{Shell, rgb};

/// With more room than this, brushes have names.
const WIDE: f32 = 880.0;
/// With less room than this, three numbers stand side by side only without their unit.
const NARROW: f32 = 560.0;
/// With less room than this, what to paint with has no names.
const TIGHT: f32 = 340.0;
/// Of two objects in a strip.
const LONGEST_NAMES: f32 = 220.0;
const AXES: [&str; 3] = ["X", "Y", "Z"];

impl Shell {
    pub(super) fn tool_strip(&mut self, ui: &mut Ui, layout: &Layout) {
        self.viewport.is_strip_wide = layout.strip().most.x > WIDE;
        self.viewport.is_strip_narrow = layout.strip().most.x < NARROW;
        self.viewport.is_strip_tight = layout.strip().most.x < TIGHT;
        let Some(strip) = self.strip_of_tool(ui) else { return };
        self.viewport.options_in_strip = self.show_strip(ui, layout, &strip);
        let is_all_there = self.viewport.options_in_strip == strip.options.len() && strip.more.is_empty();
        if is_all_there && *self.workspace.stage().page() == InspectorPage::Tool {
            self.workspace.back();
        }
    }

    pub(super) fn strip_of_tool(&self, ui: &Ui) -> Option<Strip> {
        let hint = self.workspace.hint()?;
        let mut strip = match self.workspace.tool {
            Tool::Select => self.matching_strip(hint),
            Tool::Move | Tool::Rotate | Tool::Scale => self.transform_strip(ui, hint),
            Tool::PlaceOnFace => plain("face", hint),
            Tool::Arrange => self.arrange_strip(hint),
            Tool::Orient => self.orient_strip(hint),
            Tool::Measure => self.measure_strip(hint),
            Tool::Layers => self.heights_strip(hint),
            Tool::Ears => self.ears_strip(hint),
            Tool::Emboss => self.lettering_strip(hint),
            Tool::Cut => self.knife_strip(hint),
            Tool::Combine => self.combine_strip(hint),
            Tool::Simplify => self.simplify_strip(hint),
            Tool::Paint(medium) => self.paint_strip(hint, medium),
        };
        strip.actions.push(Item::done(match self.workspace.tool {
            Tool::Select => |shell: &mut Shell| shell.workspace.matching = None,
            Tool::Emboss => |shell: &mut Shell| shell.workspace.run(Command::Deselect),
            _ => |shell: &mut Shell| shell.workspace.put_tool_away(),
        }));
        Some(strip)
    }

    /// Exact numbers for moving, turning and scaling.
    fn transform_strip(&self, ui: &Ui, hint: Hint) -> Strip {
        let w = &self.workspace;
        let Some(numbers) = w.numbers() else { return plain("transform", hint) };
        let axes = colors(ui).axes;
        let in_percent = self.viewport.scales_in_percent;
        let percents = numbers.percents.filter(|_| in_percent);
        // Not those of the last selection, should it change while somebody types.
        let of = Id::unique(("transform", numbers.title, percents.is_some(), &w.selection.copies));
        let is_position = w.tool == Tool::Move;
        let mut options: Vec<Item> = Vec::new();
        for axis in 0..3 {
            let (value, unit) = match percents {
                Some(percents) => (percents[axis], "%"),
                None => (numbers.values[axis], numbers.unit),
            };
            let (id, is_percent) = (of.with(axis), percents.is_some());
            let item = Item::new(["x", "y", "z"][axis], move |shell, ui, place| {
                let is_bare = place == Where::Strip && shell.viewport.is_strip_narrow;
                if axis == 0 && is_position && !is_bare {
                    label_color(ui, "Position", Type::Body, colors(ui).ink_2);
                }
                label_color(ui, AXES[axis], Type::Strong, axes[axis]);
                let mut value = value;
                let field = NumberField::new(AXES[axis], &mut value).step(1.0);
                let field = if is_bare { field } else { field.unit(unit) };
                let field =
                    if is_percent { field.range(0.1, 100_000.0).decimals(1) } else { field.decimals(2) };
                let response = field.width(if is_bare { BARE_NUMBER } else { NUMBER }).show(ui, id);
                if response.changed() {
                    let tag = response.dragged().then(|| id.value());
                    if is_percent {
                        shell.workspace.set_percent(axis, value, tag);
                    } else {
                        shell.workspace.set_number(axis, value, tag);
                    }
                }
                if response.drag_stopped() {
                    shell.workspace.seal();
                }
            });
            options.push(if axis < 2 { item.joined() } else { item });
        }
        let mut more = Vec::new();
        if numbers.percents.is_some() {
            let is_even = w.keeps_proportions();
            options.push(Item::new("proportions", move |shell, ui, _| {
                if icon_toggle(ui, Icon::Link, "Keep proportions", is_even, row_height(ui)).clicked() {
                    shell.workspace.keep_proportions(!is_even);
                }
            }));
            let chosen = Some(usize::from(in_percent));
            options.push(Item::choice("unit", "Unit of the size", &["mm", "%"], chosen, |shell, index| {
                shell.viewport.scales_in_percent = index == 1;
            }));
            for command in [Command::MirrorX, Command::MirrorY, Command::MirrorZ] {
                more.push(Item::button(command.id(), command.title(), command.icon(), "", move |shell| {
                    shell.workspace.run(command);
                }));
            }
        }
        let (command, text) = if w.tool == Tool::Move {
            (Command::DropToPlate, "Drop to plate")
        } else {
            (Command::ResetTransform, "Reset")
        };
        options
            .push(Item::button("reset", text, command.icon(), "", move |shell| shell.workspace.run(command)));
        Strip { id: numbers.title, hint, options, more, actions: Vec::new() }
    }

    fn arrange_strip(&self, hint: Hint) -> Strip {
        let w = &self.workspace;
        let spread = w.spread();
        let spacing_by = Item::choice(
            "spacing by",
            "Distance between objects",
            &["Auto", "Fixed"],
            Some(usize::from(spread.spacing.is_some())),
            |shell, index| shell.workspace.space_by_need(index == 0),
        );
        let mut options = vec![spacing_by.named("Spacing")];
        if let Some(spacing) = spread.spacing {
            let number = Number::new("spacing", "Distance", spacing, "mm").range(0.0, 200.0);
            options.push(
                number
                    .show(|shell, value, _| shell.workspace.respread(|spread| spread.spacing = Some(value))),
            );
        }
        options.push(Item::switch("turn", "Turn to fit", spread.turns, |shell, is_on| {
            shell.workspace.respread(|spread| spread.turns = is_on);
        }));
        if w.can(Command::FillPlate) {
            options.push(Item::button(
                "fill",
                "Fill plate",
                Command::FillPlate.icon(),
                "As many copies of the selected object as fit",
                |shell| shell.workspace.run(Command::FillPlate),
            ));
        }
        let along = Item::switch("along", "Long sides front to back", spread.along_y, |shell, is_on| {
            shell.workspace.respread(|spread| spread.along_y = is_on);
        });
        let again = Item::finish("again", "Arrange", |shell| shell.workspace.spread_again());
        Strip { id: "arrange", hint, options, more: vec![along], actions: vec![again] }
    }

    fn orient_strip(&self, hint: Hint) -> Strip {
        let is_volume = self.workspace.spread().prefer == Prefer::LeastVolume;
        let prefer = Item::choice(
            "prefer",
            "What counts most",
            &["Clean surfaces", "Little support"],
            Some(usize::from(is_volume)),
            |shell, index| {
                let prefer = if index == 1 { Prefer::LeastVolume } else { Prefer::LeastArea };
                shell.workspace.respread(|spread| spread.prefer = prefer);
            },
        );
        let again = Item::finish("again", "Orient", |shell| shell.workspace.spread_again());
        let options = vec![prefer.named("Prefer")];
        Strip { id: "orient", hint, options, more: Vec::new(), actions: vec![again] }
    }

    fn combine_strip(&self, hint: Hint) -> Strip {
        const OPS: [BooleanOp; 3] = [BooleanOp::Union, BooleanOp::Difference, BooleanOp::Intersection];
        let names = self.workspace.combinable();
        if names.len() < 2 {
            return plain("combine", hint);
        }
        let Fusion { op, base } = self.workspace.fusion();
        let chosen = OPS.iter().position(|known| *known == op);
        let mut options = vec![Item::choice(
            "op",
            "What to do",
            &["Join", "Subtract", "Intersect"],
            chosen,
            move |shell, index| {
                shell.workspace.set_fusion(Fusion { op: OPS[index], base });
            },
        )];
        let set = move |shell: &mut Shell, base| shell.workspace.set_fusion(Fusion { op, base });
        if op == BooleanOp::Difference {
            options.push(match &names[..] {
                [first, second] => {
                    let (from, what) = if base == 0 { (first, second) } else { (second, first) };
                    let text = format!("{what} from {from}");
                    Item::new("base", move |shell, ui, _| {
                        let ink = colors(ui).ink;
                        let width = rslicer_ui::text_width(ui, &text, Type::Body).min(LONGEST_NAMES);
                        ui.scope(|ui| {
                            ui.set_max_width(width);
                            truncated(ui, &text, Type::Body, ink);
                        });
                        if icon_button(ui, Icon::ArrowLeftRight, "The other way around").clicked() {
                            set(shell, 1 - base);
                        }
                    })
                }
                _ => Item::list("base", "Take the others from", names, Some(base), 150.0, set)
                    .named("The others from"),
            });
        }
        let verb = OPS.iter().zip(["Join", "Subtract", "Intersect"]).find(|(known, _)| **known == op);
        let apply =
            Item::finish("apply", verb.map_or("Apply", |(_, verb)| verb), |shell| shell.workspace.fuse());
        Strip { id: "combine", hint, options, more: Vec::new(), actions: vec![apply] }
    }

    fn simplify_strip(&self, hint: Hint) -> Strip {
        let Some(draft) = &self.workspace.draft else { return plain("simplify", hint) };
        let old = draft.thinning;
        let by = Item::choice(
            "by",
            "How far to go",
            &["By accuracy", "By size"],
            Some(usize::from(old.by_count)),
            move |shell, index| shell.thin(Thinning { by_count: index == 1, ..old }),
        );
        let number = if old.by_count {
            Number::new("percent", "Keep", old.percent, "%")
                .range(0.1, 100.0)
                .decimals(1)
                .show(move |shell, percent, _| shell.thin(Thinning { percent, ..old }))
        } else {
            Number::new("deviation", "Tolerance", old.deviation, "mm")
                .range(0.001, 10.0)
                .step(0.01)
                .decimals(3)
                .show(move |shell, deviation, _| shell.thin(Thinning { deviation, ..old }))
        };
        let [before, now] = draft.triangles();
        let counts = Item::new("count", move |_, ui, _| {
            label(ui, &thousands(before), Type::Value);
            let (at, _) = ui.allocate_exact_size(egui::Vec2::splat(size::ICON_SMALL), egui::Sense::hover());
            Icon::ArrowRight.paint(ui.painter(), at.center(), size::ICON_SMALL, colors(ui).ink_2);
            label(ui, &thousands(now), Type::ValueStrong);
            label_color(ui, "triangles", Type::Body, colors(ui).ink_2);
        });
        let mut options = vec![counts, by, number];
        if draft.loses_paint() {
            options.push(Item::new("paint", |_, ui, _| {
                label_color(ui, "Loses its paint", Type::Small, colors(ui).warning);
            }));
        }
        let back = Item::new("back", |shell, ui, _| {
            let is_back = if shell.viewport.is_strip_tight {
                icon_button(ui, Icon::RotateCcw, "Cancel").clicked()
            } else {
                ui.add(Button::quiet("Cancel")).clicked()
            };
            if is_back {
                shell.workspace.drop_draft();
            }
        });
        Strip { id: "simplify", hint, options, more: Vec::new(), actions: vec![back] }
    }

    fn thin(&mut self, thinning: Thinning) {
        if let Some(draft) = &mut self.workspace.draft {
            draft.thinning = thinning;
            self.viewport.thin_later = true;
        }
    }

    /// Simplifies once the hand is off the number, not with every one of a hundred that it goes past.
    pub(super) fn thin_at_rest(&mut self, ui: &Ui) {
        if self.viewport.thin_later && !ui.input(|i| i.pointer.any_down()) {
            self.viewport.thin_later = false;
            if let Some(thinning) = self.workspace.draft.as_ref().map(|draft| draft.thinning) {
                self.workspace.thin(thinning);
            }
        }
    }

    /// The colors that a new model came with, and their filaments.
    fn matching_strip(&self, hint: Hint) -> Strip {
        let Some(matching) = &self.workspace.matching else { return plain("matching", hint) };
        let pairs: Vec<_> = matching
            .colors()
            .map(|(tint, slot)| {
                (tint.color, crate::state::project::color(self.workspace.document(), slot), slot)
            })
            .collect();
        let count = pairs.len();
        let mut options = Vec::new();
        if matching.can_vary() {
            let most = Number::new("most", "Colors", matching.most as f64, "").range(2.0, MOST_COLORS as f64);
            options.push(most.decimals(0).show(|shell, count, _| {
                shell.workspace.match_count(count.round() as usize);
            }));
        }
        let shown = pairs.clone();
        options.push(Item::new("colors", move |shell, ui, _| {
            /// More than these are a pattern.
            const MOST: usize = 6;
            let size = size::SWATCH * 0.75;
            let width = shown.len().min(MOST) as f32 * (size + space::XS) + size::ICON_SMALL + space::XS;
            let name = format!("{} and their filaments", crate::state::workspace::counted(count, "color"));
            let (rect, button) = ui.allocate_exact_size(vec2(width, row_height(ui)), egui::Sense::click());
            button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
            for (index, (_, to, _)) in shown.iter().take(MOST).enumerate() {
                let at = rect.left_center() + vec2(size / 2.0 + index as f32 * (size + space::XS), 0.0);
                paint_swatch(ui, egui::Rect::from_center_size(at, egui::Vec2::splat(size)), rgb(*to), "");
            }
            let at = rect.right_center() - vec2(size::ICON_SMALL / 2.0, 0.0);
            Icon::ChevronRight.paint(ui.painter(), at, size::ICON_SMALL, colors(ui).ink_2);
            rslicer_ui::theme::focus_ring(ui, &button, rect);
            if button.on_hover_text("Choose a filament for each").clicked() {
                shell.workspace.show(Surface::Page(InspectorPage::Tool));
            }
        }));
        options.push(Item::button(
            "add",
            "Add as filaments",
            Icon::Plus,
            "One filament for each color, like your first one. Load them in the printer later.",
            |shell| shell.workspace.match_new(),
        ));
        options.push(Item::button(
            "nearest",
            "Use the most similar",
            Icon::Droplet,
            "Of the filaments you have in this project",
            |shell| shell.workspace.match_nearest(),
        ));
        let more = vec![Item::new("pairs", move |shell, ui, _| shell.color_pairs(ui, &pairs)).wide()];
        Strip { id: "matching", hint, options, more, actions: Vec::new() }
    }

    /// Each color of a model with its filament. Choosing one opens the list of filaments below it.
    fn color_pairs(&mut self, ui: &mut Ui, pairs: &[([u8; 3], [u8; 3], usize)]) {
        let c = colors(ui);
        let names = self.workspace.filament_names();
        let texts: Vec<String> =
            names.iter().enumerate().map(|(i, name)| format!("{}  {name}", i + 1)).collect();
        let items: Vec<_> = texts.iter().map(|text| SelectItem::new(text)).collect();
        let memory = Id::unique("color being matched");
        let open: Option<usize> = ui.data(|d| d.get_temp(memory));
        ui.scope(|ui| {
            for (index, (from, to, slot)) in pairs.iter().enumerate() {
                let row = ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = space::S;
                    for color in [from, to] {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::Vec2::splat(size::SWATCH), egui::Sense::hover());
                        paint_swatch(ui, rect, rgb(*color), "");
                        if std::ptr::eq(color, from) {
                            let (rect, _) = ui.allocate_exact_size(
                                vec2(size::ICON_SMALL, size::SWATCH),
                                egui::Sense::hover(),
                            );
                            Icon::ArrowRight.paint(ui.painter(), rect.center(), size::ICON_SMALL, c.ink_3);
                        }
                    }
                    let name = texts.get(*slot).map_or("Choose…", String::as_str);
                    truncated(ui, name, Type::Body, c.ink);
                });
                let name = format!("Filament for color {}", index + 1);
                let response = ui.interact(row.response.rect, memory.with(index), egui::Sense::click());
                response.widget_info(|| {
                    egui::WidgetInfo::selected(egui::Role::Button, true, open == Some(index), &name)
                });
                rslicer_ui::theme::focus_ring(ui, &response, row.response.rect);
                if response.clicked() {
                    ui.data_mut(|d| {
                        d.remove::<usize>(memory);
                        if open != Some(index) {
                            d.insert_temp(memory, index);
                        }
                    });
                }
                if open == Some(index)
                    && let Some(Pick::Item(slot)) =
                        PickList::new(memory.with("list"), &name).height(160.0).show(ui, &items, Some(*slot))
                {
                    self.workspace.match_color(index, slot);
                    ui.data_mut(|d| d.remove::<usize>(memory));
                }
            }
        });
    }

    /// Where the section view cuts. It stays while other tools are used.
    pub(super) fn section_strip(&mut self, ui: &mut Ui, layout: &Layout, section: Section) {
        let axis =
            Item::choice("axis", "Direction of the cut", &AXES, Some(section.axis), move |shell, axis| {
                shell.workspace.cut_away(Some(Section { axis, ..section }));
            });
        let [low, high] = self.workspace.section_span(section.axis);
        let place = low + (high - low) * f64::from(section.at);
        let set = move |shell: &mut Shell, mm: f64| {
            let at = ((mm - low) / (high - low).max(1e-3)) as f32;
            shell.workspace.cut_away(Some(Section { at, ..section }));
        };
        let at = Item::new("at", move |shell, ui, _| {
            let mut mm = place;
            if slider(ui, "Position of the section", &mut mm, low..=high, 160.0).changed() {
                set(shell, mm);
            }
        });
        let number = Number::new("section at", "Position", place, "mm").range(low, high).decimals(1);
        let number = number.show(move |shell, mm, _| set(shell, mm));
        let flip = Item::button("flip", "Flip", Icon::FlipHorizontal, "Show the other side", move |shell| {
            shell.workspace.cut_away(Some(Section { flipped: !section.flipped, ..section }));
        });
        let options = vec![axis, number, at, flip];
        let done = Item::done(|shell| shell.workspace.cut_away(None));
        let hint = Section::hint();
        let strip = Strip { id: "section", hint, options, more: Vec::new(), actions: vec![done] };
        self.show_strip(ui, layout, &strip);
    }
}

/// Only says what to do.
pub(super) fn plain(id: &'static str, hint: Hint) -> Strip {
    Strip { id, hint, options: Vec::new(), more: Vec::new(), actions: Vec::new() }
}

/// Text that tells the state of something, in a strip.
pub(super) fn told(key: &'static str, texts: Vec<(Type, String)>) -> Item {
    Item::new(key, move |_, ui, _| {
        texts.iter().for_each(|(style, text)| _ = label(ui, text, *style));
    })
}
