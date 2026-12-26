use egui::style::ScrollAnimation;
use egui::{
    Align2, Color32, FontId, Id, Key, Popup, Rect, Response, Role, ScrollArea, Sense, Ui, WidgetInfo, pos2,
    vec2,
};

use super::button::Button;
use super::paint::{self, Look, elided};
use super::text::search_field;
use crate::theme::{Type, colors, focus_ring, radius, row_height, size, space};
use crate::{Icon, fuzzy};

#[derive(Clone, Copy, Default)]
pub struct SelectItem<'a> {
    pub label: &'a str,
    /// Shown grayed on the right.
    pub detail: &'a str,
    /// Items sharing a group appear under one heading. Keep them adjacent.
    pub group: &'a str,
    /// The color of a filament before the label, with its number in the project if it has one.
    pub swatch: Option<Swatch>,
    /// A small sign after the label, and what it means.
    pub mark: Option<(Icon, &'a str)>,
    /// Whether it is among the user's favorites. `None` for what cannot be one.
    pub star: Option<bool>,
    /// More about it, shown while the pointer rests on it.
    pub tip: &'a str,
    /// It is in the list twice. A search only finds the other one.
    pub is_repeated: bool,
}

/// What was done in the list of a [`Select`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pick {
    Item(usize),
    /// Its star was clicked. The list stays open.
    Star(usize),
    /// Nothing has the name that was typed, so something new gets it. See [`PickList::none`].
    Make,
}

impl<'a> SelectItem<'a> {
    pub fn new(label: &'a str) -> Self {
        Self { label, ..Self::default() }
    }
}

/// A drop-down. Lists over eight items get a search field; typing goes straight into it.
#[must_use]
pub struct Select<'a> {
    name: &'a str,
    id: Id,
    width: f32,
    list_width: f32,
    look: Look,
    ink: Option<Color32>,
    placeholder: &'a str,
    strong: bool,
    detail: &'a str,
}

#[derive(Clone, Default)]
struct State {
    query: String,
    highlighted: usize,
    /// The list was drawn at least once since it opened. The first pass only measures it, and forgets what gets the focus.
    is_shown: bool,
    /// When it was drawn last.
    pass: u64,
}

/// What tells the list of a [`Select`] from a [`PickList`].
struct List<'a> {
    name: &'a str,
    hint: &'a str,
    height: f32,
    /// There are other controls beside it, which keep their keys.
    is_part: bool,
    /// One of what is listed, in a word.
    noun: &'a str,
    /// What makes a new one. Empty if nothing does.
    make: &'a str,
}

/// The list of a [`Select`] by itself, for popovers that hold more than a list. It takes the focus when it appears, and the
/// arrow keys and Enter for as long as its search has it.
#[must_use]
pub struct PickList<'a> {
    id: Id,
    look: List<'a>,
}

impl<'a> PickList<'a> {
    /// `name` is that of the search field.
    pub fn new(id: Id, name: &'a str) -> Self {
        Self { id, look: List { name, hint: name, height: LIST, is_part: true, noun: "", make: "" } }
    }

    /// What to say when a search finds nothing: "No filament called “Foo”", with a button that makes one if `make` has a label
    /// for it.
    pub fn none(mut self, noun: &'a str, make: &'a str) -> Self {
        (self.look.noun, self.look.make) = (noun, make);
        self
    }

    /// What was typed into the search.
    pub fn query(ui: &Ui, id: Id) -> String {
        ui.data(|d| d.get_temp::<State>(id.with("state"))).unwrap_or_default().query
    }

    /// How high it gets before it scrolls.
    pub fn height(mut self, height: f32) -> Self {
        self.look.height = height;
        self
    }

