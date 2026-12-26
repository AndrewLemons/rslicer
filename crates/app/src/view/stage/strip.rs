//! The strip above the dock with the options of the tool in use. One anatomy for all tools: what it is called and what a
//! click will do, its options in the order of their importance, and how to finish. What does not fit goes behind `⋯`.

use egui::{Align, Id, Layout as Lay, Popup, PopupCloseBehavior, RectAlign, Ui, pos2};
use rslicer_ui::theme::{Type, colors, row_height, size, space};
use rslicer_ui::{
    Button, Icon, NumberField, Pick, PickList, Segment, Segments, Select, SelectItem, Surface, divider,
    icon_button, key_hint, label, label_color, switch,
};

use crate::state::hints::Hint;
use crate::view::Shell;
use crate::view::shell::Layout;

const NUMBER: f32 = 78.0;
/// Of the popover behind `⋯`.
const POPOVER: f32 = 296.0;
/// Of lists that are drawn in it.
const LIST: f32 = 148.0;
const MORE: &str = "More options";

/// Where an option is drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Where {
    Strip,
    /// Behind `⋯`, where options stand below each other.
    More,
}

type Draw = Box<dyn Fn(&mut Shell, &mut Ui, Where)>;

/// One option, or one way to finish.
pub(super) struct Item {
    key: &'static str,
    /// Written before it.
    name: String,
    draw: Draw,
}

impl Item {
    pub fn new(key: &'static str, draw: impl Fn(&mut Shell, &mut Ui, Where) + 'static) -> Self {
        Self { key, name: String::new(), draw: Box::new(draw) }
    }

    pub fn named(self, name: &str) -> Self {
        Self { name: name.into(), ..self }
    }

    /// A button without a pending result: one more thing the tool can do.
    pub fn button(
        key: &'static str,
        text: impl Into<String>,
        icon: Icon,
        tip: &'static str,
        press: impl Fn(&mut Shell) + 'static,
    ) -> Self {
        let text = text.into();
        Self::new(key, move |shell, ui, _| {
            let response = ui.add(Button::quiet(&text).icon(icon));
            let response = if tip.is_empty() { response } else { response.on_hover_text(tip) };
            if response.clicked() {
                press(shell);
            }
        })
    }

    /// The step that finishes: solid, at the right end.
    pub fn finish(key: &'static str, text: &'static str, press: impl Fn(&mut Shell) + 'static) -> Self {
        Self::new(key, move |shell, ui, _| {
            if ui.add(Button::primary(text)).clicked() {
                press(shell);
            }
        })
    }

    pub fn done() -> Self {
        Self::finish("done", "Done", |shell| shell.workspace.put_tool_away())
    }

    pub fn switch(
        key: &'static str,
        name: &'static str,
        is_on: bool,
        set: impl Fn(&mut Shell, bool) + 'static,
    ) -> Self {
        Self::new(key, move |shell, ui, _| {
            let mut now = is_on;
            if switch(ui, &mut now, name).clicked() {
                set(shell, now);
            }
        })
        .named(name)
    }

    /// One of a few.
    pub fn choice(
        key: &'static str,
        name: &'static str,
        texts: &'static [&'static str],
        chosen: Option<usize>,
        set: impl Fn(&mut Shell, usize) + 'static,
    ) -> Self {
        Self::new(key, move |shell, ui, place| {
            let items: Vec<_> = texts.iter().map(|text| Segment::new(text)).collect();
            let mut segments = Segments::new(Id::unique(("strip choice", key)), name, &items);
            if place == Where::More {
                segments = segments.width(ui.available_width());
            }
            if let Some(index) = segments.show(ui, chosen) {
                set(shell, index);
            }
        })
    }

    /// One of many.
    pub fn list(
        key: &'static str,
        name: &'static str,
        texts: Vec<String>,
        chosen: Option<usize>,
        width: f32,
        set: impl Fn(&mut Shell, usize) + 'static,
    ) -> Self {
        Self::new(key, move |shell, ui, place| {
            let items: Vec<_> = texts.iter().map(|text| SelectItem::new(text)).collect();
            let id = Id::unique(("strip list", key));
            let picked = match place {
                Where::Strip => {
                    Select::new(name, id).width(width).list_width(240.0).show(ui, &items, chosen).1
                }
                // One popover closes the other, so the list is part of this one.
                Where::More => {
                    ui.vertical(|ui| {
                        label_color(ui, name, Type::Small, colors(ui).ink_2);
                        match PickList::new(id.with("list"), name).height(LIST).show(ui, &items, chosen) {
                            Some(Pick::Item(index)) => Some(index),
                            _ => None,
                        }
                    })
                    .inner
                }
            };
            if let Some(index) = picked {
                set(shell, index);
            }
        })
    }
}

