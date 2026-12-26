//! One setting: its name, a control that fits what it is, and what it differs from.

use egui::accesskit::Role;
use egui::{Color32, Id, Key, Modifiers, Rect, Response, Sense, Ui, WidgetInfo, vec2};
use rslicer_config::text;
use rslicer_ui::theme::{Type, colors, radius, row_height, size, space};
use rslicer_ui::{
    Button, Choice, Draft, Explanation, Icon, MenuItem, NumberField, Picture, Select, SelectItem, Thumbnail,
    explain, expr, icon_button, menu_divider, switch, thumbnails, truncated, value_field,
};

use super::pictures;
use crate::state::catalogue::{self, Setting, ValueKind};
use crate::state::guide;
use crate::state::guide::effects::effects;
use crate::state::points::{points, points_text};
use crate::state::settings_list::{Row, Target};
use crate::view::bytes;

/// Longer texts get the large editor, in bytes: more does not fit into a row.
const LONGEST_LINE: usize = 80;
/// How much of a row its value may take, so that the name stays readable.
const VALUE: f32 = 0.5;
/// The pictures of a choice with their names, and the room below them.
const PICTURES: f32 = 52.0 + space::S;
/// What a picture needs beside others to have a readable name.
const PICTURE: f32 = 62.0;
/// A line below a row.
const LINE: f32 = Type::Body.line_height();

/// As much of the text as is this wide.
fn fitting(ui: &Ui, text: &str, width: f32) -> String {
    // More than that fits nowhere, and measuring takes time.
    let text = text.char_indices().nth(LONGEST_LINE).map_or(text, |(end, _)| &text[..end]);
    let measure =
        |text: String| ui.painter().layout_no_wrap(text, Type::Body.font(), Color32::BLACK).size().x;
    if measure(text.to_owned()) <= width {
        return text.to_owned();
    }
    // In order of length, so the longest that fits can be searched for.
    let ends: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
    let fits = ends.partition_point(|end| measure(format!("{}…", &text[..*end])) <= width);
    format!("{}…", text[..ends[fits.saturating_sub(1)]].trim_end())
}

/// What was done with a row.
#[derive(Clone, PartialEq, Debug)]
pub enum RowAction {
    Set(String),
    /// Part of a drag; joined with the others into one undo step.
    Drag(String),
    DragEnded,
    Revert,
    /// Stop following the printer.
    Own,
    /// Open the page for what needs more room.
    Edit,
    /// Ask where the value is from.
    From,
    Pin,
    /// Moves a pinned setting up or down by one.
    Nudge(bool),
    /// A pinned setting is held, or was dropped, at this height.
    Hold(f32),
    Drop(f32),
}

/// Where a setting is listed. It can be on show in several places at once.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Whence {
    List,
    Pinned,
    Dial,
    /// Below the result in Preview.
    Changed,
}

impl Whence {
    const ALL: [Self; 4] = [Self::List, Self::Pinned, Self::Dial, Self::Changed];
}

pub struct ShownSetting<'a> {
    pub setting: &'a Setting,
    pub row: &'a Row,
    pub target: &'a Target,
    pub whence: Whence,
    /// Use the name that stands on its own.
    pub is_alone: bool,
    /// Beside a changed name: "was 15%".
    pub note: &'a str,
    /// A line below, such as where a search result lives.
    pub place: &'a str,
    /// Why the value cannot be used, if so.
    pub invalid: Option<&'a str>,
    /// Why the setting does nothing now, if so.
    pub idle: Option<&'static str>,
    pub is_pinned: bool,
    /// Where a pinned one can go: up and down.
    pub moves: [bool; 2],
    /// Values to choose from by name although the setting is a number, such as filaments.
    pub named: Option<&'a [(String, String)]>,
    /// 0 to 1, fading: the row was just looked for.
    pub glow: f32,
}

fn row_id(name: &str, target: &Target, whence: Whence) -> Id {
    Id::unique(("setting", name, target, whence))
}

