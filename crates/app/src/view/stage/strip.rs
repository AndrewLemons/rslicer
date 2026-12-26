//! The strip above the dock with the options of the tool in use. One frame for all tools, in one row: what it is called, its
//! options in the order of their importance, what a click does, and how to finish. What does not fit is on a page of the
//! inspector, which covers nothing.

use egui::{Align, Id, Layout as Lay, Ui, vec2};
use rslicer_ui::theme::{Type, colors, row_height, size, space};
use rslicer_ui::{
    Button, Icon, NumberField, Segment, Segments, Select, SelectItem, Surface, divider, key_hint, label,
    label_color, switch, truncated,
};

use crate::state::hints::Hint;
use crate::state::stage::{InspectorPage, Surface as Shown};
use crate::view::Shell;
use crate::view::shell::Layout;

const NUMBER: f32 = 78.0;
/// Between two options.
const GAP: f32 = space::L;
/// What a hairline between two groups takes, with the air at its sides.
const RULE: f32 = rslicer_ui::DIVIDER + 2.0 * space::S;
/// Fewer letters of an explanation say nothing.
const LEAST_TEXT: f32 = 90.0;
/// Controls on the page, after their name.
const PAGE_SEGMENTS: f32 = 200.0;
const PAGE_LIST: f32 = 180.0;

/// Where an option is drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Where {
    Strip,
    /// In the inspector, where options stand below each other.
    Page,
}

type Draw = Box<dyn Fn(&mut Shell, &mut Ui, Where)>;

/// One option, or one way to finish.
pub(super) struct Item {
    key: &'static str,
    /// Written before it.
    name: String,
    /// Has all of the width of the page.
    is_wide: bool,
    draw: Draw,
}

impl Item {
    pub fn new(key: &'static str, draw: impl Fn(&mut Shell, &mut Ui, Where) + 'static) -> Self {
        Self { key, name: String::new(), is_wide: false, draw: Box::new(draw) }
    }

    pub fn named(self, name: &str) -> Self {
        Self { name: name.into(), ..self }
    }

    /// The name of the options below it on the page.
    pub fn heading(text: &'static str) -> Self {
        let draw = move |_: &mut Shell, ui: &mut Ui, _| {
            ui.vertical(|ui| {
                ui.add_space(space::S);
                label(ui, text, Type::Heading);
            });
        };
        Self::new(text, draw).wide()
    }

