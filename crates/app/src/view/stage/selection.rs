//! What stands at the objects themselves: the bar with what is likely next, and marks where something is wrong.

use std::collections::HashMap;

use egui::{Align2, Id, Pos2, Rect, Response, Sense, Ui, Vec2, pos2, vec2};
use glam::{DAffine3, Vec3};
use rslicer_model::InstanceId;
use rslicer_render::Aabb;
use rslicer_ui::theme::{Type, colors, focus_ring, radius, row_height, size, space};
use rslicer_ui::{
    Button, Icon, MenuItem, context_bar, divider, icon_button, icon_toggle, label, paint_swatch,
};

use crate::state::at_hand::{ALIGNMENTS, AtHand};
use crate::state::command::Command;
use crate::state::menus::{Choice, List};
use crate::state::workspace::Tool;
use crate::view::shell::Slot;
use crate::view::{Layout, Shell, dragged_files, menus, rgb, severity_look, tip};

/// Of a problem mark.
const MARK: f32 = 22.0;
/// From it to what it is about.
const STEM: f32 = 8.0;

const USE_AS: &str = "Use as";
const ALIGN: &str = "Align";
/// In the order of [`ALIGNMENTS`].
const ALIGN_ICONS: [Icon; 6] = [
    Icon::AlignLeft,
    Icon::AlignMiddle,
    Icon::AlignRight,
    Icon::AlignFront,
    Icon::AlignCenter,
    Icon::AlignBack,
];

/// Where the marks of copies stand, for the shape and place that they had.
pub(super) type Tops = HashMap<InstanceId, ((u64, DAffine3), Vec<Vec3>)>;

impl Shell {
    /// Whether the scene is being moved, so that what stands at the objects would only be in the way.
    fn is_moving(&self) -> bool {
        self.viewport.drag.is_some()
            || self.viewport.box_from.is_some()
            || self.viewport.is_turning
            || self.viewport.view.motion.is_flying()
    }

    /// The bar above the selected objects.
    pub(super) fn selection_bar(&mut self, ui: &mut Ui, layout: &Layout) {
        if self.is_moving() || dragged_files(ui.ctx()).is_some() {
            return;
        }
        let Some(at_hand) = self.workspace.at_hand() else { return };
        // Those of whole objects, also for a part: the bar would hide what is around it.
        let w = &self.workspace;
        let copies = w.selected().filter_map(|id| w.document().instance(id));
        let bounds = copies.fold(Aabb::EMPTY, |all, (_, copy)| all.union(w.world_bounds(copy)));
        let Some(seen) = self.seen(&bounds) else { return };
        let id = Id::unique("selection bar");
        let size: Vec2 = ui.data(|d| d.get_temp(id)).unwrap_or(vec2(260.0, 36.0));
        let room = layout.free;
        // What it had better not cover: the object, its neighbors, marks, the axes, and the name of the plate.
        let w = &self.workspace;
        let neighbors = w.document().on_plate(w.plate()).map(|(_, copy)| copy);
        let neighbors = neighbors.filter(|copy| !w.selection.copies.contains(&copy.id));
        let mut others: Vec<Rect> = neighbors.filter_map(|copy| self.seen(&w.world_bounds(copy))).collect();
        others.extend(&self.viewport.marks);
        others.extend(layout.cluster);
        let origin = w.plate_origin(w.plate());
        // In pieces: what is around all of a long line of letters is mostly empty where that runs across the screen.
        const PIECES: u8 = 8;
        // A drawing over much of the plate is nothing to read.
        const LARGEST: f32 = 50.0;
        let areas = self.viewport.bed_print.areas().filter(|[_, _, w, h]| w.min(*h) < LARGEST);
        let lettering = areas.flat_map(|[x, y, width, height]| {
            let step = if width > height { Vec3::X * width } else { Vec3::Y * height } / f32::from(PIECES);
            let size = Vec3::new(width.min(height), width.min(height), 0.0).max(step);
            (0..PIECES)
                .map(move |i| origin + Vec3::new(x, y, 0.0) + step * f32::from(i))
                .map(move |low| (low, size))
        });
        let lettering = lettering.filter_map(|(low, size)| self.seen(&Aabb { min: low, max: low + size }));
        let place = beside(seen, size, room, &others, &lettering.collect::<Vec<_>>());
        let slot = Slot {
            pivot: Align2::LEFT_TOP,
            at: place,
            most: vec2(room.width(), size.y),
            within: room.x_range(),
            backdrop: layout.backdrop,
        };
        slot.float(ui, id, |ui| {
            let has_words = self.words_width(ui, &at_hand) <= room.width();
            context_bar(ui, |ui| self.selection_actions(ui, &at_hand, has_words))
        });
    }

