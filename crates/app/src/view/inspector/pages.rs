//! Pages on top of the settings that ask for something: a name for a preset, a long text, the corners of an outline.

use egui::accesskit::Role;
use egui::{Id, ScrollArea, Sense, Shape, Ui, UiBuilder, Vec2, WidgetInfo, pos2, vec2};
use rslicer_config::OptionId;
use rslicer_ui::theme::{Type, colors, focus_ring, radius, row_height, size, space};
use rslicer_ui::{
    Button, Icon, NumberField, Segment, Segments, code_area, icon_button, label, label_color, search_field,
    text_area, text_field, truncated,
};

use super::{footed, padded, scrolled};
use crate::state::catalogue::{Scope, Setting, ValueKind};
use crate::state::placeholders::placeholders;
use crate::state::points::{next_point, points, points_text};
use crate::state::settings_list::Target;
use crate::state::settings_view::LONGEST_TEXT;
use crate::state::stage::{Sheet, Surface};
use crate::view::Shell;

impl Shell {
    /// Asks what a new preset is called and where to list it. All else about it follows from what is open.
    pub(super) fn name_preset(&mut self, ui: &mut Ui, scope: Scope, slot: usize) {
        let (mut body, mut foot) = footed(ui);
        scrolled(&mut body, "Save as preset", |ui| self.preset_to_be(ui, &mut foot, scope, slot));
    }

    fn preset_to_be(&mut self, ui: &mut Ui, foot: &mut Ui, scope: Scope, slot: usize) {
        let c = colors(ui);
        let parent = self.workspace.named(scope, slot).text();
        let count = self.workspace.change_count(scope, slot);
        let offers = self.workspace.offers_for_new(scope);
        let naming = &mut self.settings.naming;
        let hint = "Name of the new preset";
        label(ui, "Name", Type::Heading);
        let field = Id::unique("preset-name");
        let width = ui.available_width();
        let response = text_field(ui, field, hint, &mut naming.name, "Such as “Strong brackets”", width);
        if ui.memory(|m| m.focused().is_none()) {
            response.request_focus();
        }
        let is_left_by = |key| response.lost_focus() && ui.input(|i| i.key_pressed(key));
        let (mut save, mut close) = (is_left_by(egui::Key::Enter), is_left_by(egui::Key::Escape));
        let problem = self.workspace.name_problem(scope, &naming.name);
        if let Some(problem) = problem.filter(|problem| !problem.is_empty()) {
            label_color(ui, problem, Type::Small, c.danger);
        }
        if !offers.is_empty() {
            ui.add_space(space::S);
            label(ui, "List it for", Type::Heading);
            let items: Vec<_> = offers.iter().map(|(_, name)| Segment::new(name)).collect();
            let chosen = offers.iter().position(|(offered, _)| *offered == naming.offered);
            let segments = Segments::new(Id::unique("list-it-for"), "List it for", &items);
            if let Some(picked) = segments.width(width).show(ui, chosen) {
                naming.offered = offers[picked].0;
            }
        }
        ui.add_space(space::S);
        let changes = crate::state::workspace::counted(count, "change");
        let text = format!("Keeps your {changes}, and follows “{parent}” in everything else.");
        label_color(ui, &text, Type::Small, c.ink_2);
        save |= foot.add_enabled(problem.is_none(), Button::raised("Save")).clicked();
        close |= foot.add(Button::quiet("Cancel")).clicked();
        if save {
            self.workspace.save_new_preset(scope, slot, &naming.name, naming.offered);
        } else if close {
            self.workspace.back();
        }
    }

