//! The settings themselves: the pinned ones and the dials, or a long list of which only the part in view is drawn.

use std::collections::HashMap;

use egui::accesskit::Role;
use egui::{Id, Margin, Rect, Response, Sense, Ui, UiBuilder, WidgetInfo, pos2, vec2};
use rslicer_config::OptionId;
use rslicer_ui::theme::{Type, colors, focus_ring, radius, reduced_motion, row_height, size, space};
use rslicer_ui::{
    Button, Card, DialRow, DialTracks, Explanation, Icon, SettingRow, Tone, empty_state, explain, text_width,
    truncated,
};

use super::setting_row::{self, RowAction, ShownSetting, Whence, is_typed_in};
use crate::state::catalogue::{Scope, catalogue};
use crate::state::guide::dials::Dial;
use crate::state::guide::topics::Remedy;
use crate::state::settings_list::{Row, Target};
use crate::state::settings_view::{Insight, Line, Section, Tier};
use crate::state::stage::{InspectorPage, Surface};
use crate::state::workspace::counted;
use crate::view::Shell;

/// How many changes are listed below a result before the rest is a click away.
const CHANGES: usize = 6;

/// What a click in the list does.
enum Act {
    Row(Target, OptionId, RowAction),
    Fold(Section),
    Open(Dial),
    Turn(Dial, usize),
    All(Dial),
    /// Everything behind the dial back to the preset, or to the print.
    Reset(Dial),
    ResetSection(Section),
    /// Everything of a preset back.
    ResetPreset(Target),
    OtherHardware(usize),
    Remedy(&'static Remedy),
    /// Puts a pinned setting above the one that is so many from the top.
    Place(OptionId, usize),
}

/// What all rows of a frame need to know.
struct Shown<'a> {
    shell: &'a Shell,
    insight: &'a Insight,
    is_search: bool,
    /// The setting that somebody looked for, how much it glows, and whether to scroll to it.
    wanted: Option<(OptionId, f32, bool)>,
}

impl Shell {
    pub(super) fn setting_list(&mut self, ui: &mut Ui) {
        if let Some(id) = self.workspace.take_wanted_setting() {
            self.settings.reveal = Some((id, None));
        }
        let mut lines = self.workspace.settings_lines();
        self.stay_with_the_typist(ui, &mut lines);
        let view = &self.workspace.settings;
        let (is_search, is_changed) = (!view.query.trim().is_empty(), view.changed_only);
        if lines.is_empty() {
            return self.nothing(ui);
        }
        let insight = self.workspace.insight();
        let wanted = self.glow(ui);
        let shown = Shown { shell: self, insight: &insight, is_search, wanted };
        let mut acts = Vec::new();
        ui.spacing_mut().item_spacing.y = 0.0;
        if is_search {
            // Few enough to lay out all of them.
            for line in &lines {
                shown.line(ui, line, Whence::List, &mut acts);
            }
        } else if self.workspace.prefs.tier == Tier::Essentials && !is_changed {
            shown.pinned(ui, &lines, &mut acts);
            shown.dials(ui, &mut acts);
        } else {
            shown.long(ui, &lines, &mut acts);
        }
        if is_changed && !is_search && self.workspace.rival_name().is_none() {
            ui.add_space(space::M);
            under_names(ui, |ui| self.keep_or_reset(ui));
        }
        ui.add_space(space::XL);
        self.act(acts);
    }

    /// The changes, below a result.
    pub(super) fn changes_below(&mut self, ui: &mut Ui) {
        let all = self.workspace.changed_lines();
        let count = all.iter().filter(|line| matches!(line, Line::Setting { .. })).count();
        if count == 0 || self.workspace.settings.changed_only {
            return;
        }
        let insight = self.workspace.insight();
        let mut acts = Vec::new();
        ui.spacing_mut().item_spacing.y = 0.0;
        heading(ui, "Changed", 0, 0, None);
        let shown = Shown { shell: self, insight: &insight, is_search: false, wanted: None };
        let settings = all.iter().filter(|line| matches!(line, Line::Setting { .. }));
        for line in settings.take(CHANGES) {
            shown.line(ui, line, Whence::Changed, &mut acts);
        }
        if count > CHANGES && link(ui, &format!("Show all {count} changes")).clicked() {
            self.workspace.settings.changed_only = true;
        }
        under_names(ui, |ui| {
            ui.add_space(space::S);
            self.keep_or_reset(ui);
        });
        self.act(acts);
    }