    pub fn wide(self) -> Self {
        Self { is_wide: true, ..self }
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

    /// The step that the tool is for: at the right end, before *Done*.
    pub fn finish(key: &'static str, text: impl Into<String>, press: impl Fn(&mut Shell) + 'static) -> Self {
        let text = text.into();
        Self::new(key, move |shell, ui, _| {
            if ui.add(Button::raised(&text)).clicked() {
                press(shell);
            }
        })
    }

    /// The way out, the same for every tool.
    pub fn done(leave: impl Fn(&mut Shell) + 'static) -> Self {
        Self::new("done", move |shell, ui, _| {
            if ui.add(Button::quiet("Done")).on_hover_text("Esc").clicked() {
                leave(shell);
            }
        })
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
            if place == Where::Page {
                segments = segments.width(ui.available_width().min(PAGE_SEGMENTS));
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
            let width = if place == Where::Strip { width } else { ui.available_width().min(PAGE_LIST) };
            let picked = Select::new(name, id).width(width).list_width(240.0).show(ui, &items, chosen).1;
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
    /// The most important one first. The last ones go to the page when there is no room.
    pub options: Vec<Item>,
    /// Always on the page.
    pub more: Vec<Item>,
    /// At the right end, always in sight. The last one is the way out.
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

/// What everything in a strip needs, with the gaps before it.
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
    if needs.options.is_empty() {
        // Nothing but the explanation can give way, and then as little as needed.
        return Fit { has_text: true, has_keys: false, options: 0, has_more };
    }
    let mut used = needs.title + needs.actions + needs.more;
    let fitting = needs.options.iter().take_while(|width| {
        used += **width;
        used <= room
    });
    Fit { has_text: false, has_keys: false, options: fitting.count(), has_more: true }
}

/// A hairline between two groups.
fn rule(ui: &mut Ui) {
    ui.add_space(space::S);
    divider(ui, 20.0);
    ui.add_space(space::S);
}

impl Shell {
    /// Shows a strip above the dock, or above the one that is there already. Returns how many of its options fit.
    pub(super) fn show_strip(&mut self, ui: &mut Ui, layout: &Layout, strip: &Strip) -> usize {
        let id = Id::unique(("strip", strip.id));
        let mut slot = layout.strip();
        if let Some(below) = self.strip {
            slot.at.y = below.top() - space::GAP;
        }
        let margin = egui::Margin { left: 12, right: 6, top: 0, bottom: 0 };
        let room = slot.most.x - f32::from(margin.left + margin.right);
        let known = |ui: &Ui, key: &str| ui.data(|d| d.get_temp::<f32>(id.with(key)));
        let widths: Vec<Option<f32>> = strip.options.iter().map(|item| known(ui, item.key)).collect();
        let after = |ui: &Ui, key: &str, gap: f32| known(ui, key).map_or(0.0, |width| width + gap);
        let mut options: Vec<f32> = widths.iter().map(|width| width.unwrap_or_default() + GAP).collect();
        if let Some(first) = options.first_mut() {
            *first += RULE - GAP;
        }
        let needs = Needs {
            title: known(ui, "title").unwrap_or_default(),
            text: after(ui, "text", RULE),
            keys: after(ui, "keys", GAP),
            options,
            more: size::TARGET + GAP,
            actions: after(ui, "actions", RULE),
        };
        let fit = if widths.contains(&None) || known(ui, "title").is_none() {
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
        let shown = slot.show(ui, id, Surface::capsule().margin(margin), |ui| {
            // Wider than there is room while the parts are measured, which nobody sees.
            ui.set_max_width(10_000.0);
            ui.spacing_mut().item_spacing.x = 0.0;
            let measured =
                |ui: &mut Ui, add: &mut dyn FnMut(&mut Ui)| ui.scope(|ui| add(ui)).response.rect.width();
            let ink = colors(ui).ink_2;
            let width = measured(ui, &mut |ui| {
                ui.spacing_mut().item_spacing.x = space::S;
                let (sign, _) = ui.allocate_exact_size(egui::Vec2::splat(size::ICON), egui::Sense::hover());
                strip.hint.icon.paint(ui.painter(), sign.center(), size::ICON, ink);
                let title = label(ui, strip.hint.title, Type::Strong);
                if !fit.has_text && !strip.hint.text.is_empty() {
                    title.on_hover_text(&strip.hint.text);
                }
            });
            note(ui, "title", width);
            for (index, item) in strip.options[..fit.options].iter().enumerate() {
                if index == 0 {
                    rule(ui)
                } else {
                    ui.add_space(GAP)
                }
                let width = measured(ui, &mut |ui| {
                    ui.spacing_mut().item_spacing.x = space::S;
                    if !item.name.is_empty() {
                        label_color(ui, &item.name, Type::Body, ink);
                    }
                    (item.draw)(self, ui, Where::Strip);
                });
                note(ui, item.key, width);
            }
            if fit.has_text && !strip.hint.text.is_empty() {
                rule(ui);
                let wanted = rslicer_ui::text_width(ui, &strip.hint.text, Type::Body);
                let left = room - (needs.title + needs.actions + RULE + 1.0);
                if strip.options.is_empty() && wanted > left {
                    ui.scope(|ui| {
                        ui.set_max_width(left.max(LEAST_TEXT));
                        truncated(ui, &strip.hint.text, Type::Body, ink);
                    });
                } else {
                    label_color(ui, &strip.hint.text, Type::Body, ink);
                }
                note(ui, "text", wanted);
            }
            if fit.has_keys && !strip.hint.keys.is_empty() {
                ui.add_space(GAP);
                let width = measured(ui, &mut |ui| {
                    ui.spacing_mut().item_spacing.x = GAP;
                    strip.hint.keys.iter().for_each(|(key, meaning)| key_hint(ui, key, meaning));
                });
                note(ui, "keys", width);
            }
            if !strip.actions.is_empty() || fit.has_more {
                rule(ui);
            }
            if fit.has_more {
                let is_open = *self.workspace.stage().page() == InspectorPage::Tool;
                let name = "All options";
                if rslicer_ui::icon_toggle(ui, Icon::SlidersHorizontal, name, is_open, size::TARGET).clicked()
                {
                    if is_open {
                        self.workspace.back();
                    } else {
                        self.workspace.show(Shown::Page(InspectorPage::Tool));
                    }
                }
                ui.add_space(space::S);
            }
            let width = measured(ui, &mut |ui| {
                ui.spacing_mut().item_spacing.x = space::XS;
                strip.actions.iter().for_each(|item| (item.draw)(self, ui, Where::Strip));
            });
            note(ui, "actions", width);
        });
        if is_new {
            ui.ctx().request_discard("measuring the options of a tool");
        }
        self.strip = Some(shown.response.rect);
        fit.options
    }

    /// The options of the tool that its strip has no room for.
    pub(in crate::view) fn tool_page(&mut self, ui: &mut Ui) {
        let Some(strip) = self.strip_of_tool(ui) else { return };
        let c = colors(ui);
        label_color(ui, &strip.hint.text, Type::Body, c.ink_2);
        if !strip.hint.keys.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                strip.hint.keys.iter().for_each(|(key, meaning)| key_hint(ui, key, meaning));
            });
        }
        let shown = self.viewport.options_in_strip.min(strip.options.len());
        for item in strip.options[shown..].iter().chain(&strip.more) {
            if item.is_wide {
                (item.draw)(self, ui, Where::Page);
                continue;
            }
            let height = row_height(ui);
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), height),
                Lay::left_to_right(Align::Center),
                |ui| {
                    ui.set_min_height(height);
                    if item.name.is_empty() {
                        return (item.draw)(self, ui, Where::Page);
                    }
                    label(ui, &item.name, Type::Body);
                    ui.with_layout(Lay::right_to_left(Align::Center), |ui| {
                        (item.draw)(self, ui, Where::Page);
                    });
                },
            );
        }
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
        let empty = Needs { options: Vec::new(), ..needs };
        assert!(fit(&empty, false, 100.0).has_text, "without options, it says what to do");
        let needs = Needs { options: vec![100.0], ..empty };
        assert!(fit(&needs, true, 2000.0).has_more);
    }
}
