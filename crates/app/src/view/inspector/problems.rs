//! What keeps a plate from being printed well, and what helps.

use egui::accesskit::Role;
use egui::{Id, Sense, Ui, UiBuilder, WidgetInfo, vec2};
use rslicer_ui::theme::{Type, colors, focus_ring, radius, size, space};
use rslicer_ui::{Card, Icon, Tone, empty_state, hairline, label_color, truncated};

use crate::engine::{Problem, Severity};
use crate::state::stage::{InspectorPage, Surface};
use crate::view::{Shell, severity_look};

impl Shell {
    /// Leads to the problems, only while there are any. Says the worst one.
    pub(super) fn problems_line(&mut self, ui: &mut Ui) {
        const HEIGHT: f32 = 36.0;
        let c = colors(ui);
        let Some(problems) = self.workspace.problems_in_short() else { return };
        let (icon, ink, _) = severity_look(c, problems.worst);
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), HEIGHT));
        let response = ui.interact(rect, Id::unique("problems"), Sense::click());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, problems.title()));
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(&*problems.text));
        if response.hovered() {
            ui.painter().rect_filled(rect, 0.0, c.hover);
        }
        let inside = rect.shrink2(vec2(space::INSET, 0.0));
        icon.paint(ui.painter(), inside.left_center() + vec2(size::ICON / 2.0, 0.0), size::ICON, ink);
        let end = inside.right_center() - vec2(size::ICON_SMALL / 2.0, 0.0);
        Icon::ChevronRight.paint(ui.painter(), end, size::ICON_SMALL, c.ink_3);
        let text = inside.with_min_x(inside.left() + size::ICON + space::M).with_max_x(end.x - space::L);
        let row = egui::Layout::right_to_left(egui::Align::Center);
        let mut child = ui.new_child(UiBuilder::new().max_rect(text).layout(row));
        child.spacing_mut().item_spacing.x = space::M;
        if problems.count > 1 {
            label_color(&mut child, &format!("{} more", problems.count - 1), Type::Small, c.ink_2);
        }
        let row = egui::Layout::left_to_right(egui::Align::Center);
        child.with_layout(row, |ui| truncated(ui, &problems.text, Type::Strong, c.ink));
        focus_ring(ui, &response, rect.shrink(f32::from(radius::MARK) / 2.0));
        if response.clicked() {
            self.workspace.show(Surface::Page(InspectorPage::Problems));
        }
        hairline(ui);
    }

    pub(super) fn problems(&mut self, ui: &mut Ui) {
        let problems = self.workspace.problem_list();
        if problems.is_empty() {
            ui.add_space(space::XXL);
            empty_state(ui, Icon::Check, "No problems", "This plate can be printed as it is.", |_| {});
        }
        for problem in &problems {
            self.problem_card(ui, problem);
        }
    }

    pub(super) fn problem_card(&mut self, ui: &mut Ui, problem: &Problem) {
        let (title, _) = problem.parts();
        let detail = self.workspace.problem_detail(problem);
        let tone = match problem.severity {
            Severity::Note => Tone::Suggestion,
            Severity::Warning => Tone::Warning,
            Severity::Error => Tone::Danger,
        };
        let fix = problem.fix.map(|fix| fix.label());
        let show = problem.is_somewhere().then_some("Show me");
        let actions: Vec<&str> = fix.into_iter().chain(show).collect();
        let mut card = Card::new(tone, title).detail(&detail).actions(&actions);
        if problem.severity == Severity::Note {
            card = card.icon(Icon::Info);
        }
        match card.show(ui) {
            Some(0) if fix.is_some() => self.workspace.apply_fix(problem),
            Some(_) => self.workspace.show_problem(problem),
            None => {}
        }
    }
}
