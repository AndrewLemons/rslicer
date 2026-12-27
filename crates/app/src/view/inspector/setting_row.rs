//! One setting: its name, a control that fits what it is, and what it differs from.

use egui::accesskit::Role;
use egui::{Color32, Id, Key, Modifiers, Rect, Response, Sense, Ui, WidgetInfo, vec2};
use rslicer_config::text;
use rslicer_ui::theme::{Type, colors, radius, size, space};
use rslicer_ui::{
    Button, Draft, Explanation, Icon, MenuItem, NumberField, Picture, Select, SelectItem, SettingRow,
    Thumbnail, explain, expr, icon_button, label_color, menu_divider, switch, text_width, thumbnail_columns,
    thumbnails, thumbnails_height, truncated, value_field,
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
/// A text longer than this may be cut in its row, and is told in full with the explanation, up to so many letters.
const SHORT: usize = 16;
const LONGEST_TOLD: usize = 300;
/// How much of a row its value may take, so that the name stays readable.
const VALUE: f32 = 0.5;
/// Up to so many choices are all shown as pictures, if two rows hold them. Of more, only the first row is.
const FEW: usize = 6;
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
    /// The value is measured against that of another preset or object.
    pub is_compared: bool,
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
    /// That of the user, for prices.
    pub currency: &'a str,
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

/// How a setting is laid out in a row of a certain width.
struct Plan {
    /// The value stands below the name.
    is_stacked: bool,
    pictures: Option<Pictures>,
}

/// The choices that stand below the row as pictures.
struct Pictures {
    shown: Vec<usize>,
    columns: usize,
    height: f32,
    /// There are more than fit without asking.
    has_more: bool,
}

/// Where it is kept that all pictures of a setting are on show.
fn all_pictures(setting: &Setting) -> Id {
    Id::unique(("all pictures", setting.name))
}

fn title(setting: &Setting, is_alone: bool) -> &str {
    if is_alone { &setting.title } else { setting.label }
}

fn plan(ui: &Ui, setting: &Setting, value: &str, is_alone: bool, width: f32) -> Plan {
    let pictures = has_pictures(setting, value).then(|| {
        let choices = setting.choices();
        let labels = || choices.iter().map(|choice| choice.label);
        let inside = SettingRow::room(width);
        let fitting = thumbnail_columns(ui, labels(), inside).min(choices.len());
        // Rather 3 and 2 than 4 and 1.
        let is_lonely = choices.len() <= FEW && fitting > 2 && choices.len() % fitting == 1;
        let columns = if is_lonely { fitting - 1 } else { fitting };
        let is_all = ui.data(|d| d.get_temp(all_pictures(setting))).unwrap_or(false);
        let has_more = choices.len() > FEW.min(2 * columns);
        let chosen = choices.iter().position(|choice| choice.value == value);
        let room = if is_all || !has_more { choices.len() } else { columns };
        let shown = visible(setting.name, choices, chosen, room);
        let height = thumbnails_height(ui, shown.iter().map(|i| choices[*i].label), columns, inside);
        Pictures { shown, columns, height, has_more }
    });
    let title = title(setting, is_alone);
    let room = SettingRow::room(width);
    // Measuring takes time, and most names are short.
    let is_long = title.len() as f32 * 8.0 > room - VALUE * width;
    let is_stacked = is_long && {
        let value = value_width(ui, setting, value, pictures.is_some()).min(width * VALUE);
        text_width(ui, title, Type::Body) + value > room
    };
    Plan { is_stacked, pictures }
}

/// About how much its control takes.
fn value_width(ui: &Ui, setting: &Setting, value: &str, has_pictures: bool) -> f32 {
    let text = || text_width(ui, &setting.display(value), Type::Body);
    match setting.kind {
        _ if has_pictures => 72.0,
        ValueKind::Bool => 42.0,
        ValueKind::Choice if value != text::NIL => text() + 32.0,
        _ if setting.is_color() => 48.0,
        _ if setting.is_point() => {
            let place = points(value).first().copied().unwrap_or_default();
            let width = |at: f64| coordinate(text_width(ui, &expr::shown(at, 3), Type::Strong));
            place.map(width).iter().sum::<f32>() + space::HAIR
        }
        ValueKind::Block => text() + 34.0,
        ValueKind::Text => text() + 24.0,
        _ if setting.suggestions().is_empty() => (text() + 20.0).max(48.0),
        _ => (text() + 20.0).max(48.0) + size::TARGET,
    }
}

/// The width of the field for a number of this width, with its axis before it.
fn coordinate(number: f32) -> f32 {
    (number + size::ICON + 2.0 * space::M).max(40.0)
}

/// How high a setting is in a list, without drawing it.
pub fn height(
    ui: &Ui,
    setting: &Setting,
    value: &str,
    is_alone: bool,
    has_place: bool,
    is_invalid: bool,
) -> f32 {
    let plan = plan(ui, setting, value, is_alone, ui.available_width());
    let lines = f32::from(u8::from(has_place) + u8::from(is_invalid));
    SettingRow::height(ui, plan.is_stacked) + plan.pictures.map_or(0.0, |some| some.height) + lines * LINE
}

fn has_pictures(setting: &Setting, value: &str) -> bool {
    setting.kind == ValueKind::Choice && value != text::NIL && pictures::first(setting.name).is_some()
}

/// What a value differs from.
enum Base {
    Preset,
    Print,
    /// Another preset or object that it is compared with.
    There,
}

impl ShownSetting<'_> {
    fn base(&self) -> Base {
        match self.target.is_override() {
            _ if self.is_compared => Base::There,
            true => Base::Print,
            false => Base::Preset,
        }
    }

    fn id(&self) -> Id {
        row_id(self.setting.name, self.target, self.whence)
    }

    pub fn show(&self, ui: &mut Ui) -> Option<RowAction> {
        let c = colors(ui);
        let id = self.id();
        if self.glow > 0.0 {
            let (has_place, is_invalid) = (!self.place.is_empty(), self.invalid.is_some());
            let high = height(ui, self.setting, &self.row.value, self.is_alone, has_place, is_invalid);
            let place = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), high));
            ui.painter().rect_filled(place, radius::CONTROL, c.accent_soft.gamma_multiply(self.glow));
        }
        let width = ui.available_width();
        let plan = plan(ui, self.setting, &self.row.value, self.is_alone, width);
        let most = if plan.is_stacked { width - space::M } else { width * VALUE };
        let is_override = self.target.is_override();
        let mut line = SettingRow::new(id, title(self.setting, self.is_alone))
            .stacked(plan.is_stacked)
            .changed(self.row.changed)
            .inherited(is_override && !self.row.changed)
            .note(self.note)
            .back(match self.base() {
                Base::There => "Take the value from there",
                Base::Print => "Back to the print’s value",
                Base::Preset => "Back to the preset’s value",
            })
            .pinned(self.is_pinned)
            .idle(self.idle)
            .explained();
        if self.setting.kind == ValueKind::Bool {
            line = line.padded();
        }
        let shown = line.show(ui, |ui, ink| self.control(ui, id, most, ink, plan.pictures.as_ref()));
        let (control, mut action) = shown.inner;
        if shown.is_reverted {
            action = Some(RowAction::Revert);
        } else if shown.is_pin_toggled {
            action = Some(RowAction::Pin);
        } else if shown.name.clicked() {
            action = Some(RowAction::From);
        }
        if let Some(pictures) = &plan.pictures {
            action = self.pictures(ui, id, pictures).or(action);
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
            let (icon, pin) =
                if self.is_pinned { (Icon::PinOff, "Unpin") } else { (Icon::Pin, "Pin to Essentials") };
            item(ui, icon, pin, true, RowAction::Pin);
            if self.is_pinned && self.moves != [false; 2] {
                item(ui, Icon::ArrowUp, "Move up", self.moves[0], RowAction::Nudge(true));
                item(ui, Icon::ArrowDown, "Move down", self.moves[1], RowAction::Nudge(false));
            }
            menu_divider(ui);
            let back = match self.base() {
                Base::There => "Take the value from there",
                Base::Print => "Use the print’s value",
                Base::Preset => "Reset to the preset",
            };
            item(ui, Icon::Undo2, back, self.row.changed, RowAction::Revert);
            item(ui, Icon::ListTree, "Where this value is from", true, RowAction::From);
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
        if s.kind == ValueKind::Text && !s.is_outline() && self.row.value.len() > SHORT {
            let text = self.row.value.chars().take(LONGEST_TOLD).collect::<String>();
            facts.push(("Value", rslicer_ui::line(&text).into_owned()));
        }
        if let Some((up, down)) = effects(s.name) {
            facts.push(("Higher", up.to_owned()));
            facts.push(("Lower", down.to_owned()));
        }
        // A number that only stands for a word is not one to go by.
        let least = s.def().min.filter(|min| s.meaning(&min.to_string()).is_none());
        match (least, s.def().max) {
            (Some(min), Some(max)) if max < 1e5 => {
                facts.push(("Range", format!("{} to {}", expr::shown(min, 3), s.amount(max))));
            }
            (Some(min), _) => facts.push(("At least", s.amount(min))),
            _ => {}
        }
        if s.kind != ValueKind::Block {
            facts.push((
                match self.base() {
                    Base::There => "There",
                    Base::Print => "Print",
                    Base::Preset => "Preset",
                },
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
    fn control(
        &self,
        ui: &mut Ui,
        id: Id,
        most: f32,
        ink: Color32,
        pictures: Option<&Pictures>,
    ) -> (Response, Option<RowAction>) {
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
            ValueKind::Choice if let Some(pictures) = pictures => (self.more_pictures(ui, pictures), None),
            ValueKind::Choice => {
                let items: Vec<_> = s.choices().iter().map(|c| SelectItem::new(c.label)).collect();
                self.select(ui, id, most, ink, &items, self.chosen(), |i| s.choices()[i].value.to_owned())
            }
            _ if s.is_color() => self.color(ui, value),
            _ if s.is_point() => self.point(ui, id, value, ink),
            ValueKind::Text
                if !s.def().multiline && !s.is_outline() && !s.is_unset(value) && self.fits(ui, id, most) =>
            {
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

    /// Whether a text can be typed in its row. While somebody does, it stays there.
    fn fits(&self, ui: &Ui, id: Id, most: f32) -> bool {
        let value = &self.row.value;
        let is_typed_in = ui.memory(|m| m.has_focus(id.with("text")));
        let wide = || text_width(ui, value, Type::Strong) + 2.0 * space::M + space::S;
        is_typed_in || value.len() <= LONGEST_LINE && wide() <= most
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
        // As wide as the text while it only stands there, so that the name gets the rest.
        let field = id.with("text");
        let is_typed_in = ui.memory(|m| m.has_focus(field));
        let shown = if text.is_empty() { "Empty" } else { &text };
        let natural = text_width(ui, shown, Type::Strong) + 2.0 * space::M + space::S;
        let width = if is_typed_in { most } else { natural.clamp(56.0, most) };
        let response = value_field(ui, field, &self.setting.title, &mut text, width);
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
            let spoken = format!("{}: {name}", self.setting.title);
            let number = text_width(ui, &expr::shown(point[axis], 3), Type::Strong);
            let field =
                NumberField::new(&spoken, &mut point[axis]).quiet().width(coordinate(number)).ink(ink);
            let response = field.show(ui, id);
            if !response.has_focus() {
                // Right before the number, wherever that begins.
                let at = response.rect.right_center() - vec2(space::M + number + space::S, 0.0);
                let ink = colors(ui).ink_2;
                ui.painter().text(at, egui::Align2::RIGHT_CENTER, name, Type::Small.font(), ink);
            }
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
        if !suggestions.is_empty() {
            // As close as the arrow of a list is to its text.
            ui.add_space(-space::S);
        }
        let mut number = catalogue::number(&self.row.value).unwrap_or(0.0);
        let mut percent = self.row.value.contains('%');
        let decimals = if s.kind == ValueKind::Integer { 0 } else { 3 };
        let unit = s.field_unit(number, self.currency);
        let step = match s.kind {
            ValueKind::Integer | ValueKind::Percent => 1.0,
            _ if s.is_length() || unit.is_empty() => 0.01,
            _ => 1.0,
        };
        let mut field = NumberField::new(&s.title, &mut number)
            .quiet()
            .ink(ink)
            .unit(&unit)
            .word(s.meaning(&self.row.value).unwrap_or_default())
            .length(s.is_length())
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

    /// In the place of the value, which the pictures below say already: a way to all of them.
    fn more_pictures(&self, ui: &mut Ui, pictures: &Pictures) -> Response {
        if !pictures.has_more {
            if self.row.mixed {
                ui.add_space(space::M);
                return label_color(ui, "Mixed", Type::Body, colors(ui).ink_2);
            }
            return ui.allocate_response(egui::Vec2::ZERO, Sense::hover());
        }
        let (choices, all) = (self.setting.choices(), all_pictures(self.setting));
        let is_all = pictures.shown.len() == choices.len();
        let text = if is_all { "Fewer".to_owned() } else { format!("All {}", choices.len()) };
        let icon = if is_all { Icon::ChevronUp } else { Icon::ChevronDown };
        let button = ui.add(Button::quiet(&text).trailing(icon).compact());
        let spoken = format!("{}: {text}", self.setting.title);
        button.widget_info(|| WidgetInfo::labeled(Role::Button, true, &spoken));
        ui.ctx().accesskit_node_builder(button.id, |node| node.set_expanded(is_all));
        if button.clicked() {
            ui.data_mut(|d| d.insert_temp(all, !is_all));
        }
        button
    }

    /// The choices below the row, with the one in use among them.
    fn pictures(&self, ui: &mut Ui, id: Id, pictures: &Pictures) -> Option<RowAction> {
        let choices = self.setting.choices();
        let chosen = self.chosen();
        let inside = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), pictures.height));
        ui.allocate_rect(inside, Sense::hover());
        let inside = SettingRow::inside(inside);
        let some: Vec<_> = pictures.shown.iter().map(|i| choices[*i]).collect();
        let here = chosen.and_then(|chosen| pictures.shown.iter().position(|i| *i == chosen));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inside).id_salt(id));
        if self.idle.is_some() {
            child.multiply_opacity(0.5);
        }
        let picked = self.thumbnails(&mut child, id.with("some"), &some, here, pictures.columns);
        picked.map(|i| RowAction::Set(some[i].value.to_owned()))
    }

    fn thumbnails(
        &self,
        ui: &mut Ui,
        id: Id,
        choices: &[rslicer_config::Choice],
        chosen: Option<usize>,
        columns: usize,
    ) -> Option<usize> {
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
        thumbnails(ui, id, &self.setting.title, &items, chosen, columns)
    }
}

/// The choices to show where there is room for `room` of them: always in the same order, those that people use most first, and
/// the one in use last if it would be hidden.
fn visible(name: &str, choices: &[rslicer_config::Choice], chosen: Option<usize>, room: usize) -> Vec<usize> {
    let first = pictures::first(name).unwrap_or_default();
    let known = first.iter().filter_map(|value| choices.iter().position(|choice| choice.value == *value));
    let mut shown: Vec<usize> = known.collect();
    shown.extend((0..choices.len()).filter(|i| !shown.contains(i)).collect::<Vec<_>>());
    shown.truncate(room.max(1));
    if let Some(chosen) = chosen.filter(|chosen| !shown.contains(chosen))
        && let Some(last) = shown.last_mut()
    {
        *last = chosen;
    }
    shown
}

/// A small line below a row.
fn caption(ui: &mut Ui, text: &str, ink: Color32) {
    let (_, place) = ui.allocate_space(vec2(ui.available_width(), LINE));
    let place = SettingRow::inside(place);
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
        assert_eq!(shown(at("grid"), 5)[..4], shown(at("grid"), 4), "wider shows more, in the same order");
        assert_eq!(shown(None, 99).len(), setting.choices().len());
    }

    /// Every setting there is, in the narrowest and the widest inspector.
    #[test]
    fn every_row_fits_its_inspector() {
        let w = workspace();
        let settings: Vec<_> = catalogue::catalogue().settings.iter().collect();
        for (width, is_changed) in [(280.0, false), (280.0, true), (480.0, false)] {
            let inside = width - 2.0 * space::XS;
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
                        is_compared: false,
                        note: if is_changed { "was something longer" } else { "" },
                        place: "",
                        invalid: None,
                        idle: None,
                        is_pinned: false,
                        moves: [false; 2],
                        named: None,
                        currency: "$",
                        glow: 0.0,
                    };
                    let top = ui.cursor().top();
                    shown.show(ui);
                    let high = height(ui, setting, &row.value, true, false, false);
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