    /// Something else may come into view while somebody types, such as a file that was opened. What was typed is for what was
    /// on show then.
    fn stay_with_the_typist(&mut self, ui: &Ui, lines: &mut [Line]) {
        let target = self.workspace.settings_target();
        let Some(before) = self.settings.shown.replace(target.clone()) else { return };
        let field = ui.memory(|m| m.focused()).filter(|_| ui.ctx().text_edit_focused());
        let is_in_use =
            |id: Id| catalogue().settings.iter().any(|setting| is_typed_in(id, setting.name, &before));
        if before == target || !field.is_some_and(is_in_use) {
            return;
        }
        rslicer_ui::finish_typing(ui.ctx());
        for line in lines {
            if let Line::Setting { target: of, .. } = line
                && *of == target
            {
                *of = before.clone();
            }
        }
        self.settings.shown = Some(before);
    }

    fn nothing(&mut self, ui: &mut Ui) {
        ui.add_space(space::XXL);
        let (title, body) = self.workspace.nothing_listed();
        let view = &mut self.workspace.settings;
        super::padded(ui, |ui| {
            empty_state(ui, Icon::Search, title, body, |ui| {
                if view.changed_only && ui.add(Button::new("Show all settings")).clicked() {
                    view.changed_only = false;
                } else if !view.query.is_empty() && ui.add(Button::new("Clear the search")).clicked() {
                    view.query.clear();
                }
            });
        });
    }

    /// Lights up a setting that somebody looked for, and lets it fade.
    fn glow(&mut self, ui: &Ui) -> Option<(OptionId, f32, bool)> {
        // In seconds. Panels need a moment to unfold, during which places still change.
        const UNFOLDING: f64 = 0.25;
        const FULL: f64 = 0.8;
        const GONE: f64 = 1.4;
        let now = ui.input(|i| i.time);
        let (id, since) = self.settings.reveal.as_mut()?;
        let age = now - *since.get_or_insert(now);
        let id = *id;
        if age > GONE {
            self.settings.reveal = None;
            return None;
        }
        let is_still = reduced_motion(ui.ctx()) && age < FULL;
        ui.ctx().request_repaint_after_secs(if is_still { 0.1 } else { 0.0 });
        let glow = if age < FULL { 1.0 } else { 1.0 - (age - FULL) / (GONE - FULL) };
        Some((id, glow as f32, age < UNFOLDING))
    }

