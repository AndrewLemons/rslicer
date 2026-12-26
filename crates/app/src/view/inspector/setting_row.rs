//! One setting: label, editor, and what it differs from.

use std::path::PathBuf;

use egui::{Id, Popup, Rect, Sense, Ui, UiBuilder, pos2, vec2};
use rslicer_ui::theme::{Type, colors};
use rslicer_ui::{
    Button, Draft, Explanation, Icon, NumberField, Select, SelectItem, explain, expr, icon_button, switch,
    text_field,
};

use rslicer_config::text;

use super::provenance::{self, FileAction};
use crate::state::catalogue::{self, Setting, ValueKind};
use crate::state::guide;
use crate::state::origins::Origin;
use crate::state::settings_list::{Row, Target};

pub const ROW: f32 = 34.0;
pub const TALL_ROW: f32 = 50.0;
/// Every editor but the switch has this width, so that they form one column.
const EDITOR: f32 = 128.0;

/// Longer texts get the large editor, in bytes. A field lays out all of its text.
const LONGEST_LINE: usize = 2_000;

pub enum RowAction {
    Set(String),
    /// Part of a drag; joined with the others into one undo step.
    Drag(String),
    DragEnded,
    Revert,
    /// Stop following the printer.
    Own,
    /// Open the editor for long text.
    Edit,
    /// Show or open the file that says it.
    File(FileAction),
}

pub struct SettingRow<'a> {
    pub setting: &'a Setting,
    pub row: &'a Row,
    pub target: &'a Target,
    /// Use the label that stands on its own.
    pub alone: bool,
    /// Second line when nothing is changed, such as where a search result lives.
    pub place: &'a str,
    /// Why the value cannot be used, if so. Takes the second line.
    pub invalid: Option<&'a str>,
    /// Why the setting does nothing now, if so.
    pub idle: Option<&'static str>,
    /// 0 to 1, fading: the row was just looked for.
    pub glow: f32,
    /// Where the value comes from. Only asked when somebody looks.
    pub origins: &'a dyn Fn() -> Vec<Origin>,
    /// The file behind an origin, if it can be shown.
    pub file: &'a dyn Fn(&Origin) -> Option<PathBuf>,
}

/// Whether somebody types in the editor of a setting.
pub fn is_typed_in(field: Id, name: &str, target: &Target) -> bool {
    let id = Id::unique(("setting", name, target));
    field == id.with("text") || field == id.with("number")
}