    /// How wide the bar is with all of its words.
    fn words_width(&self, ui: &Ui, at_hand: &AtHand) -> f32 {
        let words =
            at_hand.commands.iter().map(|command| Button::quiet(short(*command)).icon(command.icon()));
        let menus = [(at_hand.can_change_kind, USE_AS), (at_hand.can_align, ALIGN)];
        let menus = menus.into_iter().filter(|(is_there, _)| *is_there);
        let menus = menus.map(|(_, text)| Button::quiet(text).icon(Icon::Shapes).trailing(Icon::ChevronDown));
        let texts: f32 = words.chain(menus).map(|button| button.natural_width(ui)).sum();
        let title = rslicer_ui::text_width(ui, &at_hand.title, Type::Strong);
        texts + title + 160.0
    }

    /// Icons with words, and *More* at the end. Without room for the words, they are on hover.
    fn selection_actions(&mut self, ui: &mut Ui, at_hand: &AtHand, has_words: bool) {
        if has_words && !at_hand.title.is_empty() {
            ui.add_space(space::M);
            label(ui, &at_hand.title, Type::Strong);
            divider(ui, 20.0);
        }
        let menu_button = |ui: &mut Ui, icon: Icon, text: &str| {
            if has_words {
                ui.add(Button::quiet(text).icon(icon).trailing(Icon::ChevronDown))
            } else {
                icon_button(ui, icon, text)
            }
        };
        if at_hand.can_change_kind {
            let button = menu_button(ui, Icon::Tag, USE_AS);
            self.offers(&button, List::PartKinds);
        }
        for command in &at_hand.commands {
            let name = tip(ui, &self.workspace, *command);
            let button = if has_words {
                ui.add(Button::quiet(short(*command)).icon(command.icon())).on_hover_text(name)
            } else {
                icon_button(ui, command.icon(), &name)
            };
            if button.clicked() {
                self.workspace.run(*command);
            }
        }
        if at_hand.can_align {
            let button = menu_button(ui, Icon::AlignLeft, ALIGN);
            rslicer_ui::menu(&button).gap(space::M).show(|ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(space::HAIR);
                for (row, icons) in ALIGNMENTS.chunks(3).zip(ALIGN_ICONS.chunks(3)) {
                    ui.horizontal(|ui| {
                        for ((axis, edge, text), icon) in row.iter().zip(icons) {
                            if icon_toggle(ui, *icon, text, None, size::PRIMARY).clicked() {
                                self.workspace.align(*axis, *edge);
                                ui.close();
                            }
                        }
                    });
                }
            });
        }
        if let Some(slot) = at_hand.filament {
            self.filament_button(ui, slot, has_words);
        }
        divider(ui, 20.0);
        let more = icon_button(ui, Icon::Ellipsis, "More for the selection");
        rslicer_ui::menu(&more).gap(space::M).show(|ui| {
            let entries = self.workspace.object_menu();
            menus::entries(ui, &mut self.workspace, &entries);
        });
    }

    fn offers(&mut self, button: &Response, list: List) {
        rslicer_ui::menu(button).gap(space::M).show(|ui| {
            for offer in self.workspace.offers_of(list) {
                let item = MenuItem::new(&offer.text);
                let item = if let Some(is_on) = offer.is_on { item.checked(is_on) } else { item };
                if item.show(ui).clicked() {
                    self.workspace.choose(offer.choice);
                    ui.close();
                }
            }
        });
    }

    /// The filament of the selection, by its color. `None` if there are several.
    fn filament_button(&mut self, ui: &mut Ui, slot: Option<usize>, has_words: bool) {
        let c = colors(ui);
        let name = "Filament of the selection";
        let filaments = self.workspace.filament_colors();
        let button = match slot.and_then(|slot| Some((slot, *filaments.get(slot)?))) {
            Some((slot, color)) => {
                let (rect, button) = ui.allocate_exact_size(vec2(44.0, row_height(ui)), Sense::click());
                button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
                if button.hovered() {
                    ui.painter().rect_filled(rect, radius::CONTROL, c.hover);
                }
                let spot = rect.left_center() + vec2(space::XL, 0.0);
                let spot = Rect::from_center_size(spot, Vec2::splat(size::SWATCH));
                paint_swatch(ui, spot, rgb(color), &(slot + 1).to_string());
                let arrow = rect.right_center() - vec2(10.0, 0.0);
                Icon::ChevronDown.paint(ui.painter(), arrow, size::ICON_SMALL, c.ink_2);
                focus_ring(ui, &button, rect);
                button.on_hover_text(name)
            }
            None if has_words => {
                let button = Button::quiet("Filaments").icon(Icon::Spool).trailing(Icon::ChevronDown);
                ui.add(button).on_hover_text("There are several in the selection")
            }
            None => icon_button(ui, Icon::Spool, name),
        };
        rslicer_ui::menu(&button).gap(space::M).show(|ui| {
            let supplies = self.workspace.supplies(&self.printers);
            if let Some(slot) = menus::filaments(ui, &self.workspace, &supplies, slot) {
                self.workspace.choose(Choice::Filament(slot));
            }
        });
    }

    /// What a box in the world covers on the screen. `None` if some of it is behind the camera.
    fn seen(&self, bounds: &Aabb) -> Option<Rect> {
        if bounds.is_empty() {
            return None;
        }
        let corner = |i: usize| {
            let pick = |axis: usize| if i >> axis & 1 == 0 { bounds.min[axis] } else { bounds.max[axis] };
            Vec3::new(pick(0), pick(1), pick(2))
        };
        let points: Option<Vec<Pos2>> = (0..8).map(|i| self.project(corner(i))).collect();
        Some(Rect::from_points(&points?))
    }

    /// The places in the world where the mark of a copy can stand.
    fn tops_of(&mut self, id: InstanceId) -> Vec<Vec3> {
        let Some((object, copy)) = self.workspace.document().instance(id) else { return Vec::new() };
        let version = object.solids().fold(0, |all, part| all ^ part.mesh.version().rotate_left(7));
        let key = (version, self.workspace.placement(copy));
        if let Some((known, tops)) = self.viewport.tops.get(&id)
            && *known == key
        {
            return tops.clone();
        }
        let tops = self.workspace.tops_of(id);
        self.viewport.tops.insert(id, (key, tops.clone()));
        tops
    }

    /// Marks at objects that something is wrong with. A click selects the object and tells what.
    pub(super) fn problem_marks(&mut self, ui: &mut Ui, layout: &Layout) {
        // Most tools have something of their own there.
        let is_free = matches!(self.workspace.tool, Tool::Select | Tool::Arrange | Tool::Orient);
        let marks = self.workspace.problem_marks();
        self.viewport.tops.retain(|id, _| marks.iter().any(|mark| mark.copy == *id));
        self.viewport.marks.clear();
        if self.is_moving() || !is_free {
            return;
        }
        let c = colors(ui);
        let room = layout.free;
        let mut opened = None;
        let mut taken: Vec<Rect> = Vec::new();
        for mark in marks {
            let w = &self.workspace;
            let others = w.document().on_plate(w.plate()).filter(|(_, copy)| copy.id != mark.copy);
            let others: Vec<Rect> = others.filter_map(|(_, copy)| self.seen(&w.world_bounds(copy))).collect();
            let tops = self.tops_of(mark.copy).into_iter().filter_map(|at| self.project(at));
            let Some(at) = clearest(tops, &others) else { continue };
            let Some(rect) = free_mark(at, &taken, room) else { continue };
            taken.push(rect);
            let target = rect.expand((size::TARGET - MARK).max(0.0) / 2.0);
            let response = ui.interact(target, Id::unique(("problem mark", mark.copy)), Sense::click());
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &mark.text));
            let (icon, ink, _) = severity_look(c, mark.severity);
            // From the mark to what it is about.
            let line = [rect.center_bottom(), at];
            ui.painter().line_segment(line, egui::Stroke::new(3.0, c.raised));
            ui.painter().line_segment(line, egui::Stroke::new(1.5, ink));
            ui.painter().circle(at, 2.5, ink, egui::Stroke::new(1.0, c.raised));
            ui.painter().add(c.resting.as_shape(rect, radius::CONTROL));
            let rim = egui::Stroke::new(if response.hovered() { 1.5 } else { 1.0 }, ink);
            ui.painter().rect(rect, radius::CONTROL, c.raised, rim, egui::StrokeKind::Inside);
            icon.paint(ui.painter(), rect.center(), size::ICON_SMALL, ink);
            focus_ring(ui, &response, rect);
            if response.on_hover_text(&mark.text).clicked() {
                opened = Some(mark.copy);
            }
        }
        self.viewport.marks = taken;
        if let Some(copy) = opened {
            self.workspace.open_mark(copy);
        }
    }
}