    fn act(&mut self, acts: Vec<Act>) {
        let w = &mut self.workspace;
        for act in acts {
            let (target, id, action) = match act {
                Act::Fold(section) => {
                    w.toggle_section(section);
                    continue;
                }
                Act::Open(dial) => {
                    w.toggle_dial(dial);
                    continue;
                }
                Act::Turn(dial, choice) => {
                    w.turn(&w.print_target(), dial, choice);
                    if let Some(next) = dial.next_step(choice) {
                        w.run(next);
                    }
                    continue;
                }
                Act::All(dial) => {
                    w.show_dial_settings(dial);
                    continue;
                }
                Act::Reset(dial) => {
                    w.reset_dial(dial);
                    continue;
                }
                Act::ResetSection(section) => {
                    w.reset_section(section);
                    continue;
                }
                Act::ResetPreset(target) => {
                    w.revert_all(&target);
                    continue;
                }
                Act::OtherHardware(page) => {
                    w.toggle_other_hardware(page);
                    continue;
                }
                Act::Remedy(remedy) => {
                    w.apply_remedy(remedy);
                    continue;
                }
                Act::Place(id, to) => {
                    if let Some(setting) = w.catalogue.find(id) {
                        w.move_pin(setting, to);
                    }
                    continue;
                }
                Act::Row(target, id, action) => (target, id, action),
            };
            match action {
                RowAction::Set(value) => w.set_option(&target, id, Some(&value), None),
                RowAction::Own => w.give_own_value(&target, id),
                RowAction::Drag(value) => {
                    let tag = Id::unique((id, &target)).value();
                    w.set_option(&target, id, Some(&value), Some(tag));
                }
                RowAction::DragEnded => w.seal(),
                RowAction::Revert => w.take_back(&target, id),
                RowAction::Edit => w.show(Surface::Page(InspectorPage::Text(target, id))),
                RowAction::From => w.show(Surface::Page(InspectorPage::Provenance(target, id))),
                RowAction::Pin | RowAction::Nudge(_) => {
                    let Some(setting) = w.catalogue.find(id) else { continue };
                    match action {
                        RowAction::Nudge(up) => w.nudge_pin(setting, up),
                        _ => w.toggle_pinned(setting),
                    }
                }
                // Only pinned ones are held, and the list has found their place already.
                RowAction::Hold(_) | RowAction::Drop(_) => {}
            }
        }
    }
}