impl SettingRow<'_> {
    pub fn show(&self, ui: &mut Ui, rect: Rect) -> Option<RowAction> {
        let c = colors(ui);
        let id = Id::unique(("setting", self.setting.name, self.target));
        let mut action = None;
        if self.glow > 0.0 {
            ui.painter().rect_filled(
                rect.shrink2(vec2(4.0, 1.0)),
                4.0,
                c.accent_soft.gamma_multiply(self.glow),
            );
        }
        let (mark, soft) =
            if self.target.is_override() { (c.accent, "Print") } else { (c.changed, "Preset") };
        let mark = if self.invalid.is_some() { c.danger } else { mark };
        if self.row.changed || self.invalid.is_some() {
            let bar = Rect::from_min_size(rect.min + vec2(2.0, 5.0), vec2(3.0, rect.height() - 10.0));
            ui.painter().rect_filled(bar, 1.5, mark);
        }
        let taken = if self.setting.kind == ValueKind::Bool { 40.0 } else { EDITOR };
        let editor = Rect::from_min_max(
            pos2(rect.right() - EDITOR - 12.0, rect.top() + 3.0),
            rect.max - vec2(12.0, 3.0),
        );
        let text =
            Rect::from_min_max(rect.min + vec2(14.0, 0.0), pos2(rect.right() - taken - 20.0, rect.bottom()));

        // The label explains the setting, and a click on it tells where the value comes from. F1 does the same from the
        // keyboard, and so does Shift with it.
        let hover = ui.interact(text, id.with("label"), Sense::click() - Sense::FOCUSABLE);
        let title = if self.alone { self.setting.title.as_str() } else { self.setting.label };
        let first = Rect::from_min_size(text.min, vec2(text.width(), ROW));
        let builder =
            UiBuilder::new().max_rect(first).layout(egui::Layout::left_to_right(egui::Align::Center));
        let ink = if self.idle.is_some() { c.ink_3 } else { c.ink };
        ui.scope_builder(builder, |ui| rslicer_ui::truncated(ui, title, Type::Body, ink));
        let second = Rect::from_min_max(
            pos2(text.left(), rect.top() + 26.0),
            pos2(rect.right() - 12.0, rect.bottom()),
        );
        if self.row.changed || self.invalid.is_some() {
            let builder =
                UiBuilder::new().max_rect(second).layout(egui::Layout::left_to_right(egui::Align::Center));
            let inner = ui.scope_builder(builder, |ui| {
                ui.set_max_width(text.width() - 26.0);
                let text = match self.invalid {
                    Some(reason) => reason.to_owned(),
                    None => format!("{soft}: {}", self.setting.display(&self.row.base)),
                };
                rslicer_ui::truncated(ui, &text, Type::Small, mark);
            });
            let button = Rect::from_center_size(
                pos2(inner.response.rect.right() + 15.0, second.center().y - 1.0),
                vec2(24.0, 24.0),
            );
            let builder = UiBuilder::new().max_rect(button).id_salt(id.with("revert"));
            let name = format!("Revert {title}");
            if self.row.changed
                && ui.scope_builder(builder, |ui| icon_button(ui, Icon::RotateCcw, &name)).inner.clicked()
            {
                action = Some(RowAction::Revert);
            }
        } else if !self.place.is_empty() {
            let builder =
                UiBuilder::new().max_rect(second).layout(egui::Layout::left_to_right(egui::Align::Center));
            ui.scope_builder(builder, |ui| {
                ui.set_max_width(text.width());
                rslicer_ui::truncated(ui, self.place, Type::Small, c.ink_3);
            });
        }

        let builder = UiBuilder::new()
            .max_rect(editor)
            .layout(egui::Layout::right_to_left(egui::Align::Min))
            .id_salt(id);
        let response = ui.scope_builder(builder, |ui| {
            let (response, change) = self.editor(ui, id);
            action = change.or(action.take());
            response
        });
        let has_focus = response.inner.has_focus();
        let focused = has_focus && ui.input(|i| i.key_down(egui::Key::F1) && !i.modifiers.shift);
        let popup = Popup::menu(&hover).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        if has_focus && ui.input(|i| i.key_pressed(egui::Key::F1) && i.modifiers.shift) {
            Popup::toggle_id(ui.ctx(), popup.get_id());
        }
        let shown = popup.show(|ui| provenance::chain(ui, self.setting, &(self.origins)(), self.file));
        match shown {
            Some(shown) => action = shown.inner.map(RowAction::File).or(action),
            None => self.explain(hover, focused),
        }
        action
    }

    fn explain(&self, hover: egui::Response, focused: bool) {
        let s = self.setting;
        let plain = guide::plain(s.name).unwrap_or("");
        let body = match (plain, s.tip) {
            ("", tip) => tip,
            (plain, _) => plain,
        };
        let is_shown = focused || hover.hovered();
        let mut facts = Vec::new();
        let unit = if s.unit.contains('%') { "" } else { s.unit };
        match (s.def().min, s.def().max) {
            (Some(min), Some(max)) if max < 1e5 => facts.push(("Range", format!("{min} to {max} {unit}"))),
            (Some(min), _) => facts.push(("At least", format!("{min} {unit}"))),
            _ => {}
        }
        let base = if self.target.is_override() { "Print" } else { "Preset" };
        if s.kind != ValueKind::Block {
            facts.push((base, s.display(&self.row.base)));
        }
        if is_shown && let Some(origin) = (self.origins)().first() {
            facts.push(("Set by", provenance::in_short(origin)));
        }
        if let Some(why) = self.idle {
            facts.push(("Does nothing now", why.to_owned()));
        }
        facts.push(("In files", s.name.to_owned()));
        let explanation = Explanation { title: &s.title, body, facts: &facts, shortcut: "" };
        if focused {
            hover.show_tooltip_ui(|ui| {
                rslicer_ui::explanation_ui(ui, &explanation);
            });
        } else {
            explain(hover, &explanation);
        }
    }

    fn editor(&self, ui: &mut Ui, id: Id) -> (egui::Response, Option<RowAction>) {
        let s = self.setting;
        let value = self.row.value.as_str();
        if value == text::NIL {
            let button = ui.add(Button::new("As the printer").min_width(EDITOR));
            let name = format!("{}: as the printer. Click to set a value for this filament", s.title);
            button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
            let own = button.clicked().then_some(RowAction::Own);
            return (button, own);
        }
        match s.kind {
            ValueKind::Bool => {
                let mut on = catalogue::is_on(value);
                let response = ui.allocate_ui(vec2(40.0, 28.0), |ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        switch(ui, &mut on, &s.title)
                    })
                    .inner
                });
                let response = response.inner;
                let set = response.changed().then(|| RowAction::Set(if on { "1" } else { "0" }.into()));
                (response, set)
            }
            ValueKind::Choice => {
                let items: Vec<SelectItem> = s.choices().iter().map(|c| SelectItem::new(c.label)).collect();
                let selected = s.choices().iter().position(|c| c.value == value).filter(|_| !self.row.mixed);
                let select = Select::new(&s.title, id.with("select"))
                    .width(EDITOR)
                    .list_width(220.0)
                    .placeholder(if self.row.mixed { "Mixed" } else { value });
                let (response, picked) = select.show(ui, &items, selected);
                (response, picked.map(|i| RowAction::Set(s.choices()[i].value.to_owned())))
            }
            ValueKind::Text if value.len() <= LONGEST_LINE => {
                // Commits when the field is left, so that half-typed text never reaches the engine.
                let draft = id.with("draft");
                let mut text =
                    ui.data(|d| d.get_temp::<Draft>(draft)).map_or_else(|| value.to_owned(), |d| d.0);
                let response = text_field(ui, id.with("text"), &s.title, &mut text, "", EDITOR);
                if response.has_focus() {
                    ui.data_mut(|d| d.insert_temp(draft, Draft(text)));
                    (response, None)
                } else {
                    let drafted =
                        ui.data_mut(|d| d.remove_temp::<Draft>(draft)).map(|d| d.0).filter(|t| t != value);
                    (response, drafted.map(RowAction::Set))
                }
            }
            ValueKind::Text | ValueKind::Block => {
                let text = s.display(value);
                let response = ui.add(Button::new(&text).trailing(Icon::Pencil).min_width(EDITOR));
                let edit = response.clicked().then_some(RowAction::Edit);
                (response, edit)
            }
            _ => self.number(ui, id),
        }
    }

    fn number(&self, ui: &mut Ui, id: Id) -> (egui::Response, Option<RowAction>) {
        let s = self.setting;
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
            _ if unit == "mm" => 0.01,
            _ if unit.is_empty() => 0.01,
            _ => 1.0,
        };
        let mut field = NumberField::new(&s.title, &mut number)
            .unit(unit)
            .step(step)
            .decimals(decimals)
            .range(s.def().min.unwrap_or(f64::NEG_INFINITY), s.def().max.unwrap_or(f64::INFINITY))
            .width(EDITOR);
        if s.kind == ValueKind::NumberOrPercent {
            field = field.percent(&mut percent);
        }
        let response = field.show(ui, id.with("number"));
        let action = if response.changed() {
            let text = expr::format(number, decimals.max(if s.kind == ValueKind::Integer { 0 } else { 4 }));
            let text = if s.kind == ValueKind::Percent || percent { format!("{text}%") } else { text };
            Some(if response.dragged() { RowAction::Drag(text) } else { RowAction::Set(text) })
        } else if response.drag_stopped() {
            Some(RowAction::DragEnded)
        } else {
            None
        };
        (response, action)
    }
}