    pub fn show(self, ui: &mut Ui, items: &[SelectItem], selected: Option<usize>) -> Option<Pick> {
        let id = self.id.with("state");
        let pass = ui.ctx().cumulative_pass_nr();
        let is_new = ui.data(|d| d.get_temp::<State>(id)).is_none_or(|state| pass > state.pass + 3);
        if is_new {
            let state = State { highlighted: selected.unwrap_or(0), ..State::default() };
            ui.data_mut(|d| d.insert_temp(id, state));
        }
        list(ui, id, &self.look, items, selected)
    }
}

const SEARCH_THRESHOLD: usize = 8;
const ROW: f32 = 28.0;
/// How high a list gets before it scrolls.
const LIST: f32 = 320.0;

impl<'a> Select<'a> {
    pub fn new(name: &'a str, id: Id) -> Self {
        Self {
            name,
            id,
            width: 160.0,
            list_width: 0.0,
            look: Look::Well,
            ink: None,
            placeholder: "Choose…",
            strong: false,
            detail: "",
        }
    }

    /// Grayed text at the right end of the closed control.
    pub fn detail(mut self, text: &'a str) -> Self {
        self.detail = text;
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// Makes the list wider than the button.
    pub fn list_width(mut self, width: f32) -> Self {
        self.list_width = width;
        self
    }

    pub fn placeholder(mut self, text: &'a str) -> Self {
        self.placeholder = text;
        self
    }

    pub fn strong(mut self) -> Self {
        self.strong = true;
        self
    }

    /// For rows of settings: no outline at rest, and only as wide as its text, up to `width`.
    pub fn quiet(mut self) -> Self {
        self.look = Look::Quiet;
        self.strong = true;
        self
    }

    /// Another ink than the usual one, such as the secondary one for an inherited value.
    pub fn ink(mut self, ink: Color32) -> Self {
        self.ink = Some(ink);
        self
    }

    /// Shows the control and returns the index of a newly picked item.
    pub fn show(
        self,
        ui: &mut Ui,
        items: &[SelectItem],
        selected: Option<usize>,
    ) -> (Response, Option<usize>) {
        let (response, pick) = self.show_starred(ui, items, selected);
        let picked = pick.and_then(|pick| match pick {
            Pick::Item(index) => Some(index),
            Pick::Star(_) | Pick::Make => None,
        });
        (response, picked)
    }

    /// The same for items that can be favorites.
    pub fn show_starred(
        self,
        ui: &mut Ui,
        items: &[SelectItem],
        selected: Option<usize>,
    ) -> (Response, Option<Pick>) {
        let width = self.list_width.max(self.width);
        let (name, id) = (self.name, self.id);
        let chosen = selected.and_then(|i| items.get(i)).map(|item| (item.label, item.swatch));
        let (response, opens) = self.closed(ui, chosen);
        let state_id = id.with("state");
        if opens {
            let state = State { highlighted: selected.unwrap_or(0), ..State::default() };
            ui.data_mut(|d| d.insert_temp(state_id, state));
        }
        let picked = popup(&response, name, width)
            .show(|ui| {
                ui.set_width(width - 8.0);
                let look = List {
                    name: "Filter list",
                    hint: "Type to filter",
                    height: LIST,
                    is_part: false,
                    noun: "",
                    make: "",
                };
                list(ui, state_id, &look, items, selected)
            })
            .and_then(|inner| inner.inner);
        if matches!(picked, Some(Pick::Item(_))) {
            Popup::close_id(ui.ctx(), Popup::default_response_id(&response));
            response.request_focus();
        }
        (response, picked)
    }

    /// The same for what is easier to recognize than to read: `body` fills what opens, and closes it with `ui.close()`.
    pub fn show_with<R>(
        self,
        ui: &mut Ui,
        chosen: Option<&str>,
        body: impl FnOnce(&mut Ui) -> R,
    ) -> (Response, Option<R>) {
        let (name, width) = (self.name, self.list_width.max(self.width));
        let (response, _) = self.closed(ui, chosen.map(|text| (text, None)));
        let shown = popup(&response, name, width).show(|ui| {
            ui.set_width(width - 8.0);
            body(ui)
        });
        (response, shown.map(|shown| shown.inner))
    }

    /// The control at rest, and whether what belongs to it opens now.
    fn closed(self, ui: &mut Ui, chosen: Option<(&str, Option<Swatch>)>) -> (Response, bool) {
        let c = colors(ui);
        let (text, swatch) = chosen.unwrap_or((self.placeholder, None));
        let style = if self.strong { Type::Strong } else { Type::Body };
        let is_quiet = self.look == Look::Quiet;
        let (width, height) = if is_quiet {
            ((paint::text(ui, text, style).size().x + 32.0).min(self.width), size::TARGET)
        } else {
            (self.width, row_height(ui))
        };
        let (_, rect) = ui.allocate_space(vec2(width, height));
        let response = ui.interact(rect, self.id, Sense::click());
        let popup_id = Popup::default_response_id(&response);
        let was_open = Popup::is_id_open(ui.ctx(), popup_id);
        response.widget_info(|| WidgetInfo {
            label: Some(self.name.into()),
            current_text_value: Some(text.into()),
            ..WidgetInfo::new(Role::ComboBox)
        });
        ui.ctx().accesskit_node_builder(self.id, |node| node.set_expanded(was_open));

        let mut shape = paint::field(ui, rect, self.look, &response, false);
        if was_open {
            (shape.fill, shape.stroke) = (c.raised, egui::Stroke::new(1.0, c.outline));
        } else if response.has_focus() {
            // The ring says so, and only to those who use the keyboard.
            shape.fill = if is_quiet { Color32::TRANSPARENT } else { c.sunken };
            shape.stroke = egui::Stroke::new(1.0, c.edge);
        }
        ui.painter().add(shape);
        let ink = if chosen.is_some() { self.ink.unwrap_or(c.ink) } else { c.ink_3 };
        let lead = space::M + swatch.map_or(0.0, |_| size::SWATCH + space::S);
        let room = rect.width() - 23.0 - lead;
        let galley = elided(ui, text, style, ink, room);
        // The name goes first where there is not enough room for both.
        let left = room - galley.size().x - 12.0;
        if !self.detail.is_empty() && left > 24.0 {
            let detail = elided(ui, self.detail, Type::Small, c.ink_3, left);
            paint::put_right(ui.painter(), detail, rect.right_center() - vec2(24.0, 0.0), c.ink_3);
        }
        if let Some(swatch) = swatch {
            put_swatch(ui, rect.left_center() + vec2(space::M, 0.0), swatch);
        }
        paint::put(ui.painter(), galley, rect.left_center() + vec2(lead, 0.0), ink);
        Icon::ChevronDown.paint(
            ui.painter(),
            rect.right_center() - vec2(13.0, 0.0),
            size::ICON_SMALL,
            c.ink_2,
        );
        focus_ring(ui, &response, rect);

        // Down opens a closed list, as native combo boxes do.
        let by_key = response.has_focus()
            && !was_open
            && ui.input(|i| i.key_pressed(Key::ArrowDown) && i.modifiers.alt);
        if by_key {
            Popup::open_id(ui.ctx(), popup_id);
        }
        let opens = by_key || response.clicked() && !was_open;
        (response, opens)
    }
}

type Swatch = (Color32, Option<usize>);

/// `at` is the middle of its left edge.
fn put_swatch(ui: &Ui, at: egui::Pos2, (color, number): Swatch) {
    let place = Rect::from_center_size(at + vec2(size::SWATCH / 2.0, 0.0), vec2(size::SWATCH, size::SWATCH));
    super::filament::paint_swatch(ui, place, color, &number.map(|one| one.to_string()).unwrap_or_default());
}

fn popup<'a>(response: &Response, name: &str, width: f32) -> Popup<'a> {
    super::menu(response)
        .accessible_name(name)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .gap(4.0)
        .width(width)
}

fn list(
    ui: &mut Ui,
    state_id: Id,
    look: &List,
    items: &[SelectItem],
    selected: Option<usize>,
) -> Option<Pick> {
    let c = colors(ui);
    ui.spacing_mut().item_spacing.y = 0.0;
    let mut state: State = ui.data(|d| d.get_temp(state_id)).unwrap_or_default();
    let opening = !state.is_shown;
    state.is_shown = !ui.is_sizing_pass();
    state.pass = ui.ctx().cumulative_pass_nr();
    let query_id = state_id.with("query");
    let has_keys = !look.is_part || ui.memory(|m| m.has_focus(query_id));
    let (up, down, enter) = ui.input_mut(|i| {
        let mut take = |key| has_keys && i.consume_key(egui::Modifiers::NONE, key);
        (take(Key::ArrowUp), take(Key::ArrowDown), take(Key::Enter))
    });
    let searchable = look.is_part || items.len() > SEARCH_THRESHOLD;
    if searchable {
        let width = ui.available_width();
        let field = search_field(ui, query_id, look.name, &mut state.query, look.hint, width);
        if opening {
            field.request_focus();
        }
        if field.changed() {
            state.highlighted = 0;
        }
        ui.add_space(4.0);
    }
    let mut visible: Vec<usize> = (0..items.len()).collect();
    if !state.query.is_empty() {
        let mut scored: Vec<(i32, usize)> = visible
            .iter()
            .filter(|&&i| !items[i].is_repeated)
            .filter_map(|&i| {
                let item = &items[i];
                let more = format!("{} {}", item.group, item.detail);
                Some((fuzzy::score_with(&state.query, item.label, &more)?, i))
            })
            .collect();
        scored.sort_by_key(|&(score, i)| (-score, i));
        visible = scored.into_iter().map(|(_, i)| i).collect();
    }
    let position = if state.query.is_empty() {
        visible.iter().position(|&i| i == state.highlighted).unwrap_or(0)
    } else {
        state.highlighted.min(visible.len().saturating_sub(1))
    };
    let last = visible.len().saturating_sub(1);
    let position = match (up, down) {
        (true, _) => position.checked_sub(1).unwrap_or(last),
        (_, true) => {
            if position == last {
                0
            } else {
                position + 1
            }
        }
        _ => position,
    };
    state.highlighted =
        if state.query.is_empty() { visible.get(position).copied().unwrap_or(0) } else { position };

    let mut picked = (enter && !opening).then(|| visible.get(position).copied().map(Pick::Item)).flatten();
    if visible.is_empty() {
        ui.add_space(space::M);
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = space::S;
            let query = state.query.trim();
            if look.noun.is_empty() || query.is_empty() {
                super::label(ui, "Nothing matches", Type::Small);
                return;
            }
            super::label(ui, &format!("No {} called “{}”", look.noun, crate::line(query)), Type::Body);
            if !look.make.is_empty() && ui.add(Button::new(look.make).icon(Icon::Plus).compact()).clicked() {
                picked = Some(Pick::Make);
            }
            if ui.add(Button::quiet("Clear search").compact()).clicked() {
                state.query.clear();
                ui.memory_mut(|m| m.request_focus(query_id));
            }
        });
        ui.add_space(space::M);
    }
    // The popup is as high as it was when last measured, which is too low for a list that got longer or found its width.
    let area = ScrollArea::vertical().max_height(look.height).min_scrolled_height(look.height);
    // Where Tab leads on to other controls, the rows are for the arrow keys.
    let sense = if look.is_part { Sense::click() - Sense::FOCUSABLE } else { Sense::click() };
    area.auto_shrink([false, true]).show(ui, |ui| {
        let mut group = "";
        for (row, &index) in visible.iter().enumerate() {
            let item = &items[index];
            if state.query.is_empty() && item.group != group {
                group = item.group;
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    super::label(ui, group, Type::Heading);
                });
                ui.add_space(2.0);
            }
            let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), sense);
            response.widget_info(|| {
                WidgetInfo::selected(
                    Role::ListBoxOption,
                    true,
                    Some(index) == selected,
                    &*crate::line(item.label),
                )
            });
            if opening && row == position {
                // Where it was, from the start. The way there through a long list tells nothing.
                ui.scroll_to_rect_animation(rect, Some(egui::Align::Center), ScrollAnimation::none());
            } else if (up || down) && row == position {
                response.scroll_to_me(None);
            }
            if !ui.is_rect_visible(rect) {
                continue;
            }
            let fill = if response.hovered() || row == position { c.hover } else { Color32::TRANSPARENT };
            ui.painter().rect_filled(rect, radius::CONTROL, fill);
            if Some(index) == selected {
                Icon::Check.paint(ui.painter(), rect.left_center() + vec2(14.0, 0.0), 14.0, c.accent);
            }
            let star = item.star.map(|on| {
                let place = Rect::from_center_size(rect.right_center() - vec2(16.0, 0.0), vec2(24.0, 24.0));
                let name = if on { "Remove from favorites" } else { "Add to favorites" };
                let star = ui.interact(place, state_id.with(("star", index)), sense);
                let label = format!("{name}: {}", crate::line(item.label));
                star.widget_info(|| WidgetInfo::labeled(Role::Button, true, &label));
                if on || response.hovered() || star.hovered() || star.has_focus() {
                    let ink = if on || star.hovered() { c.ink } else { c.ink_3 };
                    // A filled one and an outline, so that the color does not stand alone.
                    if on {
                        ui.painter().circle_filled(place.center(), 9.0, c.accent_soft);
                    }
                    Icon::Star.paint(ui.painter(), place.center(), 14.0, ink);
                }
                star.on_hover_text(name)
            });
            if star.as_ref().is_some_and(Response::clicked) {
                picked = Some(Pick::Star(index));
            }
            let end = if star.is_some() { 32.0 } else { 8.0 };
            // Without headings, the row says what it belongs to.
            let place = [item.group, item.detail].into_iter().filter(|text| !text.is_empty());
            let place = match state.query.is_empty() {
                true => item.detail.to_owned(),
                false => place.collect::<Vec<_>>().join(" · "),
            };
            // Figures of equal width, so that layer heights line up from row to row.
            let font = FontId { family: Type::Value.font().family, ..Type::Small.font() };
            let detail = ui.painter().text(
                rect.right_center() - vec2(end, 0.0),
                Align2::RIGHT_CENTER,
                crate::line(&place),
                font,
                c.ink_3,
            );
            let lead = 28.0 + item.swatch.map_or(0.0, |_| size::SWATCH + space::S);
            if let Some(swatch) = item.swatch {
                put_swatch(ui, rect.left_center() + vec2(28.0, 0.0), swatch);
            }
            let style = if Some(index) == selected { Type::Strong } else { Type::Body };
            let galley = elided(ui, item.label, style, c.ink, {
                let mark = if item.mark.is_some() { 20.0 } else { 0.0 };
                rect.width() - detail.width() - 8.0 - lead - end - mark
            });
            if let Some((icon, _)) = item.mark {
                let at = pos2(rect.left() + lead + galley.size().x + 12.0, rect.center().y);
                icon.paint(ui.painter(), at, 13.0, c.ink_3);
            }
            ui.painter().galley(
                pos2(rect.left() + lead, rect.center().y - galley.size().y / 2.0),
                galley,
                c.ink,
            );
            if response.clicked() {
                picked = Some(Pick::Item(index));
            }
            let meaning = item.mark.map_or("", |(_, meaning)| meaning);
            let tips = [item.tip, meaning].into_iter().filter(|text| !text.is_empty());
            let tips: Vec<&str> = tips.collect();
            if !tips.is_empty() {
                response.on_hover_text(crate::line(&tips.join("\n\n")));
            }
        }
    });
    ui.data_mut(|d| d.insert_temp(state_id, state));
    picked
}