impl Shown<'_> {
    fn row(&self, index: usize, target: &Target) -> Row {
        self.shell.workspace.row_of(target, &catalogue().settings[index])
    }

    fn line(&self, ui: &mut Ui, line: &Line, whence: Whence, acts: &mut Vec<Act>) {
        match line {
            Line::Setting { index, target, is_alone } => {
                let row = self.row(*index, target);
                self.setting(ui, *index, target, *is_alone, &row, whence, acts);
            }
            Line::Section { section, title, changed, is_folded } => {
                match heading(ui, title, usize::from(section.group.is_some()), *changed, Some(*is_folded)).1 {
                    Some(Clicked::Title) => acts.push(Act::Fold(*section)),
                    Some(Clicked::Reset) => acts.push(Act::ResetSection(*section)),
                    None => {}
                }
            }
            Line::Preset { title, changed, target } => {
                if heading(ui, title, 0, *changed, None).1 == Some(Clicked::Reset) {
                    acts.push(Act::ResetPreset(target.clone()));
                }
            }
            Line::OtherHardware { page, count, is_open } => {
                let text = format!("{} for other hardware", counted(*count, "setting"));
                let (title, clicked) = heading(ui, &text, 1, 0, Some(!is_open));
                title.on_hover_text("This printer does not have what they are for");
                if clicked.is_some() {
                    acts.push(Act::OtherHardware(*page));
                }
            }
            Line::Pinned => _ = heading(ui, "Pinned", 1, 0, None),
            Line::Diagnosis(topic) => {
                super::beside(ui, |ui| {
                    let w = &self.shell.workspace;
                    let helps: Vec<_> = topic.remedies.iter().filter(|one| w.is_remedy(one)).collect();
                    let labels: Vec<&str> = helps.iter().map(|one| one.label).collect();
                    let card = Card::new(Tone::Suggestion, topic.title).detail(topic.advice);
                    if let Some(at) = card.actions(&labels).actions_below().show(ui) {
                        acts.push(Act::Remedy(helps[at]));
                    }
                    ui.add_space(space::S);
                });
            }
            Line::MoreOf { dial, count } => {
                let text = format!("All {count} {} settings", dial.label().to_lowercase());
                if link(ui, &text).clicked() {
                    acts.push(Act::All(*dial));
                }
            }
            // Drawn together with what they open into.
            Line::Dial { .. } => {}
        }
    }

    fn setting(
        &self,
        ui: &mut Ui,
        index: usize,
        target: &Target,
        is_alone: bool,
        row: &Row,
        whence: Whence,
        acts: &mut Vec<Act>,
    ) {
        let w = &self.shell.workspace;
        let setting = &catalogue().settings[index];
        let glow = match self.wanted {
            Some((id, glow, scrolls)) if id == setting.id && whence != Whence::Changed => {
                if scrolls {
                    let place =
                        Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), row_height(ui)));
                    ui.scroll_to_rect(place, Some(egui::Align::Center));
                }
                glow
            }
            _ => 0.0,
        };
        let place = match self.is_search {
            true if w.is_for_other_hardware(setting) => {
                format!("{} · for other hardware", setting.place_text())
            }
            true => setting.place_text(),
            false => String::new(),
        };
        let is_pinned = w.prefs.pins.contains(setting);
        let named = w.filament_choices(setting);
        let shown = ShownSetting {
            setting,
            row,
            target,
            whence,
            is_alone,
            is_compared: setting.scope == Scope::Print && w.rival_name().is_some(),
            note: &w.difference(target, setting, row),
            place: &place,
            invalid: w.invalid(setting.id),
            idle: self.insight.idle.why(setting),
            is_pinned,
            moves: if is_pinned { w.pin_moves(setting) } else { [false; 2] },
            named: named.as_deref(),
            currency: &w.prefs.currency,
            glow,
        };
        if let Some(action) = shown.show(ui) {
            acts.push(Act::Row(target.clone(), setting.id, action));
        }
    }

    /// The pinned settings, which can be dragged into another order.
    fn pinned(&self, ui: &mut Ui, lines: &[Line], acts: &mut Vec<Act>) {
        let pinned = lines.iter().take_while(|line| !matches!(line, Line::Dial { .. }));
        let (mut middles, mut tops) = (Vec::new(), Vec::new());
        let first = acts.len();
        for line in pinned {
            let top = ui.cursor().top();
            self.line(ui, line, Whence::Pinned, acts);
            if matches!(line, Line::Setting { .. }) {
                tops.push(top);
                middles.push((top + ui.cursor().top()) / 2.0);
            }
        }
        if tops.is_empty() {
            return;
        }
        tops.push(ui.cursor().top());
        for act in &mut acts[first..] {
            let Act::Row(_, id, action) = act else { continue };
            let to = |y: f32| middles.iter().filter(|middle| **middle < y).count();
            match *action {
                RowAction::Hold(y) => {
                    let line = egui::Stroke::new(2.0, colors(ui).accent);
                    ui.painter().hline(ui.max_rect().x_range(), tops[to(y)], line);
                }
                RowAction::Drop(y) => *act = Act::Place(*id, to(y)),
                _ => {}
            }
        }
        ui.add_space(space::M);
    }

    fn dials(&self, ui: &mut Ui, acts: &mut Vec<Act>) {
        let w = &self.shell.workspace;
        let tracks = DialTracks::of(
            ui,
            Dial::ALL.map(|dial| (dial.label(), dial.choices())).iter().map(|(name, all)| (*name, &all[..])),
        );
        for dial in Dial::ALL {
            let reading = self.insight.dial(dial);
            let is_open = w.prefs.open_dials.contains(&dial);
            // What would change nothing is not there to choose.
            let offered: Vec<usize> =
                (0..3).filter(|i| reading.is_offered[*i] || reading.choice == Some(*i)).collect();
            let labels: Vec<&str> = offered.iter().map(|i| dial.choices()[*i]).collect();
            let chosen = reading.choice.and_then(|choice| offered.iter().position(|i| *i == choice));
            let id = Id::unique(("dial", dial));
            let tips: Vec<String> = offered.iter().map(|i| reading.tips[*i].clone()).collect();
            let row = DialRow::new(id, dial.label(), &labels).tips(&tips).tracks(tracks);
            let row = row.changed(reading.changed).force(Some(is_open));
            let shown = row.show(ui, chosen, |ui| {
                for line in w.dial_lines(dial) {
                    self.line(ui, &line, Whence::Dial, acts);
                }
            });
            // Clicks and arrow keys on the name say what it should be from now on.
            if ui.data(|d| d.get_temp::<bool>(id)).is_some_and(|open| open != is_open) {
                acts.push(Act::Open(dial));
            }
            if let Some(picked) = shown.picked {
                acts.push(Act::Turn(dial, offered[picked]));
            }
            if shown.is_reverted {
                acts.push(Act::Reset(dial));
            }
            if shown.header.hovered() {
                let mut facts: Vec<(&str, String)> =
                    offered.iter().map(|i| (dial.choices()[*i], dial.explain(*i).to_owned())).collect();
                if reading.objects > 0 && !w.print_target().is_override() {
                    let differ = if reading.objects == 1 { "has" } else { "have" };
                    let text =
                        format!("{} {differ} settings of their own", counted(reading.objects, "object"));
                    facts.push(("Also", text));
                }
                explain(
                    shown.header,
                    &Explanation { title: dial.label(), body: "", facts: &facts, shortcut: "" },
                );
            }
        }
    }

    /// Measures all lines and draws those near the visible part, so 600 settings cost as much as 30.
    fn long(&self, ui: &mut Ui, lines: &[Line], acts: &mut Vec<Act>) {
        let w = &self.shell.workspace;
        let settings = &catalogue().settings;
        let mut rows: HashMap<usize, Row> = HashMap::new();
        let mut tops = Vec::with_capacity(lines.len());
        let mut y = 0.0;
        for (i, line) in lines.iter().enumerate() {
            tops.push(y);
            y += match line {
                Line::Setting { index, target, is_alone } => {
                    let setting = &settings[*index];
                    let row = self.row(*index, target);
                    let is_invalid = w.invalid(setting.id).is_some();
                    let height = setting_row::height(ui, setting, &row.value, *is_alone, false, is_invalid);
                    rows.insert(i, row);
                    height
                }
                Line::OtherHardware { .. } => heading_height(ui, 1),
                Line::Section { section, .. } => heading_height(ui, usize::from(section.group.is_some())),
                _ => heading_height(ui, 0),
            };
        }
        let (_, all) = ui.allocate_space(vec2(ui.available_width(), y));
        let seen = ui.clip_rect().y_range();
        // A few rows beyond the edge stay alive, so that Tab can walk out of view and take the list along.
        let beyond = 4.0 * row_height(ui);
        let first = tops.partition_point(|top| all.top() + top < seen.min - beyond).saturating_sub(1);
        let end = tops.partition_point(|top| all.top() + top <= seen.max + beyond);
        // And the one that somebody types in or looks for, wherever it is.
        let field = ui.memory(|m| m.focused()).filter(|_| ui.ctx().text_edit_focused());
        let is_kept = |line: &Line| match line {
            Line::Setting { index, target, .. } => {
                let setting = &settings[*index];
                field.is_some_and(|id| is_typed_in(id, setting.name, target))
                    || self.wanted.is_some_and(|(id, ..)| id == setting.id)
            }
            _ => false,
        };
        let kept = lines.iter().enumerate().filter(|(i, line)| !(first..end).contains(i) && is_kept(line));
        let kept: Vec<usize> = kept.map(|(i, _)| i).collect();
        for i in (first..end).chain(kept) {
            let bottom = tops.get(i + 1).copied().unwrap_or(y);
            let place = Rect::from_min_max(
                pos2(all.left(), all.top() + tops[i]),
                pos2(all.right(), all.top() + bottom),
            );
            let mut child = ui.new_child(UiBuilder::new().max_rect(place).id_salt(i));
            match (&lines[i], rows.get(&i)) {
                (Line::Setting { index, target, is_alone }, Some(row)) => {
                    self.setting(&mut child, *index, target, *is_alone, row, Whence::List, acts);
                }
                (line, _) => self.line(&mut child, line, Whence::List, acts),
            }
        }
    }
}