/// Whether somebody types in the control of a setting.
pub fn is_typed_in(field: Id, name: &str, target: &Target) -> bool {
    Whence::ALL.into_iter().any(|whence| {
        let id = row_id(name, target, whence);
        field == id.with("text") || field == id.with("number") || field == id.with("y")
    })
}

/// How high a setting is in a list, without drawing it.
pub fn height(ui: &Ui, setting: &Setting, value: &str, has_place: bool, is_invalid: bool) -> f32 {
    let below = if has_pictures(setting, value) { PICTURES } else { 0.0 };
    let lines = f32::from(u8::from(has_place) + u8::from(is_invalid));
    row_height(ui) + below + lines * LINE
}

fn has_pictures(setting: &Setting, value: &str) -> bool {
    setting.kind == ValueKind::Choice && value != text::NIL && pictures::first(setting.name).is_some()
}

impl ShownSetting<'_> {
    fn id(&self) -> Id {
        row_id(self.setting.name, self.target, self.whence)
    }

    pub fn show(&self, ui: &mut Ui) -> Option<RowAction> {
        let c = colors(ui);
        let id = self.id();
        if self.glow > 0.0 {
            let high =
                height(ui, self.setting, &self.row.value, !self.place.is_empty(), self.invalid.is_some());
            let place = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), high));
            ui.painter().rect_filled(place, radius::CONTROL, c.accent_soft.gamma_multiply(self.glow));
        }
        let title = if self.is_alone { self.setting.title.as_str() } else { self.setting.label };
        let most = ui.available_width() * VALUE;
        let is_override = self.target.is_override();
        let mut line = rslicer_ui::SettingRow::new(id, title)
            .changed(self.row.changed)
            .inherited(is_override && !self.row.changed)
            .note(if self.note.is_empty() {
                self.setting.meaning(&self.row.value).unwrap_or("")
            } else {
                self.note
            })
            .pinned(self.is_pinned)
            .idle(self.idle)
            .explained();
        if self.setting.kind == ValueKind::Bool {
            line = line.padded();
        }
        let shown = line.show(ui, |ui, ink| self.control(ui, id, most, ink));
        let (control, mut action) = shown.inner;
        if shown.is_reverted {
            action = Some(RowAction::Revert);
        } else if shown.is_pin_toggled {
            action = Some(RowAction::Pin);
        } else if shown.name.clicked() {
            action = Some(RowAction::From);
        }
        if has_pictures(self.setting, &self.row.value) {
            action = self.pictures(ui, id).or(action);
        }
        for (text, ink) in [(self.place, c.ink_3), (self.invalid.unwrap_or(""), c.danger)] {
            if !text.is_empty() {
                caption(ui, text, ink);
            }
        }
        if self.whence == Whence::Pinned {
            action = self.hold(ui, &shown.name).or(action);
        }
        let row = shown.row.union(shown.name);
        action = self.menu(ui, &row, &control).or(action);
        if control.has_focus() && ui.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::F1)) {
            action = Some(RowAction::From);
        }
        let is_asked = control.has_focus() && ui.input(|i| i.key_down(Key::F1) && !i.modifiers.shift);
        self.explain(row, is_asked);
        action
    }

    /// Pinned settings go where they are dragged.
    fn hold(&self, ui: &mut Ui, name: &Response) -> Option<RowAction> {
        let grip = ui.interact(name.rect, self.id().with("hold"), Sense::drag() - Sense::FOCUSABLE);
        let y = grip.interact_pointer_pos()?.y;
        if grip.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            return Some(RowAction::Hold(y));
        }
        grip.drag_stopped().then_some(RowAction::Drop(y))
    }

    fn menu(&self, ui: &Ui, row: &Response, control: &Response) -> Option<RowAction> {
        let by_key = control.has_focus() && ui.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::F10));
        // Opened by a key it hangs from the row, otherwise from the pointer.
        let hangs = self.id().with("menu-hangs");
        if by_key || row.secondary_clicked() {
            ui.data_mut(|d| d.insert_temp(hangs, by_key));
        }
        let popup = if ui.data(|d| d.get_temp(hangs)).unwrap_or(false) {
            rslicer_ui::menu(row).open_memory(by_key.then_some(egui::SetOpenCommand::Bool(true)))
        } else {
            rslicer_ui::context_menu(row)
        };
        let shown = popup.show(|ui| {
            ui.set_min_width(200.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut action = None;
            let mut item = |ui: &mut Ui, icon, text: &str, is_enabled: bool, what: RowAction| {
                let item = ui.add_enabled_ui(is_enabled, |ui| MenuItem::new(text).icon(icon).show(ui)).inner;
                if by_key && what == RowAction::Pin {
                    item.request_focus();
                }
                if item.clicked() {
                    action = Some(what);
                    ui.close();
                }
            };
            let pin = if self.is_pinned { "Unpin" } else { "Pin to Essentials" };
            item(ui, Icon::Star, pin, true, RowAction::Pin);
            if self.is_pinned && self.moves != [false; 2] {
                item(ui, Icon::ArrowUp, "Move up", self.moves[0], RowAction::Nudge(true));
                item(ui, Icon::ArrowDown, "Move down", self.moves[1], RowAction::Nudge(false));
            }
            menu_divider(ui);
            let back =
                if self.target.is_override() { "Use the print's value" } else { "Reset to the preset" };
            item(ui, Icon::Undo2, back, self.row.changed, RowAction::Revert);
            item(ui, Icon::History, "Where this value is from", true, RowAction::From);
            action
        });
        shown.and_then(|shown| shown.inner)
    }

    fn explain(&self, row: Response, is_asked: bool) {
        if !is_asked && !row.hovered() {
            return;
        }
        let s = self.setting;
        let body = guide::plain(s.name).filter(|text| !text.is_empty()).unwrap_or(s.tip);
        let mut facts = Vec::new();
        if let Some(why) = self.idle {
            facts.push(("Now", why.to_owned()));
        }
        if let Some((up, down)) = effects(s.name) {
            facts.push(("Higher", up.to_owned()));
            facts.push(("Lower", down.to_owned()));
        }
        let unit = if s.unit.contains('%') { "" } else { s.unit };
        match (s.def().min, s.def().max) {
            (Some(min), Some(max)) if max < 1e5 => {
                facts.push(("Range", format!("{min} to {max} {unit}").trim_end().to_owned()));
            }
            (Some(min), _) => facts.push(("At least", format!("{min} {unit}").trim_end().to_owned())),
            _ => {}
        }
        if s.kind != ValueKind::Block {
            facts.push((
                if self.target.is_override() { "Print" } else { "Preset" },
                s.display(&self.row.base),
            ));
        }
        facts.push(("In files", s.name.to_owned()));
        let explanation = Explanation { title: &s.title, body, facts: &facts, shortcut: "" };
        if is_asked {
            row.show_tooltip_ui(|ui| rslicer_ui::explanation_ui(ui, &explanation));
        } else {
            explain(row, &explanation);
        }
    }

    // ---- Controls ----

    /// The control at the right end, at most as wide as `most`.
    fn control(&self, ui: &mut Ui, id: Id, most: f32, ink: Color32) -> (Response, Option<RowAction>) {
        let s = self.setting;
        let value = self.row.value.as_str();
        if value == text::NIL {
            let name = format!("{}: as the printer. Click to set a value for this filament", s.title);
            let button = ui.add(Button::quiet("As the printer").compact());
            button.widget_info(|| WidgetInfo::labeled(Role::Button, true, &name));
            let own = button.clicked().then_some(RowAction::Own);
            return (button.on_hover_text("Set a value for this filament"), own);
        }
        if let Some(named) = self.named {
            let items: Vec<_> = named.iter().map(|(_, label)| SelectItem::new(label)).collect();
            let chosen = named.iter().position(|(number, _)| number == value);
            return self.select(ui, id, most, ink, &items, chosen, |i| named[i].0.clone());
        }
        match s.kind {
            ValueKind::Bool => {
                let mut on = catalogue::is_on(value);
                let response = switch(ui, &mut on, &s.title);
                let set = response.changed().then(|| RowAction::Set(if on { "1" } else { "0" }.into()));
                (response, set)
            }
            ValueKind::Choice if has_pictures(s, value) => self.picture_menu(ui, id, most, ink),
            ValueKind::Choice => {
                let items: Vec<_> = s.choices().iter().map(|c| SelectItem::new(c.label)).collect();
                self.select(ui, id, most, ink, &items, self.chosen(), |i| s.choices()[i].value.to_owned())
            }
            _ if s.is_color() => self.color(ui, value),
            _ if s.is_point() => self.point(ui, id, value, ink),
            ValueKind::Text if value.len() <= LONGEST_LINE && !s.def().multiline && !s.is_outline() => {
                self.text(ui, id, most, value)
            }
            ValueKind::Text | ValueKind::Block => {
                let text = s.display(value);
                let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
                let line = fitting(ui, &rslicer_ui::line(&line), most - size::ICON - 3.0 * space::M);
                let button = ui.add(Button::quiet(&line).trailing(Icon::Pencil).compact());
                button
                    .widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{}: {text}", s.title)));
                let edit = button.clicked().then_some(RowAction::Edit);
                (button, edit)
            }
            _ => self.number(ui, id, most, ink),
        }
    }

    /// Which of the choices it is. `None` if the selected objects disagree.
    fn chosen(&self) -> Option<usize> {
        let chosen = self.setting.choices().iter().position(|choice| choice.value == self.row.value);
        chosen.filter(|_| !self.row.mixed)
    }

    fn select(
        &self,
        ui: &mut Ui,
        id: Id,
        most: f32,
        ink: Color32,
        items: &[SelectItem],
        chosen: Option<usize>,
        value: impl Fn(usize) -> String,
    ) -> (Response, Option<RowAction>) {
        let select =
            Select::new(&self.setting.title, id.with("select")).quiet().width(most).list_width(240.0);
        let select = select.ink(ink).placeholder(if self.row.mixed { "Mixed" } else { &self.row.value });
        let (response, picked) = select.show(ui, items, chosen);
        (response, picked.map(|i| RowAction::Set(value(i))))
    }

    fn text(&self, ui: &mut Ui, id: Id, most: f32, value: &str) -> (Response, Option<RowAction>) {
        // Commits when the field is left, so that half-typed text never reaches the engine.
        let draft = id.with("draft");
        let known = ui.data(|d| d.get_temp::<Draft>(draft));
        let mut text = known.map_or_else(|| value.to_owned(), |draft| draft.0);
        let response = value_field(ui, id.with("text"), &self.setting.title, &mut text, most);
        if response.has_focus() {
            ui.data_mut(|d| d.insert_temp(draft, Draft(text)));
            return (response, None);
        }
        let drafted = ui.data_mut(|d| d.remove_temp::<Draft>(draft)).map(|draft| draft.0);
        (response, drafted.filter(|text| text != value).map(RowAction::Set))
    }

    fn color(&self, ui: &mut Ui, value: &str) -> (Response, Option<RowAction>) {
        let known = Color32::from_hex(value).unwrap_or(Color32::GRAY);
        let mut color = known;
        // Ends where the numbers end.
        ui.add_space(space::M);
        ui.spacing_mut().interact_size = vec2(size::PRIMARY, size::ICON + space::XS);
        let response = ui.color_edit_button_srgba(&mut color);
        let spoken = format!("{}: {value}", self.setting.title);
        response.widget_info(|| WidgetInfo::labeled(Role::ColorWell, true, &spoken));
        let [r, g, b] = bytes(color);
        let set = (color != known).then(|| RowAction::Drag(format!("#{r:02X}{g:02X}{b:02X}")));
        (response, set)
    }

    fn point(&self, ui: &mut Ui, id: Id, value: &str, ink: Color32) -> (Response, Option<RowAction>) {
        let mut point = points(value).first().copied().unwrap_or_default();
        ui.spacing_mut().item_spacing.x = space::HAIR;
        let mut action = None;
        let mut field = |ui: &mut Ui, axis: usize, name: &str, id: Id| {
            let name = format!("{}: {name}", self.setting.title);
            let field = NumberField::new(&name, &mut point[axis]).quiet().width(76.0).ink(ink);
            let response = field.unit(if axis == 0 { "x" } else { "y" }).show(ui, id);
            if response.changed() {
                let text = points_text(&[point]);
                action = Some(if response.dragged() { RowAction::Drag(text) } else { RowAction::Set(text) });
            } else if response.drag_stopped() {
                action = Some(RowAction::DragEnded);
            }
            response
        };
        let y = field(ui, 1, "Y", id.with("y"));
        let x = field(ui, 0, "X", id.with("number"));
        (if y.has_focus() { y } else { x }, action)
    }

    fn number(&self, ui: &mut Ui, id: Id, most: f32, ink: Color32) -> (Response, Option<RowAction>) {
        let s = self.setting;
        let mut picked = None;
        let suggestions = s.suggestions();
        ui.spacing_mut().item_spacing.x = 0.0;
        if !suggestions.is_empty() {
            let button = icon_button(ui, Icon::ChevronDown, &format!("Values for {}", s.title));
            rslicer_ui::menu(&button).show(|ui| {
                ui.set_min_width(160.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                for choice in suggestions {
                    let is_on = catalogue::number(choice.value) == catalogue::number(&self.row.value);
                    if MenuItem::new(choice.label).checked(is_on).show(ui).clicked() {
                        picked = Some(RowAction::Set(choice.value.to_owned()));
                        ui.close();
                    }
                }
            });
        }
        let mut number = catalogue::number(&self.row.value).unwrap_or(0.0);
        let mut percent = self.row.value.contains('%');
        let decimals = if s.kind == ValueKind::Integer { 0 } else { 3 };
        let unit = match s.kind {
            ValueKind::Percent => "%",
            ValueKind::NumberOrPercent => s.unit.split(" or").next().unwrap_or(""),
            _ => s.unit,
        };
        let step = match s.kind {
            ValueKind::Integer | ValueKind::Percent => 1.0,
            _ if unit == "mm" || unit.is_empty() => 0.01,
            _ => 1.0,
        };
        let mut field = NumberField::new(&s.title, &mut number)
            .quiet()
            .ink(ink)
            .unit(unit)
            .step(step)
            .decimals(decimals)
            .range(s.def().min.unwrap_or(f64::NEG_INFINITY), s.def().max.unwrap_or(f64::INFINITY))
            .width(most);
        if s.kind == ValueKind::NumberOrPercent {
            field = field.percent(&mut percent);
        }
        let response = field.show(ui, id.with("number"));
        let action = if response.changed() {
            let text = expr::format(number, if decimals == 0 { 0 } else { 4 });
            let text = if s.kind == ValueKind::Percent || percent { format!("{text}%") } else { text };
            Some(if response.dragged() { RowAction::Drag(text) } else { RowAction::Set(text) })
        } else if response.drag_stopped() {
            Some(RowAction::DragEnded)
        } else {
            picked
        };
        (response, action)
    }

    // ---- Pictures ----

    /// Everything that can be chosen, as pictures behind the name of what is.
    fn picture_menu(&self, ui: &mut Ui, id: Id, most: f32, ink: Color32) -> (Response, Option<RowAction>) {
        const COLUMNS: usize = 4;
        const COLUMN: f32 = 90.0;
        let choices = self.setting.choices();
        let chosen = self.chosen();
        let select = Select::new(&self.setting.title, id.with("select")).quiet().width(most).ink(ink);
        let select = select.placeholder(if self.row.mixed { "Mixed" } else { &self.row.value });
        let select = select.list_width(COLUMNS as f32 * COLUMN + space::M);
        let (button, picked) = select.show_with(ui, chosen.map(|i| choices[i].label), |ui| {
            let mut picked = None;
            ui.spacing_mut().item_spacing.y = space::S;
            for (row, some) in choices.chunks(COLUMNS).enumerate() {
                let first = row * COLUMNS;
                let here = chosen.filter(|i| (first..first + some.len()).contains(i)).map(|i| i - first);
                ui.scope(|ui| {
                    ui.set_width(some.len() as f32 * COLUMN);
                    let id = id.with(("all", row));
                    if let Some(Choice::Item(i)) = self.thumbnails(ui, id, some, here) {
                        picked = Some(RowAction::Set(some[i].value.to_owned()));
                        // The arrow keys go on looking.
                        if ui.input(|i| i.pointer.any_released()) {
                            ui.close();
                        }
                    }
                });
            }
            picked
        });
        (button, picked.flatten())
    }

    /// Some of the choices below the row, with the one in use among them.
    fn pictures(&self, ui: &mut Ui, id: Id) -> Option<RowAction> {
        let choices = self.setting.choices();
        let chosen = self.chosen();
        let mut action = None;
        let inside = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), PICTURES));
        ui.allocate_rect(inside, Sense::hover());
        let inside = inside.with_min_x(inside.left() + space::L).with_max_x(inside.right() - space::M);
        let room = ((inside.width() + space::S) / PICTURE) as usize;
        let shown = visible(self.setting.name, choices, chosen, room);
        let some: Vec<_> = shown.iter().map(|i| choices[*i]).collect();
        let here = chosen.and_then(|chosen| shown.iter().position(|i| *i == chosen));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inside).id_salt(id));
        if self.idle.is_some() {
            child.multiply_opacity(0.5);
        }
        if let Some(Choice::Item(i)) = self.thumbnails(&mut child, id.with("some"), &some, here) {
            action = Some(RowAction::Set(some[i].value.to_owned()));
        }
        action
    }

    fn thumbnails(
        &self,
        ui: &mut Ui,
        id: Id,
        choices: &[rslicer_config::Choice],
        chosen: Option<usize>,
    ) -> Option<Choice> {
        let name = self.setting.name;
        let draw = |choice: &rslicer_config::Choice| {
            let value = choice.value;
            move |painter: &egui::Painter, rect: Rect, ink: Color32| {
                pictures::draw(name, value, painter, rect, ink)
            }
        };
        let drawings: Vec<_> = choices.iter().map(draw).collect();
        let items: Vec<_> = choices
            .iter()
            .zip(&drawings)
            .map(|(choice, drawing)| Thumbnail { name: choice.label, picture: Picture::Drawing(drawing) })
            .collect();
        thumbnails(ui, id, &self.setting.title, &items, chosen, 0)
    }
}

