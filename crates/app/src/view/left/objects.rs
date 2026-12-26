//! The objects of the plate, as a tree.

use std::collections::HashMap;

use egui::{
    DragAndDrop, EventFilter, Id, Key, Modifiers, Rect, Sense, Stroke, Ui, UiBuilder, Vec2, pos2, vec2,
};
use rslicer_model::ObjectId;
use rslicer_ui::theme::{Type, colors, focus_ring, radius, row_height, size, space};
use rslicer_ui::{
    Button, Icon, NAME_INSET, ScrollArea, TreeRow, icon_button, label_color, paint_swatch, search_field,
};

use super::plates::ghost;
use super::{ROW_MARGIN, header, region_id, wide};
use crate::engine::Severity;
use crate::state::command::Command;
use crate::state::menus::Choice;
use crate::state::stage::Side;
use crate::state::tree::{Facts, Go, Held, Line, MANY_TROUBLES, Node, Pick, Renamed, Trouble};
use crate::state::workspace::counted;
use crate::view::{Region, Shell, command_button, menus, rgb};

fn row_id(line: &Line) -> Id {
    Id::unique(("object row", line.node))
}

/// The rows of a list that can be seen: files can bring hundreds of thousands.
fn in_view(ui: &Ui, count: usize) -> std::ops::Range<usize> {
    // Some more, so that the keyboard finds the next one.
    const MORE: f32 = 4.0;
    let (top, seen, height) = (ui.cursor().top(), ui.clip_rect(), row_height(ui));
    let first = (((seen.top() - top) / height - MORE).max(0.0) as usize).min(count);
    let end = (((seen.bottom() - top) / height + MORE).max(0.0) as usize).clamp(first, count);
    first..end
}

/// The field that searches the objects.
fn object_filter() -> Id {
    Id::unique("object-filter")
}

impl Shell {
    /// While the keyboard is in a list of objects that can be searched, that is what *Find* means. Returns whether it does.
    pub(in crate::view) fn finds_objects(&self, ctx: &egui::Context, command: Command) -> bool {
        let w = &self.workspace;
        let is_among = self.left.focused.is_some() && w.panel(Side::Left).is_some() && w.has_object_filter();
        let finds = command == Command::FindSetting && is_among;
        if finds {
            ctx.memory_mut(|m| m.request_focus(object_filter()));
        }
        finds
    }