fn heading_height(ui: &Ui, depth: usize) -> f32 {
    row_height(ui) + if depth == 0 { space::L } else { space::XS }
}

#[derive(PartialEq)]
enum Clicked {
    Title,
    Reset,
}

/// The title of what follows, which folds it if it can be folded, and how much is changed, which takes that back.
fn heading(
    ui: &mut Ui,
    title: &str,
    depth: usize,
    changed: usize,
    is_folded: Option<bool>,
) -> (Response, Option<Clicked>) {
    let c = colors(ui);
    let (_, all) = ui.allocate_space(vec2(ui.available_width(), heading_height(ui, depth)));
    let rect = all.with_min_y(all.bottom() - row_height(ui));
    let y = rect.center().y;
    // Screen readers jump between headings.
    let sense = if is_folded.is_some() { Sense::click() } else { Sense::hover() };
    let id = ui.scope_id().with(("heading", title, depth));
    let response = ui.interact(rect, id, sense);
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_role(Role::Heading);
        node.set_label(title);
        if let Some(is_folded) = is_folded {
            node.set_expanded(!is_folded);
        }
        if changed > 0 {
            node.set_description(format!("{changed} changed"));
        }
    });
    if response.hovered() && is_folded.is_some() {
        ui.painter().rect_filled(rect, radius::CONTROL, c.hover);
    }
    if let Some(is_folded) = is_folded {
        let icon = if is_folded { Icon::ChevronRight } else { Icon::ChevronDown };
        let at = pos2(rect.left() + SettingRow::MARK, y);
        icon.paint(ui.painter(), at, size::ICON_SMALL, c.ink_3);
    }
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(SettingRow::inside(rect))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    child.spacing_mut().item_spacing.x = space::M;
    let mut is_reset = false;
    if changed > 0 {
        let text = format!("{changed} changed");
        let width = text_width(&child, &text, Type::Caption) + size::ICON_SMALL + 3.0 * space::XS;
        let (rect, _) = child.allocate_exact_size(vec2(width, size::TARGET), Sense::hover());
        let reset = child.interact(rect, id.with("reset"), Sense::click());
        let name = format!("Reset {title}");
        reset.widget_info(|| WidgetInfo::labeled(Role::Button, true, &name));
        // The arrow comes with the pointer: the count is what matters while nobody is here.
        let is_near = reset.hovered() || reset.has_focus();
        let ink = if is_near { c.ink } else { c.ink_2 };
        let painter = child.painter();
        if is_near {
            // Around the count, which ends where values do.
            painter.rect_filled(rect.with_max_x(rect.right() + space::XS), radius::CONTROL, c.hover);
        }
        if is_near || response.hovered() {
            let at = pos2(rect.left() + space::XS + size::ICON_SMALL / 2.0, y);
            Icon::Undo2.paint(painter, at, size::ICON_SMALL, ink);
        }
        painter.text(pos2(rect.right(), y), egui::Align2::RIGHT_CENTER, text, Type::Caption.font(), ink);
        focus_ring(&child, &reset, rect);
        is_reset = reset.on_hover_text(name).clicked();
    }
    let (style, ink) = if depth == 0 { (Type::Title, c.ink) } else { (Type::Heading, c.ink_2) };
    child
        .with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| truncated(ui, title, style, ink));
    focus_ring(ui, &response, rect);
    let clicked = match () {
        () if is_reset => Some(Clicked::Reset),
        () if response.clicked() => Some(Clicked::Title),
        () => None,
    };
    (response, clicked)
}

/// A way on among the rows. Its text begins where their names do.
fn link(ui: &mut Ui, text: &str) -> Response {
    let row = egui::Layout::left_to_right(egui::Align::Center);
    let size = vec2(ui.available_width(), row_height(ui));
    let link = ui.allocate_ui_with_layout(size, row, |ui| {
        ui.add_space(SettingRow::LABEL - space::M);
        ui.add(Button::link(text).compact())
    });
    link.inner
}

/// Something else among the rows, which begins where their names do.
fn under_names(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let margin = Margin { left: SettingRow::LABEL as i8, right: space::M as i8, ..Margin::ZERO };
    egui::Frame::new().inner_margin(margin).show(ui, add);
}