/// The choices to show where there is room for `room` of them: those that people use most, and the one in use.
fn visible(name: &str, choices: &[rslicer_config::Choice], chosen: Option<usize>, room: usize) -> Vec<usize> {
    let room = room.max(3);
    if choices.len() <= room {
        return (0..choices.len()).collect();
    }
    let first = pictures::first(name).unwrap_or_default();
    let known = first.iter().filter_map(|value| choices.iter().position(|choice| choice.value == *value));
    let mut shown: Vec<usize> = known.collect();
    shown.extend((0..choices.len()).filter(|i| !shown.contains(i)).collect::<Vec<_>>());
    shown.truncate(room);
    if let Some(chosen) = chosen.filter(|chosen| !shown.contains(chosen)) {
        shown[room - 1] = chosen;
    }
    shown
}

/// A small line below a row.
fn caption(ui: &mut Ui, text: &str, ink: Color32) {
    let (_, place) = ui.allocate_space(vec2(ui.available_width(), LINE));
    let place = place.with_min_x(place.left() + space::L).with_max_x(place.right() - space::M);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(place));
    truncated(&mut child, text, Type::Caption, ink);
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::*;
    use crate::state::catalogue::Scope;
    use crate::state::workspace::tests::workspace;

    #[test]
    fn the_choice_in_use_is_among_the_pictures() {
        let setting = catalogue::catalogue().get("sparse_infill.pattern").unwrap();
        let at = |value: &str| setting.choices().iter().position(|choice| choice.value == value);
        let shown = |chosen, room| {
            let shown = visible(setting.name, setting.choices(), chosen, room);
            shown.into_iter().map(|i| setting.choices()[i].value).collect::<Vec<_>>()
        };
        assert_eq!(shown(at("grid"), 4), ["grid", "gyroid", "cubic", "honeycomb"]);
        assert_eq!(shown(at("concentric"), 4), ["grid", "gyroid", "cubic", "concentric"]);
        assert_eq!(shown(None, 1).len(), 3);
        assert_eq!(shown(None, 99).len(), setting.choices().len());
    }

    /// Every setting there is, in the narrowest and the widest inspector.
    #[test]
    fn every_row_fits_its_inspector() {
        let w = workspace();
        let settings: Vec<_> = catalogue::catalogue().settings.iter().collect();
        for (width, is_changed) in [(280.0, false), (280.0, true), (480.0, false)] {
            let inside = width - 2.0 * space::M;
            let mut places = Vec::new();
            let frame = |ui: &mut Ui| {
                places.clear();
                ui.spacing_mut().item_spacing.y = 0.0;
                for setting in &settings {
                    let target = match setting.scope {
                        Scope::Print => Target::Print,
                        Scope::Filament => Target::Filament(0),
                        Scope::Printer => Target::Printer,
                    };
                    let mut row = w.editor().row(&target, setting);
                    row.changed = is_changed;
                    let shown = ShownSetting {
                        setting,
                        row: &row,
                        target: &target,
                        whence: Whence::List,
                        is_alone: true,
                        note: if is_changed { "was something longer" } else { "" },
                        place: "",
                        invalid: None,
                        idle: None,
                        is_pinned: false,
                        moves: [false; 2],
                        named: None,
                        glow: 0.0,
                    };
                    let top = ui.cursor().top();
                    shown.show(ui);
                    let high = height(ui, setting, &row.value, false, false);
                    assert!(
                        (ui.cursor().top() - top - high).abs() < 0.5,
                        "{}: not {high} high",
                        setting.name
                    );
                    places.push((top, setting));
                }
            };
            let mut harness = Harness::builder()
                .with_size(vec2(inside, 60.0 * settings.len() as f32))
                .with_context_setup(rslicer_ui::theme::install)
                .build_ui(frame);
            harness.run_steps(3);
            for clipped in &harness.output().shapes {
                let egui::Shape::Text(text) = &clipped.shape else { continue };
                if text.galley.text().trim().is_empty() {
                    continue;
                }
                let rect = text.visual_bounding_rect();
                // Text fields scroll.
                let is_field = clipped.clip_rect.width() < inside - 1.0;
                let fits = rect.left() > -1.0 && rect.right() < inside + 1.0;
                assert!(is_field || fits, "{width}: “{}” is cut: {rect}", text.galley.text());
            }
            let controls = [Role::SpinButton, Role::ComboBox, Role::Switch, Role::Button, Role::TextInput];
            let of = |roles: &[Role]| -> Vec<(String, Rect)> {
                let nodes = harness.query_all_by(|node| roles.contains(&node.role()));
                nodes.map(|node| (node.accesskit_node().label().unwrap_or_default(), node.rect())).collect()
            };
            let (names, controls) = (of(&[Role::Link]), of(&controls));
            assert!(names.len() == settings.len() && controls.len() >= settings.len());
            for (control, place) in &controls {
                let fits = place.left() > -1.0 && place.right() < inside + 1.0;
                assert!(fits, "{width}: {control} at {place}");
            }
            let mut cut = Vec::new();
            for (name, place) in &names {
                let is_short = name.len() < "About ".len() + 12;
                if !is_short && place.width() < 66.0 {
                    cut.push((name, place.width()));
                }
                let on_it =
                    controls.iter().find(|(_, control)| control.shrink(1.0).intersects(place.shrink(1.0)));
                assert_eq!(on_it, None, "{width}: on {name} at {place}");
            }
            assert!(cut.is_empty(), "{width}: no room for {cut:?}");
        }
    }
}