/// A number with its name, for [`Item`]s. Drags become one step.
pub(super) struct Number {
    pub key: &'static str,
    pub name: &'static str,
    pub unit: &'static str,
    pub value: f64,
    pub range: (f64, f64),
    pub step: f64,
    pub decimals: usize,
}

impl Number {
    pub fn new(key: &'static str, name: &'static str, value: f64, unit: &'static str) -> Self {
        Self { key, name, unit, value, range: (f64::NEG_INFINITY, f64::INFINITY), step: 1.0, decimals: 2 }
    }

    pub fn range(self, low: f64, high: f64) -> Self {
        Self { range: (low, high), ..self }
    }

    pub fn step(self, step: f64) -> Self {
        Self { step, ..self }
    }

    pub fn decimals(self, decimals: usize) -> Self {
        Self { decimals, ..self }
    }

    /// `set` gets the new value, and a tag that joins the changes of one drag.
    pub fn show(self, set: impl Fn(&mut Shell, f64, Option<u64>) + 'static) -> Item {
        let name = self.name;
        let id = Id::unique(("strip number", self.key));
        Item::new(self.key, move |shell, ui, _| {
            let mut value = self.value;
            let field =
                NumberField::new(self.name, &mut value).unit(self.unit).range(self.range.0, self.range.1);
            let response = field.step(self.step).decimals(self.decimals).width(NUMBER).show(ui, id);
            if response.changed() {
                set(shell, value, response.dragged().then(|| id.value()));
            }
            if response.drag_stopped() {
                shell.workspace.seal();
            }
        })
        .named(name)
    }
}

/// The options of a tool.
pub(super) struct Strip {
    pub id: &'static str,
    pub hint: Hint,
    /// The most important one first. The last ones go behind `⋯` when there is no room.
    pub options: Vec<Item>,
    /// Always behind `⋯`.
    pub more: Vec<Item>,
    /// At the right end, always in sight.
    pub actions: Vec<Item>,
}

/// What is in the strip, for a width.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Fit {
    has_text: bool,
    has_keys: bool,
    options: usize,
    has_more: bool,
}

/// What everything in a strip needs, with the gaps after it.
struct Needs {
    title: f32,
    text: f32,
    keys: f32,
    options: Vec<f32>,
    more: f32,
    actions: f32,
}

/// Keys are the first to go, then the explanation, then options from the last one on.
fn fit(needs: &Needs, has_more: bool, room: f32) -> Fit {
    let more = |has| if has { needs.more } else { 0.0 };
    let all: f32 = needs.title + needs.options.iter().sum::<f32>() + needs.actions + more(has_more);
    for (has_text, has_keys) in [(true, true), (true, false), (false, false)] {
        let extra = if has_text { needs.text } else { 0.0 } + if has_keys { needs.keys } else { 0.0 };
        if all + extra <= room {
            return Fit { has_text, has_keys, options: needs.options.len(), has_more };
        }
    }
    let mut used = needs.title + needs.actions + needs.more;
    let fitting = needs.options.iter().take_while(|width| {
        used += **width;
        used <= room
    });
    Fit { has_text: false, has_keys: false, options: fitting.count(), has_more: true }
}