    /// Long text takes the whole panel instead of a dialog.
    pub(super) fn text_page(&mut self, ui: &mut Ui, target: &Target, id: OptionId) {
        let Some(setting) = self.workspace.catalogue.find(id) else { return };
        if self.settings.text.as_ref().is_none_or(|(of, known, _)| (of, *known) != (target, id)) {
            self.settings.text = Some((target.clone(), id, self.workspace.setting_text(target, id)));
        }
        let Some((_, _, text)) = &mut self.settings.text else { return };
        let is_too_long = text.len() > LONGEST_TEXT;
        let (mut body, mut foot) = footed(ui);
        let height = body.available_height();
        let scroll = ScrollArea::vertical().id_salt(("text", id)).auto_shrink([false, false]);
        scroll.show(&mut body, |ui| {
            padded(ui, |ui| {
                ui.spacing_mut().item_spacing.y = space::M;
                if !setting.tip.is_empty() {
                    label_color(ui, setting.tip, Type::Small, colors(ui).ink_2);
                }
                if is_too_long {
                    // An editor lays out all of it, which can take more memory than there is.
                    let warning = "This text is too long to edit here. It begins with:";
                    label_color(ui, warning, Type::Body, colors(ui).warning);
                    label(ui, text, Type::Code);
                } else if setting.is_outline() {
                    outline_editor(ui, setting, text);
                } else {
                    let field = Id::unique("block-text");
                    let width = ui.available_width();
                    let used = ui.cursor().top() - ui.min_rect().top();
                    if is_code(setting) {
                        let line = Type::Code.line_height();
                        let rows = ((height - used - 3.0 * space::INSET) / line).max(4.0) as usize;
                        code_area(ui, field, &setting.title, text, width, rows);
                    } else {
                        text_area(ui, field, &setting.title, text, "", width, 8);
                    }
                }
            });
        });
        let has_sheet = !is_too_long && is_code(setting);
        let done = text_buttons(&mut foot, is_too_long);
        let larger = Button::quiet("Open larger").icon(Icon::Maximize);
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        if has_sheet && foot.with_layout(layout, |ui| ui.add(larger).clicked()).inner {
            self.workspace.show(Surface::Sheet(Sheet::Code));
        }
        if let Some(apply) = done {
            self.leave_text(apply);
        }
    }

    /// Ends the page of a long text.
    fn leave_text(&mut self, apply: bool) {
        if let Some((target, id, text)) = self.settings.text.take()
            && apply
        {
            self.workspace.set_option(&target, id, Some(&text), None);
        }
        self.workspace.back();
    }

    /// The G-code of the page below, with room for its lines and with what it can refer to.
    pub(in crate::view) fn code_sheet(&mut self, ui: &mut Ui) {
        const NAMES: f32 = 248.0;
        let known = self.settings.text.as_ref().and_then(|(_, id, _)| self.workspace.catalogue.find(*id));
        let Some(setting) = known else {
            self.workspace.close_sheet();
            return;
        };
        let c = colors(ui);
        let all = ui.available_rect_before_wrap();
        ui.allocate_rect(all, Sense::hover());
        let foot = all.with_min_y(all.bottom() - size::PRIMARY);
        let body = all.with_max_y(foot.top() - space::L);
        let left = body.with_max_x(body.right() - NAMES - space::XL);
        let right = body.with_min_x(body.right() - NAMES);
        let field = Id::unique("code-large");
        let mut child = ui.new_child(UiBuilder::new().max_rect(left).id_salt("code"));
        child.spacing_mut().item_spacing.y = space::S;
        truncated(&mut child, &setting.title, Type::Strong, c.ink);
        if let Some((.., text)) = &mut self.settings.text {
            let room = child.available_size();
            numbered_code(&mut child, field, &setting.title, text, room);
        }
        let mut child = ui.new_child(UiBuilder::new().max_rect(right).id_salt("names"));
        child.spacing_mut().item_spacing.y = space::S;
        if let Some(name) = self.names_for_code(&mut child, setting.id)
            && let Some((.., text)) = &mut self.settings.text
        {
            insert_at_caret(ui, field, text, &format!("{{{name}}}"));
        }
        let row = egui::Layout::left_to_right(egui::Align::Center);
        let mut foot = ui.new_child(UiBuilder::new().max_rect(foot).layout(row).id_salt("buttons"));
        foot.spacing_mut().item_spacing.x = space::M;
        if let Some(apply) = text_buttons(&mut foot, false) {
            self.workspace.close_sheet();
            self.leave_text(apply);
        }
    }