    /// `top` is where the list begins, for telling how high it wants to be.
    pub(super) fn objects(&mut self, ui: &mut Ui, top: f32) {
        let troubles = self.workspace.troubles();
        wide(ui, |ui| {
            let many = (troubles.len() >= MANY_TROUBLES).then(|| format!("{} with problems", troubles.len()));
            header(ui, "Objects", many.as_deref(), |ui| {
                let add = icon_button(ui, Icon::Plus, "Add object");
                rslicer_ui::menu(&add).show(|ui| {
                    let entries = self.workspace.adding();
                    menus::entries(ui, &mut self.workspace, &entries);
                });
                command_button(ui, &mut self.workspace, Command::Arrange);
            });
            if self.workspace.has_object_filter() {
                ui.add_space(space::HAIR);
                let query = &mut self.workspace.tree.query;
                let hint = "Find an object";
                let width = ui.available_width();
                search_field(ui, object_filter(), hint, query, hint, width);
                ui.add_space(space::HAIR);
            }
        });
        let lines = self.workspace.tree_lines();
        let height = row_height(ui);
        self.row_keys(ui);
        let room = ui.available_height();
        let mut scroll = ScrollArea::vertical().id_salt("objects").auto_shrink([false, false]);
        // Its share is decided by what is in it.
        scroll = scroll.min_scrolled_height(0.0);
        let is_narrow = ui.available_width() < NARROW;
        self.left.usual_filament = is_narrow.then(|| self.workspace.usual_filament()).flatten();
        if let Some(wanted) = self.workspace.tree.take_wanted()
            && let Some(at) = lines.iter().position(|line| line.node == wanted)
        {
            let at = at as f32 * height;
            // As little as it takes.
            let offset = self.left.list_offset.min(at).max(at + 2.0 * height - room).max(0.0);
            scroll = scroll.vertical_scroll_offset(offset);
        }
        let header = ui.cursor().top() - top;
        let output = scroll.show(ui, |ui| {
            let frame = egui::Frame::new().inner_margin(egui::Margin::symmetric(ROW_MARGIN as i8, 0));
            frame.show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                self.object_rows(ui, &lines, &troubles);
            });
            self.rest_of_list(ui, lines.last());
        });
        self.left.list_offset = output.state.clamped_offset().y;
        // Without rows there are words, on two lines at most.
        let rows = if lines.is_empty() { 2 } else { lines.len() };
        self.left.list_height = header + rows as f32 * height + space::S;
    }

    fn object_rows(&mut self, ui: &mut Ui, lines: &[Line], troubles: &HashMap<ObjectId, Trouble>) {
        if lines.is_empty() {
            self.no_rows(ui);
            return self.begins(Region::Left, region_id());
        }
        // Tab stops at one row. It is the one that was left, or the first one that is selected.
        let focused = self.left.focused.and_then(|node| lines.iter().position(|line| line.node == node));
        let height = row_height(ui);
        let seen = in_view(ui, lines.len());
        let stop = focused.unwrap_or_else(|| {
            let is_selected =
                |line: &Line| self.workspace.facts(line, troubles).is_some_and(|facts| facts.is_selected);
            seen.clone().find(|at| is_selected(&lines[*at])).unwrap_or(seen.start)
        });
        self.begins(Region::Left, row_id(&lines[stop.min(lines.len() - 1)]));
        let skip = |ui: &mut Ui, rows: usize| {
            if rows > 0 {
                ui.allocate_space(vec2(ui.available_width(), rows as f32 * height));
            }
        };
        skip(ui, seen.start);
        self.left.focused = None;
        for at in seen.clone() {
            let next = lines[at + 1..].iter().find(|line| line.depth == 0);
            self.row(ui, &lines[at], next, at == stop, troubles);
        }
        skip(ui, lines.len() - seen.end);
    }

    fn no_rows(&mut self, ui: &mut Ui) {
        ui.add_space(space::XS);
        // As high as the button, so that the words stand on one line with it.
        ui.spacing_mut().interact_size.y = row_height(ui);
        ui.horizontal_wrapped(|ui| {
            ui.add_space(space::S);
            ui.spacing_mut().item_spacing.x = space::XS;
            let ink = colors(ui).ink_2;
            if !self.workspace.tree.query.trim().is_empty() {
                label_color(ui, "No object has this name.", Type::Body, ink);
                return;
            }
            label_color(ui, "Nothing on this plate yet.", Type::Body, ink);
            if ui.add(Button::link("Open…")).clicked() {
                self.workspace.run(Command::Open);
            }
        });
    }

    /// The empty part below the rows: a click deselects, and what is dropped there goes to the end.
    fn rest_of_list(&mut self, ui: &mut Ui, last: Option<&Line>) {
        let rest = ui.available_rect_before_wrap();
        let space = ui.interact(rest, region_id(), Sense::click());
        ui.ctx().accesskit_node_builder(space.id, |node| {
            node.set_role(egui::accesskit::Role::Group);
            node.set_label("Objects");
        });
        if space.clicked() {
            self.workspace.run(Command::Deselect);
        }
        if last.is_none_or(|line| line.node == Node::Parked) {
            return;
        }
        if space.dnd_hover_payload::<Held>().is_some_and(|held| is_order(&held)) {
            landing(ui, rest.x_range().shrink(ROW_MARGIN), rest.top());
        }
        if space.dnd_release_payload::<Held>().is_some_and(|held| is_order(&held)) {
            self.workspace.put_objects(None);
        }
    }

    /// Up and Down choose the row above and below, with Shift both and with Command none.
    fn row_keys(&mut self, ui: &Ui) {
        let Some(node) = self.left.focused else { return };
        let lines = self.workspace.tree_lines();
        let Some(line) = lines.iter().find(|line| line.node == node) else { return };
        let id = row_id(line);
        if !ui.memory(|m| m.has_focus(id)) {
            return;
        }
        let filter = EventFilter { horizontal_arrows: true, vertical_arrows: true, ..EventFilter::default() };
        ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
        let page = (ui.available_height() / row_height(ui)).max(2.0) as isize - 1;
        let is_open = line.is_open == Some(true);
        let mut pressed = None;
        for (modifiers, how) in [
            (Modifiers::SHIFT, Some(Pick::Through)),
            (Modifiers::COMMAND, None),
            (Modifiers::NONE, Some(Pick::Only)),
        ] {
            ui.input_mut(|i| {
                let mut on = |key, go| {
                    if pressed.is_none() && i.consume_key(modifiers, key) {
                        pressed = Some((go, how));
                    }
                };
                on(Key::ArrowUp, Go::By(-1));
                on(Key::ArrowDown, Go::By(1));
                on(Key::PageUp, Go::By(-page));
                on(Key::PageDown, Go::By(page));
                on(Key::Home, Go::First);
                on(Key::End, Go::Last);
                // What is open closes first, which the row itself does.
                if !is_open && line.depth > 0 {
                    on(Key::ArrowLeft, Go::Parent);
                }
            });
        }
        let Some((go, how)) = pressed else { return };
        let Some(to) = self.workspace.neighbor(node, go) else { return };
        if let Some(how) = how {
            self.workspace.pick(to, how);
        }
        self.workspace.tree.bring(to);
        self.left.focused = Some(to);
        if let Some(line) = lines.iter().find(|line| line.node == to) {
            ui.memory_mut(|m| m.request_focus(row_id(line)));
        }
    }

    fn row(
        &mut self,
        ui: &mut Ui,
        line: &Line,
        next: Option<&Line>,
        is_stop: bool,
        troubles: &HashMap<ObjectId, Trouble>,
    ) {
        let Some(mut facts) = self.workspace.facts(line, troubles) else { return };
        // The name needs the room more than what most rows would say.
        facts.filament.take_if(|slot| self.left.usual_filament == Some(*slot));
        let c = colors(ui);
        let height = row_height(ui);
        let place = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), height));
        if line.node == Node::Parked {
            let (rect, _) = ui.allocate_exact_size(place.size(), Sense::hover());
            let mut ui = ui.new_child(UiBuilder::new().max_rect(rect.shrink2(vec2(space::S, space::S))));
            label_color(&mut ui, &facts.name, Type::Caption, c.ink_2);
            return;
        }
        let renamed = match line.node {
            Node::Object(id) => Some(Renamed::Object(id)),
            Node::Part(id) => Some(Renamed::Part(id)),
            _ => None,
        };
        let is_renamed = |renaming: &crate::state::tree::Renaming| Some(renaming.what) == renamed;
        let id = row_id(line);
        if self.workspace.tree.renaming.as_ref().is_some_and(is_renamed) {
            let row =
                TreeRow::new(id, "").depth(line.depth).expanded(line.is_open).selected(facts.is_selected);
            let place = row.icon(facts.icon, c.ink_2).show(ui).text;
            let place = Rect::from_center_size(place.center(), vec2(place.width(), size::TARGET));
            let style = if facts.is_selected { Type::Strong } else { Type::Body };
            return self.name_field(ui, "Name", place.expand2(vec2(NAME_INSET, 0.0)), style);
        }

        let is_hovered = ui.rect_contains_pointer(place) && !DragAndDrop::has_any_payload(ui.ctx());
        // The focus may be on one of the marks, which must not vanish under it.
        let is_in_row = MARKS.iter().any(|one| ui.memory(|m| m.has_focus(mark_id(line.node, one))));
        let has_printer = facts.is_printed.is_some_and(|is_printed| {
            !is_printed
                || is_hovered
                || (is_in_row || ui.memory(|m| m.has_focus(id))) && rslicer_ui::theme::focus_visible(ui.ctx())
        });
        let marks = [facts.filament.is_some(), facts.trouble.is_some(), has_printer];
        let marks = marks.iter().filter(|is_there| **is_there).count() as f32 * size::TARGET;
        let room = marks + if facts.own_settings > 0 { count_width(facts.own_settings) } else { 0.0 };
        let is_skipped = facts.is_printed == Some(false);
        let row = TreeRow::new(id, &facts.name)
            .depth(line.depth)
            .expanded(line.is_open)
            .selected(facts.is_selected)
            .icon(facts.icon, c.ink_2)
            .detail(&facts.detail)
            .muted(is_skipped)
            .tab_stop(is_stop)
            .trailing(room)
            .show(ui);
        // Tab goes on to the marks of the row that has the focus, and to no others.
        row.buttons(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            self.marks(ui, line, &facts, [has_printer, troubles.len() >= MANY_TROUBLES], is_stop);
        });
        if row.toggled {
            self.workspace.toggle_branch(line.node);
        }
        let row = row.row;
        if row.has_focus() || is_in_row {
            self.left.focused = Some(line.node);
        }
        if row.clicked() {
            let how = ui.input(|i| match i.modifiers {
                m if m.shift => Pick::Through,
                m if m.command => Pick::Toggle,
                _ => Pick::Only,
            });
            self.workspace.pick(line.node, how);
            row.request_focus();
            self.left.focused = Some(line.node);
        }
        if row.double_clicked()
            && let Some(renamed) = renamed
        {
            self.workspace.begin_renaming(renamed);
        }
        if row.secondary_clicked() {
            self.workspace.hold(line);
        }
        if row.drag_started() {
            let held = self.workspace.hold(line);
            row.dnd_set_drag_payload(held);
        }
        if row.dragged() {
            let count = self.workspace.selected_objects().len();
            let text = if count > 1 { counted(count, "object") } else { facts.name.clone() };
            ghost(ui, facts.icon, &text);
        }
        if let Node::Object(object) = line.node {
            self.receive(ui, &row, object, next);
        }
        if let Node::Range(..) = line.node {
            ui.ctx().accesskit_node_builder(row.id, |node| node.set_description("Height range"));
        }
        rslicer_ui::context_menu(&row).show(|ui| {
            let entries = self.workspace.object_menu();
            menus::entries(ui, &mut self.workspace, &entries);
        });
    }

    /// Objects that are dropped on the upper half of a row go before it, and on the lower half behind it.
    fn receive(&mut self, ui: &Ui, row: &egui::Response, object: ObjectId, next: Option<&Line>) {
        let is_order = |held: std::sync::Arc<Held>| is_order(&held);
        let is_upper = ui.input(|i| i.pointer.latest_pos()).is_some_and(|at| at.y < row.rect.center().y);
        let before = match next.map(|line| line.node) {
            _ if is_upper => Some(object),
            Some(Node::Object(next)) => Some(next),
            _ => None,
        };
        if row.dnd_hover_payload::<Held>().is_some_and(is_order) {
            landing(ui, row.rect.x_range(), if is_upper { row.rect.top() } else { row.rect.bottom() });
        }
        if row.dnd_release_payload::<Held>().is_some_and(is_order) {
            self.workspace.put_objects(before);
        }
    }

    /// What stands at the end of a row, from the right: its filament, what is wrong with it, how many settings are its own, and
    /// whether it is printed. Problems are only dots where there are many.
    fn marks(
        &mut self,
        ui: &mut Ui,
        line: &Line,
        facts: &Facts,
        [has_printer, is_crowded]: [bool; 2],
        is_stop: bool,
    ) {
        let c = colors(ui);
        let node = line.node;
        if let Some(slot) = facts.filament {
            let color = rgb(crate::state::project::color(self.workspace.document(), slot));
            let name = format!("Filament {}", slot + 1);
            let response = mark(ui, mark_id(node, MARKS[0]), size::TARGET, &name, is_stop, |ui, rect| {
                let place = Rect::from_center_size(rect.center(), Vec2::splat(size::SWATCH));
                paint_swatch(ui, place, color, &(slot + 1).to_string());
            });
            if response.clicked() {
                self.workspace.hold(line);
            }
            rslicer_ui::menu(&response).show(|ui| self.swatch_menu(ui));
            response.on_hover_text(format!("{name}: {}", self.workspace.presets().filament_name(slot)));
        }
        if let (Some(trouble), Node::Object(object)) = (&facts.trouble, node) {
            let (icon, ink) = match trouble.severity {
                Severity::Error => (Icon::OctagonX, c.danger),
                _ => (Icon::TriangleAlert, c.warning),
            };
            let name = format!("Show the problem: {}", trouble.text);
            let response = mark(ui, mark_id(node, MARKS[1]), size::TARGET, &name, is_stop, |ui, rect| {
                if is_crowded {
                    ui.painter().circle_filled(rect.center(), size::DOT / 2.0, ink);
                } else {
                    icon.paint(ui.painter(), rect.center(), size::ICON, ink);
                }
            });
            if response.on_hover_text(&trouble.text).clicked() {
                self.workspace.show_trouble(object);
            }
        }
        if facts.own_settings > 0 {
            let about = format!("{} of its own", counted(facts.own_settings, "setting"));
            let width = count_width(facts.own_settings);
            let response = mark(ui, mark_id(node, MARKS[2]), width, &about, is_stop, |ui, rect| {
                let (painter, font) = (ui.painter(), Type::Caption.font());
                let end = rect.right_center() - vec2(space::XS, 0.0);
                let count = facts.own_settings.to_string();
                let text = painter.text(end, egui::Align2::RIGHT_CENTER, count, font, c.accent);
                let icon = pos2(text.left() - space::HAIR - size::ICON_SMALL / 2.0, end.y);
                Icon::SlidersHorizontal.paint(painter, icon, size::ICON_SMALL, c.accent);
            });
            if response.on_hover_text(&about).clicked() {
                self.workspace.hold(line);
                self.workspace.show_own_settings();
            }
        }
        if has_printer {
            let is_printed = facts.is_printed != Some(false);
            let (ink, name) = if is_printed { (c.ink_3, "Do not print it") } else { (c.ink, "Print it") };
            let response = mark(ui, mark_id(node, MARKS[3]), size::TARGET, name, is_stop, |ui, rect| {
                Icon::Ban.paint(ui.painter(), rect.center(), size::ICON, ink);
            });
            if response.on_hover_text(name).clicked() {
                self.workspace.pick(node, Pick::Only);
                self.workspace.run(Command::TogglePrintable);
            }
        }
    }

    /// The filaments of the project, for what is selected.
    fn swatch_menu(&mut self, ui: &mut Ui) {
        let supplies = self.workspace.supplies(&self.printers);
        let now = self.workspace.selected_filament();
        if let Some(slot) = menus::filaments(ui, &self.workspace, &supplies, now) {
            self.workspace.choose(Choice::Filament(slot));
        }
    }
}

