use egui::{
    Align2, Color32, Id, Key, Popup, Response, Role, ScrollArea, Sense, Stroke, StrokeKind, Ui, WidgetInfo,
    pos2, vec2,
};

use super::text::search_field;
use crate::theme::{CONTROL_HEIGHT, RADIUS, Type, colors, focus_ring};
use crate::{Icon, fuzzy};

pub struct SelectItem<'a> {
    pub label: &'a str,
    /// Shown greyed on the right.
    pub detail: &'a str,
    /// Items sharing a group appear under one heading. Keep them adjacent.
    pub group: &'a str,
}

impl<'a> SelectItem<'a> {
    pub fn new(label: &'a str) -> Self {
        Self { label, detail: "", group: "" }
    }
}

/// A drop-down. Lists over eight items get a search field; typing goes straight into it.
#[must_use]
pub struct Select<'a> {
    name: &'a str,
    id: Id,
    width: f32,
    list_width: f32,
    height: f32,
    placeholder: &'a str,
    strong: bool,
}

#[derive(Clone, Default)]
struct State {
    query: String,
    highlighted: usize,
}

const SEARCH_THRESHOLD: usize = 8;
const ROW: f32 = 28.0;

impl<'a> Select<'a> {
    pub fn new(name: &'a str, id: Id) -> Self {
        Self {
            name,
            id,
            width: 160.0,
            list_width: 0.0,
            height: CONTROL_HEIGHT,
            placeholder: "Choose…",
            strong: false,
        }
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

    /// Shows the control and returns the index of a newly picked item.
    pub fn show(
        self,
        ui: &mut Ui,
        items: &[SelectItem],
        selected: Option<usize>,
    ) -> (Response, Option<usize>) {
        let c = colors(ui);
        let text = selected.and_then(|i| items.get(i)).map_or(self.placeholder, |item| item.label);
        let (_, rect) = ui.allocate_space(vec2(self.width, self.height));
        let response = ui.interact(rect, self.id, Sense::click());
        let popup_id = Popup::default_response_id(&response);
        let was_open = Popup::is_id_open(ui.ctx(), popup_id);
        response.widget_info(|| WidgetInfo {
            label: Some(self.name.into()),
            current_text_value: Some(text.into()),
            ..WidgetInfo::new(Role::ComboBox)
        });
        ui.ctx().accesskit_node_builder(self.id, |node| node.set_expanded(was_open));

        let fill = if was_open {
            c.press
        } else if response.hovered() {
            c.hover
        } else {
            c.raised
        };
        let border = if response.hovered() { c.ink_3 } else { c.outline };
        ui.painter().rect(rect, RADIUS, fill, Stroke::new(1.0, border), StrokeKind::Inside);
        let ink = if selected.is_some() { c.ink } else { c.ink_3 };
        let style = if self.strong { Type::Strong } else { Type::Body };
        let galley = elided(ui, text, style, ink, rect.width() - 30.0);
        ui.painter().galley(pos2(rect.left() + 8.0, rect.center().y - galley.size().y / 2.0), galley, ink);
        Icon::ChevronDown.paint(ui.painter(), rect.right_center() - vec2(13.0, 0.0), 14.0, c.ink_2);
        focus_ring(ui, &response, rect);

        // Down opens a closed list, as native combo boxes do.
        if response.has_focus() && !was_open && ui.input(|i| i.key_pressed(Key::ArrowDown) && i.modifiers.alt)
        {
            Popup::open_id(ui.ctx(), popup_id);
        }
        let state_id = self.id.with("state");
        if response.clicked() && !was_open {
            let state = State { query: String::new(), highlighted: selected.unwrap_or(0) };
            ui.data_mut(|d| d.insert_temp(state_id, state));
        }
        let width = self.list_width.max(self.width);
        let picked = Popup::menu(&response)
            .accessible_name(self.name)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .gap(4.0)
            .width(width)
            .show(|ui| {
                ui.set_width(width - 8.0);
                list(ui, state_id, items, selected, !was_open)
            })
            .and_then(|inner| inner.inner);
        if picked.is_some() {
            Popup::close_id(ui.ctx(), popup_id);
            response.request_focus();
        }
        (response, picked)
    }
}

fn list(
    ui: &mut Ui,
    state_id: Id,
    items: &[SelectItem],
    selected: Option<usize>,
    opening: bool,
) -> Option<usize> {
    let c = colors(ui);
    ui.spacing_mut().item_spacing.y = 0.0;
    let mut state: State = ui.data(|d| d.get_temp(state_id)).unwrap_or_default();
    let (up, down, enter) = ui.input_mut(|i| {
        let mut take = |key| i.consume_key(egui::Modifiers::NONE, key);
        (take(Key::ArrowUp), take(Key::ArrowDown), take(Key::Enter))
    });
    let searchable = items.len() > SEARCH_THRESHOLD;
    if searchable {
        let width = ui.available_width();
        let field = search_field(
            ui,
            state_id.with("query"),
            "Filter list",
            &mut state.query,
            "Type to filter",
            width,
        );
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
            .filter_map(|&i| Some((fuzzy::score_with(&state.query, items[i].label, items[i].group)?, i)))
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

    let mut picked = (enter && !opening).then(|| visible.get(position).copied()).flatten();
    if visible.is_empty() {
        ui.add_space(8.0);
        ui.vertical_centered(|ui| super::label(ui, "Nothing matches", Type::Small));
        ui.add_space(8.0);
    }
    ScrollArea::vertical().max_height(320.0).auto_shrink([false, true]).show(ui, |ui| {
        let mut group = "";
        for (row, &index) in visible.iter().enumerate() {
            let item = &items[index];
            if state.query.is_empty() && item.group != group {
                group = item.group;
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    super::label(ui, group, Type::Small);
                });
                ui.add_space(2.0);
            }
            let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
            response.widget_info(|| {
                WidgetInfo::selected(
                    Role::ListBoxOption,
                    true,
                    Some(index) == selected,
                    &*crate::line(item.label),
                )
            });
            if (up || down || opening) && row == position {
                response.scroll_to_me(None);
            }
            if !ui.is_rect_visible(rect) {
                continue;
            }
            let fill = if response.hovered() || row == position { c.hover } else { Color32::TRANSPARENT };
            ui.painter().rect_filled(rect, RADIUS, fill);
            if Some(index) == selected {
                Icon::Check.paint(ui.painter(), rect.left_center() + vec2(14.0, 0.0), 14.0, c.accent);
            }
            let detail = Align2::RIGHT_CENTER.pos_in_rect(&rect.shrink(8.0));
            let detail = ui.painter().text(
                detail,
                Align2::RIGHT_CENTER,
                crate::line(item.detail),
                Type::Small.font(),
                c.ink_3,
            );
            let galley = elided(ui, item.label, Type::Body, c.ink, rect.width() - detail.width() - 44.0);
            ui.painter().galley(
                pos2(rect.left() + 28.0, rect.center().y - galley.size().y / 2.0),
                galley,
                c.ink,
            );
            if response.clicked() {
                picked = Some(index);
            }
        }
    });
    ui.data_mut(|d| d.insert_temp(state_id, state));
    picked
}

pub(crate) fn elided(
    ui: &Ui,
    text: &str,
    style: Type,
    color: Color32,
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(crate::line(text).into(), style.font(), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(8.0));
    ui.painter().layout_job(job)
}