    /// What templates can refer to. Returns the one that was clicked.
    fn names_for_code(&mut self, ui: &mut Ui, id: OptionId) -> Option<&'static str> {
        let c = colors(ui);
        label(ui, "Placeholders", Type::Strong);
        let hint = "Find a placeholder";
        let width = ui.available_width();
        search_field(ui, Id::unique("placeholder-search"), hint, &mut self.settings.placeholder, hint, width);
        let found = placeholders(id, &self.settings.placeholder);
        if found.is_empty() {
            label_color(ui, "Nothing matches", Type::Small, c.ink_2);
        }
        let mut picked = None;
        ScrollArea::vertical().id_salt("placeholders").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for one in found {
                let (_, rect) = ui.allocate_space(vec2(ui.available_width(), size::TARGET));
                let response = ui.interact(rect, Id::unique(("placeholder", one.name)), Sense::click());
                response
                    .widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Insert {}", one.name)));
                if response.hovered() {
                    ui.painter().rect_filled(rect, radius::CONTROL, c.hover);
                }
                let inside = rect.shrink2(vec2(space::S, 0.0));
                let row = egui::Layout::left_to_right(egui::Align::Center);
                let mut child = ui.new_child(UiBuilder::new().max_rect(inside).layout(row));
                truncated(&mut child, one.name, Type::Code, c.ink);
                focus_ring(ui, &response, rect);
                if response.on_hover_text(one.about).clicked() {
                    picked = Some(one.name);
                }
            }
        });
        picked
    }
}

fn is_code(setting: &Setting) -> bool {
    setting.kind == ValueKind::Block && setting.name != "notes.text"
}

/// What ends a text: whether it applies.
fn text_buttons(ui: &mut Ui, is_too_long: bool) -> Option<bool> {
    let apply = !is_too_long && ui.add(Button::raised("Apply")).clicked();
    let cancel = ui.add(Button::quiet(if is_too_long { "Close" } else { "Cancel" })).clicked();
    apply.then_some(true).or(cancel.then_some(false))
}

/// G-code with the numbers of its lines, which are as long as they are.
fn numbered_code(ui: &mut Ui, id: Id, name: &str, text: &mut String, room: Vec2) {
    let c = colors(ui);
    let line = Type::Code.line_height();
    let count = text.split('\n').count();
    let digits = count.to_string().len().max(2);
    let font = Type::Code.font();
    let digit = ui.painter().layout_no_wrap("0".into(), font.clone(), c.ink_3).size().x;
    let gutter = digits as f32 * digit + 2.0 * space::M;
    let (frame, _) = ui.allocate_exact_size(room, Sense::hover());
    ui.painter().rect_filled(frame, radius::CONTROL, c.sunken);
    let mut child = ui.new_child(UiBuilder::new().max_rect(frame.shrink(space::HAIR)).id_salt("lines"));
    ScrollArea::both().id_salt(id).auto_shrink([false, false]).show(&mut child, |ui| {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let numbers = ui.allocate_space(vec2(gutter, count as f32 * line + 2.0 * space::S)).1;
            let field = egui::TextEdit::multiline(text)
                .id(id)
                .font(egui::FontSelection::from(font.clone()))
                .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, space::S as i8)))
                .desired_width(f32::INFINITY)
                .desired_rows((room.y / line) as usize - 1)
                .show(ui);
            let spoken = field.response.clone();
            spoken.widget_info(|| WidgetInfo {
                label: Some(name.into()),
                ..WidgetInfo::text_edit(true, "", "", "")
            });
            // Beside the rows as they were laid out, of which only those in view are drawn.
            let seen = ui.clip_rect().y_range();
            let mut number = 1;
            let mut is_first = true;
            for row in &field.galley.rows {
                let y = field.galley_pos.y + row.rect().center().y;
                if is_first && seen.contains(y) {
                    let at = pos2(numbers.right() - space::M, y);
                    let align = egui::Align2::RIGHT_CENTER;
                    ui.painter().text(at, align, number.to_string(), font.clone(), c.ink_3);
                }
                is_first = row.ends_with_newline;
                number += usize::from(is_first);
            }
        });
    });
}

