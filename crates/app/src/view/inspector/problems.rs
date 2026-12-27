//! What keeps a plate from being printed well, and what helps.

use egui::accesskit::Role;
use egui::text::LayoutJob;
use egui::{Id, Rect, Sense, Ui, UiBuilder, WidgetInfo, pos2, vec2};
use rslicer_ui::theme::{Type, colors, focus_ring, radius, size, space};
use rslicer_ui::{Button, Card, Icon, Tone, empty_state, hairline, text_width};

use crate::engine::{Fix, Severity};
use crate::state::problems::{ProblemGroup, more_problems, problem_count};
use crate::state::stage::{InspectorPage, Surface};
use crate::view::{Shell, severity_look};

/// Keeps numbers and their unit in one line.
fn unbroken(text: &str) -> String {
    text.replace(" mm", "\u{a0}mm")
}

impl Shell {
    /// Only while there are problems: the worst, with what repairs it. The rest of the row leads to all of them.
    pub(super) fn problems_line(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let groups = self.workspace.problem_groups();
        let Some(worst) = groups.first() else { return };
        let (icon, ink, _) = severity_look(c, worst.severity);
        // The words beside it name what it is about already.
        let button = worst.fix.map(|fix| (Button::new(&fix.verb()).compact().natural_width(ui), fix));
        let end = button.map_or(size::ICON_SMALL, |(width, _)| width);
        let lead = size::ICON + space::M;
        let whole = ui.available_width() - 2.0 * space::INSET - lead;
        let beside = whole - end - space::L;
        // Beside a button, words in several lines would stand in a column of their own.
        let title = unbroken(&worst.title);
        let is_below = button.is_some() && text_width(ui, &title, Type::Strong) > beside;
        let room = if is_below { whole } else { beside };
        let lines = |text: &str, style: Type, ink| {
            let mut job = LayoutJob::simple(text.into(), style.font(), ink, room);
            job.sections.iter_mut().for_each(|part| part.format.line_height = Some(style.line_height()));
            ui.painter().layout_job(job)
        };
        let title = lines(&title, Type::Strong, c.ink);
        let more = more_problems(&groups).map(|more| lines(&format!("and {more}"), Type::Small, c.ink_2));
        let text = title.size().y + more.as_ref().map_or(0.0, |more| more.size().y);
        let below_text = if is_below { space::S + size::TARGET } else { 0.0 };
        let height = (text + below_text + 2.0 * space::M).max(size::CAPSULE);

        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
        let response = ui.interact(rect, Id::unique("problems"), Sense::click());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, problem_count(&groups)));
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(&*worst.title));
        if response.hovered() {
            ui.painter().rect_filled(rect, 0.0, c.hover);
        }
        let inside = rect.shrink2(vec2(space::INSET, 0.0));
        let top = rect.center().y - (text + below_text) / 2.0;
        // The sign, the first line and what stands at its end are on one height.
        let first = top + Type::Strong.line_height() / 2.0;
        icon.paint(ui.painter(), pos2(inside.left() + size::ICON / 2.0, first), size::ICON, ink);
        let at = pos2(inside.left() + lead, top);
        let below = at + vec2(0.0, title.size().y);
        ui.painter().galley(at, title, c.ink);
        if let Some(more) = more {
            ui.painter().galley(below, more, c.ink_2);
        }
        focus_ring(ui, &response, rect.shrink(f32::from(radius::MARK) / 2.0));
        let is_fixed = match button {
            Some((width, fix)) => {
                // Below the words there is room for all of its name.
                let (place, name) = if is_below {
                    let place =
                        Rect::from_min_size(at + vec2(0.0, text + space::S), vec2(room, size::TARGET));
                    (place, fix.label())
                } else {
                    let center = pos2(inside.right() - width / 2.0, first);
                    (Rect::from_center_size(center, vec2(width, size::TARGET)), fix.verb())
                };
                let mut child = ui.new_child(UiBuilder::new().max_rect(place));
                let button = child.add(Button::new(&name).compact());
                button.widget_info(|| WidgetInfo::labeled(Role::Button, true, fix.label()));
                button.clicked()
            }
            None => {
                let end = pos2(inside.right() - size::ICON_SMALL / 2.0, first);
                Icon::ChevronRight.paint(ui.painter(), end, size::ICON_SMALL, c.ink_3);
                false
            }
        };
        if is_fixed {
            self.workspace.fix_problems(worst);
        } else if response.clicked() {
            self.workspace.show(Surface::Page(InspectorPage::Problems));
        }
        hairline(ui);
    }

    pub(super) fn problems(&mut self, ui: &mut Ui) {
        let groups = self.workspace.problem_groups();
        if groups.is_empty() {
            ui.add_space(space::XXL);
            empty_state(ui, Icon::Check, "No problems", "This plate can be printed as it is.", |_| {});
        }
        for group in &groups {
            self.problem_card(ui, group);
        }
    }

    pub(super) fn problem_card(&mut self, ui: &mut Ui, group: &ProblemGroup) {
        let tone = match group.severity {
            Severity::Note => Tone::Suggestion,
            Severity::Warning => Tone::Warning,
            Severity::Error => Tone::Danger,
        };
        let fix = group.fix.map(Fix::label);
        let show = group.is_somewhere().then_some("Show me");
        let actions: Vec<&str> = fix.as_deref().into_iter().chain(show).collect();
        let (title, detail) = (unbroken(&group.title), unbroken(&group.detail));
        let mut card = Card::new(tone, &title).detail(&detail).actions(&actions).actions_below();
        if group.severity == Severity::Note {
            card = card.icon(Icon::Info);
        }
        match card.show(ui) {
            Some(0) if fix.is_some() => self.workspace.fix_problems(group),
            Some(_) => self.workspace.show_problems(group),
            None => {}
        }
    }
}