/// Which of these points on the screen has its mark farthest from the `others`. Far enough is as good as farther, and then the
/// first one is best.
fn clearest(points: impl Iterator<Item = Pos2>, others: &[Rect]) -> Option<Pos2> {
    const ENOUGH: f32 = 24.0;
    let clear = |at: &Pos2| {
        let mark = Rect::from_min_max(*at - vec2(MARK / 2.0, MARK + STEM), *at + vec2(MARK / 2.0, 0.0));
        let gaps = others.iter().map(|other| {
            let gap = (other.min - mark.max).max(mark.min - other.max);
            // Below zero where both overlap, by how much.
            if gap.max_elem() < 0.0 { gap.max_elem() } else { gap.max(Vec2::ZERO).length() }
        });
        gaps.fold(ENOUGH, f32::min)
    };
    let mut best: Option<(f32, Pos2)> = None;
    for at in points {
        let clear = clear(&at);
        if best.is_none_or(|(known, _)| clear > known + 0.5) {
            best = Some((clear, at));
        }
    }
    best.map(|(_, at)| at)
}

/// Where the mark for a point goes: right above it, or higher if there is another one. `None` if that is out of sight.
fn free_mark(at: Pos2, taken: &[Rect], room: Rect) -> Option<Rect> {
    let above =
        |lift: f32| Rect::from_center_size(at - vec2(0.0, MARK / 2.0 + STEM + lift), Vec2::splat(MARK));
    let is_free = |rect: &Rect| {
        room.contains_rect(*rect) && !taken.iter().any(|one| one.expand(space::XS).intersects(*rect))
    };
    (0..12).map(|step| above(step as f32 * (MARK + space::S) / 2.0)).find(is_free)
}