impl Shell {
    /// Shows a strip above the dock, or above the one that is there already.
    pub(super) fn show_strip(&mut self, ui: &mut Ui, layout: &Layout, strip: &Strip) {
        let id = Id::unique(("strip", strip.id));
        let size: Option<egui::Vec2> = ui.data(|d| d.get_temp(id));
        let mut slot = layout.tool_strip(size.map_or(0.0, |size| size.x));
        if let Some(below) = self.strip {
            slot.at = pos2(slot.at.x, below.top() - space::GAP);
        }
        let margin = egui::Margin { left: 12, right: 6, top: 6, bottom: 6 };
        let gap = space::L;
        let room = slot.most.x - f32::from(margin.left + margin.right);
        let known =
            |ui: &Ui, key: &str| ui.data(|d| d.get_temp::<f32>(id.with(key))).map(|width| width + gap);
        let widths: Vec<Option<f32>> = strip.options.iter().map(|item| known(ui, item.key)).collect();
        let needs = Needs {
            title: known(ui, "title").unwrap_or_default(),
            // It changes while the tool is used, which must not move the rest around.
            text: known(ui, "text").unwrap_or_default(),
            keys: known(ui, "keys").unwrap_or_default(),
            options: widths.iter().map(|width| width.unwrap_or_default()).collect(),
            more: size::TARGET + gap,
            actions: known(ui, "actions").unwrap_or_default(),
        };
        let fit = if widths.contains(&None) {
            Fit { has_text: true, has_keys: true, options: widths.len(), has_more: true }
        } else {
            fit(&needs, !strip.more.is_empty(), room)
        };
        let mut is_new = false;
        let mut note = |ui: &Ui, key: &str, width: f32| {
            let old: Option<f32> = ui.data(|d| d.get_temp(id.with(key)));
            if old.is_none_or(|old| (old - width).abs() > 0.5) {
                ui.data_mut(|d| d.insert_temp(id.with(key), width));
                is_new = true;
            }
        };
        let shown = slot.show(ui, id, Surface::bar().margin(margin), |ui| {
            // Wider than there is room while the parts are measured, which nobody sees.
            ui.set_max_width(10_000.0);
            ui.spacing_mut().item_spacing.x = gap;
            let measured =
                |ui: &mut Ui, add: &mut dyn FnMut(&mut Ui)| ui.scope(|ui| add(ui)).response.rect.width();
            let width = measured(ui, &mut |ui| {
                let title = label(ui, strip.hint.title, Type::Strong);
                if !fit.has_text && !strip.hint.text.is_empty() {
                    title.on_hover_text(&strip.hint.text);
                }
            });
            note(ui, "title", width);
            if fit.has_text && !strip.hint.text.is_empty() {
                let ink = colors(ui).ink_2;
                let width = measured(ui, &mut |ui| _ = label_color(ui, &strip.hint.text, Type::Body, ink));
                note(ui, "text", width);
            }
            if fit.has_keys && !strip.hint.keys.is_empty() {
                let width = measured(ui, &mut |ui| {
                    ui.spacing_mut().item_spacing.x = space::M;
                    strip.hint.keys.iter().for_each(|(key, meaning)| key_hint(ui, key, meaning));
                });
                note(ui, "keys", width);
            }
            for item in &strip.options[..fit.options] {
                let width = measured(ui, &mut |ui| {
                    ui.spacing_mut().item_spacing.x = space::S;
                    if !item.name.is_empty() {
                        label(ui, &item.name, Type::Body);
                    }
                    (item.draw)(self, ui, Where::Strip);
                });
                note(ui, item.key, width);
            }
            if fit.has_more {
                let rest: Vec<&Item> = strip.options[fit.options..].iter().chain(&strip.more).collect();
                self.more_options(ui, &rest);
            }
            if !strip.actions.is_empty() {
                let width = measured(ui, &mut |ui| {
                    ui.spacing_mut().item_spacing.x = space::S;
                    if !strip.options.is_empty() || !strip.more.is_empty() {
                        divider(ui, 20.0);
                    }
                    strip.actions.iter().for_each(|item| (item.draw)(self, ui, Where::Strip));
                });
                note(ui, "actions", width);
            }
        });
        if is_new {
            ui.ctx().request_discard("measuring the options of a tool");
        }
        self.strip = Some(shown.response.rect);
    }

    fn more_options(&mut self, ui: &mut Ui, items: &[&Item]) {
        let button = icon_button(ui, Icon::Ellipsis, MORE);
        let popup = Popup::menu(&button).align(RectAlign::TOP_END).gap(space::L);
        popup.close_behavior(PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_width(POPOVER);
            egui::Frame::new().inner_margin(space::S as i8).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = space::S;
                for item in items {
                    ui.horizontal(|ui| {
                        // Names stand in the middle of what they name.
                        ui.set_min_height(row_height(ui));
                        if item.name.is_empty() {
                            return (item.draw)(self, ui, Where::More);
                        }
                        label(ui, &item.name, Type::Body);
                        ui.with_layout(Lay::right_to_left(Align::Center), |ui| {
                            (item.draw)(self, ui, Where::More);
                        });
                    });
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_matters_least_makes_room_first() {
        let needs = Needs {
            title: 50.0,
            text: 200.0,
            keys: 60.0,
            options: vec![100.0, 80.0, 90.0],
            more: 40.0,
            actions: 70.0,
        };
        let shown = |room| {
            let fit = fit(&needs, false, room);
            (fit.has_text, fit.has_keys, fit.options, fit.has_more)
        };
        assert_eq!(shown(650.0), (true, true, 3, false));
        assert_eq!(shown(620.0), (true, false, 3, false));
        assert_eq!(shown(400.0), (false, false, 3, false));
        assert_eq!(shown(380.0), (false, false, 2, true));
        assert_eq!(shown(100.0), (false, false, 0, true));
        assert!(fit(&needs, true, 2000.0).has_more);
    }
}