/// Panels narrower than this have only the filaments that are not the usual one.
const NARROW: f32 = 220.0;

/// The marks of a row, from the right.
const MARKS: [&str; 4] = ["filament", "trouble", "settings", "printer"];

fn mark_id(node: Node, mark: &str) -> Id {
    Id::unique(("mark", node, mark))
}

/// Room for how many settings something has of its own, beside their icon.
fn count_width(count: usize) -> f32 {
    /// Of a digit in a caption.
    const DIGIT: f32 = 7.0;
    2.0 * space::XS + size::ICON_SMALL + space::HAIR + DIGIT * count.to_string().len() as f32
}

/// A small button in a row.
fn mark(
    ui: &mut Ui,
    id: Id,
    width: f32,
    name: &str,
    is_stop: bool,
    paint: impl FnOnce(&Ui, Rect),
) -> egui::Response {
    let (_, rect) = ui.allocate_space(vec2(width, size::TARGET));
    let sense = if is_stop { Sense::click() } else { Sense::click() - Sense::FOCUSABLE };
    let response = ui.interact(rect, id, sense);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    if response.hovered() {
        ui.painter().rect_filled(rect, radius::CONTROL, colors(ui).press);
    }
    paint(ui, rect);
    focus_ring(ui, &response, rect.shrink(1.0));
    response
}

fn is_order(held: &Held) -> bool {
    matches!(held, Held::Copies(copies) if !copies.is_empty())
}

/// Where dragged rows would go.
fn landing(ui: &Ui, x: egui::Rangef, y: f32) {
    ui.painter().hline(x, y, Stroke::new(2.0, colors(ui).accent));
}