/// What a command is called in the bar.
fn short(command: Command) -> &'static str {
    match command {
        Command::EditLettering => "Edit",
        Command::OwnSettings => "Settings",
        Command::Arrange => "Arrange",
        command => command.title(),
    }
}

/// Where a bar of this size goes, always inside `room`: above what it is about, below, or at one of its sides. The one
/// where it covers least of `others` wins, and of two that are nearly as good the first. What is `minor` counts less.
fn beside(about: Rect, size: Vec2, room: Rect, others: &[Rect], minor: &[Rect]) -> Pos2 {
    let (middle, gap) = (about.center() - size / 2.0, space::L);
    let last = (room.max - size).max(room.min);
    let above = |lift: f32| pos2(middle.x, about.top() - gap - size.y - lift);
    let places = [
        above(0.0),
        above(space::L),
        above(2.0 * space::L),
        above(MARK + STEM + space::M),
        pos2(middle.x, about.bottom() + gap),
        pos2(about.right() + gap, middle.y),
        pos2(about.left() - gap - size.x, middle.y),
    ];
    // Above is where one looks for it: for a little of the lettering it does not leave.
    let habits = [0.0, 0.01, 0.02, 0.03, 0.12, 0.2, 0.2].map(|share| share * size.x * size.y);
    let places = places.into_iter().zip(habits).map(|(at, habit)| (at.clamp(room.min, last), habit));
    let cost = |(at, habit): &(Pos2, f32)| {
        let bar = Rect::from_min_size(*at, size);
        let covered = |of: &Rect| {
            let common = bar.intersect(*of);
            common.width().max(0.0) * common.height().max(0.0)
        };
        let all: f32 = others.iter().map(covered).sum();
        habit + 2.0 * covered(&about) + all + 0.8 * minor.iter().map(covered).sum::<f32>()
    };
    places.min_by(|a, b| cost(a).total_cmp(&cost(b))).map_or(room.min, |(at, _)| at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_make_way_for_each_other() {
        let room = Rect::from_min_max(pos2(0.0, 0.0), pos2(500.0, 500.0));
        let first = free_mark(pos2(100.0, 200.0), &[], room).unwrap();
        assert_eq!(first.bottom(), 200.0 - STEM);
        let second = free_mark(pos2(108.0, 200.0), &[first], room).unwrap();
        assert!(second.bottom() < first.top());
        assert_eq!(free_mark(pos2(100.0, 5.0), &[], room), None);
    }

    #[test]
    fn the_bar_covers_as_little_as_it_can() {
        let room = Rect::from_min_max(pos2(100.0, 60.0), pos2(900.0, 700.0));
        let size = vec2(200.0, 36.0);
        let about = |top: f32, bottom: f32| Rect::from_min_max(pos2(450.0, top), pos2(550.0, bottom));
        let at = |top: f32, bottom: f32| beside(about(top, bottom), size, room, &[], &[]);
        assert_eq!(at(300.0, 400.0), pos2(400.0, 252.0));
        assert_eq!(at(70.0, 400.0), pos2(400.0, 412.0));
        assert_eq!(
            at(-50.0, 2000.0),
            pos2(562.0, 682.0 - 25.0 + 7.0),
            "beside something that is as high as the view"
        );
        assert!(room.contains(at(-50.0, 2000.0)));
        let edge = Rect::from_min_max(pos2(80.0, 300.0), pos2(120.0, 400.0));
        assert_eq!(beside(edge, size, room, &[], &[]).x, 100.0);

        let above = Rect::from_min_max(pos2(400.0, 200.0), pos2(600.0, 295.0));
        let with = |others: &[Rect]| beside(about(300.0, 400.0), size, room, others, &[]);
        assert_eq!(with(&[above]), pos2(400.0, 412.0), "a neighbor behind it");
        let below = above.translate(vec2(0.0, 210.0));
        assert_eq!(with(&[above, below]), pos2(562.0, 332.0));
        let mark = Rect::from_min_max(pos2(489.0, 270.0), pos2(511.0, 292.0));
        assert!(with(&[mark]).y + size.y <= mark.top(), "higher where there is a mark");
        let near = |left: f32| Rect::from_min_max(pos2(left, 100.0), pos2(left + 60.0, 400.0));
        let points = [pos2(100.0, 90.0), pos2(200.0, 90.0), pos2(300.0, 90.0)];
        assert_eq!(clearest(points.into_iter(), &[]), Some(points[0]));
        assert_eq!(clearest(points.into_iter(), &[near(60.0)]), Some(points[1]));
        assert_eq!(clearest(points.into_iter(), &[near(60.0), near(170.0)]), Some(points[2]));
    }
}