/// Puts a text where somebody types, and the caret after it.
fn insert_at_caret(ui: &Ui, field: Id, text: &mut String, new: &str) {
    use egui::text::{CCursor, CCursorRange};
    let mut state = egui::TextEdit::load_state(ui.ctx(), field).unwrap_or_default();
    let end = text.chars().count();
    let range = state.cursor.char_range().map_or([end, end], |range| {
        let [from, to] = range.sorted_cursors();
        [from, to].map(|cursor| usize::from(cursor.index).min(end))
    });
    let byte = |at: usize| text.char_indices().nth(at).map_or(text.len(), |(byte, _)| byte);
    text.replace_range(byte(range[0])..byte(range[1]), new);
    let after = CCursor::new(range[0] + new.chars().count());
    state.cursor.set_char_range(Some(CCursorRange::one(after)));
    egui::TextEdit::store_state(ui.ctx(), field, state);
    ui.memory_mut(|m| m.request_focus(field));
}

/// The corners of an outline, with a picture of what they come to.
fn outline_editor(ui: &mut Ui, setting: &Setting, text: &mut String) {
    const PICTURE: f32 = 140.0;
    let c = colors(ui);
    let mut corners = points(text);
    let (frame, _) = ui.allocate_exact_size(vec2(ui.available_width(), PICTURE), Sense::hover());
    ui.painter().rect_filled(frame, radius::CARD, c.sunken);
    let ends = |axis: usize| {
        let of_axis = corners.iter().map(|corner| corner[axis] as f32);
        of_axis.fold((f32::MAX, f32::MIN), |(low, high), at| (low.min(at), high.max(at)))
    };
    let ((left, right), (front, back)) = (ends(0), ends(1));
    if corners.len() > 1 {
        let inside = frame.shrink(space::XL);
        let scale = (inside.width() / (right - left).max(1.0)).min(inside.height() / (back - front).max(1.0));
        let middle = pos2((left + right) / 2.0, (front + back) / 2.0);
        // Seen from above, with the front of the printer below.
        let place = |corner: &[f64; 2]| {
            let from = vec2(corner[0] as f32 - middle.x, middle.y - corner[1] as f32);
            frame.center() + from * scale
        };
        let line = egui::Stroke::new(1.5, c.accent);
        ui.painter().add(Shape::closed_line(corners.iter().map(place).collect(), line));
        for (i, corner) in corners.iter().enumerate().take(24) {
            ui.painter().circle_filled(place(corner), 3.0, c.accent);
            if corners.len() <= 8 {
                let at = place(corner) + (frame.center() - place(corner)).normalized() * 11.0;
                let font = Type::Caption.font();
                ui.painter().text(at, egui::Align2::CENTER_CENTER, (i + 1).to_string(), font, c.ink_2);
            }
        }
    }
    let mut is_changed = false;
    let mut gone = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = space::HAIR;
        for (i, corner) in corners.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::S;
                let (number, _) = ui.allocate_exact_size(vec2(size::TARGET, row_height(ui)), Sense::hover());
                let font = Type::Small.font();
                ui.painter().text(
                    number.center(),
                    egui::Align2::CENTER_CENTER,
                    (i + 1).to_string(),
                    font,
                    c.ink_2,
                );
                let width = (ui.available_width() - size::TARGET - 2.0 * space::S) / 2.0;
                for (axis, unit) in ["x", "y"].into_iter().enumerate() {
                    let name = format!("Point {}, {unit}", i + 1);
                    let field = NumberField::new(&name, &mut corner[axis]).unit(unit).width(width);
                    is_changed |= field.show(ui, Id::unique((setting.name, i, axis))).changed();
                }
                if icon_button(ui, Icon::X, &format!("Remove point {}", i + 1)).clicked() {
                    gone = Some(i);
                }
            });
        }
    });
    if let Some(gone) = gone {
        corners.remove(gone);
        is_changed = true;
    }
    if ui.add(Button::quiet("Add a point").icon(Icon::Plus).compact()).clicked() {
        corners.push(next_point(&corners));
        is_changed = true;
    }
    if is_changed {
        *text = points_text(&corners);
    }
}
